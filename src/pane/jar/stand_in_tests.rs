//! A jar for tests that runs a real program in this process: the tests of what
//! a tab does need no built `spyc-jar`, and no process of its own for each
//! tab (#1612). A test asks for one by its place ([`place`]); [`super::spawn`]
//! then starts the program here, on a PTY this holds, and takes it through the
//! same client, over the same socket and frames, as it takes a real jar's.
//!
//! What a tab sees of a jar is here: output, a window ahead of the owner's acks
//! at most, input, sizes, signals, the foreground, what `describe` says of the
//! program, and an exit sent once all the output has gone. A program whose
//! owner has gone runs on, until its test's [`TestDir`] ends it.
//!
//! What it leaves out, a test of a jar itself asks of a real one
//! ([`super::test_dir::built_jar`]):
//! - it has no process: its tab names none, and `describe` gives no `pid`, since
//!   that would be the test's own, which a test may signal;
//! - it holds no lock, which a process can't see its own of;
//! - it writes no token and no start's mark, and takes one owner in its life:
//!   nothing takes a tab back from it, so it keeps no log to replay and no
//!   snapshot;
//! - it refuses an upgrade, and signals nothing its program left behind.
//!
//! The tests below run each on both, so the stand-in can't pass what a real jar
//! fails, nor the other way round. [`super::fake`] is the other test jar: it runs
//! nothing, and a test writes its every frame.

use std::collections::VecDeque;
use std::io::Write as _;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::Duration;

use anyhow::Context;
use rustix::event::{PollFd, PollFlags};
use rustix::process::{Pid, Signal, kill_process_group};
use spyc_jar::proto::{self, JarSignal, Msg, ReadError, Role, reason};

use super::test_dir::TestDir;
use super::{Jarred, Place, ReplayGate, Resume, Spec, connect, offsets, place as places};
use crate::pane::earlier::{Earlier, Forget, How, PtyStart, Started, start_program};

/// The `binary` of a place whose jars are stand-ins: no file has the name.
const BINARY: &str = "(a stand-in jar)";

/// How far the program may print ahead of its owner's acks, as a jar's default.
const WINDOW: u64 = 1 << 20;

/// How long a welcome, a hello or a lookup's question may take.
const WAIT: Duration = Duration::from_secs(20);

/// A place in `dir` whose jars are stand-ins. `dir` ends what they still run.
pub fn place(dir: &TestDir) -> Place {
    Place {
        binary: PathBuf::from(BINARY),
        ..super::tests::place_in(dir.path(), PathBuf::new())
    }
}

/// Whether `place`'s jars are stand-ins.
pub(super) fn is_at(place: &Place) -> bool {
    place.binary == Path::new(BINARY)
}

/// Start `argv` in a stand-in listening at `socket`, and take it as its
/// owner, as [`super::spawn`] does a real jar's.
pub(super) fn spawn(
    spec: &Spec,
    socket: &Path,
    (argv, env): (&[String], &[(String, String)]),
    cwd: &Path,
    size: (u16, u16),
    (earlier, forget): (Earlier, &Forget),
) -> anyhow::Result<Jarred> {
    let (master, slave) = crate::pane::pty_host::native::for_a_test(size)?;
    let flags = rustix::fs::fcntl_getfl(&master)?;
    rustix::fs::fcntl_setfl(&master, flags | rustix::fs::OFlags::NONBLOCK)?;
    let listener = UnixListener::bind(socket).context("bind the stand-in's socket")?;
    let named = [
        env,
        &[("SPYC_JAR_SOCKET".into(), socket.display().to_string())],
    ]
    .concat();
    let started = start_program(
        earlier,
        forget,
        How::Pty(PtyStart {
            slave: &slave,
            argv,
            cwd,
            env: &named,
        }),
    )
    .inspect_err(|_| {
        let _ = std::fs::remove_file(socket);
    })?;
    let Started::Pty(program) = started else {
        anyhow::bail!("a start on a PTY started a jar");
    };
    drop(slave);
    let jar = Arc::new(StandIn {
        pid: program
            .process_id()
            .and_then(|pid| Pid::from_raw(i32::try_from(pid).ok()?))
            .context("the program's pid")?,
        master,
        socket: socket.to_path_buf(),
        state: Mutex::default(),
        changed: Condvar::new(),
        exited: Bell::new()?,
        over: Bell::new()?,
    });
    let on = |run: fn(&Arc<StandIn>)| {
        let jar = Arc::clone(&jar);
        thread::spawn(move || run(&jar));
    };
    on(StandIn::read_the_program);
    let waits = Arc::clone(&jar);
    thread::spawn(move || waits.wait_for_the_program(program));
    let listens = Arc::clone(&jar);
    thread::spawn(move || listens.listen(&listener));

    let (client, welcome) = places::connect(socket, Role::Owner, WAIT, b"a stand-in's")?;
    let Msg::Welcome {
        child_pid, base, ..
    } = welcome
    else {
        anyhow::bail!("expected a welcome, got {welcome:?}");
    };
    let from = Resume {
        pid: child_pid,
        replay: base,
        offsets: offsets::Offsets::new(base),
        gate: ReplayGate::open(),
    };
    connect(client, from, socket, size, spec.place.repaint_hold)
}

/// Whether the stand-in has its one owner.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Owner {
    #[default]
    ToCome,
    Here,
    Gone,
}

#[derive(Default)]
struct State {
    owner: Owner,
    /// The owner asked for the log, so output goes to it.
    asked: bool,
    /// Answers to the owner, which go before the log.
    answers: VecDeque<Msg>,
    /// What the program printed and its terminal's sizes, in order, not yet
    /// sent.
    log: VecDeque<Msg>,
    /// How many bytes the program has printed, and how many the owner has
    /// said it parsed.
    head: u64,
    acked: u64,
    /// Input the terminal hasn't taken.
    untyped: usize,
    foreground: u32,
    /// How the program ended: its code, and whether that is a signal's number.
    exit: Option<(i32, bool)>,
    /// All the program printed is in the log.
    all_read: bool,
    exit_acked: bool,
    info: Vec<(String, String)>,
}

impl State {
    /// Take what the owner is to be sent now.
    fn take_frames(&mut self, (foreground, exit_sent): &mut (u32, bool)) -> Vec<Msg> {
        let mut frames: Vec<Msg> = self.answers.drain(..).collect();
        if !self.asked {
            return frames;
        }
        if self.foreground != *foreground {
            *foreground = self.foreground;
            frames.push(Msg::Foreground { pgid: *foreground });
        }
        frames.extend(self.log.drain(..));
        if let Some((code, signaled)) = self.exit.filter(|_| self.all_read && !*exit_sent) {
            *exit_sent = true;
            frames.push(Msg::Exited { code, signaled });
        }
        frames
    }
}

struct StandIn {
    pid: Pid,
    master: OwnedFd,
    socket: PathBuf,
    state: Mutex<State>,
    changed: Condvar,
    /// Rung once the program has ended, and once the stand-in has.
    exited: Bell,
    over: Bell,
}

/// Readable from its one ring on, for a poll beside another descriptor.
struct Bell(UnixStream, UnixStream);

impl Bell {
    fn new() -> std::io::Result<Self> {
        let (rings, hears) = UnixStream::pair()?;
        Ok(Self(rings, hears))
    }

    fn ring(&self) {
        let _ = (&self.0).write_all(&[1]);
    }
}

/// Wait for `fd` to be ready for `flags`, or for `bell`; with `look`, only
/// look. Whether `fd` is.
fn ready(fd: impl AsFd, flags: PollFlags, bell: &Bell, look: bool) -> bool {
    let now = rustix::event::Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    loop {
        let mut fds = [PollFd::new(&fd, flags), PollFd::new(&bell.1, PollFlags::IN)];
        match rustix::event::poll(&mut fds, look.then_some(&now)) {
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => return false,
            Ok(_) => return !fds[0].revents().is_empty(),
        }
    }
}

impl StandIn {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait for `st` to change.
    fn wait<'a>(&self, st: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed
            .wait(st)
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Make a change to the state, and end the stand-in if it was the last: its
    /// program ended, its exit taken or nobody there to take it.
    fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut st = self.lock();
        let made = change(&mut st);
        if st.exit.is_some() && (st.exit_acked || st.owner == Owner::Gone) {
            self.over.ring();
        }
        drop(st);
        self.changed.notify_all();
        made
    }

    /// Log what the program prints until it has ended and all of it is read:
    /// a process it left may hold its terminal open, so its end decides, not
    /// the terminal's.
    fn read_the_program(self: &Arc<Self>) {
        let mut buf = [0u8; 8192];
        loop {
            let mut st = self.lock();
            while st.owner != Owner::Gone && st.head - st.acked >= WINDOW {
                st = self.wait(st);
            }
            let ended = st.exit.is_some();
            drop(st);
            if !ready(&self.master, PollFlags::IN, &self.exited, ended) {
                if ended {
                    break;
                }
                continue;
            }
            let read = match rustix::io::read(&self.master, &mut buf) {
                Err(rustix::io::Errno::AGAIN | rustix::io::Errno::INTR) => continue,
                Ok(0) | Err(_) => break,
                Ok(n) => &buf[..n],
            };
            self.change(|st| {
                self.look_at_the_foreground(st);
                let offset = st.head;
                st.head += read.len() as u64;
                if st.owner != Owner::Gone {
                    let bytes = read.to_vec();
                    st.log.push_back(Msg::Output { offset, bytes });
                }
            });
        }
        self.change(|st| st.all_read = true);
    }

    /// Keep how the program ended, reaping it under the state's lock: until
    /// its exit is kept, its pid is its own, and a signal may go to it.
    fn wait_for_the_program(&self, mut program: Box<dyn portable_pty::Child + Send + Sync>) {
        let end = spyc_jar::child_end::wait(self.pid);
        self.change(|st| {
            st.exit = Some(end.map_or((-1, false), |end| {
                end.terminating_signal().map_or_else(
                    || (end.exit_status().unwrap_or(-1), false),
                    |number| (number, true),
                )
            }));
            let _ = program.wait();
        });
        self.exited.ring();
    }

    /// The terminal's foreground group, read as output comes and as the owner
    /// speaks: a job that starts printing nothing shows at its next word.
    fn look_at_the_foreground(&self, st: &mut State) {
        st.foreground = rustix::termios::tcgetpgrp(&self.master)
            .ok()
            .and_then(|group| u32::try_from(group.as_raw_nonzero().get()).ok())
            .unwrap_or(0);
    }

    /// Take the owner and answer lookups until the stand-in is over.
    fn listen(self: &Arc<Self>, listener: &UnixListener) {
        while ready(listener, PollFlags::IN, &self.over, false) {
            let Ok(conn) = crate::fork_lock::accept_unforked(listener) else {
                break;
            };
            let _ = self.welcome(conn);
        }
        let _ = std::fs::remove_file(&self.socket);
    }

    fn welcome(self: &Arc<Self>, mut conn: UnixStream) -> anyhow::Result<()> {
        conn.set_read_timeout(Some(WAIT))?;
        let Ok(Some(Msg::Hello { role, .. })) = proto::read_msg(&mut conn) else {
            return Ok(());
        };
        let refusal = match role {
            Role::Owner if self.lock().owner == Owner::ToCome => None,
            Role::Owner => Some((reason::OWNER_PRESENT, "a stand-in jar takes one owner")),
            Role::Lookup => None,
            Role::Reader | Role::Program => {
                Some((reason::ROLE_NOT_PERMITTED, "a stand-in jar has no readers"))
            }
        };
        if let Some((reason, why)) = refusal {
            let why = why.into();
            proto::write_msg(&mut conn, &Msg::Refused { reason, why })?;
            return Ok(());
        }
        let size = rustix::termios::tcgetwinsize(&self.master)?;
        let welcome = Msg::Welcome {
            version: proto::VERSION,
            child_pid: self.pid.as_raw_nonzero().get().unsigned_abs(),
            head: 0,
            base: 0,
            rows: size.ws_row,
            cols: size.ws_col,
        };
        if role == Role::Lookup {
            proto::write_msg(&mut conn, &welcome)?;
            if matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Describe))) {
                let described = self.describe(&self.lock());
                proto::write_msg(&mut conn, &described)?;
            }
            return Ok(());
        }
        self.lock().owner = Owner::Here;
        let to_owner = conn.try_clone()?;
        proto::write_msg(&mut conn, &welcome)?;
        let jar = Arc::clone(self);
        thread::spawn(move || jar.write_to_the_owner(to_owner));
        let jar = Arc::clone(self);
        thread::spawn(move || jar.serve_the_owner(conn));
        Ok(())
    }

    fn describe(&self, st: &State) -> Msg {
        let mut fields = st.info.clone();
        let owner = if st.owner == Owner::Here {
            "connected"
        } else {
            "none"
        };
        fields.push(("owner".into(), owner.into()));
        // Named while it is the program's: a test's end signals it.
        if st.exit.is_none() {
            let pid = self.pid.as_raw_nonzero().to_string();
            fields.push(("program_pid".into(), pid));
        }
        Msg::Description { fields }
    }

    /// Send the owner its answers, then the foreground, the log and, once all
    /// of that has gone, the exit.
    fn write_to_the_owner(&self, mut conn: UnixStream) {
        let mut sent = (0, false);
        while let Some(frames) = self.frames_to_send(&mut sent) {
            for frame in frames {
                if proto::write_msg(&mut conn, &frame).is_err() {
                    return;
                }
            }
        }
    }

    /// What to send next, once there is something: `None` once the owner has
    /// gone. `sent` is the foreground last sent, and whether the exit was.
    fn frames_to_send(&self, sent: &mut (u32, bool)) -> Option<Vec<Msg>> {
        let mut frames = Vec::new();
        let nothing_yet = |st: &mut State| {
            frames = st.take_frames(sent);
            frames.is_empty() && st.owner == Owner::Here
        };
        drop(self.changed.wait_while(self.lock(), nothing_yet));
        (!frames.is_empty()).then_some(frames)
    }

    /// Act on what the owner sends until its connection ends, or it has been
    /// silent past a jar's deadline.
    fn serve_the_owner(self: &Arc<Self>, mut conn: UnixStream) {
        let _ = conn.set_read_timeout(Some(spyc_jar::limits::OWNER_DEADLINE));
        let (typed, to_type) = mpsc::channel();
        let jar = Arc::clone(self);
        thread::spawn(move || jar.type_in(&to_type));
        while !self.lock().exit_acked {
            let msg = match proto::read_msg(&mut conn) {
                Ok(Some(msg)) => msg,
                Ok(None) => continue,
                Err(ReadError::UnknownCritical(kind)) => {
                    self.change(|st| st.answers.push_back(Msg::Unsupported { kind }));
                    continue;
                }
                Err(_) => break,
            };
            self.change(|st| {
                self.look_at_the_foreground(st);
                let answer = self.act(st, msg, &typed);
                st.answers.extend(answer);
            });
        }
        self.change(|st| {
            st.owner = Owner::Gone;
            st.log.clear();
        });
        let _ = conn.shutdown(std::net::Shutdown::Both);
    }

    /// Do what the owner's `msg` asks: the answer it gets, if any.
    fn act(&self, st: &mut State, msg: Msg, typed: &mpsc::Sender<Vec<u8>>) -> Option<Msg> {
        let refused = |reason, why: &str| {
            let why = why.into();
            Some(Msg::Refused { reason, why })
        };
        match msg {
            Msg::Replay { from: 0 } if !st.asked => st.asked = true,
            Msg::Replay { .. } => return refused(reason::INVALID, "a stand-in jar keeps no log"),
            Msg::Ping { n } => return Some(Msg::Pong { n }),
            Msg::Input { bytes } | Msg::Reply { bytes } => {
                if st.untyped + bytes.len() > spyc_jar::limits::INBOX_CAP {
                    return refused(reason::INVALID, "the program isn't reading its input");
                }
                st.untyped += bytes.len();
                let _ = typed.send(bytes);
            }
            Msg::Resize {
                rows,
                cols,
                px_w,
                px_h,
            } => {
                let size = rustix::termios::Winsize {
                    ws_row: rows,
                    ws_col: cols,
                    ws_xpixel: px_w,
                    ws_ypixel: px_h,
                };
                if rustix::termios::tcsetwinsize(&self.master, size).is_ok() {
                    let offset = st.head;
                    st.log.push_back(Msg::Resized { offset, rows, cols });
                }
            }
            Msg::SetInfo { key, value } => {
                st.info.retain(|(k, _)| *k != key);
                st.info.push((key, value));
            }
            Msg::Ack { offset } => st.acked = st.acked.max(offset.min(st.head)),
            Msg::AckExit => st.exit_acked = st.exit.is_some(),
            Msg::Signal { .. } if st.exit.is_some() => {
                return refused(reason::PROGRAM_EXITED, "the program has ended");
            }
            Msg::Signal { signal } => self.signal(signal),
            Msg::Describe => return Some(self.describe(st)),
            Msg::StoreSnapshot(_) => {}
            Msg::FetchSnapshot => return Some(Msg::Snapshot(None)),
            Msg::Upgrade { .. } => {
                return refused(reason::UPGRADE_REJECTED, "a stand-in jar isn't upgraded");
            }
            other => return refused(reason::INVALID, &format!("not an owner's: {other:?}")),
        }
        None
    }

    /// Signal the program as a jar does, its exit not kept yet: an interrupt
    /// to the terminal's foreground group, a kill to that and the program's,
    /// any other to the program's.
    fn signal(&self, signal: i32) {
        let Some(which) = JarSignal::from_wire(signal) else {
            return;
        };
        let front = rustix::termios::tcgetpgrp(&self.master)
            .ok()
            .filter(|front| *front != self.pid);
        let (groups, sent) = match which {
            JarSignal::Interrupt => ([front.or(Some(self.pid)), None], Signal::INT),
            JarSignal::Kill => ([Some(self.pid), front], Signal::KILL),
            JarSignal::Terminate => ([Some(self.pid), None], Signal::TERM),
            JarSignal::Stop => ([Some(self.pid), None], Signal::STOP),
            JarSignal::Continue => ([Some(self.pid), None], Signal::CONT),
            JarSignal::Hangup => ([Some(self.pid), None], Signal::HUP),
        };
        for group in groups.into_iter().flatten() {
            let _ = kill_process_group(group, sent);
        }
    }

    /// Type what the owner sent into the terminal, on a thread of its own: a
    /// program that reads nothing holds up nothing else.
    fn type_in(&self, typed: &mpsc::Receiver<Vec<u8>>) {
        while let Ok(bytes) = typed.recv() {
            let mut left = &bytes[..];
            while !left.is_empty() {
                match rustix::io::write(&self.master, left) {
                    Ok(n) => left = &left[n..],
                    Err(rustix::io::Errno::INTR) => {}
                    Err(rustix::io::Errno::AGAIN) => {
                        if !ready(&self.master, PollFlags::OUT, &self.exited, false) {
                            return;
                        }
                    }
                    Err(_) => return,
                }
            }
            self.lock().untyped -= bytes.len();
        }
    }
}

/// A test of a jar's program, run on a real jar and on the stand-in: a fault in
/// spyc's side of the connection must fail both.
macro_rules! on_both {
    ($($(#[$doc:meta])* fn $name:ident($place:ident, $dir:ident) $body:block)*) => {$(
        $(#[$doc])*
        mod $name {
            use super::*;

            fn check($place: &Place, $dir: &TestDir) $body

            #[test]
            fn in_a_real_jar() {
                let dir = TestDir::new("jr");
                let real = crate::pane::jar::test_dir::built_jar();
                check(&crate::pane::jar::tests::place_in(dir.path(), real), &dir);
            }

            #[test]
            fn in_the_stand_in() {
                let dir = TestDir::new("ji");
                check(&place(&dir), &dir);
            }
        }
    )*};
}

#[cfg(test)]
mod checks {
    use super::super::tests::{read_until, recorded_exit, spawn_in};
    use super::*;
    use crate::pane::pty_host::PtyHost;

    /// How often a test looks again, under the hang guard.
    const LOOK_AGAIN: Duration = Duration::from_millis(20);

    fn pid(host: &PtyHost) -> u32 {
        host.process_id().expect("the program's pid")
    }

    fn until(what: &str, done: impl FnMut() -> bool) {
        crate::patience::until(what, LOOK_AGAIN, done);
    }

    /// End `host`'s program with a kill.
    fn end(host: &mut PtyHost) {
        host.signal(JarSignal::Kill).expect("asked of its jar");
        assert_eq!(recorded_exit(host).signal(), Some("signal 9"));
    }

    on_both! {
        /// What's typed reaches the program, which finds its jar by name, and
        /// its last words come before its exit; the socket goes with it.
        fn a_program_reads_prints_and_exits(place, dir) {
            let mut host = spawn_in(
                place,
                "printf \"[$SPYC_JAR_SOCKET]\"; read x; printf \"got:$x\"; exit 3",
                dir.path(),
            )
            .unwrap();
            assert!(host.jarred());
            let socket = host.jar_socket().expect("its socket").to_path_buf();
            read_until(&host, &format!("[{}]", socket.display()));
            host.write_all(b"hi\n").unwrap();
            read_until(&host, "got:hi");
            let status = recorded_exit(&mut host);
            assert_eq!((status.exit_code(), status.signal()), (3, None));
            until("the jar to go", || !socket.exists());
        }

        /// The program's terminal has the tab's size from its start, and each
        /// size after it.
        fn a_program_has_the_tabs_size(place, dir) {
            let mut host = spawn_in(place, "exec sh", dir.path()).unwrap();
            host.write_all(b"echo at:$(stty size)\n").unwrap();
            read_until(&host, "at:24 80");
            host.resize(31, 97).unwrap();
            host.write_all(b"echo at:$(stty size)\n").unwrap();
            read_until(&host, "at:31 97");
            end(&mut host);
        }

        /// A signal that ends the program is its exit's.
        fn a_signal_reaches_the_program(place, dir) {
            let mut host = spawn_in(place, "exec cat", dir.path()).unwrap();
            host.signal(JarSignal::Terminate).unwrap();
            assert_eq!(recorded_exit(&mut host).signal(), Some("signal 15"));
        }

        /// The tab hears which job is in front of its shell, and an interrupt
        /// ends that one alone.
        fn a_job_in_front_is_the_one_interrupted(place, dir) {
            let mut host = spawn_in(place, "exec sh -i", dir.path()).unwrap();
            let shell = pid(&host);
            host.write_all(b"cat\n").unwrap();
            until("the job in front", || {
                host.foreground_pgrp().is_some_and(|front| front != shell)
            });
            host.signal_foreground(JarSignal::Interrupt).unwrap();
            until("the shell back in front", || {
                host.foreground_pgrp() == Some(shell)
            });
            host.write_all(b"echo still:$((1+1))\n").unwrap();
            read_until(&host, "still:2");
            end(&mut host);
        }

        /// A program that prints more than a jar lets it get ahead goes on as
        /// the tab reads it: three times the window, its end after it.
        fn a_flood_past_the_window_all_comes(place, dir) {
            let mut host = spawn_in(
                place,
                "head -c 3145728 /dev/zero | tr '\\0' x; printf 'all:%s' of-it",
                dir.path(),
            )
            .unwrap();
            let got = read_until(&host, "all:of-it");
            assert_eq!(got.matches('x').count(), 3 << 20);
            assert_eq!(recorded_exit(&mut host).exit_code(), 0);
        }

        /// A program runs on once its owner has gone, and its jar says it has
        /// none.
        fn a_program_outlives_its_owner(place, dir) {
            let host = spawn_in(place, "exec cat", dir.path()).unwrap();
            let program = pid(&host);
            let socket = host.jar_socket().expect("its socket").to_path_buf();
            let says = |key: &str| {
                let said = spyc_jar::client::describe(&socket).unwrap_or_default();
                said.into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
            };
            assert_eq!(says("owner").as_deref(), Some("connected"));
            host.sever_jar();
            until("the jar to have no owner", || {
                says("owner").is_some_and(|owner| owner.starts_with("none"))
            });
            assert!(crate::running::runs(program), "the program went with it");
            assert_eq!(says("program_pid"), Some(program.to_string()));
        }

        /// A tab that is closed ends its program.
        fn a_closed_tabs_program_ends(place, dir) {
            let mut host = spawn_in(place, "exec cat", dir.path()).unwrap();
            let program = pid(&host);
            host.shutdown(Duration::from_millis(500));
            until("the program to end", || !crate::running::runs(program));
        }
    }
}
