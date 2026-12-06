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
//! A spyc a `^d` started in the session's own jar, and one an `:attach` gives
//! a session to, is told which spyc it took the session from
//! (`took_over_from`). That spyc lets its jars go as it hands the session
//! over, and a jar says so only once it has seen the connection close, so a
//! jar that still names it is waited for in the same way: on the jar's own
//! word that it has gone, never taken for another spyc's (#1549).
//!
//! A restart of a tab whose jar runs ends the program through the jar, and
//! sees the jar go, before anything starts. A jar another spyc owns is never
//! ended from here, and no restart that refuses sends the program anything:
//! a live tab's own connection, which the restart is handed ([`OwnLink`]),
//! carries the kill only once every check that can refuse has passed.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use portable_pty::{ExitStatus, PtySize};
use spyc_jar::client::{Client, Refusal, UnknownKind};
use spyc_jar::proto::{JarSignal, Msg, Role, reason};

use super::confirmed::confirmed;
use super::link::{self, Link, Lost, Watch};
use super::place::{SocketState, socket_state};
use super::{
    ADOPT_WAIT, Adoption, END_HELD_WAIT, ENDING_POLL, JarProcess, Jarred, Place, REBIND_WAIT,
    ReplayGate, Resume, Spec, choose, connect, held, offsets, snapshots, tokens,
};

/// How often a wait for a jar to let a connection of this spyc's go asks it.
pub(super) const LET_GO_POLL: Duration = Duration::from_millis(100);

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

/// The spycs this one took a session from: by a `^d`'s handover, at the
/// start, and by each `:attach`.
static TOOK_OVER_FROM: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// Say this spyc took a session from the spyc `pid`, whose jars it waits
/// for as that spyc lets them go.
pub fn took_over_from(pid: u32) {
    let mut from = TOOK_OVER_FROM
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !from.contains(&pid) {
        from.push(pid);
    }
}

/// Whether this spyc took a session from the spyc `pid`.
fn took_over_from_pid(pid: u32) -> bool {
    TOOK_OVER_FROM
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&pid)
}

/// Who owns a jar, as the jar says.
#[derive(Debug, PartialEq, Eq)]
enum Holder {
    /// A connection of this process: a tab's own, on its way out.
    This,
    /// A spyc this one took a session from (`took_over_from`), which lets its
    /// jars go as it hands the session over.
    Predecessor(u32),
    /// Another spyc, by the pid the jar gives.
    Other(Option<u32>),
    /// A connection the jar names no pid for: it says so for a moment as an
    /// owner it took leaves, so it is asked again, never taken for another
    /// spyc's.
    Unnamed,
    Nobody,
    /// The lookup met a critical kind spyc doesn't know, and the client rule
    /// closed it (SPYC-TRAP `jar-client-rule`): the jar isn't asked again.
    Met(UnknownKind),
}

/// Who owns the jar at `socket`; `None` when it doesn't answer.
fn holder(socket: &Path) -> Option<Holder> {
    let fields = match super::place::describe(socket) {
        Ok(fields) => fields,
        Err(e) => return spyc_jar::client::met_in(&e).map(Holder::Met),
    };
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
        p if took_over_from_pid(p) => Holder::Predecessor(p),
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
    /// A lookup met a critical kind spyc doesn't know: the take-back is
    /// over, and the jar isn't asked again.
    Met(UnknownKind),
}

/// Wait for the jar at `socket` to let go of a connection of this spyc's,
/// `since` the jar first said this spyc held it. Only a restore (`verdict`)
/// concludes anything: from the jar's own answer, never from silence. A
/// lookup that meets a critical kind spyc doesn't know ends it at once.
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
        Some(Holder::Met(met)) => Some(LetGo::Met(*met)),
        Some(_) => Some(LetGo::Answered),
        None => Some(LetGo::Unanswered),
    }
}

/// One try at the jar at `socket`, as its owner.
enum Try {
    Taken(Box<Jarred>),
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
    /// The client rule closed the connection on a critical kind spyc doesn't
    /// know: the take-back is over, and isn't tried again on its own.
    Met(UnknownKind),
}

/// One ask of the jar at `socket` to be taken, from `from` when given;
/// `known`, the jar as a process, is read from the owner connection's peer
/// if not known yet.
fn try_once(
    place: &Place,
    socket: &Path,
    size: (u16, u16),
    from: Option<u64>,
    known: &mut Option<JarProcess>,
) -> Try {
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
                None => silent_or_met(&e),
            };
        }
    };
    // The jar's pid from the connection itself: a lookup could go unanswered
    // under load, and would hold the adoption's replay back meanwhile.
    if known.is_none() {
        *known = client
            .peer_pid()
            .ok()
            .filter(|pid| *pid != 0)
            .and_then(super::process_of);
    }
    match take(client, welcome, place, socket, size, from) {
        Ok(jarred) => Try::Taken(Box::new(jarred.or_process(*known))),
        Err(e) => silent_or_met(&e),
    }
}

/// A try that got no welcome in time or lost its connection, asked again;
/// or one the client rule closed (SPYC-TRAP `jar-client-rule`), which isn't.
fn silent_or_met(e: &anyhow::Error) -> Try {
    spyc_jar::client::met_in(e).map_or_else(|| Try::Silent(format!("{e:#}")), Try::Met)
}

/// Take back the running jar at `socket` for `spec`'s tab: its program,
/// untouched, or a detached stand-in saying why it can't be. `None` once
/// the jar has gone: a restore then starts the program afresh, a retake ends
/// the tab.
pub(super) fn back(spec: &Spec, socket: &Path, size: (u16, u16)) -> anyhow::Result<Option<Jarred>> {
    let back = back_or_left(spec, socket, size)?;
    Ok(back.map(|jarred| jarred.or_process(spec.adopt_process)))
}

/// [`back`], each stand-in it leaves naming no process.
fn back_or_left(spec: &Spec, socket: &Path, size: (u16, u16)) -> anyhow::Result<Option<Jarred>> {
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
    // The jar as a process: the saved one while it runs, else asked of it.
    let mut known = spec.adopt_process.and_then(confirmed);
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
            SocketState::Stale | SocketState::Missing => {
                return Ok(super::unreached(socket, spec.adopt_process)
                    .map(|jar| unreached_tab(socket, jar, size)));
            }
            SocketState::Unknown => {
                return Ok(Some(link::detached(socket, &cant_tell(socket), size)));
            }
            SocketState::Live => {}
        }
        match try_once(&spec.place, socket, size, spec.replay_from, &mut known) {
            Try::Taken(jarred) => return Ok(Some(*jarred)),
            Try::NoToken => return Ok(Some(link::detached(socket, &no_token(socket), size))),
            Try::Untrusted(why) => return Ok(Some(untrusted_tab(socket, &why, size))),
            Try::Refused(why) => return Ok(Some(refused_tab(socket, &why, size))),
            // One try, then no more on spyc's own: `^a R` is the person asking.
            Try::Met(met) => return Ok(Some(met_tab(socket, met, size))),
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
                        LetGo::Met(met) => return Ok(Some(met_tab(socket, met, size))),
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
                    if let LetGo::Met(met) = wait_let_go(socket, watch, Instant::now(), false) {
                        return Ok(Some(met_tab(socket, met, size)));
                    }
                    this_since = this_since_after(this_since, Heard::Other, Instant::now());
                }
                Some(Holder::Met(met)) => return Ok(Some(met_tab(socket, met, size))),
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

/// A detached tab whose jar at `socket` the ownership check refused.
fn untrusted_tab(socket: &Path, why: &str, size: (u16, u16)) -> Jarred {
    let why = format!(
        "This tab's jar at {} isn't trusted ({why}). Nothing was taken back or started \
         here.\n^a x closes this tab.",
        socket.display()
    );
    link::detached(socket, &why, size)
}

/// A detached tab whose jar at `socket` refused this spyc.
fn refused_tab(socket: &Path, why: &str, size: (u16, u16)) -> Jarred {
    let why = format!(
        "This tab's jar at {} refused this spyc ({why}). Its program runs on, and nothing was \
         started here.\n^a x closes this tab.",
        socket.display()
    );
    link::detached(socket, &why, size)
}

/// A detached tab whose jar at `socket` sent a critical kind spyc doesn't
/// know, so the client rule closed the connection (SPYC-TRAP
/// `jar-client-rule`): its program runs on in the jar, and nothing takes it
/// back on spyc's own.
fn met_tab(socket: &Path, met: UnknownKind, size: (u16, u16)) -> Jarred {
    link::detached(socket, &link::met_screen(met), size)
}

/// A detached tab whose jar `jar` runs but can't be reached at `socket`
/// (R4-1): nothing started, and `^a R` takes it back once it can be.
fn unreached_tab(socket: &Path, jar: JarProcess, size: (u16, u16)) -> Jarred {
    let why = format!(
        "This tab's jar still runs (pid {}), but can't be reached: its socket at {} and its \
         lock file are gone, as a logout and a login within a minute leave them. Its program \
         wasn't started again.\nThe jar puts them back when it next looks, within a minute; \
         ^a R takes the tab back once it can be reached. ^a x closes this tab.",
        jar.pid,
        socket.display()
    );
    Jarred {
        process: Some(jar),
        unreached: true,
        ..link::detached(socket, &why, size)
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
    // Asked once this spyc owns the jar: who turned the kitty flags on.
    let (kitty_owner, kitty_wake) = ask_kitty_owner(socket);
    Ok(Jarred {
        adoption: Some(Adoption {
            snapshot,
            kitty_owner,
            kitty_wake,
        }),
        ..jarred
    })
}

/// Ask the jar at `socket` which process group turned the kitty keyboard
/// flags on, on a thread of its own: a jar busy for seconds (parked in an
/// upgrade) holds nothing up, and its answer lands in the pane when it comes,
/// the pane woken for it once it has one (the [`super::KittyWake`]). A jar
/// that doesn't describe itself within its own bound, or a thread that can't
/// start, leaves the answer closed with nothing sent: no answer.
fn ask_kitty_owner(socket: &Path) -> (super::KittyOwnerAnswer, super::KittyWake) {
    let (tx, rx) = std::sync::mpsc::channel();
    let wake = super::KittyWake::default();
    let (socket, woken) = (socket.to_path_buf(), std::sync::Arc::clone(&wake));
    let _ = std::thread::Builder::new()
        .name("jar-kitty-owner".into())
        .spawn(move || {
            if let Ok(fields) = super::place::describe(&socket) {
                let _ = tx.send(super::kitty_owner::kitty_owner_of(&fields));
            }
            drop(tx);
            if let Some(wake) = woken.get() {
                wake();
            }
        });
    (rx, wake)
}

/// End the program the jar at `socket` holds, through the jar, and see the
/// jar go: what a restart of its tab does before it starts anything (C2).
/// A jar another spyc owns is never ended from here ([`OwnedElsewhere`]);
/// one this spyc can't end in time leaves the restart undone. `process`
/// is that jar as a process, when the tab's record names it: a jar that runs
/// but can't be reached leaves the restart undone too (R4-1), once its end,
/// if it is ending (its files go before its process does), has been waited
/// out. A jar whose
/// socket has gone is waited for until it binds it again (#1638). `own` is
/// the tab's own connection to the jar, which ends the program while it
/// stands, as no other connection can.
pub fn end_held(
    place: &Place,
    socket: &Path,
    process: Option<JarProcess>,
    own: Option<&OwnLink>,
    watch: Option<&Watch>,
) -> anyhow::Result<()> {
    let start = Instant::now();
    let mut until = start + END_HELD_WAIT;
    let mut said_rebind = false;
    let mut said_ending = false;
    // Each connection closed unanswered: what the jar's program does, nobody
    // has seen.
    let mut unanswered = false;
    if let Some(w) = watch {
        w.say("Ending its program in its jar first…");
    }
    loop {
        if held(Some(socket), process).is_none() {
            return Ok(());
        }
        if let Some(jar) = super::unreached(socket, process) {
            // A jar ending takes its socket and lock file away before its
            // process exits: that end is waited out, as any jar's is, within
            // the restart's wait. One that outlasts it can't be reached.
            anyhow::ensure!(
                Instant::now() < until,
                "its jar still runs (pid {}) but can't be reached at {}; nothing was started",
                jar.pid,
                socket.display()
            );
            if let Some(w) = watch.filter(|_| !said_ending) {
                w.say("Its jar runs without its socket and lock file: waiting for it to go…");
                said_ending = true;
            }
            std::thread::sleep(LET_GO_POLL);
            continue;
        }
        let left = until.saturating_duration_since(Instant::now());
        let own = own.filter(|o| o.exit().is_none());
        let token = match (own, tokens::load(place, socket)) {
            (Some(_), _) => None,
            (None, Some(token)) => Some(token),
            (None, None) => {
                // This spyc can't end it, but a jar already ending (its
                // program has ended) goes by itself: wait for that, not for
                // a token.
                if left.is_zero() {
                    return Err(NoToken(socket.to_path_buf()).into());
                }
                std::thread::sleep(LET_GO_POLL);
                continue;
            }
        };
        // Nothing answers at a jar's path until its next socket check puts
        // the socket back: the wait runs on from now, within `REBIND_WAIT`.
        if socket.symlink_metadata().is_err() {
            until = until
                .max(Instant::now() + END_HELD_WAIT)
                .min(start + REBIND_WAIT);
            anyhow::ensure!(
                Instant::now() < until,
                "its jar at {} still runs, but its socket has gone and the jar didn't put it \
                 back; nothing was started",
                socket.display()
            );
            if let Some(w) = watch.filter(|_| !said_rebind) {
                w.say("Its jar's socket has gone: waiting for the jar to put it back…");
                said_rebind = true;
            }
            std::thread::sleep(LET_GO_POLL);
            continue;
        }
        let left = until.saturating_duration_since(Instant::now());
        anyhow::ensure!(
            !left.is_zero(),
            "{} in its jar at {}, so nothing was started",
            if unanswered {
                "can't tell whether its program still runs: the jar closed each connection unanswered"
            } else {
                "its program still runs"
            },
            socket.display()
        );
        let Some(token) = token else {
            // SPYC-TRAP(restart-refuses-before-kill): every check that can
            // refuse the restart is behind it; only now does the kill go.
            if let Some(own) = own
                && own.end(socket, process, until)?
            {
                return Ok(());
            }
            continue;
        };
        if end_as_owner(socket, process, &token, (left, until), &mut unanswered)? {
            return Ok(());
        }
    }
}

/// `e`, from a restart's end of its tab's program, said as the client rule's
/// when it met a critical kind spyc doesn't know (SPYC-TRAP
/// `jar-client-rule`): one try, and nothing started, since nobody saw the
/// program end.
fn end_met(e: anyhow::Error) -> anyhow::Error {
    match spyc_jar::client::met_in(&e) {
        Some(met) => e.context(format!(
            "this tab's jar sent a message this spyc doesn't know (kind {}), so the restart let \
             go of it: its program may still run in the jar, and nothing was started",
            met.kind
        )),
        None => e,
    }
}

/// One try at ending the program in the jar at `socket` as its owner, with
/// this spyc's `token`, connecting within `left` and done by `until`:
/// whether it ended and the jar went. False to look again, `unanswered` set
/// when the jar closed the connection before answering.
fn end_as_owner(
    socket: &Path,
    process: Option<JarProcess>,
    token: &[u8],
    (left, until): (Duration, Instant),
    unanswered: &mut bool,
) -> anyhow::Result<bool> {
    match super::place::connect(socket, Role::Owner, left, token) {
        Ok((client, _)) => {
            if end_through(client, socket, process, until)? {
                return Ok(true);
            }
            // Closed before the exit came: the loop's head looks again, a
            // poll on, so a jar that drops each owner isn't asked in a spin.
            *unanswered = true;
            std::thread::sleep(LET_GO_POLL);
        }
        Err(e) => match e.downcast_ref::<Refusal>() {
            Some(r) if r.reason == reason::OWNER_PRESENT => match holder(socket) {
                Some(Holder::Other(pid)) => return Err(OwnedElsewhere(pid).into()),
                Some(Holder::Met(met)) => return Err(end_met(met.into())),
                _ => std::thread::sleep(LET_GO_POLL),
            },
            _ if spyc_jar::client::met_in(&e).is_some() => return Err(end_met(e)),
            // The jar went, or lost its socket, while this connected: the
            // loop's head tells which.
            _ if held(Some(socket), process).is_none() || socket.symlink_metadata().is_err() => {}
            // A jar that closed the connection unanswered may be ending,
            // its program's exit collected: the loop's head reads its lock
            // again while time is left. A refusal is final.
            None if closed_unanswered(&e) => {
                *unanswered = true;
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
    Ok(false)
}

/// Whether `e` is a connection the jar closed without answering, as a jar
/// does once it is ending.
fn closed_unanswered(e: &anyhow::Error) -> bool {
    use std::io::ErrorKind;
    e.chain().any(|cause| {
        let io =
            cause.downcast_ref::<std::io::Error>().or_else(|| {
                match cause.downcast_ref::<spyc_jar::proto::ReadError>() {
                    Some(spyc_jar::proto::ReadError::Io(e)) => Some(e),
                    _ => None,
                }
            });
        io.is_some_and(|e| {
            matches!(
                e.kind(),
                ErrorKind::UnexpectedEof
                    | ErrorKind::ConnectionReset
                    | ErrorKind::BrokenPipe
                    | ErrorKind::NotConnected
            ) || peer_closing(e)
        })
    })
}

/// Whether `e` is XNU's `EPROTOTYPE`, which it gives a send to a Unix
/// socket whose peer is closing.
#[cfg(target_os = "macos")]
fn peer_closing(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(rustix::io::Errno::PROTOTYPE.raw_os_error())
}

#[cfg(not(target_os = "macos"))]
const fn peer_closing(_: &std::io::Error) -> bool {
    false
}

/// End the program of the jar `client` owns, and see the jar go, by
/// `until`. False when the jar closed the connection before the program's
/// exit came: a jar whose exit the replaced tab acknowledged ends at once,
/// and can welcome this connection just before it does (#1695). The caller
/// looks at it again; nothing here concludes the program ended.
fn end_through(
    mut client: Client,
    socket: &Path,
    process: Option<JarProcess>,
    until: Instant,
) -> anyhow::Result<bool> {
    let asked = client
        .send(&Msg::Signal {
            signal: JarSignal::Kill as i32,
        })
        // From the newest byte: only the exit matters now.
        .and_then(|()| client.send(&Msg::Replay { from: u64::MAX }));
    if let Err(e) = asked {
        let e = anyhow::Error::from(e);
        if !closed_unanswered(&e) {
            return Err(e);
        }
        return Ok(false);
    }
    loop {
        let left = until.saturating_duration_since(Instant::now());
        anyhow::ensure!(
            !left.is_zero(),
            "its program didn't end in its jar at {}; nothing was started",
            socket.display()
        );
        match client.recv(left) {
            Ok(Some(Msg::Exited { .. })) => break,
            Ok(Some(Msg::Output { offset, bytes })) => {
                let _ = client.send(&Msg::Ack {
                    offset: offset + bytes.len() as u64,
                });
            }
            Ok(Some(_) | None) => {}
            Err(e) if closed_unanswered(&e) => return Ok(false),
            Err(e) => return Err(end_met(e)),
        }
    }
    // A jar already gone needs no ack: the wait below sees it went.
    let _ = client.send(&Msg::AckExit);
    see_jar_go(socket, process, until)?;
    Ok(true)
}

/// See the jar at `socket` go by `until`, its program's exit come: it ends
/// once its exit is collected.
fn see_jar_go(socket: &Path, process: Option<JarProcess>, until: Instant) -> anyhow::Result<()> {
    while held(Some(socket), process).is_some() {
        anyhow::ensure!(
            Instant::now() < until,
            "its program ended, but its jar at {} still runs; nothing was started",
            socket.display()
        );
        std::thread::sleep(ENDING_POLL);
    }
    Ok(())
}

/// A live tab's own connection to the jar its restart ends, handed to the
/// restart (#1792). The jar welcomes no other owner while it stands, so the
/// program is ended over it, and only once every check that can refuse the
/// restart has passed: a kill sent before them stays queued for a stopped
/// jar, which carries it out when it runs again, whatever the restart then
/// decided. Once handed over, the tab's pane signals nothing through it, and
/// dropped, it ends the connection as a crash would: a restart that refused
/// leaves the program running in its jar.
pub struct OwnLink {
    link: Arc<Link>,
    handed: bool,
}

impl OwnLink {
    /// The connection `signals` is, while no exit or loss has come over it.
    pub fn of(signals: &super::Signals) -> Option<Self> {
        let own = Self {
            link: Arc::clone(&signals.0),
            handed: false,
        };
        own.exit().is_none().then_some(own)
    }

    /// Hand it to the restart: the tab's pane signals nothing through it from
    /// now on.
    pub fn hand_over(&mut self) {
        self.link.handed.store(true, Ordering::Release);
        self.handed = true;
    }

    /// What came over it to end it: the program's exit, or the loss of the
    /// connection.
    fn exit(&self) -> Option<ExitStatus> {
        self.link
            .exit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// End the program over it, and see the jar go, by `until`. False when
    /// the connection ended before the program's exit came: the jar ended
    /// this spyc's lease, or went.
    fn end(
        &self,
        socket: &Path,
        process: Option<JarProcess>,
        until: Instant,
    ) -> anyhow::Result<bool> {
        if self.link.signal(JarSignal::Kill).is_err() {
            return Ok(false);
        }
        let left = until.saturating_duration_since(Instant::now());
        let exit = self
            .link
            .exited
            .wait_timeout_while(
                self.link
                    .exit
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
                left,
                |e| e.is_none(),
            )
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .clone();
        let Some(status) = exit else {
            anyhow::bail!(
                "its program didn't end in its jar at {}; nothing was started",
                socket.display()
            );
        };
        if Lost::ALL.iter().any(|l| status.signal() == Some(l.label())) {
            return Ok(false);
        }
        see_jar_go(socket, process, until)?;
        Ok(true)
    }
}

impl Drop for OwnLink {
    fn drop(&mut self) {
        if self.handed {
            self.link.out.abort();
        }
    }
}

impl super::Signals {
    /// Whether the tab's restart holds this connection ([`OwnLink`]).
    pub fn handed_over(&self) -> bool {
        self.0.handed.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A jar that names the kitty keyboard flags' owner gives the pane it;
    /// one too old to say, or with none on, names none, and the pane takes
    /// the group in front, as it always did.
    #[test]
    fn a_tab_taken_back_takes_the_kitty_owner_its_jar_names() {
        let fields = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect()
        };
        let owner =
            |pairs: &[(&str, &str)]| super::super::kitty_owner::kitty_owner_of(&fields(pairs));
        assert_eq!(
            owner(&[("owner", "connected"), ("kitty_owner", "4242")]),
            Some(4242)
        );
        assert_eq!(owner(&[("owner", "connected")]), None, "an old jar");
        assert_eq!(owner(&[("kitty_owner", "")]), None);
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

    /// R4-1, refuter round 3 (D2): a take-back learns its jar's pid from its
    /// owner connection's peer, never from a lookup it would wait on, which
    /// under load could leave the saved tab without it. Fails closed.
    #[test]
    fn a_take_back_asks_its_jar_no_lookup_for_its_pid() {
        let src = crate::guard_support::production_half(include_str!("take.rs"));
        let body = |name: &str| -> String {
            src.split(&format!("fn {name}("))
                .nth(1)
                .and_then(|b| b.split("\nfn ").next())
                .unwrap_or_else(|| panic!("premise: {name} is there"))
                .to_string()
        };
        for name in ["back_or_left", "try_once"] {
            let body = body(name);
            assert!(
                !body.contains("describe(") && !body.contains("process_at("),
                "{name} asks the jar a lookup: {body}"
            );
        }
        assert!(
            body("try_once").contains("peer_pid("),
            "the jar's pid comes from the owner connection's peer"
        );
    }
}
