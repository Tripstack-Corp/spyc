//! spyc's link to its own session jar, made as spyc starts in it: a jar slow
//! to answer is waited for while its lock is held, spyc says so on its
//! terminal past a [`LINK_WAIT`], and a `^C` or a terminate signal stops the
//! wait (#1923, #1982). So is one whose socket and lock file a cleaner took,
//! while it is spyc's parent (#2513).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};

use spyc_jar::proto::{Msg, Role};

use super::{LINK_WAIT, OwnJar, own_session, shown_name};

/// Link to spyc's own jar when it runs in one, as its program; `None` for a
/// plain spyc. [`Stopped`] when the person stopped the wait for a jar that
/// doesn't answer (#1923): spyc then starts nothing.
pub fn link_own() -> Result<Option<OwnJar>, Stopped> {
    let Some(given) = own_session() else {
        return Ok(None);
    };
    // SPYC-TRAP(own-jar-at-given-path): resolved only to compare. The jar is
    // reached where it was bound, at the path it was given: the resolved one
    // can be too long for a socket (`/tmp` is `/private/tmp` on macOS).
    let jar = Named::of(&given);
    match wait_for_link(&given, &jar) {
        Waited::Linked(Ok(own)) => Ok(Some(own)),
        Waited::Linked(Err(e)) => {
            crate::spyc_debug!("own jar: {} won't take this spyc: {e:#}", given.display());
            Ok(None)
        }
        Waited::Stopped(signal) => Err(Stopped {
            line: jar.still_runs(),
            signal,
        }),
    }
}

/// A wait for spyc's own jar that the person stopped with a `^C` or a
/// terminate signal (#1923): the jar is left as it was, and spyc goes having
/// started nothing.
#[derive(Debug)]
pub struct Stopped {
    line: String,
    signal: i32,
}

impl Stopped {
    /// What spyc says as it goes: the jar still runs, and how to reach it.
    pub fn line(&self) -> &str {
        &self.line
    }

    /// The status spyc exits with: the shell's for an end by its signal.
    pub const fn status(&self) -> i32 {
        128 + self.signal
    }
}

/// The session jar as spyc names it on its terminal while it waits for it:
/// its name, through the cleaner a jar's text is shown through, and its pid,
/// spyc's parent, since the jar starts spyc as its program.
struct Named {
    name: String,
    pid: String,
}

impl Named {
    fn of(socket: &Path) -> Self {
        let name = shown_name(socket).unwrap_or_else(|| socket.display().to_string());
        let pid = rustix::process::getppid()
            .map_or_else(|| "unknown".to_string(), |p| p.as_raw_nonzero().to_string());
        Self {
            name: spyc_jar::client::shown(&name),
            pid,
        }
    }

    /// The notice of a wait that has gone on for a `LINK_WAIT`.
    fn waiting(&self) -> String {
        format!(
            "spyc: waiting for its session jar {} (pid {}) to answer; ^C stops waiting",
            self.name, self.pid
        )
    }

    /// The line of a stopped wait.
    fn still_runs(&self) -> String {
        format!(
            "spyc: stopped waiting; session jar {} (pid {}) still runs: spyc attach {} reaches it",
            self.name, self.pid, self.name
        )
    }
}

/// What spyc's wait for its own jar hears: the link's end, or a signal that
/// stops the wait.
enum Heard {
    Linked(anyhow::Result<OwnJar>),
    Stop(i32),
}

/// How spyc's wait for its own jar ended.
enum Waited {
    Linked(anyhow::Result<OwnJar>),
    Stopped(i32),
}

/// [`link`] to the jar at `socket` on a thread of its own, while this one
/// waits for it to end, or for a `^C` or a terminate signal, which stops the
/// wait (#1923). Past the first [`LINK_WAIT`] with neither, spyc says on its
/// terminal that it waits, naming `jar`. Nothing else ends the wait: the
/// link ends when the jar answers, or when its lock is free.
fn wait_for_link(socket: &Path, jar: &Named) -> Waited {
    let (tx, heard) = std::sync::mpsc::channel();
    let stops = StopSignals::hear(tx.clone());
    let to_link = socket.to_path_buf();
    let linking = std::thread::Builder::new()
        .name("own-jar-link".into())
        .spawn(move || {
            let _ = tx.send(Heard::Linked(link(&to_link)));
        });
    let waited = match linking {
        Ok(_) => wait_on(&heard, || eprintln!("{}", jar.waiting())),
        Err(e) => {
            crate::spyc_debug!("own jar: linked on the starting thread: {e:#}");
            Waited::Linked(link(socket))
        }
    };
    drop(stops);
    waited
}

/// What the wait on `heard` ends with: the link's end, or a stop.
/// `notice` runs once, after the first [`LINK_WAIT`] with neither.
fn wait_on(heard: &std::sync::mpsc::Receiver<Heard>, notice: impl FnOnce()) -> Waited {
    use std::sync::mpsc::RecvTimeoutError;
    let first = heard.recv_timeout(LINK_WAIT);
    if matches!(first, Err(RecvTimeoutError::Timeout)) {
        notice();
    }
    let next = match first {
        Ok(heard) => Some(heard),
        Err(RecvTimeoutError::Timeout) => heard.recv().ok(),
        Err(RecvTimeoutError::Disconnected) => None,
    };
    match next {
        Some(Heard::Linked(linked)) => Waited::Linked(linked),
        Some(Heard::Stop(signal)) => Waited::Stopped(signal),
        None => Waited::Linked(Err(anyhow::anyhow!(
            "the link to spyc's own jar ended without a word"
        ))),
    }
}

/// `^C` and a terminate signal heard as a stop of spyc's wait for its own
/// jar while this lives: signal-hook's iterator, on a thread of its own,
/// sends each on the wait's channel, and a SIGTERM meanwhile doesn't end
/// spyc where `terminal` would.
struct StopSignals(signal_hook::iterator::Handle);

impl StopSignals {
    fn hear(tx: std::sync::mpsc::Sender<Heard>) -> Option<Self> {
        use signal_hook::consts::{SIGINT, SIGTERM};
        let mut signals = match signal_hook::iterator::Signals::new([SIGINT, SIGTERM]) {
            Ok(signals) => signals,
            Err(e) => {
                crate::spyc_debug!("own jar: its wait can't be stopped: {e:#}");
                return None;
            }
        };
        let handle = signals.handle();
        let spawned = std::thread::Builder::new()
            .name("own-jar-stop".into())
            .spawn(move || {
                for signal in signals.forever() {
                    let _ = tx.send(Heard::Stop(signal));
                }
            });
        if let Err(e) = spawned {
            crate::spyc_debug!("own jar: its wait can't be stopped: {e:#}");
            handle.close();
            return None;
        }
        crate::terminal::leave_terminate_to_a_wait(true);
        Some(Self(handle))
    }
}

impl Drop for StopSignals {
    fn drop(&mut self) {
        crate::terminal::leave_terminate_to_a_wait(false);
        self.0.close();
    }
}

/// Connect to the jar at `socket` as its program, and ask whether a terminal
/// is attached: the jar says `attached` at once to a program that connects
/// while it has an owner, and its description, asked after, follows that.
///
/// A jar slow to answer is waited for while it lives, its lock not free and
/// the connection open: taken for none, spyc would run as a plain spyc beside
/// the session its jar holds, and start that session's tabs again (#1923).
/// So is one not reached, its socket missing or refusing, while its lock is
/// held, or, its lock file gone too, while it is still spyc's parent (#2513):
/// the jar puts both files back at its next look.
pub(super) fn link(socket: &Path) -> anyhow::Result<OwnJar> {
    let parent = rustix::process::getppid();
    link_while(socket, || {
        parent.is_some_and(is_a_jar) && rustix::process::getppid() == parent
    })
}

/// Whether process `pid`, spyc's parent, is a jar, by the name its starter
/// gave it (`spyc-jar NAME`), which an upgrade keeps. A spyc started from
/// the session's `$` has the jar's socket in its environment too, but a
/// shell for its parent. A parent whose command can't be read is taken for
/// the jar: taken for none, spyc would run as a plain spyc beside it.
fn is_a_jar(pid: rustix::process::Pid) -> bool {
    let pid = pid.as_raw_nonzero().get().unsigned_abs();
    crate::proc_group::commands(&[pid])
        .into_iter()
        .find_map(|(_, command)| command)
        .is_none_or(|command| command.starts_with("spyc-jar"))
}

/// [`link`], `its_jar` whether spyc's parent is still that jar.
fn link_while(socket: &Path, its_jar: impl Fn() -> bool) -> anyhow::Result<OwnJar> {
    use spyc_jar::lock::LockState;
    let alive = || spyc_jar::lock::state(socket) != LockState::Free;
    // A held lock is a running jar however its socket fares: one a cleaner
    // took, which the jar binds again, or one refusing while the jar is
    // stopped with its backlog full (macOS). No lock file says nothing, and
    // the jar that started spyc runs for as long as it is its parent.
    let runs = || match spyc_jar::lock::state(socket) {
        LockState::Held => true,
        LockState::Unknown => its_jar(),
        LockState::Free => false,
    };
    let (mut client, _) = loop {
        match super::super::place::connect_while(socket, Role::Program, LINK_WAIT, b"", alive) {
            Ok(linked) => break linked,
            Err(e) if e.downcast_ref::<spyc_jar::client::Unreached>().is_some() && runs() => {}
            Err(e) => return Err(e),
        }
    };
    client.send(&Msg::Describe)?;
    let mut attached = false;
    loop {
        match client.recv(LINK_WAIT)? {
            Some(Msg::Attached) => attached = true,
            Some(Msg::Detached) => attached = false,
            Some(Msg::Description { fields }) => {
                attached |= fields.iter().any(|(k, v)| k == "owner" && v == "connected");
                // Its jar's instance is this spyc's, and the next image's
                // after an `:upgrade` in place (owner ruling 77).
                if let Some((_, instance)) = fields.iter().find(|(k, _)| k == "instance") {
                    super::super::take::in_own_jar(instance);
                }
                break;
            }
            None if alive() => {}
            None => anyhow::bail!("the jar didn't describe itself, and its lock is free"),
            Some(_) => {}
        }
    }
    let address = socket
        .file_stem()
        .map_or_default(|s| s.to_string_lossy().into_owned());
    Ok(OwnJar {
        name: shown_name(socket).unwrap_or_else(|| address.clone()),
        address,
        socket: socket.to_path_buf(),
        client: Some(client),
        tx: None,
        attached: Arc::new(AtomicBool::new(attached)),
        attaches: Arc::new(AtomicU64::new(0)),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use super::*;

    /// A state root, and a sessions directory, both private, as spyc's are.
    fn private_sessions() -> (tempfile::TempDir, tempfile::TempDir, PathBuf) {
        use std::os::unix::fs::PermissionsExt as _;
        let state = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("s");
        std::fs::create_dir(&sessions).unwrap();
        for private in [dir.path(), sessions.as_path()] {
            std::fs::set_permissions(private, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        (state, dir, sessions)
    }

    /// A fake own jar on `listener`: it takes one connection and reads its
    /// hello, says so on `heard`, and once `go` is sent or dropped welcomes
    /// it, reads its `Describe` and says it is owned. The connection stays
    /// open until `keep` is dropped.
    fn fake_own_jar(
        listener: std::os::unix::net::UnixListener,
        heard: std::sync::mpsc::Sender<()>,
        go: std::sync::mpsc::Receiver<()>,
        keep: std::sync::mpsc::Receiver<()>,
    ) {
        use spyc_jar::proto;
        std::thread::spawn(move || {
            let Ok((mut conn, _)) = listener.accept() else {
                return;
            };
            let Ok(Some(Msg::Hello { .. })) = proto::read_msg(&mut conn) else {
                return;
            };
            let _ = heard.send(());
            let _ = go.recv();
            let welcome = Msg::Welcome {
                version: proto::VERSION,
                child_pid: 0,
                head: 0,
                base: 0,
                rows: 24,
                cols: 80,
            };
            let _ = proto::write_msg(&mut conn, &welcome);
            let Ok(Some(Msg::Describe)) = proto::read_msg(&mut conn) else {
                return;
            };
            let fields = vec![("owner".to_string(), "connected".to_string())];
            let _ = proto::write_msg(&mut conn, &Msg::Description { fields });
            let _ = keep.recv();
        });
    }

    /// [`link`] to `socket` on a thread of its own: whether a terminal is
    /// attached, or the link's error.
    fn link_on_a_thread(
        state: &Path,
        socket: &Path,
    ) -> std::thread::JoinHandle<Result<bool, String>> {
        let (state, socket) = (state.to_path_buf(), socket.to_path_buf());
        std::thread::spawn(move || {
            crate::state::with_state_root(&state, || link(&socket))
                .map(|own| own.attached())
                .map_err(|e| format!("{e:#}"))
        })
    }

    /// Past the 20 s spyc once waited to link to its own jar: a lower bound
    /// on a hold, which load only lengthens.
    const PAST_ONE_LINK_WAIT: Duration = Duration::from_secs(25);

    /// #1923: a session jar slow to welcome spyc's link (accepted, its hello
    /// read, then silent past the 20 s spyc once waited), its lock held, is
    /// waited for, and the link is made once it welcomes.
    #[test]
    fn a_session_jar_slow_to_welcome_is_waited_for_while_its_lock_is_held() {
        let (state, _dir, sessions) = private_sessions();
        let socket = sessions.join("SLOW_WELCOME.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let _lock = super::super::super::client_rule_tests::HeldLock::of(&socket);
        let (heard_tx, heard) = std::sync::mpsc::channel();
        let (go, go_rx) = std::sync::mpsc::channel();
        let (_keep, keep_rx) = std::sync::mpsc::channel::<()>();
        fake_own_jar(listener, heard_tx, go_rx, keep_rx);
        let link = link_on_a_thread(state.path(), &socket);
        crate::patience::until("the link's hello", Duration::from_millis(50), || {
            heard.try_recv().is_ok()
        });
        std::thread::sleep(PAST_ONE_LINK_WAIT);
        let waiting = !link.is_finished();
        go.send(()).unwrap();
        crate::patience::until("the link to end", Duration::from_millis(50), || {
            link.is_finished()
        });
        let linked = link.join().expect("the link's thread");
        assert!(
            linked.is_ok(),
            "a session jar slow to welcome, its lock held, was given up on (still waiting past \
             the hold: {waiting}): {linked:?}"
        );
    }

    /// [`wait_on`] a [`link`] to `socket`, each on a thread of its own, as
    /// spyc's start waits for its own jar: the sender a stop goes on, as a
    /// `^C` does, whether the notice was given, and the wait.
    struct LinkWait {
        stop: std::sync::mpsc::Sender<Heard>,
        noticed: Arc<AtomicBool>,
        wait: std::thread::JoinHandle<Waited>,
    }

    impl LinkWait {
        fn start(state: &Path, socket: &Path) -> Self {
            let (tx, heard) = std::sync::mpsc::channel();
            let (state, socket) = (state.to_path_buf(), socket.to_path_buf());
            let linked = tx.clone();
            std::thread::spawn(move || {
                let own = crate::state::with_state_root(&state, || link(&socket));
                let _ = linked.send(Heard::Linked(own));
            });
            let noticed = Arc::new(AtomicBool::new(false));
            let told = Arc::clone(&noticed);
            let wait =
                std::thread::spawn(move || wait_on(&heard, || told.store(true, Ordering::SeqCst)));
            Self {
                stop: tx,
                noticed,
                wait,
            }
        }

        /// Stop the wait as a `^C` does, and say how it ended.
        fn ctrl_c(self) -> String {
            let _ = self.stop.send(Heard::Stop(signal_hook::consts::SIGINT));
            self.end()
        }

        /// How the wait ended, once it has.
        fn end(self) -> String {
            crate::patience::until("the wait to end", Duration::from_millis(50), || {
                self.wait.is_finished()
            });
            match self.wait.join().expect("the wait's thread") {
                Waited::Linked(Ok(_)) => "linked".to_string(),
                Waited::Linked(Err(e)) => format!("given up: {e:#}"),
                Waited::Stopped(signal) => format!("stopped by signal {signal}"),
            }
        }
    }

    /// #1982 on Linux: the session jar's socket is missing (a cleaner of the
    /// runtime directory took it; the jar binds it again at its next check),
    /// its lock held throughout. spyc's link waits by the lock past the 20 s
    /// it once gave up at, says it waits, and a `^C` stops the wait.
    #[test]
    fn a_missing_socket_beside_a_held_lock_is_waited_for_until_a_ctrl_c() {
        let (state, _dir, sessions) = private_sessions();
        let socket = sessions.join("NO_SOCKET.sock");
        let _lock = super::super::super::client_rule_tests::HeldLock::of(&socket);
        let waiting = LinkWait::start(state.path(), &socket);
        std::thread::sleep(PAST_ONE_LINK_WAIT);
        let noticed = waiting.noticed.load(Ordering::SeqCst);
        let ended = waiting.ctrl_c();
        assert_eq!(
            ended,
            format!("stopped by signal {}", signal_hook::consts::SIGINT),
            "a session jar whose socket was missing, its lock held, wasn't waited for"
        );
        assert!(noticed, "a wait past the 20 s said nothing");
    }

    /// #1982 on Linux: the session jar's socket refuses (a dead socket file
    /// at its path), its lock held: what macOS answers a stopped jar's full
    /// backlog with. spyc's link waits by the lock past the 20 s it once gave
    /// up at, says it waits, and a `^C` stops the wait.
    #[test]
    fn a_refusing_socket_beside_a_held_lock_is_waited_for_until_a_ctrl_c() {
        let (state, _dir, sessions) = private_sessions();
        let socket = sessions.join("REFUSING.sock");
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        let _lock = super::super::super::client_rule_tests::HeldLock::of(&socket);
        let waiting = LinkWait::start(state.path(), &socket);
        std::thread::sleep(PAST_ONE_LINK_WAIT);
        let noticed = waiting.noticed.load(Ordering::SeqCst);
        let ended = waiting.ctrl_c();
        assert_eq!(
            ended,
            format!("stopped by signal {}", signal_hook::consts::SIGINT),
            "a session jar whose socket refused, its lock held, wasn't waited for"
        );
        assert!(noticed, "a wait past the 20 s said nothing");
    }

    /// Set in the copies of the test binary [`a_jar_is_known_by_its_name`] runs.
    const NAMED_CHILD: &str = "SPYC_OWN_LINK_NAMED_CHILD";

    /// A jar is known by the name its starter gives it, whatever its binary
    /// is called; a program under another name is none; and one that can't be
    /// read is taken for one.
    #[test]
    fn a_jar_is_known_by_its_name() {
        use crate::fork_lock::Fork;
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        if std::env::var_os(NAMED_CHILD).is_some() {
            // Until its input ends.
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            return;
        }
        let me = "pane::jar::session::own_link::tests::a_jar_is_known_by_its_name";
        let run = |name: &str| {
            Command::new(std::env::current_exe().unwrap())
                .arg0(name)
                .args(["--exact", me])
                .env(NAMED_CHILD, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .fork_spawn()
                .expect("run a copy of the test")
        };
        let pid = |id: u32| rustix::process::Pid::from_raw(i32::try_from(id).unwrap()).unwrap();
        let (mut jar, mut shell) = (run("spyc-jar SAGE"), run("-zsh"));
        let found = (is_a_jar(pid(jar.id())), is_a_jar(pid(shell.id())));
        for child in [&mut jar, &mut shell] {
            let _ = child.kill();
            let _ = child.wait();
        }
        assert_eq!(found, (true, false));
        assert!(is_a_jar(pid(jar.id())), "one that can't be read");
    }

    /// [`link_while`] to `socket` on a thread of its own, `its_jar` whether
    /// spyc's parent is its jar: whether a terminal is attached, or the
    /// link's error.
    fn link_with_parent(
        state: &Path,
        socket: &Path,
        its_jar: impl Fn() -> bool + Send + 'static,
    ) -> std::thread::JoinHandle<Result<bool, String>> {
        let (state, socket) = (state.to_path_buf(), socket.to_path_buf());
        std::thread::spawn(move || {
            crate::state::with_state_root(&state, || link_while(&socket, its_jar))
                .map(|own| own.attached())
                .map_err(|e| format!("{e:#}"))
        })
    }

    /// #2513: a cleaner of the runtime directory took the session jar's
    /// socket and its lock file both, so nothing there says whether the jar
    /// runs. It does while it is spyc's parent, since it started spyc: the
    /// link, at the 20 s it once gave up at, asks that and waits on, and is
    /// made once the jar has put both back.
    #[test]
    fn a_jar_whose_socket_and_lock_file_are_gone_is_waited_for_while_it_is_the_parent() {
        let (state, _dir, sessions) = private_sessions();
        let socket = sessions.join("BOTH_GONE.sock");
        let asked = Arc::new(AtomicBool::new(false));
        let link = link_with_parent(state.path(), &socket, {
            let asked = Arc::clone(&asked);
            move || {
                asked.store(true, Ordering::SeqCst);
                true
            }
        });
        crate::patience::until(
            "the link to ask for its parent, or to end",
            Duration::from_millis(50),
            || asked.load(Ordering::SeqCst) || link.is_finished(),
        );
        let asked = asked.load(Ordering::SeqCst);
        let _lock = super::super::super::client_rule_tests::HeldLock::of(&socket);
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let (heard_tx, _heard) = std::sync::mpsc::channel();
        let (_, go_rx) = std::sync::mpsc::channel();
        let (_keep, keep_rx) = std::sync::mpsc::channel::<()>();
        fake_own_jar(listener, heard_tx, go_rx, keep_rx);
        crate::patience::until("the link to end", Duration::from_millis(50), || {
            link.is_finished()
        });
        let linked = link.join().expect("the link's thread");
        assert!(
            linked.is_ok(),
            "spyc's own jar, its files both gone, was given up on (whether it is the parent \
             was asked: {asked}): {linked:?}"
        );
    }

    /// #2513: with neither file there, the wait lasts only while spyc's
    /// parent is that jar: once it isn't, as when the jar ended, or for a
    /// spyc started from the session's `$`, which has a shell for a parent,
    /// the link is given up.
    #[test]
    fn a_jar_whose_files_are_gone_is_given_up_once_it_isnt_the_parent() {
        let (state, _dir, sessions) = private_sessions();
        let socket = sessions.join("NOT_PARENT.sock");
        let link = link_with_parent(state.path(), &socket, || false);
        crate::patience::until("the link to end", Duration::from_millis(50), || {
            link.is_finished()
        });
        let linked = link.join().expect("the link's thread");
        assert!(linked.is_err(), "linked to a jar that isn't there");
    }

    /// #1923, the jar's end mid-wait, as the link sees it: a session jar
    /// stopped with its socket refusing (what macOS answers a stopped jar's
    /// full backlog with) and its lock held is waited for, and the wait says
    /// so. Then the jar is killed: its lock goes free and its socket file is
    /// left, refusing. The wait ends, given up at the next refused connect,
    /// rather than waiting on.
    #[test]
    fn a_stopped_session_jar_killed_mid_wait_ends_the_wait() {
        let (state, _dir, sessions) = private_sessions();
        let socket = sessions.join("KILLED.sock");
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        let lock = super::super::super::client_rule_tests::HeldLock::of(&socket);
        let waiting = LinkWait::start(state.path(), &socket);
        crate::patience::until("the wait's notice", Duration::from_millis(50), || {
            waiting.noticed.load(Ordering::SeqCst)
        });
        drop(lock);
        let ended = waiting.end();
        assert!(
            ended.starts_with("given up: ") && ended.contains("Connection refused"),
            "a stopped session jar killed mid-wait: {ended}"
        );
    }
}
