//! Taking a running jar back, as a restored or lapsed tab's, and ending the
//! program a jar holds before its tab starts again (review 3.0: C2, P1).
//!
//! A tab this spyc owned is taken back for as long as its jar runs. A jar
//! that's silent is asked again, try after try, never given up on after one
//! welcome's wait; one whose lease a connection of this spyc's still holds
//! (the tab's own, closed a moment before) is asked again once the jar says
//! that connection has gone. Only a jar another spyc owns, one this spyc has
//! no token for, one that refuses it, or one the ownership check doesn't
//! trust (the 3.0 review, E2) leaves the tab detached, its screen saying
//! which.
//!
//! A spyc a `^d` started in the session's own jar is told which spyc it took
//! the session from (`took_over_from`). That spyc lets its jars go only once
//! this one runs, so a jar it still holds is waited for in the same way: on
//! the jar's own word that it has gone, never taken for another spyc's.
//!
//! A restart of a tab whose jar runs ends the program through the jar, and
//! sees the jar go, before anything starts. A jar another spyc owns is never
//! ended from here.

use std::path::Path;
use std::time::{Duration, Instant};

use portable_pty::PtySize;
use spyc_jar::client::{Client, Refusal};
use spyc_jar::proto::{JarSignal, Msg, Role, reason};

use super::link::{self, Watch};
use super::place::{SocketState, socket_state};
use super::{
    ADOPT_WAIT, Adoption, END_HELD_WAIT, ENDING_POLL, Jarred, Place, ReplayGate, Resume, Spec,
    choose, connect, held, offsets, snapshots, tokens,
};

/// How often a wait for a jar to let a connection of this spyc's go asks it.
const LET_GO_POLL: Duration = Duration::from_millis(100);

/// How long a restored tab waits for its jar to let go of a connection of
/// this spyc's, as one an `:upgrade`'s `exec` closed: past the jar's
/// deadline for an owner it hears nothing from.
const LET_GO_RESTORING: Duration =
    spyc_jar::limits::OWNER_DEADLINE.saturating_add(Duration::from_secs(1));

/// A jar another spyc owns: its program is that spyc's, and is never ended
/// or started a second time from here.
#[derive(Debug)]
pub struct OwnedElsewhere(pub Option<u32>);

impl std::fmt::Display for OwnedElsewhere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "another spyc{} owns this tab's jar; its program runs on there, and nothing was \
             started here",
            by_pid(self.0)
        )
    }
}

impl std::error::Error for OwnedElsewhere {}

fn by_pid(pid: Option<u32>) -> String {
    pid.map_or_else(String::new, |p| format!(" (pid {p})"))
}

/// The spyc this one took its session from, by a `^d`'s handover: set once,
/// at the start.
static TOOK_OVER_FROM: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

/// Say this spyc took its session from the spyc `pid`, whose jars it waits
/// for as that spyc lets them go.
pub fn took_over_from(pid: u32) {
    let _ = TOOK_OVER_FROM.set(pid);
}

/// Who owns a jar, as the jar says.
#[derive(Debug, PartialEq, Eq)]
enum Holder {
    /// A connection of this process: a tab's own, on its way out.
    This,
    /// The spyc this one took its session from (`took_over_from`), which lets
    /// its jars go once this one runs.
    Predecessor(u32),
    /// Another spyc, by the pid the jar gives.
    Other(Option<u32>),
    /// A connection the jar names no pid for: it says so for a moment as an
    /// owner it took leaves, so it is asked again, never taken for another
    /// spyc's.
    Unnamed,
    Nobody,
}

/// Who owns the jar at `socket`; `None` when it doesn't answer.
fn holder(socket: &Path) -> Option<Holder> {
    let fields = super::place::describe(socket).ok()?;
    let field = |key: &str| {
        fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    if !field("owner").is_some_and(|o| o.starts_with("connected")) {
        return Some(Holder::Nobody);
    }
    let Some(pid) = field("owner_pid").and_then(|p| p.parse::<u32>().ok()) else {
        return Some(Holder::Unnamed);
    };
    Some(match pid {
        p if p == std::process::id() => Holder::This,
        p if TOOK_OVER_FROM.get() == Some(&p) => Holder::Predecessor(p),
        _ => Holder::Other(Some(pid)),
    })
}

/// How a wait for a jar to let go of this spyc's connection ended.
#[derive(Debug, PartialEq, Eq)]
enum LetGo {
    /// The jar said its owner is another, or none: ask it again.
    Answered,
    /// The jar didn't answer, ended, or the tab no longer wants it: ask
    /// again, which finds out which.
    Unanswered,
    /// The jar still said this spyc owns it past its own deadline for an
    /// owner it hears nothing from: a live connection of this process
    /// holds it, never the closed one a retake or a restore waits on.
    StillThis,
}

/// Wait for the jar at `socket` to let go of a connection of this spyc's,
/// `since` the jar first said this spyc held it. Only a restore (`verdict`)
/// concludes anything: from the jar's own answer, never from silence.
fn wait_let_go(socket: &Path, watch: Option<&Watch>, since: Instant, verdict: bool) -> LetGo {
    loop {
        let answer = holder(socket);
        if let Some(found) = let_go_verdict(answer.as_ref(), since.elapsed(), verdict) {
            return found;
        }
        let wanted = watch.is_none_or(Watch::wanted);
        if !wanted || socket_state(socket) != SocketState::Live {
            return LetGo::Unanswered;
        }
        std::thread::sleep(LET_GO_POLL);
    }
}

/// What a jar said when asked who owns it, for [`this_since_after`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Heard {
    This,
    Other,
    Nothing,
}

/// When the jar's present run of "this spyc" answers began, once it has said
/// `heard` at `now`. The run lasts only while each answer says so: any other
/// answer, or none (a jar stopped, starved or parked), ends it, so a silence
/// never counts toward the jar's deadline.
fn this_since_after(since: Option<Instant>, heard: Heard, now: Instant) -> Option<Instant> {
    match heard {
        Heard::This => Some(since.unwrap_or(now)),
        Heard::Other | Heard::Nothing => None,
    }
}

/// What one answer from a jar to "who owns you" decides, `held` since the
/// jar first said this spyc: `None` to ask again. A restore concludes
/// another tab of this spyc holds the jar only from the jar still saying so
/// past its deadline; no answer concludes nothing.
fn let_go_verdict(answer: Option<&Holder>, held: Duration, verdict: bool) -> Option<LetGo> {
    match answer {
        Some(Holder::This) if verdict && held >= LET_GO_RESTORING => Some(LetGo::StillThis),
        Some(Holder::This | Holder::Predecessor(_)) => None,
        Some(_) => Some(LetGo::Answered),
        None => Some(LetGo::Unanswered),
    }
}

/// One try at the jar at `socket`, as its owner.
enum Try {
    Taken(Jarred),
    /// Another connection holds the jar's lease.
    Owned,
    Refused(String),
    NoToken,
    /// The ownership check refused the jar's socket (the 3.0 review, E2):
    /// evidence about the socket, so it isn't asked again.
    Untrusted(String),
    /// No welcome in time, or the connection lost after one: the jar is
    /// asked again for as long as it runs.
    Silent(String),
}

fn try_once(place: &Place, socket: &Path, size: (u16, u16), from: Option<u64>) -> Try {
    // A socket file gone a moment (its jar binds it again) is a silence; a
    // directory or a socket the ownership check refuses is evidence.
    if let Err(e) = super::place::trusted_now(socket) {
        return Try::Untrusted(format!("{e:#}"));
    }
    let Some(token) = tokens::load(place, socket) else {
        return Try::NoToken;
    };
    let (client, welcome) = match super::place::connect(socket, Role::Owner, ADOPT_WAIT, &token) {
        Ok(answered) => answered,
        Err(e) => {
            return match e.downcast_ref::<Refusal>() {
                Some(r) if r.reason == reason::OWNER_PRESENT => Try::Owned,
                Some(r) => Try::Refused(r.why.clone()),
                None => Try::Silent(format!("{e:#}")),
            };
        }
    };
    match take(client, welcome, place, socket, size, from) {
        Ok(jarred) => Try::Taken(jarred),
        Err(e) => Try::Silent(format!("{e:#}")),
    }
}

/// Take back the running jar at `socket` for `spec`'s tab: its program,
/// untouched, or a detached stand-in saying why it can't be. `None` once
/// the jar has gone: a restore then starts the program afresh, a retake ends
/// the tab.
pub(super) fn back(spec: &Spec, socket: &Path, size: (u16, u16)) -> anyhow::Result<Option<Jarred>> {
    let watch = spec.watch.as_ref();
    // When the jar first said a connection of this spyc's holds it.
    let mut this_since: Option<Instant> = None;
    let mut said = String::new();
    let mut say = |line: String| {
        if line != said {
            if let Some(w) = watch {
                w.say(&line);
            }
            said = line;
        }
    };
    // When the jar was last asked: every arm that asks it again does so no
    // sooner than a `LET_GO_POLL` after (#1399), so a jar that keeps naming
    // no owner, or one it gives no pid for, is never asked in a tight loop.
    let mut asked: Option<Instant> = None;
    loop {
        if let Some(at) = asked {
            std::thread::sleep(LET_GO_POLL.saturating_sub(at.elapsed()));
        }
        anyhow::ensure!(
            watch.is_none_or(Watch::wanted),
            "the tab closed while its jar was taken back"
        );
        asked = Some(Instant::now());
        match socket_state(socket) {
            SocketState::Stale | SocketState::Missing => return Ok(None),
            SocketState::Unknown => {
                return Ok(Some(link::detached(socket, &cant_tell(socket), size)));
            }
            SocketState::Live => {}
        }
        match try_once(&spec.place, socket, size, spec.replay_from) {
            Try::Taken(jarred) => return Ok(Some(jarred)),
            Try::NoToken => return Ok(Some(link::detached(socket, &no_token(socket), size))),
            Try::Untrusted(why) => {
                let why = format!(
                    "This tab's jar at {} isn't trusted ({why}). Nothing was taken back or \
                     started here.\n^a x closes this tab.",
                    socket.display()
                );
                return Ok(Some(link::detached(socket, &why, size)));
            }
            Try::Refused(why) => {
                let why = format!(
                    "This tab's jar at {} refused this spyc ({why}). Its program runs on, and \
                     nothing was started here.\n^a x closes this tab.",
                    socket.display()
                );
                return Ok(Some(link::detached(socket, &why, size)));
            }
            Try::Owned => match holder(socket) {
                Some(Holder::Other(pid)) => {
                    let why = owned_elsewhere(pid);
                    return Ok(Some(link::detached(socket, &why, size)));
                }
                Some(Holder::This) => {
                    say(
                        "Its jar still has this spyc's last connection to it; taking it back \
                         once that has gone."
                            .into(),
                    );
                    // A retake waits for as long as the jar runs; a restore whose
                    // jar still says so past its deadline finds a tab of this
                    // spyc's holding it.
                    this_since = this_since_after(this_since, Heard::This, Instant::now());
                    let since = this_since.unwrap_or_else(Instant::now);
                    let heard = match wait_let_go(socket, watch, since, !spec.retake) {
                        LetGo::StillThis => {
                            let why = format!(
                                "Another tab of this spyc has this tab's jar ({}); its program \
                                 runs there.\n^a x closes this tab.",
                                socket.display()
                            );
                            return Ok(Some(link::detached(socket, &why, size)));
                        }
                        LetGo::Answered => Heard::Other,
                        LetGo::Unanswered => Heard::Nothing,
                    };
                    this_since = this_since_after(this_since, heard, Instant::now());
                }
                Some(Holder::Predecessor(pid)) => {
                    say(format!(
                        "Its jar is still held by the spyc this session came from (pid {pid}); \
                         taking it back once that lets it go."
                    ));
                    // That spyc lets go once this one runs, or its jar drops it
                    // at the jar's deadline if it died: the jar says which.
                    wait_let_go(socket, watch, Instant::now(), false);
                    this_since = this_since_after(this_since, Heard::Other, Instant::now());
                }
                Some(Holder::Nobody | Holder::Unnamed) => {
                    this_since = this_since_after(this_since, Heard::Other, Instant::now());
                }
                None => this_since = this_since_after(this_since, Heard::Nothing, Instant::now()),
            },
            Try::Silent(why) => {
                this_since = this_since_after(this_since, Heard::Nothing, Instant::now());
                say(format!(
                    "Its jar hasn't answered ({why}). It still runs, and this tab is taken back \
                     once it does."
                ));
            }
        }
    }
}

/// A detached tab's screen when another spyc owns its jar.
fn owned_elsewhere(pid: Option<u32>) -> String {
    format!(
        "This tab's program runs in its jar for another spyc{}, so nothing runs here.\n^a R \
         won't start it here while that spyc has it; ^a x closes this tab and leaves the \
         program running there.",
        by_pid(pid)
    )
}

/// A detached tab's screen when this spyc has no token for its jar.
pub(super) fn no_token(socket: &Path) -> String {
    format!(
        "This tab's program still runs in its jar at {}, but this spyc has no token for that \
         jar, so it can't take it back or end it. Nothing was started here, and ^a R won't \
         start it beside it.\n`spyc --jars` lists the jar and its pid; ^a x closes this tab.",
        socket.display()
    )
}

/// A detached tab's screen when nothing can tell whether its jar runs.
fn cant_tell(socket: &Path) -> String {
    format!(
        "Can't tell whether this tab's jar at {} still runs, so its program wasn't started \
         again, and ^a R won't start it while that can't be told.\n^a x closes this tab.",
        socket.display()
    )
}

/// This spyc has no token for the jar at the path it names, so can't end
/// its program there.
#[derive(Debug)]
pub struct NoToken(pub std::path::PathBuf);

impl std::fmt::Display for NoToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "this spyc has no token for the jar at {}, so can't end its program; nothing was \
             started",
            self.0.display()
        )
    }
}

impl std::error::Error for NoToken {}

/// Another spyc, by its pid when the jar knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OtherSpyc(pub Option<u32>);

/// Another spyc that owns the jar at `socket`, as the jar says within
/// `wait`; `None` when the jar names this spyc, no one, an owner it gives
/// no pid for, or doesn't answer in time.
pub fn owned_elsewhere_now(socket: &Path, wait: Duration) -> Option<OtherSpyc> {
    let fields = spyc_jar::client::describe_within(socket, wait).ok()?;
    let field = |key: &str| {
        fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    if !field("owner").is_some_and(|o| o.starts_with("connected")) {
        return None;
    }
    // An owner the jar names no pid for can't be told from this spyc's.
    let pid = field("owner_pid").and_then(|p| p.parse::<u32>().ok())?;
    (pid != std::process::id()).then_some(OtherSpyc(Some(pid)))
}

/// A jar that welcomed this spyc as its owner, taken: its snapshot chosen
/// and its replay asked for, or, for a lapsed capture or task (C6), its
/// replay asked for from `replay_from`, where its host had read to.
fn take(
    mut client: Client,
    welcome: Msg,
    place: &Place,
    socket: &Path,
    (rows, cols): (u16, u16),
    replay_from: Option<u64>,
) -> anyhow::Result<Jarred> {
    let Msg::Welcome {
        child_pid,
        base,
        head,
        rows: had_rows,
        cols: had_cols,
        ..
    } = welcome
    else {
        anyhow::bail!("expected a welcome, got {welcome:?}");
    };
    client.send(&Msg::FetchSnapshot)?;
    let mut fetched = Vec::new();
    loop {
        match client.recv(ADOPT_WAIT)? {
            Some(Msg::Snapshot(Some(s))) => fetched.push(s),
            Some(Msg::Snapshot(None)) => break,
            Some(_) => {}
            None => anyhow::bail!("{} listed no snapshots", socket.display()),
        }
    }
    let snapshot = choose(&fetched, head, |blob| {
        snapshots::unstamp(blob).is_some_and(crate::pane::engine_ghostty::snapshot_decodes)
    })
    .cloned()
    .filter(|_| replay_from.is_none());
    // What the pane holds reaches the snapshot's offset, or for a lapsed
    // host where it had read to; the jar holds bytes from `base`. Past a
    // gap the first byte handed over follows a cut.
    let from = replay_from.unwrap_or_else(|| snapshot.as_ref().map_or(base, |s| s.offset));
    let cut = match replay_from {
        Some(at) => at < base,
        None => snapshot.is_none() && base > 0,
    };
    let offsets = if cut {
        offsets::Offsets::after_cut(base)
    } else {
        offsets::Offsets::new(from)
    };
    let replay = from.max(base);
    let resume = Resume {
        pid: child_pid,
        replay,
        offsets,
        gate: ReplayGate::until(head),
    };
    let jarred = connect(client, resume, socket, (rows, cols), place.repaint_hold)?;
    if (had_rows, had_cols) != (rows, cols) {
        jarred.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
    }
    Ok(Jarred {
        adoption: Some(Adoption { snapshot }),
        ..jarred
    })
}

/// End the program the jar at `socket` holds, through the jar, and see the
/// jar go: what a restart of its tab does before it starts anything (C2).
/// A jar another spyc owns is never ended from here ([`OwnedElsewhere`]);
/// one this spyc can't end in time leaves the restart undone.
pub fn end_held(place: &Place, socket: &Path, watch: Option<&Watch>) -> anyhow::Result<()> {
    let until = Instant::now() + END_HELD_WAIT;
    if let Some(w) = watch {
        w.say("Ending its program in its jar first…");
    }
    loop {
        if held(Some(socket)).is_none() {
            return Ok(());
        }
        let left = until.saturating_duration_since(Instant::now());
        let Some(token) = tokens::load(place, socket) else {
            // This spyc can't end it, but a jar already ending (a live
            // tab's restart has killed its program over the tab's own
            // connection) goes by itself: wait for that, not for a token.
            if left.is_zero() {
                return Err(NoToken(socket.to_path_buf()).into());
            }
            std::thread::sleep(LET_GO_POLL);
            continue;
        };
        anyhow::ensure!(
            !left.is_zero(),
            "its program still runs in its jar at {}, so nothing was started",
            socket.display()
        );
        match super::place::connect(socket, Role::Owner, left, &token) {
            Ok((client, _)) => return end_through(client, socket, until),
            Err(e) => match e.downcast_ref::<Refusal>() {
                Some(r) if r.reason == reason::OWNER_PRESENT => match holder(socket) {
                    Some(Holder::Other(pid)) => return Err(OwnedElsewhere(pid).into()),
                    _ => std::thread::sleep(LET_GO_POLL),
                },
                // A jar that closed the connection unanswered, or whose socket
                // went as it was looked at, may be ending, its program's exit
                // collected, and one whose lock is free has gone: its lock says
                // which, at the top, while time is left. A refusal, or a socket
                // the ownership check refuses, is final.
                None if held(Some(socket)).is_none()
                    || ((closed_unanswered(&e) || socket.symlink_metadata().is_err())
                        && Instant::now() < until) =>
                {
                    std::thread::sleep(LET_GO_POLL);
                }
                _ => {
                    return Err(e.context(format!(
                        "end the program in the jar at {}; nothing was started",
                        socket.display()
                    )));
                }
            },
        }
    }
}

/// Whether `e` is a connection the jar closed without answering, as a jar
/// does once it is ending.
fn closed_unanswered(e: &anyhow::Error) -> bool {
    use std::io::ErrorKind;
    e.chain().any(|cause| {
        let kind = cause
            .downcast_ref::<std::io::Error>()
            .map(std::io::Error::kind)
            .or_else(
                || match cause.downcast_ref::<spyc_jar::proto::ReadError>() {
                    Some(spyc_jar::proto::ReadError::Io(e)) => Some(e.kind()),
                    _ => None,
                },
            );
        matches!(
            kind,
            Some(ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::BrokenPipe)
        )
    })
}

/// End the program of the jar `client` owns, and see the jar go, by
/// `until`.
fn end_through(mut client: Client, socket: &Path, until: Instant) -> anyhow::Result<()> {
    client.send(&Msg::Signal {
        signal: JarSignal::Kill as i32,
    })?;
    // From the newest byte: only the exit matters now.
    client.send(&Msg::Replay { from: u64::MAX })?;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        anyhow::ensure!(
            !left.is_zero(),
            "its program didn't end in its jar at {}; nothing was started",
            socket.display()
        );
        match client.recv(left)? {
            Some(Msg::Exited { .. }) => break,
            Some(Msg::Output { offset, bytes }) => {
                let _ = client.send(&Msg::Ack {
                    offset: offset + bytes.len() as u64,
                });
            }
            Some(_) | None => {}
        }
    }
    client.send(&Msg::AckExit)?;
    // The jar ends once its exit is collected.
    while held(Some(socket)).is_some() {
        anyhow::ensure!(
            Instant::now() < until,
            "its program ended, but its jar at {} still runs; nothing was started",
            socket.display()
        );
        std::thread::sleep(ENDING_POLL);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A jar that closes a restart's connection unanswered as it ends (its
    /// program's exit collected, its socket and lock not yet gone) is waited
    /// for on its lock, not taken for one that refused the restart (#1454).
    #[test]
    fn a_jar_ending_as_its_restart_connects_is_waited_for() {
        use std::os::unix::net::UnixListener;
        let dir = super::super::test_dir::TestDir::new("eh");
        let place = Place {
            binary: "/nonexistent".into(),
            dirs: vec![
                dir.path().join("spyc"),
                dir.path().join("spyc").join("jars"),
            ],
            tokens: dir.path().join("tokens"),
            hold: super::super::place::HOLD,
            repaint_hold: Duration::from_secs(2),
        };
        place.prepare().unwrap();
        let socket = place.socket("0123456789abcdef");
        tokens::save(&place, &socket, b"0123456789abcdef0123").unwrap();
        // The jar's lock, held as a running jar holds it.
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(spyc_jar::lock::path(&socket))
            .unwrap();
        // Held as the jar holds it. A look from this same process sees a
        // `flock` on macOS; on Linux it sees no lock this process takes, so
        // there the test shows only that a jar whose lock is free is gone.
        #[cfg(target_os = "linux")]
        rustix::fs::fcntl_lock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
        #[cfg(not(target_os = "linux"))]
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
        let listener = UnixListener::bind(&socket).unwrap();
        let jar = std::thread::spawn(move || {
            // The restart's connection is closed unanswered, then the jar is
            // gone: its listener, then its lock.
            let (conn, _) = listener.accept().unwrap();
            drop(conn);
            drop(listener);
            drop(lock);
        });
        let ended = end_held(&place, &socket, None);
        // A restart that never connected leaves the jar waiting to accept:
        // this connection lets it go on.
        let _ = std::os::unix::net::UnixStream::connect(&socket);
        jar.join().unwrap();
        assert!(ended.is_ok(), "{ended:?}");
    }

    /// A jar at `socket` with no lock file, so a look finds it running for
    /// as long as it listens. `answer` replies to each `hello` by its role
    /// (`None` for a look that sends nothing), and says whether the jar has
    /// now gone: its socket removed, its listener closed. Stopped by the flag
    /// it returns and a connection.
    fn listening_jar(
        socket: &Path,
        mut answer: impl FnMut(Option<Role>, &mut std::os::unix::net::UnixStream) -> bool
        + Send
        + 'static,
    ) -> (
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        std::thread::JoinHandle<()>,
    ) {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stopping = std::sync::Arc::clone(&stop);
        let at = socket.to_path_buf();
        let thread = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if stopping.load(SeqCst) {
                    break;
                }
                let Ok(mut conn) = conn else { continue };
                let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
                let role = match spyc_jar::proto::read_msg(&mut conn) {
                    Ok(Some(Msg::Hello { role, .. })) => Some(role),
                    _ => None,
                };
                if answer(role, &mut conn) {
                    let _ = std::fs::remove_file(&at);
                    break;
                }
            }
        });
        (stop, thread)
    }

    /// A place for a tab's jar in `dir`, with this spyc's token for its socket.
    fn place_with_token(dir: &Path) -> (Place, std::path::PathBuf) {
        let place = Place {
            binary: "/nonexistent".into(),
            dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
            tokens: dir.join("tokens"),
            hold: super::super::place::HOLD,
            repaint_hold: Duration::from_secs(2),
        };
        place.prepare().unwrap();
        let socket = place.socket("0123456789abcdef");
        tokens::save(&place, &socket, b"0123456789abcdef0123").unwrap();
        (place, socket)
    }

    /// A restart its jar refuses for good (the token isn't the jar's) fails
    /// at once with the jar's reason: only a connection closed unanswered,
    /// as by a jar ending, is asked again (#1454).
    #[test]
    fn a_restart_its_jar_refuses_fails_at_once_with_the_jars_reason() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let dir = super::super::test_dir::TestDir::new("rf");
        let (place, socket) = place_with_token(dir.path());
        let refusals = std::sync::Arc::new(AtomicUsize::new(0));
        let counted = std::sync::Arc::clone(&refusals);
        let (stop, jar) = listening_jar(&socket, move |role, conn| {
            if role.is_none() {
                return false;
            }
            let refused = Msg::Refused {
                reason: reason::WRONG_TOKEN,
                why: "not this jar's token".into(),
            };
            let _ = spyc_jar::proto::write_msg(conn, &refused);
            counted.fetch_add(1, SeqCst);
            false
        });
        let ended = end_held(&place, &socket, None);
        stop.store(true, SeqCst);
        let _ = std::os::unix::net::UnixStream::connect(&socket);
        jar.join().unwrap();
        let e = ended.expect_err("a restart its jar refused started nothing");
        assert!(format!("{e:#}").contains("not this jar's token"), "{e:#}");
        assert_eq!(
            refusals.load(SeqCst),
            1,
            "asked again after a refusal: {e:#}"
        );
    }

    /// A start whose last jar says its program has ended waits for that jar
    /// to go, on the jar's word, however long past the 2 s a jar usually
    /// takes; it isn't refused as one whose program still runs (#1454).
    #[test]
    fn a_start_waits_for_a_last_jar_that_says_its_program_has_ended() {
        let dir = super::super::test_dir::TestDir::new("sw");
        let (place, socket) = place_with_token(dir.path());
        let mut described: Option<Instant> = None;
        let (stop, jar) = listening_jar(&socket, move |role, conn| {
            // Gone once it has said so and outlasted the usual wait.
            if described.is_some_and(|at| at.elapsed() > super::super::ENDING_WAIT * 5 / 4) {
                return true;
            }
            if role != Some(Role::Lookup) {
                return false;
            }
            let welcome = Msg::Welcome {
                version: spyc_jar::proto::VERSION,
                child_pid: 0,
                head: 0,
                base: 0,
                rows: 24,
                cols: 80,
            };
            if spyc_jar::proto::write_msg(conn, &welcome).is_ok()
                && matches!(spyc_jar::proto::read_msg(conn), Ok(Some(Msg::Describe)))
            {
                let fields = vec![("exit".to_string(), "0".to_string())];
                let _ = spyc_jar::proto::write_msg(conn, &Msg::Description { fields });
                described.get_or_insert_with(Instant::now);
            }
            false
        });
        let spec = super::super::Spec {
            place,
            name: "0123456789abcdef".into(),
            adopt: None,
            retake: false,
            exit_linger: None,
            watch: None,
            replay_from: None,
        };
        let started =
            super::super::spawn(&spec, "true", &["true".into()], dir.path(), (24, 80), &[]);
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = std::os::unix::net::UnixStream::connect(&socket);
        jar.join().unwrap();
        // Its last jar gone, the start goes on to the jar this place names,
        // which doesn't exist.
        let Err(e) = started else {
            panic!("a jar started at /nonexistent");
        };
        assert!(
            e.downcast_ref::<super::super::NoUsableJar>().is_some(),
            "refused while its last jar ended: {e:#}"
        );
    }

    /// A start whose last jar is still there and never answers can't tell
    /// whether its program still runs, and says so; it doesn't start it (#1454).
    #[test]
    fn a_start_whose_last_jar_never_answers_says_it_cant_tell() {
        let dir = super::super::test_dir::TestDir::new("sn");
        let (place, socket) = place_with_token(dir.path());
        let (stop, jar) = listening_jar(&socket, |_, _| false);
        let spec = super::super::Spec {
            place,
            name: "0123456789abcdef".into(),
            adopt: None,
            retake: false,
            exit_linger: None,
            watch: None,
            replay_from: None,
        };
        let started =
            super::super::spawn(&spec, "true", &["true".into()], dir.path(), (24, 80), &[]);
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = std::os::unix::net::UnixStream::connect(&socket);
        jar.join().unwrap();
        let Err(e) = started else {
            panic!("started beside a jar that may still run");
        };
        assert!(format!("{e:#}").contains("can't tell whether"), "{e:#}");
    }

    /// A jar the spyc this session came from still holds is waited for, however
    /// long it holds it: that spyc lets go once this one runs, or the jar drops
    /// it at the jar's deadline. No time concludes it holds the jar for good.
    #[test]
    fn a_jar_the_handing_over_spyc_holds_is_waited_for_never_given_up_on() {
        let long = LET_GO_RESTORING * 10;
        for verdict in [true, false] {
            assert_eq!(
                let_go_verdict(Some(&Holder::Predecessor(4242)), long, verdict),
                None
            );
        }
        assert_eq!(
            let_go_verdict(Some(&Holder::Other(Some(4242))), Duration::ZERO, true),
            Some(LetGo::Answered),
            "another spyc's jar is answered at once"
        );
    }

    /// A restore concludes another tab of this spyc holds its jar only from
    /// the jar still naming this spyc past its deadline: silence concludes
    /// nothing, however long, and a retake never concludes it.
    #[test]
    fn only_the_jars_answer_past_its_deadline_says_another_tab_holds_it() {
        let past = LET_GO_RESTORING + Duration::from_secs(1);
        assert_eq!(
            let_go_verdict(Some(&Holder::This), past, true),
            Some(LetGo::StillThis)
        );
        assert_eq!(
            let_go_verdict(Some(&Holder::This), Duration::ZERO, true),
            None
        );
        assert_eq!(let_go_verdict(Some(&Holder::This), past, false), None);
        assert_eq!(let_go_verdict(None, past, true), Some(LetGo::Unanswered));
        assert_eq!(
            let_go_verdict(Some(&Holder::Nobody), past, true),
            Some(LetGo::Answered)
        );
        assert_eq!(
            let_go_verdict(Some(&Holder::Other(Some(7))), past, true),
            Some(LetGo::Answered)
        );
    }

    /// A jar that said "this spyc", then was silent past its deadline
    /// (stopped, starved, parked), and on waking still names the old
    /// connection whose end it hasn't read yet, isn't taken to hold another
    /// tab of this spyc: the silence isn't the jar's answer. When it then
    /// says "no owner", the tab is asked for again and taken back.
    #[test]
    fn a_jars_first_answer_after_a_silence_is_judged_on_its_own() {
        let t0 = Instant::now();
        let woke = t0 + LET_GO_RESTORING + Duration::from_secs(1);
        let since = this_since_after(None, Heard::This, t0);
        let since = this_since_after(since, Heard::Nothing, woke);
        let since = this_since_after(since, Heard::This, woke).expect("it said this spyc");
        assert_ne!(
            let_go_verdict(Some(&Holder::This), woke - since, true),
            Some(LetGo::StillThis),
            "a silence counted toward the jar's deadline"
        );
        assert_eq!(
            let_go_verdict(Some(&Holder::Nobody), woke - since, true),
            Some(LetGo::Answered),
            "\"no owner\" sends the retake back to the jar"
        );
        assert_eq!(this_since_after(Some(since), Heard::Other, woke), None);
    }
}
