//! A jar's start mark (#1781): from its socket's bind until its starter
//! connects, a new jar has no owner and describes itself as one whose owner
//! went, so another spyc's look for jars no spyc owns could take a tab a
//! running spyc is opening for an orphan. `jar::spawn` marks the start, the
//! spyc's pid and start, beside the jar's token before the jar runs, or
//! doesn't go ahead. A start that fails or panics before its jar is asked for
//! its program removes the mark ([`Marked`]); one that succeeds
//! keeps it until a save of the spyc's session lists the jar ([`saved_in`],
//! #1793), from when the look finds the jar by that session instead. The
//! look leaves a jar whose mark names a spyc still running
//! ([`starter_running`]). A start that fails or panics once the jar it
//! started runs tells that jar to end and forgets its token, and a capture's
//! mark ([`Unfinished`], #2050); a jar it took back is left as it was.
//!
//! A mark also says what the start is (#2541): the tab it is for, the ids that
//! tab had before each `^a R` since a save last listed it, and, once known,
//! the jar's process and its program's. `^a R` gives a tab a new id and a new
//! jar, so until a save lists them the session on disk names the program the
//! restart ended. A mark is on disk before its program can run, so reading a
//! session finds what a spyc that crashed there had started ([`left_beside`],
//! `state::sessions::started_since`). A restart with jars off is marked the
//! same way, beside no token ([`mark_native`]).
//!
//! A jar holds its program until an owner's first hello, and one no owner
//! asks goes with nothing run, so its start's mark says so until one does
//! (`unasked`, [`asking`]): a tab whose restart got no further starts again
//! ([`Start::ran_nothing`]).
//!
//! A mark a crashed starter leaves goes with the jar's token
//! (`tokens::forget`: a discard, an ending, the sweep of the jar's stale
//! socket), or when a spyc takes the jar back (`take::try_once`), whose mark
//! keeps what it says of the start. A dead spyc's mark names no owner
//! meanwhile, so a jar no saved session leads to is offered as before.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use super::JarProcess;
use super::place::Place;
use crate::pane::earlier::Forget;
use crate::proc_group::Exact;
use crate::state::sessions::{Manifest, SavedProgramState, SavedTab};

/// What a mark says of the spyc starting a jar: its pid, its start in
/// seconds where read, and its exact start (#1708).
#[derive(Debug, Serialize, Deserialize)]
struct Starter {
    pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started: Option<u64>,
    #[serde(flatten)]
    exact: Exact,
    /// Absent on a mark an older spyc wrote, which an older spyc ignores.
    #[serde(default)]
    start: Start,
}

impl Starter {
    /// This spyc, starting `start`.
    fn this(start: Start) -> Self {
        Self {
            pid: std::process::id(),
            started: crate::proc_group::own_start_secs(),
            exact: crate::proc_group::own_exact(),
            start,
        }
    }
}

/// What a start starts, as its mark says it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Start {
    /// The tab's id; empty for one no spyc said.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tab: String,
    /// The ids the tab had before its restarts, those a session on disk may
    /// still name it by.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaces: Vec<String>,
    /// The jar's socket: none with jars off, or where its path isn't text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<PathBuf>,
    /// The jar as a process, once it has started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jar: Option<JarProcess>,
    /// The program, once the jar's welcome or the spawn named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<JarProcess>,
    /// No owner's hello has gone to the jar ([`asking`]). Absent on a mark
    /// that doesn't say, whose jar may have been asked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unasked: bool,
}

impl Start {
    /// Whether it may have started anything: a spyc that crashed between the
    /// mark and the jar started nothing, and the tab is still the one the
    /// save names. A jar it had no time to name has bound its socket since.
    fn began(&self) -> bool {
        let bound = |s: &PathBuf| super::socket_state(s) != super::SocketState::Missing;
        self.jar.is_some()
            || self.program.is_some()
            || self.asked()
            || self.socket.as_ref().is_some_and(bound)
    }

    /// Whether an owner's hello may have gone to its jar, so that a program may
    /// run, though the mark couldn't name even the jar.
    pub const fn asked(&self) -> bool {
        self.socket.is_some() && !self.unasked
    }

    /// Whether the start is over and ran nothing: no spyc asked its jar, and
    /// the jar has gone as one does that started no program. An older spyc
    /// asks a jar and leaves the mark as it was, so the jar's end says it
    /// too: one that ends itself with its program over, or never started,
    /// leaves no socket and no record, one killed with its program running
    /// leaves its socket, and one that failed its record.
    pub fn ran_nothing(&self) -> bool {
        let no_trace = |s: &PathBuf| {
            super::socket_state(s) == super::SocketState::Missing
                && spyc_jar::record::path(s).symlink_metadata().is_err()
        };
        self.unasked
            && self.program.is_none()
            && self.jar.is_some_and(|jar| !super::runs(jar))
            && self.socket.as_ref().is_some_and(no_trace)
    }
}

/// Why no hello went to a jar: its start's mark, at this path, would go on
/// saying that no owner has asked it.
#[derive(Debug)]
pub(super) struct NotAsked(PathBuf);

impl std::fmt::Display for NotAsked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "spyc didn't ask the tab's jar for its program, as it can't write {}",
            self.0.display()
        )
    }
}

/// An owner's hello is about to go to the jar at `socket`, which may start its
/// program on it: its start's mark, in the tokens directory `dir`, stops
/// saying that none has. No hello goes when it can't be written.
pub(super) fn asking(dir: &Path, socket: &Path) -> anyhow::Result<()> {
    let Some(path) = path_in(dir, socket) else {
        return Ok(());
    };
    let _step = crate::handover_fault::step();
    let _changing = changing();
    let Some(mut said) = read(&path).filter(|said| said.start.unasked) else {
        return Ok(());
    };
    said.start.unasked = false;
    let said = serde_json::to_vec(&said)?;
    crate::state::private::write(&path, &said).with_context(|| NotAsked(path))?;
    crate::handover_fault::wrote(crate::handover_fault::Wrote::StartAsked);
    crate::handover_fault::reached(crate::handover_fault::Point::StartAsked);
    Ok(())
}

/// Held while a mark is written or read to be removed: the loop's save takes
/// a mark by what it says, as the start's worker says more in it.
static CHANGING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn changing() -> std::sync::MutexGuard<'static, ()> {
    CHANGING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Where the mark that a spyc is starting the jar at `socket` is kept, in
/// the tokens directory `dir`: a dot-file beside its token, which the
/// session tokens' sweep passes over.
fn path_in(dir: &Path, socket: &Path) -> Option<PathBuf> {
    let stem = socket.file_stem()?.to_str()?;
    Some(dir.join(format!(".{stem}.starting")))
}

/// A start's mark: dropping it removes the mark, so a start that fails, or
/// a panic unwinding through `jar::spawn`, leaves none, unless its jar was
/// asked for its program, which may run on: then only a save takes the mark.
/// A start that succeeds keeps it ([`Marked::keep`]).
#[must_use = "dropping it removes the mark at once"]
pub(in crate::pane) struct Marked {
    /// `None` for a socket without a name, which has no mark.
    path: Option<PathBuf>,
    starter: Starter,
    /// What a mark here said before a take-back wrote its own, where it says
    /// what a crashed spyc started: a take that fails puts it back, or the
    /// next restore couldn't find the program.
    before: Option<Vec<u8>>,
    /// It is a jar's start, no take-back of one.
    starts: bool,
    kept: bool,
}

impl Drop for Marked {
    fn drop(&mut self) {
        let Some(path) = self.path.as_deref().filter(|_| !self.kept) else {
            return;
        };
        match self.before.take() {
            Some(before) => _ = mark(path, &before),
            None if self.starts && read(path).is_some_and(|said| said.start.asked()) => {}
            None => unmark(path),
        }
    }
}

impl Marked {
    /// A mark at `path` that this spyc makes `start`, not yet on disk.
    fn new(path: Option<PathBuf>, start: Start, before: Option<Vec<u8>>) -> Self {
        Self {
            path,
            starter: Starter::this(start),
            before,
            starts: false,
            kept: false,
        }
    }

    /// Write it, or go on without: a take-back, a start with no jar, or what a
    /// start's mark on disk says less of.
    fn write(&self) {
        let _ = self.written();
    }

    fn written(&self) -> anyhow::Result<()> {
        let path = self.path.as_deref().context("a socket without a name")?;
        mark(path, &serde_json::to_vec(&self.starter)?)
            .with_context(|| format!("can't write {}", path.display()))
    }

    /// The jar has started, as `jar`: its socket may not be bound yet.
    pub(super) fn jar_started(&mut self, jar: Option<JarProcess>) {
        self.starter.start.jar = jar;
        self.write();
    }

    /// The tab's program runs, as `program`.
    pub(in crate::pane) fn runs(&mut self, program: Option<JarProcess>) {
        self.starter.start.program = program;
        self.starter.start.unasked = false;
        self.write();
    }

    /// The start failed and `jar::spawn` has reaped its jar, at `socket`. One
    /// that no owner's hello had gone to, as the mark on disk says, ran nothing.
    /// Else what it ran may run on, and the mark on disk, which says that it was
    /// asked, is never taken off it: only the jar's token is forgotten.
    pub(super) fn jar_ended(self, place: &Place, socket: &Path, forget: &Forget) {
        let said = self.path.as_deref().and_then(read);
        if said.is_some_and(|said| said.start.unasked) {
            super::tokens::forget(place, socket);
            forget.never_asked();
        } else {
            super::tokens::forget_token_in(&place.tokens, socket);
            self.keep();
        }
    }

    /// The start succeeded: the mark stays until a save of this spyc's
    /// session lists the tab ([`saved_in`]), so no look finds the jar neither
    /// marked nor listed while this spyc runs, though it stops before it
    /// saves (#1793), and no restore misses it if this spyc crashes first
    /// (#2541).
    pub(in crate::pane) fn keep(mut self) {
        self.kept = true;
    }
}

/// Mark the jar at `socket` as this spyc's to start, by its pid and start,
/// `0600` beside its token: a start of `tab`, which had the ids `replaces`
/// before.
///
/// SPYC-TRAP(jar-start-marked-first): one that can't be marked doesn't go
/// ahead. A save made as it starts may name the program before it, so after a
/// crash nothing would tell of what it began.
pub(super) fn mark_start(
    place: &Place,
    socket: &Path,
    tab: &str,
    replaces: Vec<String>,
) -> anyhow::Result<Marked> {
    let start = Start {
        tab: tab.to_string(),
        replaces,
        socket: socket.to_str().map(PathBuf::from),
        unasked: true,
        ..Start::default()
    };
    let mut marked = Marked::new(path_in(&place.tokens, socket), start, None);
    marked.starts = true;
    if let Err(e) = marked.written() {
        super::tokens::forget(place, socket);
        return Err(e.context("the tab's jar wasn't started, as spyc can't note that it is"));
    }
    // A test holds the start here, marked and its jar not yet started.
    crate::pause::at("jar-marked");
    Ok(marked)
}

/// Mark the jar at `socket` as this spyc's to take back, keeping what a mark
/// there says of its start.
pub(super) fn mark_taken(place: &Place, socket: &Path) -> Marked {
    let path = path_in(&place.tokens, socket);
    let said = path.as_deref().and_then(super::tokens::read_own);
    let start = said.as_deref().and_then(starter_in).map(|s| s.start);
    let before = said.filter(|_| start.as_ref().is_some_and(|s| !s.tab.is_empty()));
    let marked = Marked::new(path, start.unwrap_or_default(), before);
    marked.write();
    marked
}

/// Mark a restart whose program runs on a PTY of spyc's, by its tab's id:
/// `None` for a start that is no restart, which the session on disk already
/// names, or never did.
pub(in crate::pane) fn mark_native(forget: &Forget) -> Option<Marked> {
    let tab = forget.tab()?;
    let path = path_of_tab(&super::place::tokens_dir().ok()?, tab);
    let mut replaces = forget.replaced();
    also(
        &mut replaces,
        read(&path).map_or_else(Vec::new, |s| s.start.replaces),
    );
    if replaces.is_empty() {
        return None;
    }
    let start = Start {
        tab: tab.to_string(),
        replaces,
        ..Start::default()
    };
    let marked = Marked::new(Some(path), start, None);
    marked.write();
    Some(marked)
}

/// Note in `forget` the ids its tab had before, as the marks of its last jar,
/// `adopt`, and of the one at `socket` say.
pub(super) fn note_replaced(forget: &Forget, place: &Place, adopt: Option<&Path>, socket: &Path) {
    for path in (adopt.into_iter().chain([socket])).filter_map(|s| path_in(&place.tokens, s)) {
        if let Some(said) = read(&path) {
            forget.replacing(said.start.replaces);
        }
    }
}

/// Add to `ids` each of `more` it lacks.
pub fn also(ids: &mut Vec<String>, more: impl IntoIterator<Item = String>) {
    for id in more {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
}

/// Where the mark of a start with no jar is kept, in the tokens directory
/// `dir`: as the tab's jar's would be.
fn path_of_tab(dir: &Path, tab: &str) -> PathBuf {
    dir.join(format!(".{}.starting", super::place::short_name(tab)))
}

/// What the mark at `path` says; `None` for none, or one that doesn't read.
fn read(path: &Path) -> Option<Starter> {
    starter_in(&super::tokens::read_own(path)?)
}

fn starter_in(said: &[u8]) -> Option<Starter> {
    serde_json::from_slice(said).ok()
}

/// Every start the marks beside the saved sessions in `sessions` say, those
/// of a spyc that crashed before a save named them among them.
pub fn left_beside(sessions: &Path) -> Vec<Start> {
    left_in(&sessions.with_file_name("jar-tokens"))
}

/// [`left_beside`], in the tokens directory `dir`.
pub fn left_in(dir: &Path) -> Vec<Start> {
    let Ok(entries) = crate::state::private::list(dir) else {
        return Vec::new();
    };
    entries
        .into_iter()
        .filter(|e| e.name.to_str().is_some_and(is_mark))
        .filter_map(|e| Some(read(&e.path)?.start))
        .filter(|start| !start.tab.is_empty() && start.began())
        .collect()
}

/// Whether `name` is a mark's file name ([`path_in`]).
fn is_mark(name: &str) -> bool {
    name.starts_with('.') && name.ends_with(".starting")
}

/// The tabs and tasks in `manifest` are in a save of this spyc's session: a
/// look finds each jar by that session now, and a restore each tab, so no
/// mark need say this spyc is starting it (#1793). A save made as a tab's
/// start was still going says nothing of what that start began, so the mark
/// that does stays for a later one (#2539, #2585).
fn saved_in(dir: &Path, manifest: &Manifest) {
    let closed = manifest.closed_projects.iter().map(|c| &c.project);
    for tab in (manifest.projects.iter().chain(closed)).flat_map(|p| &p.tabs) {
        let jar = tab.jar_socket.as_deref().and_then(|s| path_in(dir, s));
        let own = (!tab.pane_id.is_empty()).then(|| path_of_tab(dir, &tab.pane_id));
        let own = own.filter(|own| Some(own) != jar.as_ref());
        for path in jar.into_iter().chain(own) {
            let _changing = changing();
            let start = read(&path).map_or_else(Start::default, |s| s.start);
            if !mid_start(tab) {
                remove(&path);
            }
            // The tab's starts between that save and this one, all over.
            for id in &start.replaces {
                remove(&path_of_tab(dir, id));
            }
        }
    }
    for task in &manifest.tasks {
        forget_in(dir, &task.jar_socket);
    }
}

/// Whether `tab` was saved while a start in its place was going, so that its
/// save names nothing that start began.
pub const fn mid_start(tab: &SavedTab) -> bool {
    matches!(
        tab.program_state,
        SavedProgramState::Starting | SavedProgramState::StartingTold
    )
}

/// A start from when it has started its jar until its pane is made, or a
/// capture's host is ready to land (#2050, the owner's ruling 45; #2137).
/// Dropped before then, because the start failed or panicked on its worker, it
/// tells the jar to end its program and forgets the jar and its token, so no
/// look offers it as a jar no spyc owns. A capture's mark goes too; a tab's
/// names that program until a save does, as it may outlive a jar gone before
/// it was told. A jar the start took back is not its own: it is left running,
/// its token kept. A panic that ends spyc is a crash and does neither
/// (SPYC-TRAP `panic-severs-jars`).
#[must_use = "dropping it ends and forgets the jar it holds at once"]
pub struct Unfinished(Option<Started>);

/// The jar a start started, and what reaches its program.
struct Started {
    place: Place,
    socket: PathBuf,
    signals: super::Signals,
    /// It is a tab's, whose start mark a save takes.
    tab: bool,
}

impl Unfinished {
    /// A start that holds no jar of its own: one with no jar, or one that
    /// took a program back.
    pub const NONE: Self = Self(None);

    /// The start in `place` whose jar is at `socket`, its program reached
    /// through `signals`: armed unless it `took_back` a program already in
    /// that jar; a `tab`'s, or a capture's.
    pub fn for_started_jar(
        place: Option<&Place>,
        socket: Option<&Path>,
        signals: Option<super::Signals>,
        took_back: bool,
        tab: bool,
    ) -> Self {
        match (place, socket, signals) {
            (Some(place), Some(socket), Some(signals)) if !took_back => Self(Some(Started {
                place: place.clone(),
                socket: socket.to_path_buf(),
                signals,
                tab,
            })),
            _ => Self::NONE,
        }
    }

    /// The start is done, and the jar is its tab's or capture's.
    pub fn finished(mut self) {
        self.0 = None;
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        let Some(started) = self.0.take() else {
            return;
        };
        // No start runs on the UI thread, so no test reaches this (#2050).
        if std::thread::panicking() && crate::terminal::a_panic_here_ends_spyc() {
            return;
        }
        let _ = started.signals.send(spyc_jar::proto::JarSignal::Kill);
        crate::spyc_debug!(
            "jar start: {} told to end and forgotten: the start failed once the jar ran",
            started.socket.display()
        );
        if started.tab {
            super::tokens::forget_token_in(&started.place.tokens, &started.socket);
        } else {
            super::tokens::forget(&started.place, &started.socket);
        }
        // Told to end, the jar is for no spyc to read.
        crate::handover_fault::kept();
    }
}

/// [`saved_in`] `place`'s tokens directory, else this user's: what
/// `App::listed_in_a_save` does after a save of this spyc's session.
pub fn listed_in_a_save(place: Option<&Place>, manifest: &Manifest) {
    let dir = match place {
        Some(place) => place.tokens.clone(),
        None => match super::place::tokens_dir() {
            Ok(dir) => dir,
            Err(e) => {
                crate::spyc_debug!("jar start marks: none looked for: {e:#}");
                return;
            }
        },
    };
    saved_in(&dir, manifest);
}

/// The mark at `path` says `said`.
fn mark(path: &Path, said: &[u8]) -> std::io::Result<()> {
    let _changing = changing();
    crate::state::private::write(path, said).inspect_err(|e| {
        crate::spyc_debug!("jar start: {} unmarked: {e:#}", path.display());
    })
}

/// No start is marked at `path` now.
fn unmark(path: &Path) {
    let _changing = changing();
    remove(path);
}

/// Remove the mark at `path`, [`CHANGING`] held.
fn remove(path: &Path) {
    let _ = crate::state::private::remove(path);
}

/// No spyc is starting the jar at `socket` now, whose mark is in the tokens
/// directory `dir`: its token is forgotten, or a save lists it.
pub(super) fn forget_in(dir: &Path, socket: &Path) {
    if let Some(path) = path_in(dir, socket) {
        unmark(&path);
    }
}

/// The pid of the spyc starting the jar at `socket`, when its mark names one
/// that still runs: judged by its pid, start and exact start as a saved
/// session's spyc is (`sessions::another_spyc_runs`), so the mark of a spyc
/// that died, or whose pid another process has since, names none. This
/// spyc's own mark is no other's, and a mark that doesn't read names none.
pub(super) fn starter_running(place: &Place, socket: &Path) -> Option<u32> {
    let starter = read(&path_in(&place.tokens, socket)?)?;
    crate::state::sessions::another_spyc_runs(Some(starter.pid), starter.started, starter.exact)
        .then_some(starter.pid)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::super::place::{HOLD, Place};
    use crate::fork_lock::Fork;

    fn place_in(dir: &Path) -> Place {
        Place {
            binary: PathBuf::from("/nonexistent"),
            dirs: vec![dir.join("jars")],
            tokens: dir.join("jar-tokens"),
            hold: HOLD,
            repaint_hold: Duration::from_secs(2),
        }
    }

    /// #1781: a start's mark names its spyc while that one runs, and none
    /// once it has died or its pid is another process's. This spyc's own is
    /// no other's; the session tokens' sweep leaves it, and forgetting the
    /// token, or the start's end, takes it.
    #[test]
    fn a_start_names_its_spyc_while_it_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        let socket = place.sockets().join("0123456789abcdef.sock");
        let mark = place.tokens.join(".0123456789abcdef.starting");
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        assert_eq!(super::starter_running(&place, &socket), None, "no mark");
        let mut other = std::process::Command::new("sleep")
            .arg("30")
            .fork_spawn()
            .unwrap();
        let pid = other.id();
        let mut started = None;
        crate::patience::until(
            "the other process's start",
            Duration::from_millis(20),
            || {
                started = crate::proc_group::started_epoch_secs(pid);
                started.is_some()
            },
        );
        let started = started.unwrap();
        let exact = crate::proc_group::read_of(pid).exact;
        let names = |started: u64, exact: crate::proc_group::Exact| {
            let starter = super::Starter {
                pid,
                started: Some(started),
                exact,
                start: super::Start::default(),
            };
            std::fs::write(&mark, serde_json::to_vec(&starter).unwrap()).unwrap();
        };
        names(started, exact);
        assert_eq!(super::starter_running(&place, &socket), Some(pid));
        names(started + 3600, crate::proc_group::Exact::NONE);
        assert_eq!(
            super::starter_running(&place, &socket),
            None,
            "a mark whose pid another process has"
        );
        // #1708: within the seconds' slack, the exact start tells a later
        // process with the pid from the one the mark names.
        let later = crate::proc_group::Exact {
            start_ticks: exact.start_ticks.map(|t| t + 1),
            start_us: exact.start_us.map(|us| us + 1),
            ..exact
        };
        names(started, later);
        assert_eq!(
            super::starter_running(&place, &socket),
            None,
            "a mark whose pid a later process has, within the slack"
        );
        std::fs::write(&mark, format!("{pid} {started}\n")).unwrap();
        assert_eq!(
            super::starter_running(&place, &socket),
            None,
            "a mark that doesn't read"
        );
        names(started, exact);
        other.kill().unwrap();
        other.wait().unwrap();
        assert_eq!(
            super::starter_running(&place, &socket),
            None,
            "a dead spyc's mark"
        );

        let marked = super::mark_taken(&place, &socket);
        let own: super::Starter = serde_json::from_slice(&std::fs::read(&mark).unwrap()).unwrap();
        assert_eq!(own.pid, std::process::id(), "{own:?}");
        assert_eq!(own.exact, crate::proc_group::own_exact(), "{own:?}");
        assert_eq!(
            super::starter_running(&place, &socket),
            None,
            "this spyc's own"
        );
        assert_eq!(super::super::place::sweep(&place, Duration::ZERO), 0);
        assert!(mark.exists(), "the sweep took a start's mark");
        drop(marked);
        assert!(!mark.exists(), "the start's end left its mark");
        let marked = super::mark_taken(&place, &socket);
        super::super::tokens::forget(&place, &socket);
        assert!(!mark.exists(), "the mark outlived the token");
        drop(marked);
        super::mark_taken(&place, &socket).keep();
        assert!(mark.exists(), "a start that succeeded let its mark go");
        super::forget_in(&place.tokens, &socket);
        assert!(!mark.exists(), "a take-back left the mark");
    }

    /// A session whose one tab is `tab`.
    fn session(tab: serde_json::Value) -> crate::state::sessions::Manifest {
        let mut saved = serde_json::json!({"command": "cat", "label": "cat", "cwd": "/w"});
        (saved.as_object_mut().unwrap()).extend(tab.as_object().unwrap().clone());
        crate::state::sessions::parse_manifest(serde_json::json!({
            "id": 7, "epoch_secs": 100, "saved_at": "then", "cwd": "/w", "tabs": [saved],
            "active_tab": 0, "pane_height_pct": 45, "pane_focused": true,
        }))
        .expect("a session")
    }

    /// #2539, #2585: a save made as a start was still going leaves its mark,
    /// which says what that start began, for a later save to take. #1793: a
    /// mark goes with a save that lists its tab, by its jar or, with jars off,
    /// by its id.
    #[test]
    fn a_mark_goes_with_a_save_that_says_as_much() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        let socket = place.socket("tab");
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        let path = super::path_in(&place.tokens, &socket).unwrap();
        let program = crate::pane::jar::process_of(std::process::id());
        let as_saved = |state: &str| {
            session(serde_json::json!({
                "pane_id": "tab", "jar_socket": socket, "program_state": state,
            }))
        };
        super::mark_start(&place, &socket, "tab", vec!["old".into()])
            .unwrap()
            .keep();
        super::saved_in(
            &place.tokens,
            &session(serde_json::json!({"pane_id": "old"})),
        );
        assert!(
            path.exists(),
            "a save of the tab before its restart took it"
        );
        super::saved_in(&place.tokens, &as_saved("starting"));
        assert!(path.exists(), "a save made mid-start took its start's mark");
        let mut marked = super::mark_start(&place, &socket, "tab", vec!["old".into()]).unwrap();
        marked.runs(program);
        marked.keep();
        super::saved_in(&place.tokens, &as_saved("starting"));
        assert!(
            path.exists(),
            "a save that names no program took one's mark"
        );
        super::saved_in(&place.tokens, &as_saved("running"));
        assert!(!path.exists(), "a save that lists the jar left its mark");
        super::mark_start(&place, &socket, "tab", Vec::new())
            .unwrap()
            .keep();
        super::saved_in(
            &place.tokens,
            &session(serde_json::json!({"pane_id": "tab"})),
        );
        assert!(!path.exists(), "a save that lists the tab left its mark");
    }

    /// SPYC-TRAP `jar-asked-on-disk-first`: an owner's hello goes only once the
    /// start's mark on disk no longer says that none has; where that can't be
    /// written none goes, and the error says why.
    #[test]
    fn no_owner_asks_a_jar_whose_mark_says_none_has() {
        use std::os::unix::fs::PermissionsExt as _;
        type Road = fn(&Place, &Path) -> anyhow::Result<()>;
        let roads: [(&str, Road); 3] = [
            ("connect_owner", |place, socket| {
                super::super::place::connect_owner(place, socket, Duration::from_secs(5), b"t")
                    .map(drop)
            }),
            ("connect_owner_asking", |place, socket| {
                let mut looks = 0;
                let waiting = || {
                    looks += 1;
                    looks < 100
                };
                super::super::place::connect_owner_asking(place, socket, b"t", waiting).map(drop)
            }),
            ("connect_owner_at_most", |place, socket| {
                let wait = Duration::from_secs(5);
                super::super::place::connect_owner_at_most(&place.tokens, socket, wait, b"t")
                    .map(drop)
            }),
        ];
        for (road, asks) in roads {
            let tmp = crate::pane::jar::test_dir::TestDir::new("ask");
            let place = place_in(tmp.path());
            place.prepare().unwrap();
            let socket = place.socket("tab");
            super::super::tokens::save(&place, &socket, b"t").unwrap();
            super::mark_start(&place, &socket, "tab", vec!["old".into()])
                .unwrap()
                .keep();
            let mark = super::path_in(&place.tokens, &socket).unwrap();
            let unasked = |mark: &Path| super::read(mark).expect("a mark").start.unasked;
            assert!(unasked(&mark), "premise: a new start's jar is unasked");
            let jar = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            jar.set_nonblocking(true).unwrap();

            let set = |mode| {
                let mode = std::fs::Permissions::from_mode(mode);
                std::fs::set_permissions(&place.tokens, mode).unwrap();
            };
            set(0o500);
            let said = asks(&place, &socket);
            set(0o700);
            let said = format!("{:#}", said.expect_err(road));
            assert!(
                said.contains("can't write") && said.contains(&mark.display().to_string()),
                "{road}: {said}"
            );
            assert!(jar.accept().is_err(), "{road}: the jar was asked");
            assert!(unasked(&mark), "{road}");

            jar.set_nonblocking(false).unwrap();
            let seen = std::thread::spawn(move || {
                use std::io::Read as _;
                let (mut hello, _) = jar.accept().unwrap();
                hello.read_exact(&mut [0]).unwrap();
                super::read(&mark).expect("a mark").start.unasked
            });
            assert!(asks(&place, &socket).is_err(), "{road}: no jar answers");
            assert!(
                !seen.join().unwrap(),
                "{road}: asked, and the mark says not"
            );
        }
    }

    /// A start no spyc asked ran nothing once its jar has gone with no trace.
    /// An older spyc asks and leaves the mark, so a jar killed with a program
    /// (its socket left) or one that failed (its record) isn't one.
    #[test]
    fn only_a_jar_gone_without_a_trace_ran_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("j.sock");
        let runs = crate::pane::jar::process_of(std::process::id());
        let gone = Some(crate::pane::jar::test_dir::gone_jar());
        assert!(runs.is_some(), "premise: this test's own start is read");
        let start = |jar, program, unasked| super::Start {
            tab: "b".into(),
            socket: Some(socket.clone()),
            jar,
            program,
            unasked,
            ..super::Start::default()
        };
        let ran_nothing = |jar, program, unasked| start(jar, program, unasked).ran_nothing();
        assert_eq!(
            [
                ran_nothing(gone, None, true),
                ran_nothing(gone, None, false),
                ran_nothing(gone, gone, true),
                ran_nothing(runs, None, true),
                ran_nothing(None, None, true),
            ],
            [true, false, false, false, false],
            "(gone unasked, asked, a program named, the jar running, no jar named)"
        );
        let record = spyc_jar::record::path(&socket);
        std::fs::write(&record, "").unwrap();
        assert!(!ran_nothing(gone, None, true), "a jar that failed");
        std::fs::remove_file(&record).unwrap();
        super::super::test_dir::dead_socket(&socket);
        assert!(!ran_nothing(gone, None, true), "a jar killed");
    }

    /// #2541: a take-back keeps what a crashed starter's mark says of the
    /// start, and one that fails puts that mark back: the session on disk
    /// still names the tab by the id it had before.
    #[test]
    fn a_take_back_keeps_what_the_starts_mark_says() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        let socket = place.socket("tab");
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        let left = || super::left_in(&place.tokens);
        let mut marked = super::mark_start(&place, &socket, "tab", vec!["old".into()]).unwrap();
        assert_eq!(left(), [], "a start that began nothing is one to follow");
        marked.jar_started(crate::pane::jar::process_of(std::process::id()));
        marked.keep();
        let said = left();
        assert_eq!(said.len(), 1);
        assert_eq!(
            (said[0].tab.as_str(), &said[0].replaces[..]),
            ("tab", &["old".to_string()][..])
        );
        drop(super::mark_taken(&place, &socket));
        assert_eq!(left(), said, "a take that failed took the mark");
        super::mark_taken(&place, &socket).keep();
        assert_eq!(
            left(),
            said,
            "a take-back's mark lost what the start's said"
        );
        let forget = crate::pane::earlier::Forget::default();
        super::note_replaced(&forget, &place, None, &socket);
        assert_eq!(forget.replaced(), ["old"]);
        let started = || super::mark_start(&place, &socket, "tab", vec!["old".into()]).unwrap();
        drop(started());
        assert_eq!(left(), [], "a start that failed left its mark");
        // One that failed once its jar was asked may have begun a program.
        let marked = started();
        super::asking(&place.tokens, &socket).unwrap();
        drop(marked);
        let said = left();
        assert_eq!(said.len(), 1, "the mark went with the start");
        assert!(said[0].asked(), "{said:?}");
        let marked = started();
        super::asking(&place.tokens, &socket).unwrap();
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        marked.jar_ended(&place, &socket, &forget);
        assert_eq!(left().len(), 1, "the mark went with the token");
        assert!(super::super::tokens::load(&place, &socket).is_none());
        assert!(!forget.ran_nothing());
    }
}
