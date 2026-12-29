//! spyc's link to its own session jar, made as spyc starts in it: a jar slow
//! to answer, or out of reach, is waited for while its lock is held or it is
//! spyc's parent, spyc says so on its terminal past a [`LINK_WAIT`], and a
//! `^C` or a terminate signal stops the wait (#1923, #1982, #2513). A jar
//! that answers and won't take its spyc ends it ([`WontTake`]).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::Duration;

use spyc_jar::proto::{Msg, Role};

use super::super::place;
use super::{LINK_WAIT, OwnJar, own_session, shown_name};

mod wont_take;
use wont_take::{WontTake, wont_take};

/// How long spyc leaves its own jar before it tries again to link to it.
const LINK_RETRY: Duration = Duration::from_millis(200);

/// Link to spyc's own jar when it runs in one, as its program; `None` for a
/// plain spyc. [`Stopped`] when the person stopped the wait for a jar that
/// doesn't answer (#1923), or the jar won't take spyc: spyc then starts
/// nothing.
pub fn link_own() -> Result<Option<OwnJar>, Stopped> {
    let Some(given) = own_session() else {
        return Ok(None);
    };
    // SPYC-TRAP(own-jar-at-given-path): resolved only to compare. The jar is
    // reached where it was bound, at the path it was given: the resolved one
    // can be too long for a socket (`/tmp` is `/private/tmp` on macOS).
    match wait_for_link(&given) {
        Waited::Linked(Ok(own)) => Ok(Some(own)),
        Waited::Linked(Err(e)) => {
            crate::spyc_debug!("own jar: {} won't take this spyc: {e:#}", given.display());
            e.downcast_ref::<WontTake>().map_or(Ok(None), |why| {
                Err(Stopped {
                    line: Named::of(&given).wont_take(why),
                    status: 1,
                })
            })
        }
        Waited::Stopped(signal) => Err(Stopped {
            line: Named::of(&given).still_runs(),
            status: 128 + signal,
        }),
    }
}

/// A start that goes no further, nothing started: the person stopped spyc's
/// wait for its own jar with a `^C` or a terminate signal, the jar left as it
/// was (#1923), or that jar won't take spyc.
#[derive(Debug)]
pub struct Stopped {
    line: String,
    status: i32,
}

impl Stopped {
    /// What spyc says as it goes: what it knows of the jar, and how to go on.
    pub fn line(&self) -> &str {
        &self.line
    }

    /// The status spyc exits with: the shell's for an end by a signal, else 1.
    pub const fn status(&self) -> i32 {
        self.status
    }
}

/// The session jar as spyc names it on its terminal: its name, through the
/// cleaner a jar's text is shown through, and its pid when it is known to
/// run: spyc's parent when that is a jar, since the jar starts spyc as its
/// program, else the process that holds its lock.
struct Named {
    name: String,
    pid: Option<u32>,
    /// Why spyc doesn't trust the folder its socket is in, when it doesn't:
    /// spyc connects to no jar there until that is put right (#2569).
    folder: Option<String>,
}

impl Named {
    fn of(socket: &Path) -> Self {
        Self::under(socket, Parent::now())
    }

    /// [`Self::of`], spyc's parent being `parent`.
    fn under(socket: &Path, parent: Parent) -> Self {
        let name = shown_name(socket).unwrap_or_else(|| socket.display().to_string());
        let pid = match (parent, spyc_jar::lock::holder(socket)) {
            (Parent::Jar, _) => parent_pid(),
            (_, spyc_jar::lock::Holder::Held(pid)) => Some(pid),
            _ => None,
        };
        let folder = socket
            .parent()
            .and_then(|dir| place::trusted_dir(dir).err());
        Self {
            name: spyc_jar::client::shown(&name),
            pid,
            folder: folder.map(|why| spyc_jar::client::shown(&format!("{why:#}"))),
        }
    }

    /// Its name, and its pid when known.
    fn shown(&self) -> String {
        self.pid.map_or_else(
            || self.name.clone(),
            |pid| format!("{} (pid {pid})", self.name),
        )
    }

    /// The notice of a wait that has gone on for a `LINK_WAIT`.
    fn waiting(&self) -> String {
        let jar = self.shown();
        self.folder.as_ref().map_or_else(
            || format!("spyc: waiting for its session jar {jar} to answer; ^C stops waiting"),
            |why| {
                format!(
                    "spyc: can't reach its session jar {jar} yet: {why}. It goes on once that is \
                     put right; ^C stops waiting"
                )
            },
        )
    }

    /// The line of a stopped wait: the jar still runs, when that is known.
    fn still_runs(&self) -> String {
        let (jar, name) = (self.shown(), &self.name);
        if self.pid.is_some() {
            format!(
                "spyc: stopped waiting; session jar {jar} still runs: spyc attach {name} reaches it"
            )
        } else {
            format!(
                "spyc: stopped waiting for session jar {jar}; if it still runs, spyc attach \
                 {name} reaches it"
            )
        }
    }

    /// The line of a spyc its jar won't take, for `why`.
    fn wont_take(&self, why: &WontTake) -> String {
        let (jar, name) = (self.shown(), &self.name);
        match why {
            WontTake::Answered(why) => format!(
                "spyc: its session jar {jar} won't take it: {why}. Nothing was started; \
                 `spyc -r` brings a saved session back"
            ),
            WontTake::AnotherAnswers => format!(
                "spyc: another session's jar answers at {name}, so this one can't reach its own. \
                 Nothing was started; `spyc attach {name}` reaches that session, and `spyc -r` \
                 brings a saved one back"
            ),
        }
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
/// terminal that it waits, naming the jar. Nothing else ends the wait: the
/// link ends when the jar answers, or when nothing says it runs ([`waits`]).
fn wait_for_link(socket: &Path) -> Waited {
    let (tx, heard) = std::sync::mpsc::channel();
    let stops = StopSignals::hear(tx.clone());
    let to_link = socket.to_path_buf();
    let linking = std::thread::Builder::new()
        .name("own-jar-link".into())
        .spawn(move || {
            let _ = tx.send(Heard::Linked(link(&to_link)));
        });
    let waited = match linking {
        Ok(_) => wait_on(&heard, || {
            crate::stderr_capture::say(Named::of(socket).waiting());
        }),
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

/// What spyc's parent process is. A jar starts its program itself, and an
/// `:upgrade` in place keeps the parent, so a spyc in its own jar is that
/// jar's child for as long as the jar runs, whatever becomes of its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Parent {
    Jar,
    Other,
    /// Its command line can't be read.
    Unread,
}

/// The pid of spyc's parent.
fn parent_pid() -> Option<u32> {
    let pid = rustix::process::getppid()?;
    u32::try_from(pid.as_raw_nonzero().get()).ok()
}

impl Parent {
    fn now() -> Self {
        parent_pid().map_or(Self::Unread, Self::at)
    }

    /// What process `pid` is.
    fn at(pid: u32) -> Self {
        crate::proc_group::argv_of(pid).map_or(Self::Unread, |argv| Self::of(&argv))
    }

    /// `said` of spyc's parent, whose pid is now `pid` and was `first` as the
    /// link began: the jar that started spyc is its parent from the first, so
    /// a later one, which took spyc in as that jar ended, is none, read or not
    /// (macOS shows no one else launchd's command line).
    fn since(first: Option<u32>, pid: Option<u32>, said: Self) -> Self {
        if pid == first { said } else { Self::Other }
    }

    /// The process whose command line is `argv`: a jar is started as
    /// `spyc-jar NAME`, or by its path.
    fn of(argv: &[String]) -> Self {
        const JAR: &str = spyc_jar::store::ENTRY_FILE;
        let Some(name) = argv.first().filter(|name| !name.is_empty()) else {
            return Self::Unread;
        };
        let by_path = Path::new(name).file_name() == Some(JAR.as_ref());
        if by_path || name.split(' ').next() == Some(JAR) {
            Self::Jar
        } else {
            Self::Other
        }
    }
}

/// Whether spyc, its link to the jar at `socket` failed with `e`, tries
/// again. A jar that answered, refusing spyc or in a kind spyc doesn't know,
/// has decided it ([`wont_take`]).
// SPYC-TRAP(own-jar-by-parent): files gone say nothing of the jar, which
// puts them back within a minute; a spyc that gave up on it would start the
// session's tabs a second time.
fn waits(e: &anyhow::Error, socket: &Path, parent: Parent) -> bool {
    use spyc_jar::client::{Refusal, Unreached, met_in};
    use spyc_jar::lock::LockState;
    if e.downcast_ref::<Refusal>().is_some() || met_in(e).is_some() {
        return false;
    }
    match (parent, spyc_jar::lock::state(socket)) {
        (Parent::Jar, _) | (Parent::Unread, LockState::Unknown) => true,
        // A held lock is a running jar however its socket fares (#1982): one
        // a cleaner took, which the jar binds again, or one refusing while
        // the jar is stopped with its backlog full (macOS).
        (_, LockState::Held) => e.downcast_ref::<Unreached>().is_some(),
        _ => false,
    }
}

/// Link to the jar at `socket` as its program, waiting for a jar slow to
/// answer or out of reach for as long as [`waits`] says: taken for none, spyc
/// would run as a plain spyc beside the session its jar holds, and start that
/// session's tabs again (#1923, #1982, #2513). A jar that is spyc's own and
/// won't take it is a [`WontTake`]; any other error is a plain spyc's.
pub(super) fn link(socket: &Path) -> anyhow::Result<OwnJar> {
    let first = parent_pid();
    link_under(socket, || Parent::since(first, parent_pid(), Parent::now()))
}

/// [`link`], spyc's parent being what `parent` says as it is asked.
fn link_under(socket: &Path, parent: impl Fn() -> Parent) -> anyhow::Result<OwnJar> {
    let mut refused = false;
    loop {
        let e = match link_once(socket, &parent) {
            Ok(own) => return Ok(own),
            Err(e) => e,
        };
        let now = parent();
        match wont_take(&e, now) {
            // A refusal is asked about once more: a jar that had no hello in
            // time refuses that connection, and takes the next. An unknown
            // kind isn't (SPYC-TRAP `jar-client-rule`).
            Some(why) if refused || spyc_jar::client::met_in(&e).is_some() => {
                return Err(why.into());
            }
            Some(_) => refused = true,
            None if waits(&e, socket, now) => {}
            None => return Err(e),
        }
        std::thread::sleep(LINK_RETRY);
    }
}

/// Connect to the jar at `socket` as its program, and ask whether a terminal
/// is attached: the jar says `attached` at once to a program that connects
/// while it has an owner, and its description, asked after, follows that.
/// A jar that accepted is waited for while it lives, its lock not free or
/// spyc its child.
fn link_once(socket: &Path, parent: &impl Fn() -> Parent) -> anyhow::Result<OwnJar> {
    use spyc_jar::lock::LockState;
    let alive = || spyc_jar::lock::state(socket) != LockState::Free || parent() == Parent::Jar;
    let (mut client, _) =
        super::super::place::connect_while(socket, Role::Program, LINK_WAIT, b"", alive)?;
    client.send(&Msg::Describe)?;
    let mut attached = false;
    loop {
        match client.recv(LINK_WAIT)? {
            Some(Msg::Attached) => attached = true,
            Some(Msg::Detached) => attached = false,
            Some(Msg::Description { fields }) => {
                attached |= fields.iter().any(|(k, v)| k == "owner" && v == "connected");
                // Its jar's instance is this spyc's, and the next image's
                // after an `:upgrade` in place.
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

    /// Take connections on `listener`, reading each one's hello and sending it
    /// the next of `answers`, as bytes, or closing it for an empty one: the
    /// connections that came, open.
    fn answering(
        listener: std::os::unix::net::UnixListener,
        answers: Vec<Vec<u8>>,
    ) -> Arc<std::sync::Mutex<Vec<std::os::unix::net::UnixStream>>> {
        use std::io::Write as _;
        let came = Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = Arc::clone(&came);
        std::thread::spawn(move || {
            for answer in answers {
                let Ok((mut conn, _)) = listener.accept() else {
                    return;
                };
                let _ = spyc_jar::proto::read_msg(&mut conn);
                kept.lock().unwrap().push(conn.try_clone().unwrap());
                let _ = conn.write_all(&answer);
                if answer.is_empty() {
                    let _ = conn.shutdown(std::net::Shutdown::Both);
                }
            }
        });
        came
    }

    fn bytes(msg: &Msg) -> Vec<u8> {
        let mut bytes = Vec::new();
        spyc_jar::proto::write_msg(&mut bytes, msg).unwrap();
        bytes
    }

    fn late_hello() -> Vec<u8> {
        bytes(&Msg::Refused {
            reason: spyc_jar::proto::reason::INVALID,
            why: "expected a hello".into(),
        })
    }

    /// Why `linked`'s jar won't take spyc, when that is why it failed.
    fn wont(linked: anyhow::Result<OwnJar>) -> Option<WontTake> {
        linked.map_or_else(|e| e.downcast_ref::<WontTake>().cloned(), |_| None)
    }

    /// A jar that refuses one connection, its hello late, and takes the next
    /// is linked to; one that refuses twice won't take spyc, a connection it
    /// closed with no answer between the two or not.
    #[test]
    fn a_jar_that_refuses_once_is_asked_again() {
        let (state, _dir, sessions) = private_sessions();
        let taken = [
            bytes(&Msg::Welcome {
                version: spyc_jar::proto::VERSION,
                child_pid: 0,
                head: 0,
                base: 0,
                rows: 24,
                cols: 80,
            }),
            bytes(&Msg::Description { fields: Vec::new() }),
        ]
        .concat();
        let closed = Vec::new;
        for (name, then, asks) in [
            ("ONCE", vec![taken], 2),
            ("TWICE", vec![late_hello()], 2),
            ("APART", vec![closed(), late_hello(), late_hello()], 3),
        ] {
            let socket = sessions.join(format!("{name}.sock"));
            let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let answers = std::iter::once(late_hello()).chain(then).collect();
            let came = answering(listener, answers);
            let linked =
                crate::state::with_state_root(state.path(), || link_under(&socket, || Parent::Jar));
            assert_eq!(linked.is_ok(), name == "ONCE", "{name}");
            let why = (name != "ONCE").then(|| WontTake::Answered("expected a hello".into()));
            assert_eq!(wont(linked), why, "{name}");
            assert_eq!(came.lock().unwrap().len(), asks, "{name}");
        }
    }

    /// A newer jar that sends a critical kind spyc doesn't know won't take
    /// it, asked once (SPYC-TRAP `jar-client-rule`); under a shell the same
    /// answer leaves a plain spyc.
    #[test]
    fn a_newer_jar_whose_kind_spyc_doesnt_know_wont_take_it() {
        const LATER_KIND: u8 = 251;
        let (state, _dir, sessions) = private_sessions();
        for (name, parent) in [("LATER", Parent::Jar), ("BY_HAND", Parent::Other)] {
            let socket = sessions.join(format!("{name}.sock"));
            let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let later = vec![0, 0, 0, 2, LATER_KIND, spyc_jar::proto::CRITICAL];
            let came = answering(listener, vec![later.clone(), later]);
            let linked =
                crate::state::with_state_root(state.path(), || link_under(&socket, move || parent));
            assert!(linked.is_err(), "{name}");
            let why = wont(linked).map(|why| why.to_string());
            assert_eq!(
                why.is_some_and(|why| why.contains(&format!("kind {LATER_KIND}"))),
                parent == Parent::Jar,
                "{name}"
            );
            assert_eq!(came.lock().unwrap().len(), 1, "{name}: asked again");
        }
    }

    /// What a parent's command line says of it: a session's jar, a tab's, one
    /// started by its path and one that upgraded are jars.
    #[test]
    fn a_jar_is_known_by_its_command_line() {
        let of =
            |argv: &[&str]| Parent::of(&argv.iter().map(ToString::to_string).collect::<Vec<_>>());
        for jar in [
            &["spyc-jar CORIANDER_CLOVE", "--wire", "1"][..],
            &["spyc-jar CORIANDER_CLOVE", "resume-handover", "/x/spyc-jar"],
            &["/home/u/my files/jar-bin/0a1b/spyc-jar", "--wire", "1"],
            &["spyc-jar"],
        ] {
            assert_eq!(of(jar), Parent::Jar, "{jar:?}");
        }
        for other in [
            &["-zsh"][..],
            &["/sbin/init"],
            &["spyc-jarless"],
            &["sh", "-c", "spyc-jar"],
            &["/home/u/spyc-jar/spyc"],
        ] {
            assert_eq!(of(other), Parent::Other, "{other:?}");
        }
        assert_eq!(of(&[]), Parent::Unread);
        assert_eq!(of(&[""]), Parent::Unread);
    }

    /// #2513: with the jar's socket and lock file both gone, spyc's parent
    /// decides: a jar, or one that can't be read, is waited for past the 20 s,
    /// and any other isn't.
    #[test]
    fn with_its_jars_files_gone_spyc_waits_by_its_parent() {
        let (state, _dir, sessions) = private_sessions();
        let socket = sessions.join("NO_FILES.sock");
        // Set at the end, so no link's thread tries on after the test.
        let over = Arc::new(AtomicBool::new(false));
        let waits = [Parent::Jar, Parent::Unread, Parent::Other].map(|parent| {
            let over = Arc::clone(&over);
            let now = move || {
                if over.load(Ordering::SeqCst) {
                    Parent::Other
                } else {
                    parent
                }
            };
            (parent, LinkWait::start_under(state.path(), &socket, now))
        });
        std::thread::sleep(PAST_ONE_LINK_WAIT);
        for (parent, wait) in waits {
            let ended = wait.ctrl_c();
            if parent == Parent::Other {
                assert!(ended.starts_with("given up: "), "{parent:?}: {ended}");
            } else {
                assert!(ended.starts_with("stopped by "), "{parent:?}: {ended}");
            }
        }
        over.store(true, Ordering::SeqCst);
    }

    /// Stopped while its parent can't be read and no lock file says who runs,
    /// spyc says neither that the jar still runs nor a pid for it.
    #[test]
    fn a_stopped_wait_says_only_what_is_known_of_the_jar() {
        let (state, _dir, sessions) = private_sessions();
        let socket = sessions.join("NOT_KNOWN.sock");
        let lines = |parent| {
            crate::state::with_state_root(state.path(), || {
                let jar = Named::under(&socket, parent);
                (jar.waiting(), jar.still_runs())
            })
        };
        let (waiting, stopped) = lines(Parent::Unread);
        for line in [&waiting, &stopped] {
            assert!(!line.contains("(pid"), "a pid for a jar not known: {line}");
        }
        assert!(
            !stopped.contains("still runs:") && stopped.contains("if it still runs"),
            "a jar not known to run was said to: {stopped}"
        );
        assert!(stopped.contains("spyc attach NOT_KNOWN"), "{stopped}");

        let parent = rustix::process::getppid().unwrap().as_raw_nonzero();
        let (waiting, stopped) = lines(Parent::Jar);
        assert!(waiting.contains(&format!("(pid {parent})")), "{waiting}");
        assert!(
            stopped.contains(&format!("(pid {parent}) still runs:")),
            "{stopped}"
        );

        // Held by a process that isn't spyc's parent: its pid is the jar's.
        let _lock = super::super::super::client_rule_tests::HeldLock::of(&socket);
        let spyc_jar::lock::Holder::Held(holder) = spyc_jar::lock::holder(&socket) else {
            panic!("premise: the lock is held");
        };
        for parent in [Parent::Unread, Parent::Other] {
            let (_, stopped) = lines(parent);
            assert!(
                stopped.contains(&format!("(pid {holder}) still runs:")),
                "{parent:?}: {stopped}"
            );
        }
        // spyc's parent, a jar, is the one that started it, whoever holds the
        // lock at its name.
        assert_ne!(i64::from(holder), i64::from(parent.get()), "premise");
        let (_, stopped) = lines(Parent::Jar);
        assert!(stopped.contains(&format!("(pid {parent})")), "{stopped}");
    }

    /// Once the jar that started spyc has ended, spyc's parent is another
    /// process, which is no jar though its command line can't be read.
    #[test]
    fn a_parent_that_came_later_is_no_jar() {
        for said in [Parent::Jar, Parent::Unread, Parent::Other] {
            assert_eq!(Parent::since(Some(7), Some(7), said), said);
            assert_eq!(Parent::since(Some(7), Some(1), said), Parent::Other);
            assert_eq!(Parent::since(Some(7), None, said), Parent::Other);
        }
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
            Self::start_under(state, socket, Parent::now)
        }

        /// [`Self::start`], spyc's parent being what `parent` says.
        fn start_under(
            state: &Path,
            socket: &Path,
            parent: impl Fn() -> Parent + Send + 'static,
        ) -> Self {
            let (tx, heard) = std::sync::mpsc::channel();
            let (state, socket) = (state.to_path_buf(), socket.to_path_buf());
            let linked = tx.clone();
            std::thread::spawn(move || {
                let own = crate::state::with_state_root(&state, || link_under(&socket, parent));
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

    /// #2569: spyc waiting for its jar in a sessions folder open to others
    /// says that the folder is what keeps it, and says nothing of one that
    /// isn't.
    #[test]
    fn a_wait_in_a_folder_open_to_others_names_the_folder() {
        use std::os::unix::fs::PermissionsExt as _;
        let (state, _dir, sessions) = private_sessions();
        let socket = sessions.join("OPEN_FOLDER.sock");
        let said = |mode| {
            std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(mode)).unwrap();
            crate::state::with_state_root(state.path(), || Named::of(&socket).waiting())
        };
        let closed = said(0o700);
        assert!(!closed.contains("open to others"), "{closed}");
        let open = said(0o755);
        assert!(
            open.contains(&format!("{} is open to others", sessions.display()))
                && open.contains("^C stops waiting"),
            "the wait doesn't name the folder: {open}"
        );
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
        crate::pane::jar::test_dir::dead_socket(&socket);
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
    /// read is neither.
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
        let (mut jar, mut shell) = (run("spyc-jar SAGE"), run("-zsh"));
        let found = (Parent::at(jar.id()), Parent::at(shell.id()));
        for child in [&mut jar, &mut shell] {
            let _ = child.kill();
            let _ = child.wait();
        }
        assert_eq!(found, (Parent::Jar, Parent::Other));
        assert_eq!(Parent::at(jar.id()), Parent::Unread, "one that has gone");
    }

    /// [`link_under`] to `socket` on a thread of its own, `its_jar` whether
    /// spyc's parent is its jar: whether a terminal is attached, or the
    /// link's error.
    fn link_with_parent(
        state: &Path,
        socket: &Path,
        its_jar: impl Fn() -> bool + Send + 'static,
    ) -> std::thread::JoinHandle<Result<bool, String>> {
        let (state, socket) = (state.to_path_buf(), socket.to_path_buf());
        std::thread::spawn(move || {
            crate::state::with_state_root(&state, || {
                link_under(&socket, || {
                    if its_jar() {
                        Parent::Jar
                    } else {
                        Parent::Other
                    }
                })
            })
            .map(|own| own.attached())
            .map_err(|e| format!("{e:#}"))
        })
    }

    /// #2513: a cleaner of the runtime directory took the session jar's
    /// socket and its lock file both, so nothing there says whether the jar
    /// runs. It does while it is spyc's parent, since it started spyc: the
    /// link asks that and waits on, and is made once the jar has put both back.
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
        crate::pane::jar::test_dir::dead_socket(&socket);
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
