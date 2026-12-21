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
//! A spyc a `^d` or a `:detach` started in a session's own jar, and one an
//! `:attach` gives a session to, is told which spyc it took the session from
//! (`took_over_from`), by its pid and instance (owner ruling 88). That spyc
//! lets its jars go as it hands the session over, and a jar says so only
//! once it has seen the connection close, so a jar that still names it is
//! waited for in the same way: on the jar's own word that it has gone, never
//! taken for another spyc's (#1549). A spyc with its pid and another
//! instance is another spyc.
//!
//! A restart of a tab whose jar runs ends the program there first: that is
//! `end_held`'s.

use std::path::Path;
use std::time::{Duration, Instant};

use portable_pty::PtySize;
use spyc_jar::client::{Client, Refusal, UnknownKind};
use spyc_jar::proto::{Msg, Role, reason};

use super::confirmed::confirmed;
use super::link::{self, Watch};
use super::owner_word::{self, Instance, Read, Spyc};
use super::place::{SocketState, socket_state};
use super::{
    ADOPT_WAIT, Adoption, JarProcess, Jarred, Place, ReplayGate, Resume, Spec, choose, connect,
    offsets, snapshots, tokens,
};

/// How often a wait for a jar to let a connection of this spyc's go asks it.
pub(super) const LET_GO_POLL: Duration = Duration::from_millis(100);

/// How long a restored tab waits for its jar to let go of a connection of
/// this spyc's, as one an `:upgrade`'s `exec` closed: past the jar's
/// deadline for an owner it hears nothing from.
const LET_GO_RESTORING: Duration =
    spyc_jar::limits::OWNER_DEADLINE.saturating_add(Duration::from_secs(1));

/// A take-back that found no jar where its record says. `ended` when a fact
/// shows the jar ended: the process its record names doesn't run, or its
/// lock file is there and nothing holds it. Otherwise nothing there says
/// whether it runs: its socket and lock file are gone, as a logout's cleanup
/// leaves a jar that runs on (R4-1).
#[derive(Debug)]
pub struct NoJarToTake {
    pub socket: std::path::PathBuf,
    pub ended: bool,
}

impl NoJarToTake {
    /// What a take-back of the jar at `socket`, whose record names
    /// `process`, found once [`super::held`] found no jar there.
    pub(super) fn found(socket: &Path, process: Option<JarProcess>) -> Self {
        Self {
            socket: socket.to_path_buf(),
            ended: process.is_some() || lock_is_free(socket),
        }
    }

    /// What a capture's or task's take-back says, of `whose` jar (`this
    /// task's`): one with no fact that its jar ended says its program may
    /// still run, as it may.
    pub fn said_of(&self, whose: &str) -> String {
        if self.ended {
            return format!("{whose} jar has gone, and its program with it");
        }
        format!(
            "{whose} jar can't be found or reached at {}, and nothing there says it ended: its \
             socket and lock file are gone, as a logout's cleanup leaves a jar that runs on, so \
             its program may still run there; nothing was started",
            self.socket.display()
        )
    }
}

/// A tab's take-back, as its `[jar lost]` stand-in says it: the label a
/// restart's refusal reads (#1792), so one with no fact that its jar ended
/// says its jar is lost to spyc and its program's end unseen.
impl std::fmt::Display for NoJarToTake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.ended {
            return f.write_str("this tab's jar has gone, and its program with it");
        }
        write!(
            f,
            "this tab's jar is lost: it can't be found or reached at {}, and nothing there \
             says whether it ended, so its program's end wasn't seen; nothing was started",
            self.socket.display()
        )
    }
}

impl std::error::Error for NoJarToTake {}

/// Whether the jar at `socket` has ended, as its lock says: the lock file is
/// there and nothing holds it. A sweep leaves both while a saved session
/// names the socket (SPYC-TRAP `jar-sweep-keeps-the-fact`).
fn lock_is_free(socket: &Path) -> bool {
    spyc_jar::lock::state(socket) == spyc_jar::lock::LockState::Free
}

/// Whether a take-back of the jar at `socket` that failed with `e` found the
/// jar ended, by a fact: as [`NoJarToTake`] read it, or for one that failed
/// otherwise, by the jar's lock now.
pub fn take_back_found_ended(e: &anyhow::Error, socket: &Path) -> bool {
    e.downcast_ref::<NoJarToTake>()
        .map_or_else(|| lock_is_free(socket), |n| n.ended)
}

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

/// The spycs this one took a session from, each by its pid and its instance
/// (owner ruling 88): by a `^d`'s handover or a `:detach`, at the start, and
/// by each `:attach`.
static TOOK_OVER_FROM: std::sync::Mutex<Vec<(u32, Instance)>> = std::sync::Mutex::new(Vec::new());

/// Say this spyc took a session from the spyc `pid` whose instance is
/// `instance`, whose jars it waits for as that spyc lets them go. With no
/// instance, as from a spyc of a build before owner ruling 88, any spyc with
/// that pid on this host is that one.
pub fn took_over_from(pid: u32, instance: Option<u64>) {
    let spyc = (pid, instance.map_or(Instance::Unnamed, Instance::Named));
    let mut from = TOOK_OVER_FROM
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !from.contains(&spyc) {
        from.push(spyc);
    }
}

/// Whether this spyc took a session from the spyc on this host with pid
/// `pid` and instance `instance`: one it recorded with that pid and that
/// instance, or with either naming none.
fn took_over_from_spyc(pid: u32, instance: Instance) -> bool {
    TOOK_OVER_FROM
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|&(p, i)| p == pid && may_be(i, instance))
}

/// Whether a spyc named with instance `a` may be the one named with `b`,
/// both by one pid on one host: the same instance, or either names none
/// (owner ruling 88). An unreadable one is no spyc's.
const fn may_be(a: Instance, b: Instance) -> bool {
    match (a, b) {
        (Instance::Unreadable, _) | (_, Instance::Unreadable) => false,
        (Instance::Unnamed, _) | (_, Instance::Unnamed) => true,
        (Instance::Named(a), Instance::Named(b)) => a == b,
    }
}

/// The variable a `^d`'s or a `:detach`'s handover sets for the spyc it
/// starts in a session's own jar: `PID#INSTANCE`, the handing spyc's pid in
/// decimal and its instance in hex. Not an argument: an older spyc installed
/// exits on an argument it doesn't know, and ignores a variable. A program
/// that spyc starts inherits it, so it is honoured only with
/// `--handed-over-by` naming the same pid ([`took_over_at_start`]), which
/// no shell passes and an `:upgrade` in place strips, and it is kept from
/// every tab's program ([`passed_on`]).
pub const HANDED_OVER_INSTANCE: &str = "SPYC_HANDED_OVER_INSTANCE";

/// What [`HANDED_OVER_INSTANCE`] is set to for the spyc this one hands a
/// session to.
pub fn handing_over() -> String {
    format!("{}#{:016x}", std::process::id(), own_instance())
}

/// At this spyc's start: it took its session from the spyc `by`, when
/// `--handed-over-by` names one, with the instance [`HANDED_OVER_INSTANCE`]
/// (`value`) names, when that names the same pid. Without the flag the
/// variable names no spyc this one took anything from.
pub fn took_over_at_start(by: Option<u32>, value: Option<&std::ffi::OsStr>) {
    let Some(by) = by else {
        return;
    };
    let named = value
        .and_then(std::ffi::OsStr::to_str)
        .map(owner_word::named);
    let instance = match named {
        Some((Some(pid), Instance::Named(instance))) if pid == by => Some(instance),
        _ => None,
    };
    took_over_from(by, instance);
}

/// Whether a jar whose owner names itself `PID#INSTANCE` (`named`) on this
/// host is taken for the jar of a spyc this one took a session from.
#[cfg(test)]
pub fn taken_for_a_predecessors(named: &str) -> bool {
    let word = format!("{named}@{}", own_host());
    matches!(holder_by(Some(&word), None), Holder::Predecessor(_))
}

/// Whether a program spyc starts in a tab is given the variable `key` of
/// spyc's own environment: never [`HANDED_OVER_INSTANCE`], which names
/// the spyc that handed this one its session, nor a debug knob.
pub fn passed_on(key: &std::ffi::OsStr) -> bool {
    key != HANDED_OVER_INSTANCE && spyc_jar::knobs::passed_on(key)
}

/// Who owns a jar, as the jar says.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Holder {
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

/// The jar's key for which spyc owns it, in that spyc's own word (#2182).
pub(super) const OWNER_SPYC: &str = "owner_spyc";

/// This spyc as it names itself to each jar it takes (`owner_spyc`):
/// `PID#INSTANCE@HOST` ([`super::owner_word`]), its instance
/// [`own_instance`]. Over an ssh forward the jar's peer is sshd, so the pid
/// the jar gives for its owner names no spyc; and two spycs with one pid on
/// one host are two owners by their instance (owner ruling 77). The pid and
/// the instance stay across an `:upgrade` in place, an `exec`, as a jar's
/// lease on a connection that `exec` closed does until the jar sees it gone.
pub(super) fn own_spyc() -> &'static str {
    static OWN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    OWN.get_or_init(|| me().word())
}

/// This spyc, as its word names it.
fn me() -> Spyc<'static> {
    Spyc {
        pid: std::process::id(),
        instance: own_instance(),
        host: own_host(),
    }
}

/// This spyc's instance: the instance of the session jar it runs in, which
/// it reads as it links to that jar ([`in_own_jar`]) and which an
/// `:upgrade` in place, an `exec` in that same jar, reads again; else, for a
/// plain spyc, whose `:upgrade` is a `^d`'s handover to another process,
/// one drawn at random for this process.
fn own_instance() -> u64 {
    *OWN_INSTANCE.get_or_init(|| {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u32(std::process::id());
        h.finish()
    })
}

static OWN_INSTANCE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();

/// This spyc runs in the session jar whose instance is `instance`, as that
/// jar describes itself (`instance`, in hex): spyc's own from here.
pub(super) fn in_own_jar(instance: &str) {
    match u64::from_str_radix(instance, 16) {
        Ok(read) if OWN_INSTANCE.set(read).is_ok() || OWN_INSTANCE.get() == Some(&read) => {}
        Ok(read) => crate::spyc_debug!(
            "own jar: its instance {read:016x} came after this spyc named itself by another"
        ),
        Err(e) => crate::spyc_debug!("own jar: its instance {instance:?} isn't hex: {e}"),
    }
}

/// This host's name as this spyc first read it, the host of its word: a
/// rename after it (macOS renames a host with no `HostName` set when it
/// joins another network) never makes that word another host's.
fn own_host() -> &'static str {
    static HOST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HOST.get_or_init(host_name)
}

/// This machine's name, as `uname` gives it.
fn host_name() -> String {
    #[cfg(test)]
    if let Some(renamed) = RENAMED.with(|r| r.borrow().clone()) {
        return renamed;
    }
    rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .trim()
        .to_owned()
}

#[cfg(test)]
thread_local! {
    /// The host's name a test gives this thread, as after a rename: macOS
    /// renames a host with no `HostName` set when it joins another network.
    pub(super) static RENAMED: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

/// Who owns the jar at `socket`; `None` when it doesn't answer.
pub(super) fn holder(socket: &Path) -> Option<Holder> {
    match super::place::describe(socket) {
        Ok(fields) => Some(holder_in(&fields)),
        Err(e) => spyc_jar::client::met_in(&e).map(Holder::Met),
    }
}

/// Who owns a jar that describes itself as `fields`.
fn holder_in(fields: &[(String, String)]) -> Holder {
    let field = |key: &str| {
        fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    if !field("owner").is_some_and(|o| o.starts_with("connected")) {
        return Holder::Nobody;
    }
    // A jar from before #2182 keeps `owner_spyc` once its owner has gone,
    // so only a jar that describes itself by #2182's keys is taken at it.
    let forgets = SINCE_OWNER_SPYC.iter().all(|key| field(key).is_some());
    holder_by(
        field(OWNER_SPYC).filter(|s| forgets && !s.is_empty()),
        field("owner_pid").and_then(|p| p.parse::<u32>().ok()),
    )
}

/// The keys a jar describes itself by since it forgets `owner_spyc` with
/// its owner (#2182).
const SINCE_OWNER_SPYC: [&str; 4] = [
    "program_cwd",
    "foreground_pid",
    "foreground_command",
    "foreground_cwd",
];

/// Who owns a jar whose owner is connected: by that owner's own word,
/// `owner_spyc`, when it gave one (#2182), else by the pid the jar gives
/// for it. A spyc on another host is never this one, nor one this spyc took
/// a session from; nor is one with this pid on this host but another
/// instance this one (owner ruling 77), nor one with the pid of a spyc this
/// one took a session from but another instance that one (owner ruling 88).
fn holder_by(owner_spyc: Option<&str>, owner_pid: Option<u32>) -> Holder {
    let (pid, instance) = match owner_spyc.map(|word| owner_word::read(word, me())) {
        Some(Read::Me) => return Holder::This,
        Some(Read::Elsewhere) => return Holder::Other(None),
        Some(Read::Another(Some(p), _)) if p == std::process::id() => {
            return Holder::Other(Some(p));
        }
        Some(Read::Another(pid, instance)) => (pid, instance),
        None => (owner_pid, Instance::Unnamed),
    };
    match pid {
        None => Holder::Unnamed,
        Some(p) if p == std::process::id() => Holder::This,
        Some(p) if took_over_from_spyc(p, instance) => Holder::Predecessor(p),
        Some(p) => Holder::Other(Some(p)),
    }
}

/// What a jar says of its owner to a judge of a saved session (#2037).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owned {
    /// Another live process, by the pid the jar gives: neither this spyc
    /// nor one it took a session from.
    ByAnother(Option<u32>),
    /// No other: no owner, this spyc, a spyc it took a session from, a
    /// passing connection, or a jar whose lock says it is gone.
    NotByAnother,
    /// A jar that may be live and didn't answer in time: nothing is
    /// concluded of it, never that no one owns it.
    Unanswered,
}

/// How long a judge of a saved session, off spyc's loop, asks its jars again
/// while one that may be live doesn't answer (#2225): past the longest a live
/// jar is silent, parked for an upgrade, so one starved under load answers
/// within it. Running out concludes nothing: what still hasn't answered is
/// left alone, and the restore says so.
pub const ASK_AGAIN_FOR: Duration = Duration::from_secs(20);
/// How often that judge asks them again.
pub const ASK_AGAIN_EVERY: Duration = Duration::from_millis(500);

/// Whether the jar at `socket`, which didn't answer, may answer if asked
/// again (#2245): its lock is held, so a jar lives there however slow, or
/// something takes a connection there or can't be told not to. A socket
/// that isn't there, or refuses at once with no lock held, has no slow
/// answer to wait for. It is reached only through the ownership check
/// ([`super::place::reach`]). That decides only whether to ask again:
/// whether its jar is gone still can't be told (`jar-gone-on-evidence`), so
/// it stays unanswered.
pub fn may_answer_later(socket: &Path) -> bool {
    use super::place::{Reach, reach};
    if spyc_jar::lock::state(socket) == spyc_jar::lock::LockState::Held {
        return true;
    }
    if matches!(socket.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return false;
    }
    !matches!(reach(socket), Reach::Refused)
}

/// What the jar at `socket` says of its owner ([`Owned`]).
pub fn owned(socket: &Path) -> Owned {
    match holder(socket) {
        Some(Holder::Other(pid)) => Owned::ByAnother(pid),
        Some(_) => Owned::NotByAnother,
        None => match socket_state(socket) {
            SocketState::Stale | SocketState::Missing => Owned::NotByAnother,
            SocketState::Live | SocketState::Unknown => Owned::Unanswered,
        },
    }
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
    // Its owner now, this spyc marks the jar as a start does, in place of a
    // mark a starter that crashed left, until its own save lists the jar
    // (#1793). A take that fails lets the jar go, and the mark with it.
    let marked = super::start_mark::mark(place, socket);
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
        Ok(jarred) => {
            marked.keep();
            Try::Taken(Box::new(jarred.or_process(*known)))
        }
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
            // A test holds a take-back here, between two tries, its jar unmarked.
            crate::pause::at("take-back-between-tries");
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
            Try::NoToken => return Ok(Some(no_token(socket, spec, size))),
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

/// A detached tab whose jar this spyc has no token for, as the start `spec`
/// asks for it: its screen says whether a kill went to its program.
fn no_token(socket: &Path, spec: &Spec, size: (u16, u16)) -> Jarred {
    let told = spec.watch.as_ref().is_some_and(Watch::told);
    link::detached(socket, &no_token_told(socket, told), size)
}

/// [`no_token`]'s screen; `told` once a kill went to the program, its end
/// unseen.
pub(super) fn no_token_told(socket: &Path, told: bool) -> String {
    format!(
        "{}, but this spyc has no token for that jar, so it can't take it back or end it. \
         Nothing was started here, and ^a R won't start it beside it.\n`spyc --jars` lists the \
         jar and its pid; ^a x closes this tab.",
        held_says(socket, told)
    )
}

/// What a tab says of its program in the jar at `socket`, which still holds
/// it: once a kill has gone to it (`told`), never that it still runs, but
/// what is known, that the kill went, its end wasn't seen, and the jar is
/// held (#1792).
pub fn held_says(socket: &Path, told: bool) -> String {
    if told {
        format!(
            "This tab's program was told to end in its jar at {}, and its end wasn't seen; the \
             jar is held",
            socket.display()
        )
    } else {
        format!(
            "This tab's program still runs in its jar at {}",
            socket.display()
        )
    }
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
/// `wait`, read as a take-back reads it ([`holder_in`]); `None` when the
/// jar names this spyc, no one, an owner it gives no pid for, or doesn't
/// answer in time.
pub fn owned_elsewhere_now(socket: &Path, wait: Duration) -> Option<OtherSpyc> {
    let fields = spyc_jar::client::describe_within(socket, wait).ok()?;
    match holder_in(&fields) {
        Holder::Other(pid) => Some(OtherSpyc(pid)),
        Holder::Predecessor(pid) => Some(OtherSpyc(Some(pid))),
        Holder::This | Holder::Unnamed | Holder::Nobody | Holder::Met(_) => None,
    }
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
