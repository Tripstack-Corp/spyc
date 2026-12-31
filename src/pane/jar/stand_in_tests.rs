//! A jar for tests that runs a real program in this process: the tests of what
//! a tab does need no built `spyc-jar`, and no process of its own for each
//! tab (#1612). A test asks for one by its place ([`place`]); [`super::spawn`]
//! then starts the program here, on a PTY this holds, and takes it through the
//! same client, over the same socket and frames, as it takes a real jar's.
//!
//! What a tab sees of a jar is here: output, joined into frames as a jar joins
//! it, a window ahead of the owner's acks at most; input, what the program
//! hasn't read going with its owner; sizes, signals and the foreground; a
//! start refused in a directory it can't start in; what `describe` says of the
//! program and its owner; and an exit sent once all the output has gone. A
//! program whose owner has gone runs on, until its test's [`TestDir`] ends it.
//!
//! What it leaves out, a test of a jar itself asks of a real one
//! ([`super::test_dir::built_jar`]):
//! - it has no process: its tab names none, and `describe` gives no `pid`, since
//!   that would be the test's own, which a test may signal. For the same reason
//!   it names the program's pid only while the program runs;
//! - of the rest of `describe` it lacks what [`NOT_DESCRIBED`] lists, how long
//!   its owner has been gone and why it went (`owner_left`), and which program
//!   turned the kitty keyboard on (`kitty_owner`);
//! - it holds no lock, which a process can't see its own of;
//! - it writes no record, no token and no start's mark, and takes one owner in
//!   its life: nothing takes a tab back from it, so it keeps no log to replay
//!   and no snapshot, and goes with its owner once its program has ended, its
//!   exit taken or not;
//! - it lets nobody watch, and its program can't connect to it;
//! - it refuses an upgrade, and signals nothing its program left behind;
//! - it closes no bracketed paste its owner left open;
//! - it starts its program before its owner comes, not at the owner's hello, as
//!   spyc starts one outside a jar: with the variables
//!   [`crate::pane::pty_host::native`] passes on, and with no notice of a slow
//!   start. A program that can't be found refuses the start, where in a jar it
//!   starts and exits, its tab saying why.
//!
//! The checks below ask both jars the same, and that is all they show: a fault
//! none of them asks about can still show in one jar alone. What a stand-in is
//! found to do differently belongs in the list above, or mended. [`super::fake`]
//! is the other test jar: it runs nothing, and a test writes its every frame.

use std::collections::VecDeque;
use std::io::Write as _;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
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

/// An output frame this long has no more joined to it, as a jar's.
const JOINED: usize = 1 << 20;

/// The most typed into the terminal at once, as a jar's.
const CHUNK: usize = 4096;

/// How long typing waits to look again at a terminal nothing holds open.
const HUNG_UP: Duration = Duration::from_millis(20);

/// How long a welcome, a hello or a lookup's question may take.
const WAIT: Duration = Duration::from_secs(20);

/// What a jar's description has and a stand-in's lacks.
#[cfg(test)]
const NOT_DESCRIBED: [&str; 13] = [
    "instance",
    "created",
    "jar",
    "build",
    "commit",
    "pid",
    "overflow",
    "linger",
    "exit_linger",
    "record",
    "owner_pid",
    "log",
    "snapshots",
];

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
    let program = (argv, env);
    StandIn::start(spec, socket, program, cwd, size, (earlier, forget))?;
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
        far: None,
        ended_away: false,
    };
    connect(client, from, socket, size, spec.place.repaint_hold)
}

/// Whether a program can start in `dir`.
fn can_start_in(dir: &Path) -> rustix::io::Result<()> {
    // Its own `.`: a file has none.
    rustix::fs::access(dir.join("."), rustix::fs::Access::EXEC_OK)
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
    untyped: VecDeque<u8>,
    foreground: u32,
    /// How the program ended: its code, and whether that is a signal's number.
    exit: Option<(i32, bool)>,
    /// All the program printed is in the log.
    all_read: bool,
    exit_acked: bool,
    info: Vec<(String, String)>,
}

impl State {
    /// Take what the owner is to be sent now, as a jar batches it: output
    /// that waited joined into frames of up to about 1 MiB, and the exit once
    /// all before it has been taken.
    fn take_frames(&mut self, (foreground, exit_sent): &mut (u32, bool)) -> Vec<Msg> {
        let mut frames: Vec<Msg> = self.answers.drain(..).collect();
        if !self.asked {
            return frames;
        }
        if self.foreground != *foreground {
            *foreground = self.foreground;
            frames.push(Msg::Foreground { pgid: *foreground });
        }
        let exit = self
            .exit
            .filter(|_| self.all_read && self.log.is_empty() && !*exit_sent);
        for msg in self.log.drain(..) {
            if let Msg::Output { offset, bytes } = &msg
                && let Some(Msg::Output {
                    offset: from,
                    bytes: before,
                }) = frames.last_mut()
                && *from + before.len() as u64 == *offset
                && before.len() < JOINED
            {
                before.extend_from_slice(bytes);
            } else {
                frames.push(msg);
            }
        }
        if let Some((code, signaled)) = exit {
            *exit_sent = true;
            frames.push(Msg::Exited { code, signaled });
        }
        frames
    }
}

struct StandIn {
    /// The program, as it was started, and where.
    argv: String,
    cwd: String,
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
    /// Start `argv` in a stand-in listening at `socket`, or refuse a `cwd` it
    /// can't start in as a jar does, whose word it is that nothing ran.
    fn start(
        spec: &Spec,
        socket: &Path,
        (argv, env): (&[String], &[(String, String)]),
        cwd: &Path,
        size: (u16, u16),
        (earlier, forget): (Earlier, &Forget),
    ) -> anyhow::Result<Arc<Self>> {
        if let Err(e) = can_start_in(cwd) {
            earlier.shown_ended()?;
            forget.never_asked();
            let refusal = spyc_jar::client::Refusal {
                reason: reason::UNSPECIFIED,
                why: format!("the program didn't start: spawn the program: {e}"),
            };
            return Err(super::welcome::said_of_start(refusal.into(), cwd));
        }
        let (master, slave) = crate::pane::pty_host::pty_for_a_test(size)?;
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
        let state = State {
            info: spec.info.clone(),
            ..State::default()
        };
        let jar = Arc::new(Self {
            argv: argv.join(" "),
            cwd: cwd.display().to_string(),
            pid: program
                .process_id()
                .and_then(|pid| Pid::from_raw(i32::try_from(pid).ok()?))
                .context("the program's pid")?,
            master,
            socket: socket.to_path_buf(),
            state: Mutex::new(state),
            changed: Condvar::new(),
            exited: Bell::new()?,
            over: Bell::new()?,
        });
        let on = |run: fn(&Arc<Self>)| {
            let jar = Arc::clone(&jar);
            thread::spawn(move || run(&jar));
        };
        on(Self::read_the_program);
        let waits = Arc::clone(&jar);
        thread::spawn(move || waits.wait_for_the_program(program));
        let listens = Arc::clone(&jar);
        thread::spawn(move || listens.listen(&listener));
        Ok(jar)
    }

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
                proto::write_msg(&mut conn, &self.describe())?;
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

    /// What a jar says of its program and its owner. What another process is
    /// asked for is read with the state let go, as a jar reads it.
    fn describe(&self) -> Msg {
        use spyc_jar::process::{command_of, cwd_of};
        let front = {
            let mut st = self.lock();
            self.look_at_the_foreground(&mut st);
            st.foreground
        };
        let program = self.pid.as_raw_nonzero().get().unsigned_abs();
        let live = [
            ("program_cwd", cwd_of(program)),
            ("foreground_command", command_of(front)),
            ("foreground_cwd", cwd_of(front)),
        ];
        let size = rustix::termios::tcgetwinsize(&self.master)
            .map_or_else(|_| String::new(), |s| format!("{}x{}", s.ws_row, s.ws_col));
        let id = self.socket.file_stem().unwrap_or_default();
        let (mut fields, exit, owner) = {
            let st = self.lock();
            let owner = if st.owner == Owner::Here {
                "connected"
            } else {
                "none"
            };
            (st.info.clone(), st.exit, owner)
        };
        let mut say = |key: &str, value: String| fields.push((key.into(), value));
        say("id", id.to_string_lossy().into_owned());
        say("program", self.argv.clone());
        say("cwd", self.cwd.clone());
        say("size", size);
        say("owner", owner.into());
        for (key, value) in live {
            say(key, value);
        }
        say(
            "foreground_pid",
            if front == 0 {
                String::new()
            } else {
                front.to_string()
            },
        );
        match exit {
            // Named while it is the program's: a test's end signals it.
            None => say("program_pid", program.to_string()),
            Some((code, true)) => say("exit", format!("signal {code}")),
            Some((code, false)) => say("exit", code.to_string()),
        }
        Msg::Description { fields }
    }

    /// Send the owner its answers, then the foreground, the log and, once all
    /// of that has gone, the exit.
    fn write_to_the_owner(&self, mut conn: UnixStream) {
        let mut sent = (0, false);
        while let Some(frames) = self.frames_to_send(&mut sent) {
            let batch: Vec<u8> = frames.iter().flat_map(proto::encode).collect();
            if conn.write_all(&batch).is_err() {
                return;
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
        let jar = Arc::clone(self);
        thread::spawn(move || jar.type_in());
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
            let described = matches!(msg, Msg::Describe).then(|| self.describe());
            self.change(|st| {
                self.look_at_the_foreground(st);
                let answer = described.or_else(|| self.act(st, msg));
                st.answers.extend(answer);
            });
        }
        self.change(|st| {
            st.owner = Owner::Gone;
            st.log.clear();
            // Its own, as a jar has it.
            st.info
                .retain(|(k, _)| k != "owner_mcp" && k != "owner_spyc");
            // What the program isn't taking goes with who typed it.
            self.type_what_is_taken(st);
            st.untyped.clear();
        });
        let _ = conn.shutdown(std::net::Shutdown::Both);
    }

    /// Do what the owner's `msg` asks: the answer it gets, if any.
    fn act(&self, st: &mut State, msg: Msg) -> Option<Msg> {
        let refused = |reason, why: &str| {
            let why = why.into();
            Some(Msg::Refused { reason, why })
        };
        match msg {
            Msg::Replay { from: 0 } if !st.asked => st.asked = true,
            Msg::Replay { .. } => return refused(reason::INVALID, "a stand-in jar keeps no log"),
            Msg::Ping { n } => return Some(Msg::Pong { n }),
            Msg::Input { bytes } | Msg::Reply { bytes } => {
                if st.untyped.len() > spyc_jar::limits::INBOX_CAP {
                    return refused(reason::INVALID, "the program isn't reading its input");
                }
                st.untyped.extend(bytes);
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
                if let Err(why) = spyc_jar::state::pair_fits(&st.info, &key, &value) {
                    return refused(reason::INVALID, why);
                }
                st.info.retain(|(k, _)| *k != key);
                st.info.push((key, value));
            }
            Msg::Ack { offset } => st.acked = st.acked.max(offset.min(st.head)),
            Msg::AckExit => st.exit_acked = st.exit.is_some(),
            Msg::Signal { .. } if st.exit.is_some() => {
                return refused(reason::PROGRAM_EXITED, "the program has ended");
            }
            Msg::Signal { signal } => self.signal(signal),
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
    /// to the terminal's foreground group, a kill to that and the program's, a
    /// stop to the program's and then that one, a continue the other way
    /// round, a terminate to the program's and, while that is stopped, the
    /// other's, which it wakes, any other to the program's.
    fn signal(&self, signal: i32) {
        let Some(which) = JarSignal::from_wire(signal) else {
            return;
        };
        if which == JarSignal::Stop {
            let _ = kill_process_group(self.pid, Signal::STOP);
            spyc_jar::child_end::see_stopped(self.pid);
        }
        let front = rustix::termios::tcgetpgrp(&self.master)
            .ok()
            .filter(|front| *front != self.pid);
        let (groups, sent) = match which {
            JarSignal::Interrupt => ([front.or(Some(self.pid)), None], Signal::INT),
            JarSignal::Kill => ([Some(self.pid), front], Signal::KILL),
            JarSignal::Terminate if spyc_jar::child_end::is_stopped(self.pid) => {
                ([Some(self.pid), front], Signal::TERM)
            }
            JarSignal::Terminate => ([Some(self.pid), None], Signal::TERM),
            JarSignal::Stop => ([front, None], Signal::STOP),
            JarSignal::Continue => ([front, Some(self.pid)], Signal::CONT),
            JarSignal::Hangup => ([Some(self.pid), None], Signal::HUP),
        };
        for group in groups.into_iter().flatten() {
            let _ = kill_process_group(group, sent);
            if which == JarSignal::Terminate && Some(group) == front {
                let _ = kill_process_group(group, Signal::CONT);
            }
        }
    }

    /// Type what the owner sent into the terminal, on a thread of its own: a
    /// program that reads nothing holds up nothing else. Over once the owner has
    /// gone, or the program has with nothing left to read its terminal.
    fn type_in(&self) {
        let nothing_yet = |st: &mut State| st.untyped.is_empty() && st.owner == Owner::Here;
        loop {
            let st = self.changed.wait_while(self.lock(), nothing_yet);
            if st.unwrap_or_else(PoisonError::into_inner).owner != Owner::Here {
                return;
            }
            if !ready(&self.master, PollFlags::OUT, &self.over, false) {
                return;
            }
            let mut st = self.lock();
            let before = st.untyped.len();
            self.type_what_is_taken(&mut st);
            // Ready, and it took nothing: hung up, its buffer full.
            if before > 0 && st.untyped.len() == before {
                if st.exit.is_some() {
                    return;
                }
                drop(st);
                thread::sleep(HUNG_UP);
            }
        }
    }

    /// Type what the terminal takes at once of what waits.
    fn type_what_is_taken(&self, st: &mut State) {
        while !st.untyped.is_empty() {
            let chunk: Vec<u8> = st.untyped.iter().take(CHUNK).copied().collect();
            match rustix::io::write(&self.master, &chunk) {
                Ok(n) if n > 0 => drop(st.untyped.drain(..n)),
                Err(rustix::io::Errno::INTR) => {}
                _ => return,
            }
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
    use super::super::tests::{new_spec, read_until, recorded_exit, spawn_in, spawn_spec};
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

    /// What the jar at `socket` says of itself.
    fn described(socket: &Path) -> Vec<(String, String)> {
        spyc_jar::client::describe(socket).unwrap_or_default()
    }

    fn says(socket: &Path, key: &str) -> Option<String> {
        let mut said = described(socket).into_iter();
        said.find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// Cut `host` off its jar, and wait for the jar to know.
    fn sever(host: &PtyHost, socket: &Path) {
        host.sever_jar();
        until("the jar to have no owner", || {
            says(socket, "owner").is_some_and(|owner| owner.starts_with("none"))
        });
    }

    /// The numbers to `last`, each with `end` after it.
    fn numbered(last: u32, end: &str) -> String {
        use std::fmt::Write as _;
        (1..=last).fold(String::new(), |mut lines, n| {
            let _ = write!(lines, "{n}{end}");
            lines
        })
    }

    /// `got` is `wanted`, or how long each is, where they first part and how
    /// each ends: too long to show whole.
    fn assert_same_output(got: &str, wanted: &str) {
        const SHOWN: usize = 24;
        if got == wanted {
            return;
        }
        let parts = (got.bytes().zip(wanted.bytes()))
            .take_while(|(a, b)| a == b)
            .count();
        let place = |s: &str| {
            let near = parts.saturating_sub(SHOWN)..s.len().min(parts + SHOWN);
            s.as_bytes()[near].escape_ascii().to_string()
        };
        let end = |s: &str| {
            let last = s.len().saturating_sub(SHOWN)..;
            s.as_bytes()[last].escape_ascii().to_string()
        };
        panic!(
            "{} bytes came, not {}; from byte {parts} they differ: \"{}\", not \"{}\"; \
             the ends: \"{}\", not \"{}\"; {} of its line ends came as \\r\\r\\n",
            got.len(),
            wanted.len(),
            place(got),
            place(wanted),
            end(got),
            end(wanted),
            got.matches("\r\r\n").count()
        );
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
            // The shell before it is interactive, and lets a TERM go by.
            host.write_all(b"cat\n").unwrap();
            read_until(&host, "cat\r\ncat");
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
            assert_eq!(says(&socket, "owner").as_deref(), Some("connected"));
            sever(&host, &socket);
            assert!(crate::running::runs(program), "the program went with it");
            assert_eq!(says(&socket, "program_pid"), Some(program.to_string()));
        }

        /// A tab that is closed ends its program.
        fn a_closed_tabs_program_ends(place, dir) {
            let mut host = spawn_in(place, "exec cat", dir.path()).unwrap();
            let program = pid(&host);
            host.shutdown(Duration::from_millis(500));
            until("the program to end", || !crate::running::runs(program));
        }

        /// Output that waits for a tab that isn't reading comes whole, every
        /// line in its place, as much of it as one frame holds. The terminal
        /// adds nothing: a Mac's, its queue full between the two halves of a
        /// line end it makes of `\n`, can write the first again.
        fn output_that_waited_comes_whole(place, dir) {
            let done = dir.path().join("done");
            let mut host = spawn_in(
                place,
                &format!(
                    "stty -onlcr; seq 1 160000; : > {}; exec cat",
                    done.display()
                ),
                dir.path(),
            )
            .unwrap();
            until("the program to have printed it", || done.exists());
            let got = read_until(&host, "\n160000\n");
            assert_same_output(&got, &numbered(160_000, "\n"));
            end(&mut host);
        }

        /// What is typed reaches the program once, in order.
        fn what_is_typed_comes_once(place, dir) {
            let typed = numbered(2000, "\n");
            let (first, then) = typed.split_at(typed.len() / 2);
            let mut host = spawn_in(
                place,
                &format!(
                    "stty raw -echo; printf ready; head -c {} > first; printf half; \
                     head -c {} > then; printf done; exec cat",
                    first.len(),
                    then.len()
                ),
                dir.path(),
            )
            .unwrap();
            // The second half waits for the first to be read, so what comes
            // twice shows in it.
            for (part, before) in [(first, "ready"), (then, "half")] {
                read_until(&host, before);
                for some in part.as_bytes().chunks(500) {
                    host.write_all(some).unwrap();
                }
            }
            read_until(&host, "done");
            for (part, read) in [(first, "first"), (then, "then")] {
                assert_eq!(std::fs::read_to_string(dir.path().join(read)).unwrap(), part);
            }
            end(&mut host);
        }

        /// A terminal's answer reaches the program that asked.
        fn a_program_gets_its_terminals_answers(place, dir) {
            let mut host = spawn_in(
                place,
                "stty raw -echo; printf ready; head -c 6 > answer; printf done; exec cat",
                dir.path(),
            )
            .unwrap();
            read_until(&host, "ready");
            host.reply_writer().send(b"\x1b[1;6R".to_vec()).unwrap();
            read_until(&host, "done");
            assert_eq!(std::fs::read(dir.path().join("answer")).unwrap(), b"\x1b[1;6R");
            end(&mut host);
        }

        /// A directory that isn't there refuses the start, and the tab knows
        /// that nothing ran, and why.
        fn a_start_in_no_directory_is_refused(place, dir) {
            let forget = Forget::default();
            let gone = dir.path().join("gone");
            let e = spawn_spec(new_spec(place, "gone"), &forget, "exec cat", &gone)
                .err()
                .expect("the start is refused");
            assert!(!e.is::<crate::pane::jar::Unwelcomed>(), "{e:#}");
            let why = format!("{e:#}");
            assert!(why.ends_with("/gone, isn't there"), "{why}");
            assert!(forget.ran_nothing(), "the tab may think its start ran");
        }

        /// A jar describes its program: where it started and at what size,
        /// what its tab said of it, and what is in front of its terminal now.
        fn a_jar_describes_its_program(place, dir) {
            let spec = Spec {
                info: vec![("label".into(), "a tab".into())],
                ..new_spec(place, "described")
            };
            let mut host =
                spawn_spec(spec, &Forget::default(), "exec sh -i", dir.path()).unwrap();
            let socket = host.jar_socket().expect("its socket").to_path_buf();
            host.resize(31, 97).unwrap();
            host.write_all(b"cd /; cat\n").unwrap();
            until("cat to be in front", || {
                says(&socket, "foreground_command").is_some_and(|front| front.ends_with("cat"))
            });
            let said = described(&socket);
            let says = |key: &str| {
                let (_, value) = said.iter().find(|(k, _)| k == key)?;
                Some(value.as_str())
            };
            assert_eq!(says("label"), Some("a tab"));
            assert_eq!(says("cwd"), dir.path().to_str());
            assert_eq!(says("size"), Some("31x97"));
            assert_eq!(says("program_pid"), Some(pid(&host).to_string().as_str()));
            assert_eq!(says("program_cwd"), Some("/"));
            assert_eq!(says("foreground_cwd"), Some("/"));
            assert_ne!(says("foreground_pid"), says("program_pid"));
            end(&mut host);
        }

        /// Input its program hasn't read goes with its owner.
        fn unread_input_goes_with_its_owner(place, dir) {
            const TYPED: usize = 200_000;
            let (out, done) = (dir.path().join("out"), dir.path().join("done"));
            // It reads until nothing has come for a second.
            let program = format!(
                "stty raw -echo; printf ready; kill -STOP $$; stty min 0 time 10; \
                 cat > {0}; mv {0} {1}; exec sleep 1000",
                out.display(),
                done.display()
            );
            let mut host = spawn_in(place, &program, dir.path()).unwrap();
            read_until(&host, "ready");
            let socket = host.jar_socket().expect("its socket").to_path_buf();
            host.write_all(&vec![b'z'; TYPED]).unwrap();
            let link = host.jar_signals().expect("a jar");
            until("the jar to take it", || link.0.input.pairs_answered() > 0);
            sever(&host, &socket);
            let program = Pid::from_raw(i32::try_from(pid(&host)).unwrap());
            until("the program to have read what is there", || {
                let _ = kill_process_group(program.expect("a pid"), Signal::CONT);
                done.exists()
            });
            let read = std::fs::metadata(&done).unwrap().len();
            assert!((1..TYPED as u64).contains(&read), "{read} of {TYPED} bytes came");
        }
    }

    /// What a stand-in's description lacks is what [`NOT_DESCRIBED`] names, and
    /// the rest it says as a jar does.
    #[test]
    fn a_stand_in_describes_itself_as_a_jar_but_for_what_is_named() {
        let cwd = TestDir::new("jc");
        let of = |place: &Place| {
            let mut host = spawn_in(place, "exec cat", cwd.path()).unwrap();
            let socket = host.jar_socket().expect("its socket").to_path_buf();
            until("the program to be in front", || {
                says(&socket, "owner_spyc").is_some()
                    // Not the shell before its `exec`, whose words end in
                    // the program's name.
                    && says(&socket, "foreground_command").as_deref() == Some("cat")
            });
            let program = pid(&host).to_string();
            let mut said = described(&socket);
            said.sort();
            for (_, value) in &mut said {
                if *value == program {
                    *value = "the program".into();
                }
            }
            end(&mut host);
            said
        };
        let dir = TestDir::new("jr");
        let real = crate::pane::jar::test_dir::built_jar();
        let mut jar = of(&crate::pane::jar::tests::place_in(dir.path(), real));
        let dir = TestDir::new("ji");
        let stand_in = of(&place(&dir));
        jar.retain(|(key, _)| !NOT_DESCRIBED.contains(&key.as_str()));
        assert_eq!(stand_in, jar);
    }

    /// Output that waited goes as one frame, as a jar joins it, and the exit on
    /// its own once all of that has gone.
    #[test]
    fn waiting_output_goes_as_one_frame() {
        let output = |offset, len| {
            let bytes = vec![b'x'; len];
            Msg::Output { offset, bytes }
        };
        let resized = Msg::Resized {
            offset: 16384,
            rows: 1,
            cols: 2,
        };
        let mut st = State {
            asked: true,
            all_read: true,
            exit: Some((3, false)),
            ..State::default()
        };
        st.log
            .extend([output(0, 8192), output(8192, 8192), resized.clone()]);
        st.log.push_back(output(16384, 8192));
        let mut sent = (0, false);
        let frames = [output(0, 16384), resized, output(16384, 8192)];
        assert_eq!(st.take_frames(&mut sent), frames);
        let (code, signaled) = (3, false);
        assert_eq!(st.take_frames(&mut sent), [Msg::Exited { code, signaled }]);
    }

    /// Nothing of a stand-in runs on once its exit is taken, its program's
    /// terminal full of what it never read.
    #[test]
    fn a_stand_in_ends_with_its_terminal_full() {
        let dir = TestDir::new("ji");
        let spec = new_spec(&place(&dir), "full");
        spec.place.prepare().unwrap();
        let socket = spec.place.bindable_socket(&spec.name).unwrap();
        let program = "stty raw -echo; printf ready; exec sleep 1000";
        let argv = ["sh", "-c", program].map(String::from);
        let start = (Earlier::None, &Forget::default());
        let jar =
            StandIn::start(&spec, &socket, (&argv, &[]), dir.path(), (24, 80), start).unwrap();
        let (owner, _) = places::connect(&socket, Role::Owner, WAIT, b"a test's").unwrap();
        let (mut from_jar, to_jar) = owner.split();
        let mut hears = |what: &str, wanted: &dyn Fn(&Msg) -> bool| {
            until(what, || {
                let heard = from_jar.recv(LOOK_AGAIN).expect("its jar answers");
                heard.is_some_and(|msg| wanted(&msg))
            });
        };
        let say = |msg: &Msg| to_jar.send(msg).expect("its jar hears");
        say(&Msg::Replay { from: 0 });
        hears(
            "the program to be ready",
            &|msg| matches!(msg, Msg::Output { bytes, .. } if bytes.ends_with(b"ready")),
        );
        say(&Msg::Input {
            bytes: vec![b'z'; 300_000],
        });
        say(&Msg::Ping { n: 1 });
        hears("the input to be taken", &|msg| *msg == Msg::Pong { n: 1 });
        say(&Msg::Signal {
            signal: JarSignal::Kill as i32,
        });
        hears("the exit", &|msg| matches!(msg, Msg::Exited { .. }));
        say(&Msg::AckExit);
        until("the stand-in's threads to end", || {
            Arc::strong_count(&jar) == 1
        });
    }
}
