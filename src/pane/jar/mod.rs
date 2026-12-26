//! A pane tab's program in a `spyc-jar` (#1099, `[pane] jars`): the jar holds
//! the program and its PTY, and outlives spyc. `PtyHost` drives it through
//! [`Jarred`]'s stand-ins for the PTY master and the child.
//!
//! - [`place`]: where the sockets, tokens and the binary are, and the sweep of
//!   sockets whose jars are gone.
//! - `tokens`: each jar's token, on its standard input and in a `0600` file.
//! - [`attach`]: `spyc attach`, a terminal attached to a session's own jar.
//! - `exit_watch`: the end of a jar that can't be reached, heard from the
//!   kernel (#1800).
//! - `link`: the connection, its reader thread and the `portable-pty` traits.
//! - [`listing`]: `spyc --jars`.
//! - `offsets`: the jar offset of what the pane has parsed.
//! - [`orphans`]: jars no spyc owns, found and discarded.
//! - `quit_ended`: a jar a restore finds as the quit before it ends it.
//! - `repaint`: the program made to draw its screen again after a gap.
//! - [`session`]: a session's own jar, the one spyc itself runs in.
//! - [`snapshots`]: when a pane's engine is snapshotted, and its storing.
//! - `spec`: a pane's jar, asked for.
//! - `start_token`: a start's token, in place before its jar runs and given
//!   back if it doesn't, one start of a jar at a time (#2512).
//! - [`store`]: the jar binaries every jar starts from.
//! - `take`: a running jar taken back, and a program ended in its jar before
//!   its tab starts again.
//! - `welcome`: why a new jar's start failed before it welcomed spyc.
//! - `whose`: whose a jar is, as it tells an agent's MCP proxy.
//!
//! With jars on, a tab's program runs in a jar or not at all: a jar that
//! can't be started, ends before it answers (one that doesn't speak this
//! spyc's wire version exits with 75 first) or doesn't answer while it holds
//! the program fails the tab, and nothing runs (SPYC-TRAP `jar-or-nothing`).
//! One with no usable `spyc-jar` fails with [`NoUsableJar`], and spyc offers
//! to run tabs without jars (`app::jarless`).
//! Every wait here blocks, so the loop never makes one: a tab's jar is
//! started or taken back on a worker (`app::pane_starts`).
//!
//! A restored tab whose jar still runs takes it back, its program untouched:
//! the pane starts from the jar's snapshot and the jar replays what the
//! program printed since. A jar that won't take it (another spyc owns it, or
//! this one has no token for it) leaves the tab `[detached]`, its screen
//! saying why, and nothing is started in its place. Every start whose record
//! names a jar asks [`held`] first: a program that jar may still hold is
//! taken back or ended there, never started beside it (SPYC-TRAP
//! `jar-never-twice`).

pub mod attach;
mod closing;
mod confirmed;
mod described;
mod end_held;
mod end_left;
mod ending;
mod exit_watch;
mod facts;
pub mod image;
mod kitty_owner;
mod link;
pub mod listing;
mod offsets;
pub mod orphans;
mod owner_word;
pub mod place;
mod ps_name;
mod quit_ended;
mod refused;
pub mod remote;
mod repaint;
mod said;
pub mod session;
pub mod shutdown;
pub mod snapshots;
mod spec;
mod stand_ins;
pub mod start_mark;
mod start_token;
pub mod store;
mod take;
mod tokens;
mod upgrade_answer;
mod watch;
mod welcome;
mod whose;

#[cfg(test)]
mod build_info_tests;
#[cfg(test)]
mod client_rule_tests;
#[cfg(test)]
mod connect_refusal_tests;
#[cfg(test)]
mod end_held_tests;
#[cfg(test)]
mod exit_tests;
#[cfg(test)]
pub mod fake;
#[cfg(test)]
mod fake_tests;
#[cfg(test)]
mod guard_tests;
#[cfg(test)]
mod half_frame_tests;
#[cfg(test)]
mod input_tests;
#[cfg(test)]
mod input_upgrade_tests;
#[cfg(test)]
mod last_jar_tests;
#[cfg(test)]
mod own_link_tests;
#[cfg(test)]
mod owner_tests;
#[cfg(test)]
mod place_end_tests;
#[cfg(test)]
mod record_tests;
#[cfg(test)]
mod refusal_tests;
#[cfg(test)]
mod repaint_tests;
#[cfg(test)]
mod reply_tests;
#[cfg(test)]
mod session_start_tests;
#[cfg(test)]
mod socket_path_tests;
#[cfg(test)]
mod start_tests;
#[cfg(test)]
mod start_token_tests;
#[cfg(test)]
mod store_tests;
#[cfg(test)]
pub mod test_dir;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod wait_guard_tests;
#[cfg(test)]
mod window_ahead_tests;

use std::io::Write;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use anyhow::Context;
use portable_pty::{Child, MasterPty, PtySize};
use spyc_jar::client::Client;
use spyc_jar::proto::{JarSignal, Msg, Snapshot};
use std::path::PathBuf;

pub use crate::state::sessions::JarProcess;
use attach::TAKEOVER_WAIT;
#[cfg(test)]
pub use end_held::AS_IT_GOES;
#[cfg(test)]
pub use end_held::STOPS_ONCE_TOLD;
pub use end_held::{GoneFirst, GoneUnseen, OwnLink, ToldToEnd, end_held, wait_to_go};
pub use end_left::LeftJar;
pub use exit_watch::ExitWatch;
pub use facts::JarFacts;
pub use kitty_owner::{KittyOwnerAnswer, KittyWake, SuspendedAnswer};
pub use link::bytes_of;
pub use link::{EXIT_UNKNOWN, Lost};
pub use place::Place;
use session::LINK_WAIT;
use snapshots::choose;
pub use snapshots::{SnapshotSink, Snapshotter};
pub use spec::{Spec, caught_starting, jar_of, spec_for};
pub use stand_ins::{detached, ended, ended_at, ended_unknown, no_token_screen, starting_watched};
pub use take::{
    ASK_AGAIN_EVERY, ASK_AGAIN_FOR, HANDED_INSTANCE, NoJarToTake, NoToken, OtherSpyc, Owned,
    OwnedElsewhere, a_giver_runs, held_says, instance_to_hand, may_answer_later, owned,
    owned_elsewhere_now, shown_ended, take_back_found_ended, took_over_from,
};
#[cfg(test)]
pub use take::{in_own_jar, own_spyc};
pub use tokens::{
    give_back_all as give_back_tokens, known as token_known, take_notes as take_token_notes,
    take_over as take_over_token,
};
pub use upgrade_answer::UpgradeAnswer;
pub use watch::Watch;
pub use welcome::Unwelcomed;
use welcome::{closed_after_hello, jar_ended, ran_nothing, unwelcomed_after};
pub use whose::{Whose, whose};

use link::{JarChild, JarMaster, JarReader, JarReplies, Link, ReplayGate};
use place::{SocketState, socket_state};
use ps_name::jar_name;

/// No `spyc-jar` this session can start: none beside spyc, one that can't
/// run, or another build's. Jars on, a tab fails with it, and spyc offers to
/// run tabs without jars (`app::jarless`).
#[derive(Debug)]
pub struct NoUsableJar(pub String);

impl std::fmt::Display for NoUsableJar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hint = welcome::CHECK_INSTALL;
        write!(f, "no usable spyc-jar: {}. {hint}", self.0)
    }
}

impl std::error::Error for NoUsableJar {}

/// The jar a start's record names, when it may still hold that program: its
/// lock is held, or nothing can tell. The one question every start of a tab,
/// task or capture whose record names a jar asks before a program runs: one
/// that gets `Some` takes the program back or ends it there, and never
/// starts it beside it.
// SPYC-TRAP(jar-never-twice): every start whose record names a jar asks here
// first; no start of a program reaches a PTY around it.
//
// A record that names the jar's process too (`process`) is held while that
// process runs, whatever its files say: a logout and a login between two of
// the jar's checks leave a running jar with no socket and no lock file.
pub fn held(record: Option<&Path>, process: Option<JarProcess>) -> Option<&Path> {
    record.filter(|s| match socket_state(s) {
        SocketState::Live | SocketState::Unknown => true,
        SocketState::Stale | SocketState::Missing => process.is_some_and(runs),
    })
}

/// Whether the jar `process` names still runs, as the one judge of a saved
/// process (`proc_group::saved_exactly`, whose rule #1352's spycs share)
/// says: this user's, alive, started when it did, or alive and this user's with a start
/// that can't be read just now, which is held rather than started beside.
/// Another user's process is no jar of this user's.
pub fn runs(process: JarProcess) -> bool {
    use crate::proc_group::Saved;
    matches!(
        crate::proc_group::saved_exactly(process.pid, process.started, process.exact),
        Saved::Ours | Saved::Unconfirmed
    )
}

/// The jar `process` names, when it runs but can't be reached at `socket`:
/// its socket and lock file are gone, or its lock is free.
pub fn unreached(socket: &Path, process: Option<JarProcess>) -> Option<JarProcess> {
    process.filter(|p| {
        matches!(
            socket_state(socket),
            SocketState::Stale | SocketState::Missing
        ) && runs(*p)
    })
}

/// Process `pid` as a record names a jar: `None` when its start can't be
/// read, since a record without it couldn't tell that jar from a pid reused.
pub fn process_of(pid: u32) -> Option<JarProcess> {
    let read = crate::proc_group::read_of(pid);
    match read.start {
        crate::proc_group::Start::At(started) => Some(JarProcess {
            pid,
            started,
            exact: read.exact,
        }),
        crate::proc_group::Start::Gone | crate::proc_group::Start::Unreadable => None,
    }
}

/// A start refused because the jar its record names may still hold its
/// program.
#[derive(Debug)]
pub struct StillRuns(pub PathBuf);

impl std::fmt::Display for StillRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "its program may still run in its jar at {}; it wasn't started twice",
            self.0.display()
        )
    }
}

impl std::error::Error for StillRuns {}

/// Why a tab's start failed for no usable jar, when it did.
pub fn no_usable_jar(e: &anyhow::Error) -> Option<&str> {
    e.downcast_ref::<NoUsableJar>().map(|n| n.0.as_str())
}

/// The warning for a file of your own that turns jars off: running tabs
/// without jars is deprecated in 3.0 and goes in 3.1 (#1611, #1612). Said when
/// spyc starts, and by a reload only when the config in force didn't say it.
pub const JARLESS_DEPRECATED: &str = "[pane] jars = false: running tabs without jars is deprecated, and \
     goes in 3.1; remove the line to run them in jars";

/// Whether tabs run in jars when no file of the user's says: yes, but not in
/// a unit test, whose tabs would start jars in the user's own runtime
/// directory. A test that wants jars turns them on, in a place of its own.
pub const BY_DEFAULT: bool = by_default(cfg!(test));

const fn by_default(unit_test: bool) -> bool {
    !unit_test
}

/// `binary`, run once untimed. A test that starts the freshly built
/// `spyc-jar` itself, as no production start does (spyc runs a jar from its
/// store only after `build-info` has run the copy), pays macOS's first-run
/// scan here rather than inside a wait: under a gate's load the scan can
/// outlast the wait, and a jar that hasn't run yet makes no socket.
#[cfg(test)]
pub fn warmed(binary: PathBuf) -> PathBuf {
    use crate::fork_lock::Fork;
    static WARMED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    let mut warmed = WARMED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !warmed.contains(&binary) {
        let _ = std::process::Command::new(&binary)
            .arg("build-info")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .fork_status();
        warmed.push(binary.clone());
    }
    binary
}

/// A jarred program, as `PtyHost` drives it.
pub struct Jarred {
    pub master: Box<dyn MasterPty + Send>,
    pub child: Box<dyn Child + Send + Sync>,
    /// The start a stand-in stands in for, `None` for anything else.
    pub start: Option<Watch>,
    /// Where the terminal's replies to the program's queries go.
    pub replies: Box<dyn Write + Send>,
    /// `None` for a detached tab, whose jar answers to someone else.
    pub signals: Option<Signals>,
    pub snapshots: Option<SnapshotSink>,
    /// The jar's socket, which a saved session records: `None` for a tab
    /// whose jar hasn't been started.
    pub socket: Option<PathBuf>,
    /// Set when a running program was taken back rather than started.
    pub adoption: Option<Adoption>,
    /// The jar as a process, which a saved session records with `socket`.
    pub process: Option<JarProcess>,
    /// A detached tab's whose jar runs but couldn't be reached: `^a R`
    /// takes it back once it can be.
    pub unreached: bool,
    /// The program the jar runs, as a process: what a restart looks for once
    /// the jar is lost, since a program that ignores the hangup outlives it
    /// (#1582). Named only by the jar's welcome (`connect`), and carried to
    /// the tab by [`JarFacts::welcomed`] (#1792).
    program: Option<JarProcess>,
}

impl Jarred {
    /// Whether this is a stand-in whose text is all there, and which runs
    /// nothing and waits for no start: its pane needs no thread, so that a tab
    /// can say why it runs nothing when there is none to be had (#2698).
    pub const fn is_final(&self) -> bool {
        self.signals.is_none() && self.start.is_none()
    }

    /// This, naming its jar as `process` where it names a jar but no
    /// process.
    #[must_use]
    pub fn or_process(mut self, process: Option<JarProcess>) -> Self {
        if self.socket.is_some() {
            self.process = self.process.or(process);
        }
        self
    }
}

/// A running program taken back from its jar.
pub struct Adoption {
    /// The snapshot the pane's engine starts from; the replay begins at its
    /// offset. `None`: the replay begins at the oldest byte the jar holds.
    pub snapshot: Option<Snapshot>,
    /// The jar's answer to who turned the kitty keyboard flags on, asked off
    /// the take-back (`kitty_owner.rs`).
    pub kitty_owner: KittyOwnerAnswer,
    /// Its word on whether its program was stopped, asked with it. The host
    /// takes it.
    pub suspended: Option<SuspendedAnswer>,
    /// Wakes the loop once those answers have come: set when the pane is built,
    /// or the task's host lands.
    pub kitty_wake: KittyWake,
}

/// `text`'s lines as a terminal shows them.
fn as_screen(text: &str) -> String {
    text.replace('\n', "\r\n")
}

/// The jar's key for its owner's MCP socket.
const OWNER_MCP: &str = "owner_mcp";

/// `JAR_PROTOCOL.md` R30a: the MCP socket of the spyc that owns the jar at
/// `socket`, as the jar says; `None` while no spyc owns it, or when it
/// doesn't answer. Asked as a lookup, which needs no token, of a socket of
/// this user's in a directory that is this user's alone (#1404).
pub fn owner_mcp(socket: &Path) -> Option<std::path::PathBuf> {
    owner_mcp_answered(socket).ok().flatten()
}

/// [`owner_mcp`], or why the jar didn't answer, in which a proxy reads the
/// client rule's verdict.
pub fn owner_mcp_answered(socket: &Path) -> anyhow::Result<Option<std::path::PathBuf>> {
    Ok(whose(socket)?.owner)
}

/// How long spyc waits for a jar's answer to an upgrade: past the longest
/// the jar takes to give one.
pub const UPGRADE_WAIT: Duration =
    spyc_jar::limits::UPGRADE_AT_MOST.saturating_add(Duration::from_secs(10));
const _: () = assert!(UPGRADE_WAIT.as_millis() > spyc_jar::limits::UPGRADE_AT_MOST.as_millis());

/// Signals to a jarred program's group, which only its jar sends.
#[derive(Clone)]
pub struct Signals(Arc<Link>);

impl Signals {
    /// Ask the jar to run `binary`, a store entry, in place, named to it
    /// through the held state root (`state::private::jar_path`), and wait for
    /// its answer. The connection's own threads go on pinging and taking
    /// output meanwhile.
    pub fn upgrade(&self, binary: &std::path::Path, wait: Duration) -> UpgradeAnswer {
        let link = &self.0;
        let binary = match crate::state::private::jar_path(binary) {
            Ok(named) => named,
            Err(e) => {
                return UpgradeAnswer::Refused(format!("{}: {e:#}", binary.display()));
            }
        };
        *link.upgrade.lock().unwrap_or_else(PoisonError::into_inner) = None;
        // The reader keeps an exit before it answers with one, so an end this
        // doesn't see is answered after the line above.
        if link.has_ended() {
            return UpgradeAnswer::Ended;
        }
        link.upgrades_unanswered
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let ask = Msg::Upgrade {
            binary: binary.display().to_string(),
        };
        if link.out.send(&ask).is_err() {
            return UpgradeAnswer::Ended;
        }
        let until = Instant::now() + wait;
        let mut answer = link.upgrade.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(a) = answer.take() {
                return a;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return UpgradeAnswer::NoAnswer;
            }
            answer = link
                .upgrade_answered
                .wait_timeout(answer, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// The answer to an upgrade [`Self::upgrade`] gave up waiting for, however
    /// late: no clock ends the wait, the connection's end does.
    pub fn late_upgrade_answer(&self) -> UpgradeAnswer {
        let link = &self.0;
        let mut answer = link.upgrade.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(a) = answer.take() {
                return a;
            }
            answer = link
                .upgrade_answered
                .wait(answer)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// End [`Self::upgrade`]'s wait as its clock would, now.
    #[cfg(test)]
    pub fn time_out_upgrade(&self) {
        self.0.answer_upgrade(UpgradeAnswer::NoAnswer);
    }

    /// Ask the jar to signal its program, which it is told of when that stops
    /// or continues it, for the spyc that takes it back ([`kitty_owner`]): of a
    /// stop first and of a continue after, so a spyc that dies between the two
    /// leaves a program shown stopped that runs, which one `^z` mends. Shown
    /// running while stopped, it would take two.
    pub fn send(&self, signal: JarSignal) -> std::io::Result<()> {
        let suspended = |word| self.tell(&[(kitty_owner::SUSPENDED, word)]);
        if signal == JarSignal::Stop {
            suspended("yes");
        }
        let sent = self.0.signal(signal);
        if matches!(
            (signal, &sent),
            (JarSignal::Continue, Ok(())) | (JarSignal::Stop, Err(_))
        ) {
            suspended("");
        }
        sent
    }

    /// The program's output is wanted no more: it is read and dropped up to
    /// the exit, once whoever took it has gone.
    pub(super) fn drop_output(&self) {
        self.0
            .untaken
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// The jar offset just past the last byte this connection handed over.
    pub fn reached(&self) -> u64 {
        self.0
            .offsets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .reached()
    }

    /// Whether the jar has answered nothing for a while after a ping.
    pub fn silent(&self) -> bool {
        self.0.silent.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Whether [`Self::silent`] changed since last asked.
    pub fn take_silence_change(&self) -> bool {
        self.0
            .silence_changed
            .swap(false, std::sync::atomic::Ordering::AcqRel)
    }

    /// The critical kind the jar sent that spyc doesn't know, once the client
    /// rule closed the connection on it: the tab's fact.
    pub fn met(&self) -> Option<spyc_jar::client::UnknownKind> {
        self.0.met.get().copied()
    }

    /// What the jar refused of this connection since last asked.
    pub fn take_notes(&self) -> Vec<String> {
        let kept = &mut *self.0.notes.lock().unwrap_or_else(PoisonError::into_inner);
        let mut notes = std::mem::take(kept);
        notes.extend((self.0.far.as_deref()).and_then(|h| self.0.undelivered.take_note(h)));
        notes
    }

    /// Have `wake` called whenever the jar refuses something, so its note
    /// is said without waiting for other news of the tab.
    pub fn notify(&self, wake: crate::pane::PaneWake) {
        *self.0.notice.lock().unwrap_or_else(PoisonError::into_inner) = Some(wake);
    }

    /// End the connection now, as a crash would, signalling nothing: what is
    /// still queued is never written. The jar reads what was already sent,
    /// then the end, and the lease goes as at any close.
    #[track_caller]
    pub fn sever(&self) {
        self.0
            .severed
            .store(true, std::sync::atomic::Ordering::Release);
        self.0.out.abort();
        crate::handover_fault::wrote(crate::handover_fault::Wrote::Released);
    }

    /// Whether [`Self::sever`] ended the connection: what runs on in the jar
    /// was meant to.
    pub(super) fn severed(&self) -> bool {
        self.0.severed.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Tell the jar what it holds: each key whose value it hasn't been sent
    /// yet. The jar keeps them when its owner goes, and needs none once its
    /// program has ended (#2498). A value refused is refused for good, over the
    /// frame limit or on a connection that has ended, so it isn't sent again:
    /// the loop tells each jar on every pass, and each one an ended connection
    /// refuses is counted among what the jar never took (#2206).
    pub fn tell(&self, info: &[(&str, &str)]) {
        if self.0.program_ended() {
            return;
        }
        let mut told = self
            .0
            .told
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for &(key, value) in info {
            if told.iter().any(|(k, v)| k == key && v == value) {
                continue;
            }
            let msg = Msg::SetInfo {
                key: key.to_string(),
                value: value.to_string(),
            };
            let _ = self.0.out.send(&msg);
            told.retain(|(k, _)| k != key);
            told.push((key.to_string(), value.to_string()));
        }
    }
}

/// How often a restart looks for its tab's last jar to have ended.
const ENDING_POLL: Duration = Duration::from_millis(20);
/// How often a tab's start looks for its jar's socket, while the jar runs.
const ANSWER_TRY: Duration = Duration::from_millis(50);
/// How long a tab's start waits for its program before its screen says it
/// hasn't started yet; it waits on (#1473). A bound on when it is said,
/// never a verdict.
const START_NOTICE: Duration = Duration::from_secs(10);

/// How long a running jar has to welcome this spyc and list its snapshots:
/// past the longest it answers nothing, parked for an upgrade.
const ADOPT_WAIT: Duration = Duration::from_secs(20);
/// How long a restart waits for the program its tab's jar holds to end, and
/// the jar with it: past the longest the jar answers nothing. Running out
/// starts nothing.
const END_HELD_WAIT: Duration = ADOPT_WAIT;
/// How long a restart waits in all when its tab's jar runs but its socket
/// has gone: the jar binds it again at its next socket check, at most a
/// minute off, and then has a restart's usual wait. Running out starts
/// nothing.
const REBIND_WAIT: Duration = spyc_jar::jar::SOCKET_CHECK.saturating_add(END_HELD_WAIT);
/// How long a connection's end waits for its jar's held lock to go, or the
/// jar to describe itself: past the longest a live jar answers nothing.
/// Running out reads the jar as live, as its lock says.
const ENDED_LOCK_WAIT: Duration = ADOPT_WAIT;
/// An owner with nothing to send pings this often, inside the jar's deadline.
const PING_EVERY: Duration = Duration::from_secs(2);
/// A jar whose socket takes no bytes for this long has stopped, and its
/// connection is ended: past the longest it reads nothing, parked for an
/// upgrade.
pub const WRITE_STALL: Duration = Duration::from_secs(20);

/// Whether a wait on a jar outlasts the longest it can be silent, so giving
/// up on a busy jar never ends a connection, leaves a tab detached or fails a
/// start. Whether a jar has gone is its lock's to say, never a wait's.
const fn outwaits_a_parked_jar(wait: Duration) -> bool {
    wait.as_millis() > spyc_jar::limits::PARKED_AT_MOST.as_millis()
}

// SPYC-TRAP(jar-outwait): a wait whose end gives up on a jar (ends a
// connection, leaves a tab detached, fails a start) outlasts the jar's longest
// silence; an owner is heard from inside the jar's deadline.
const _: () = {
    assert!(outwaits_a_parked_jar(ADOPT_WAIT));
    assert!(outwaits_a_parked_jar(END_HELD_WAIT));
    assert!(outwaits_a_parked_jar(REBIND_WAIT));
    assert!(outwaits_a_parked_jar(ENDED_LOCK_WAIT));
    assert!(outwaits_a_parked_jar(WRITE_STALL));
    assert!(outwaits_a_parked_jar(LINK_WAIT));
    assert!(outwaits_a_parked_jar(TAKEOVER_WAIT));
    assert!(outwaits_a_parked_jar(ASK_AGAIN_FOR));
    assert!(PING_EVERY.as_millis() < spyc_jar::limits::OWNER_DEADLINE.as_millis());
};

/// What a jar's start writes on its standard input: `start`, then what the
/// jar holds, `told`, so the jar knows it before its program runs (#2230); an
/// older jar reads past it. Without `told` where it would pass the jar's
/// `START_MAX`, as a long command said thrice can: `SetInfo` tells it later.
fn start_bytes(start: &spyc_jar::cli::Start, told: &spyc_jar::cli::Info) -> Vec<u8> {
    let (bytes, info) = (start.encode(), spyc_jar::cli::Start::info_bytes(told));
    if told.is_empty() || (bytes.len() + info.len()) as u64 > spyc_jar::cli::START_MAX {
        return bytes;
    }
    [bytes, info].concat()
}

/// Start a jar running `argv` in `cwd` at `rows` x `cols`, with `env` added
/// to spyc's own, and take it as its owner.
///
/// SPYC-TRAP(jar-or-nothing): with jars on, a tab's program runs in a jar or
/// not at all. A jar that can't be started is the tab's failure, said in the
/// error, never a program run another way that would die with spyc.
pub fn spawn(
    spec: &Spec,
    command: &str,
    argv: &[String],
    cwd: &Path,
    (rows, cols): (u16, u16),
    env: &[(String, String)],
    (earlier, forget): (crate::pane::earlier::Earlier, &crate::pane::earlier::Forget),
) -> anyhow::Result<Jarred> {
    let place = &spec.place;
    place.prepare().context("no place for the tab's jar")?;
    sweep_once(place);
    let socket = place.socket(&spec.name);
    // Read before its last jar's mark goes with that jar's token.
    start_mark::note_replaced(forget, place, spec.adopt.as_deref(), &socket);
    let earlier = match take_back_or_look(spec, (rows, cols), earlier)? {
        ControlFlow::Break(jarred) => return Ok(*jarred),
        ControlFlow::Continue(earlier) => earlier,
    };
    let _asking = spec.watch.as_ref().map(Watch::reads_while_wanted);
    let socket = place.bindable_socket(&spec.name)?;
    // SPYC-TRAP(jar-refused-start-writes-no-token): what `start_program` would
    // refuse is refused here, before the last jar's token is touched.
    let look = || earlier.shown_ended().map_err(anyhow::Error::from);
    let starting = start_token::Starting::alone_at(&socket, spec.watch.as_ref(), look)?;
    ending::clear_for_start(place, &socket, spec.watch.as_ref(), look)?;
    set_last_record_aside(&socket, spec.watch.as_ref());
    if let Some(entry) = place.binary.parent()
        && spyc_jar::store::store_of(&place.binary).is_some()
    {
        store::touch(entry);
    }
    let token = start_token::StartToken::save_new(place, &socket, starting)?;
    // SPYC-TRAP(jar-start-marked-first): marked before the jar runs, kept until a save lists it.
    let mut marked = start_mark::mark_start(place, &socket, &spec.name, forget.replaced())?;
    // SPYC-TRAP(jar-token-stdin): the token goes on the jar's standard input,
    // never in its arguments or environment; as a file, never a pipe
    // (`crate::child_io`).
    let input = spyc_jar::cli::Start {
        token: token.bytes().to_vec(),
        socket: socket.clone(),
        cwd: Some(cwd.to_path_buf()),
        rows,
        cols,
        hold: Some(place.hold),
        exit_linger: spec.exit_linger,
        argv: argv.to_vec(),
    };
    let input = crate::child_io::input(&start_bytes(&input, &spec.info))
        .context("hand the tab's jar its start")?;
    // What `ps` shows: the program's name and the wire version. Everything
    // else goes on its standard input. Only that, of spyc's descriptors
    // (#1614).
    let start = crate::pane::earlier::JarStart {
        binary: &place.binary,
        arg0: jar_name(command, argv.first().map_or("", String::as_str)),
        args: vec!["--wire".into(), spyc_jar::proto::VERSION.to_string()],
        stdin: input,
        env,
    };
    let started =
        crate::pane::earlier::start_program(earlier, forget, crate::pane::earlier::How::Jar(start));
    let mut jar = match started {
        Ok(crate::pane::earlier::Started::Jar(jar)) => jar,
        Ok(crate::pane::earlier::Started::Pty(_)) => {
            anyhow::bail!("a jar's start started no jar");
        }
        Err(e) => {
            if crate::pane::earlier::refused(&e).is_some() {
                return Err(e);
            }
            let why = format!("the tab's jar, {}, didn't start", place.binary.display());
            if let Some(io) = e.downcast_ref::<std::io::Error>()
                && matches!(
                    io.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                )
            {
                return Err(NoUsableJar(format!("{why}: {io}")).into());
            }
            return Err(e.context(why));
        }
    };
    marked.jar_started(process_of(jar.id()));
    // A test holds the start here, its jar running and unowned.
    crate::pause::at("jar-spawned");
    let watch = spec.watch.as_ref();
    let (client, welcome) = match answer(&mut jar, place, &socket, token.bytes(), watch) {
        Ok(answered) => answered,
        Err(e) => {
            // Gone before `token` is given back.
            let _ = jar.kill();
            // Its own exit, however the start saw it go.
            let failed = jar.wait().ok().filter(|s| ran_nothing(*s));
            marked.jar_ended(forget, failed.is_some());
            return Err(match failed {
                Some(status) if e.is::<Unwelcomed>() => jar_ended(status),
                _ => e,
            });
        }
    };
    token.its_jar_runs();
    let process = reap(jar, socket.clone());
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
    };
    let left = (process, process_of(child_pid));
    let connects = || connect(client, from, &socket, (rows, cols), place.repaint_hold);
    let jarred = marked.connects((place, &socket), left, forget, connects)?;
    Ok(jarred.or_process(process))
}

/// The jar `spec` takes back, once it's had; or what a start in its place goes
/// by, the program that names found ended.
fn take_back_or_look(
    spec: &Spec,
    size: (u16, u16),
    earlier: crate::pane::earlier::Earlier,
) -> anyhow::Result<ControlFlow<Box<Jarred>, crate::pane::earlier::Earlier>> {
    let _asking = spec.watch.as_ref().map(Watch::reads_while_wanted);
    let mut earlier = earlier;
    if let Some(at) = held(spec.adopt.as_deref(), spec.adopt_process) {
        match take::back(spec, at, size)? {
            take::Back::Taken(jarred) => return Ok(ControlFlow::Break(jarred)),
            // The jar said its program ended, so what the save names is looked
            // for: only a jar that went with no word may have run another.
            take::Back::EndedByQuit => earlier = spec.after_quit.unwrap_or(earlier),
            take::Back::Gone => {}
        }
    }
    if spec.retake || spec.only_back {
        return Err(spec::no_jar_to_take(spec));
    }
    find_ended(spec, earlier)?;
    Ok(ControlFlow::Continue(earlier))
}

/// Look for the program the tab had, `earlier`, before anything else can
/// refuse the start, as the jar `spec` was to take back may have gone since
/// the start's own look; `start_program` looks again as it spawns.
///
/// SPYC-TRAP(jar-never-twice): a start refused before its look would read as
/// a tab that never ran a program (#1851).
fn find_ended(spec: &Spec, earlier: crate::pane::earlier::Earlier) -> anyhow::Result<()> {
    earlier.shown_ended()?;
    if let Some(watch) = &spec.watch {
        watch.found_ended();
    }
    Ok(())
}

/// Set aside the record the last jar at `socket` left (#1427), apart from
/// the new jar's, which its good end removes, and say where on the starting
/// tab's screen, and what it says (#1792).
fn set_last_record_aside(socket: &Path, watch: Option<&Watch>) {
    if let Some(aside) = place::set_record_aside(socket)
        && let Some(w) = watch
    {
        w.say(&link::aside_note(&aside));
    }
}

/// Reap the jar at `socket` while spyc runs (once spyc is gone, whoever
/// inherits it does), saying on `:stderr` a jar that ended other than well,
/// with its record (#1427). That line doesn't count as the record shown: the
/// user may never open `:stderr`, so the record stays until a tab's note or
/// `spyc --jars` names it. With no thread to be had it is left to spyc's exit.
fn reap(mut jar: spyc_jar::spawn::Child, socket: PathBuf) -> Option<JarProcess> {
    let process = process_of(jar.id());
    let _ = crate::threads::refusable(std::thread::Builder::new()).spawn(move || {
        if let Ok(status) = jar.wait()
            && !status.success()
        {
            eprintln!(
                "spyc: the jar at {} ended: {status}; its record: {} (spyc --jars lists it)",
                socket.display(),
                spyc_jar::record::path(&socket).display()
            );
        }
    });
    process
}

/// Where a connection's stream begins, and what the pane already holds.
struct Resume {
    pid: u32,
    replay: u64,
    offsets: offsets::Offsets,
    gate: ReplayGate,
    /// The host of a jar on another one (#2182), whose pids are its own:
    /// `pid` is then 0.
    far: Option<String>,
}

/// Reach the jar just started as `jar` at `socket` and take its welcome.
///
/// Its socket is waited for, then a connection to it is tried until one is
/// made, and then its welcome is waited for on that one connection, each for
/// as long as the jar runs and the tab wants it, however slow its program is
/// to start: never failed on time alone (#1473, #1924). A jar no connection
/// reaches within its hold ends itself, having started nothing. While its
/// connection stands, no other is made: the jar may take that one as its
/// owner, and another would be refused for it. One the jar closes unanswered
/// is made again while the jar runs, as it has no thread for that one, or is
/// ending (#2698): it starts its program once at most, and then its welcome
/// names it. After [`START_NOTICE`], `watch`'s tab says the program hasn't
/// started; the jar's exit ends the wait at once.
fn answer(
    jar: &mut spyc_jar::spawn::Child,
    place: &Place,
    socket: &Path,
    token: &[u8],
    watch: Option<&Watch>,
) -> anyhow::Result<(Client, Msg)> {
    let started = Instant::now();
    let mut told = false;
    let mut tell = |listens: bool| {
        if !told && started.elapsed() >= START_NOTICE {
            told = true;
            if let Some(w) = watch {
                let secs = START_NOTICE.as_secs();
                w.say(&if listens {
                    spyc_jar::pty::start_notice(secs, "spyc-jar pty-child")
                } else {
                    spyc_jar::pty::jar_notice(secs)
                });
            }
        }
    };
    loop {
        // Before the jar is asked, too: it runs nothing until it is.
        anyhow::ensure!(
            watch.is_none_or(Watch::wanted),
            "the tab closed while its jar started"
        );
        if socket.symlink_metadata().is_ok() {
            break;
        }
        if let Some(status) = jar.try_wait().context("wait for spyc-jar")? {
            return Err(jar_ended(status));
        }
        tell(false);
        std::thread::sleep(ANSWER_TRY);
    }
    let mut waiting = || {
        tell(true);
        // A tab closed meanwhile wants it no longer.
        matches!(jar.try_wait(), Ok(None)) && watch.is_none_or(Watch::wanted)
    };
    let mut closed = false;
    let got = loop {
        let got = place::connect_owner_asking(place, socket, token, &mut waiting);
        let Err(e) = &got else { break got };
        closed |= closed_after_hello(e);
        if !closed || e.is::<spyc_jar::client::Refusal>() || !waiting() {
            break got;
        }
        std::thread::sleep(ANSWER_TRY);
    };
    got.or_else(|e| match jar.try_wait().context("wait for spyc-jar")? {
        Some(status) if status.code() == Some(spyc_jar::cli::WIRE_NOT_SERVED) => {
            Err(jar_ended(status))
        }
        // Past its hello, the jar may have started the program; its
        // connection closing then is its end, whether or not its exit has
        // been collected yet.
        Some(status) => Err(Unwelcomed(Some(status)).into()),
        None if e.is::<start_mark::NotAsked>() => Err(e),
        None if closed_after_hello(&e) => Err(Unwelcomed(None).into()),
        None => Err(unwelcomed_after(&e, socket)),
    })
}

/// Take a jar that welcomed this spyc as its owner, streaming from `from`.
fn connect(
    client: Client,
    from: Resume,
    socket: &Path,
    (rows, cols): (u16, u16),
    repaint_hold: Duration,
) -> anyhow::Result<Jarred> {
    if spyc_jar::panic_at::fails_at(spyc_jar::panic_at::Point::TuiConnectErr) {
        anyhow::bail!("a failure at tui.connect.err, as asked");
    }
    // Read before the replay starts: a repaint's sizes go out as it arrives,
    // and a pane that lands late leaves the jar to read them together.
    let here = from.far.is_none();
    let program = here.then(|| process_of(from.pid)).flatten();
    let jar = client
        .peer_pid()
        .ok()
        .filter(|pid| here && *pid != 0)
        .and_then(process_of);
    let (rx, out) = client
        .split_queued(PING_EVERY, WRITE_STALL)
        .map_err(|unsplit| unsplit.error)?;
    out.send(&Msg::Replay { from: from.replay })?;
    // The jar names its owner's MCP socket to the pane's proxy and hooks, which
    // follow it to this spyc after a crash, a handover or an upgrade. The jar
    // forgets it when this connection goes.
    if let Some(mcp) = crate::mcp::socket_path().filter(|_| here) {
        out.send(&Msg::SetInfo {
            key: OWNER_MCP.into(),
            value: mcp.display().to_string(),
        })?;
    }
    // #2182: which spyc owns the jar, in its own word; the jar forgets it too.
    out.send(&Msg::SetInfo {
        key: take::OWNER_SPYC.into(),
        value: take::own_spyc().into(),
    })?;
    let link = Arc::new(Link {
        out,
        pid: from.pid,
        far: from.far,
        jar,
        fg: std::sync::atomic::AtomicU32::new(0),
        exit: Mutex::new(None),
        exited: Condvar::new(),
        offsets: Mutex::new(from.offsets),
        gate: from.gate,
        size: Mutex::new(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        }),
        told: Mutex::new(Vec::new()),
        upgrade: Mutex::new(None),
        upgrade_answered: Condvar::new(),
        upgrades_unanswered: std::sync::atomic::AtomicU32::new(0),
        notes: Mutex::new(Vec::new()),
        notice: Mutex::new(None),
        silent: std::sync::atomic::AtomicBool::new(false),
        silence_changed: std::sync::atomic::AtomicBool::new(false),
        #[cfg(test)]
        closed_until: Mutex::new(None),
        #[cfg(test)]
        replay_note: fake::Reading::default(),
        met: std::sync::OnceLock::new(),
        handed: std::sync::atomic::AtomicBool::new(false),
        untaken: std::sync::atomic::AtomicBool::new(false),
        severed: std::sync::atomic::AtomicBool::new(false),
        stalled: std::sync::atomic::AtomicBool::new(false),
        answered: std::sync::atomic::AtomicBool::new(false),
        input: link::Answers::default(),
        undelivered: link::Undelivered::default(),
    });
    let (bytes_tx, bytes_rx) = mpsc::sync_channel::<Vec<u8>>(64);
    {
        let link = Arc::clone(&link);
        let socket = socket.to_path_buf();
        std::thread::Builder::new()
            .name("jar-reader".into())
            .spawn(move || link::read_frames(rx, &link, &bytes_tx, &socket, repaint_hold))?;
    }
    Ok(Jarred {
        master: Box::new(JarMaster {
            link: Arc::clone(&link),
            reader: Mutex::new(Some(JarReader {
                rx: bytes_rx,
                buf: Vec::new(),
                pos: 0,
            })),
        }),
        child: Box::new(JarChild(Arc::clone(&link))),
        start: None,
        replies: Box::new(JarReplies(Arc::clone(&link))),
        signals: Some(Signals(Arc::clone(&link))),
        snapshots: Some(SnapshotSink(link)),
        socket: Some(socket.to_path_buf()),
        adoption: None,
        process: None,
        unreached: false,
        program,
    })
}

/// Sweep the socket directory once per spyc, on its first jar started
/// outside a step of a handover: a spyc that never runs one never looks. A
/// sweep forgets ended jars' tokens, which no spyc reads, but inside a
/// handover's step the run-time check would take them for the handover's
/// writes (`handover_fault`), so it waits for the next jar.
fn sweep_once(place: &Place) {
    static SWEPT: std::sync::Once = std::sync::Once::new();
    if crate::handover_fault::in_step() {
        return;
    }
    SWEPT.call_once(|| {
        let n = place::sweep(place, place::SWEEP_AFTER);
        crate::spyc_debug!("jar sweep: {n} stale socket(s) removed");
    });
}

/// The sweep a spyc's first jar start runs ([`sweep_once`]), for a test
/// whose process has made its first start already. How many it removed.
#[cfg(test)]
pub fn sweep_as_a_first_start_does(place: &Place) -> usize {
    place::sweep(place, place::SWEEP_AFTER)
}
