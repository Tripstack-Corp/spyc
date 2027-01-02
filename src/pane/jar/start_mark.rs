//! A jar's start mark (#1781): from its socket's bind until its starter
//! connects, a new jar has no owner and describes itself as one whose owner
//! went, so another spyc's look for jars no spyc owns could take a tab a
//! running spyc is opening for an orphan. `jar::spawn` marks the start, the
//! spyc's pid and start, beside the jar's token before the jar runs, or
//! doesn't go ahead. A start that fails or panics before its jar is asked for
//! its program removes the mark ([`Marked`], but see [`unbegun`]); one that succeeds
//! keeps it until a save of the spyc's session lists the jar ([`taken_by_a_save`],
//! #1793), from when the look finds the jar by that session instead. The
//! look leaves a jar whose mark names a spyc still running
//! ([`starter_running`]). A start that fails or panics once the jar it
//! started runs tells that jar to end ([`Unfinished`], #2050): its mark says so
//! first (`told`), and stays with the jar's token until the first save made
//! once the jar and the program are known gone ([`Starter::may_go`]), by any
//! spyc once the machine has started again and no session's file names its tab, so
//! whatever stops spyc meanwhile, the next one can end that program
//! ([`told_to_end`]). No look offers such a jar, whether its starter still runs
//! or not. A jar a start took back is left as it was.
//!
//! A mark also says what the start is (#2541): the tab it is for, the ids that
//! tab had before each `^a R` since a save last listed it, and, once known,
//! the jar's process and its program's. `^a R` gives a tab a new id and a new
//! jar, so until a save lists them the session on disk names the program the
//! restart ended. A mark is on disk before its program can run, so reading a
//! session finds what a spyc that crashed there had started ([`left_beside`],
//! `state::sessions::started_since`). A spyc before 3.1 marked a restart outside
//! a jar the same way, beside no token, and such a mark is still read.
//!
//! A jar holds its program until an owner's first hello, and one no owner
//! asks goes with nothing run, so its start's mark says so until one does
//! (`unasked`, [`asking`]): a tab whose restart got no further starts again
//! ([`Start::ran_nothing`]).
//!
//! A start that waits for a slow `spyc-jar` is marked before it waits
//! ([`mark_waiting`]), in the words a start marked and gone no further has: a
//! save made meanwhile names no program, and only that mark says that nothing
//! had begun (#2563).
//!
//! A mark a crashed starter leaves goes with the jar's token
//! (`tokens::forget`: a discard, an ending, the sweep of the jar's stale
//! socket, once the program the mark names has ended, [`names_what_runs`]), or
//! when a spyc takes the jar back (`take::try_once`), whose mark keeps what it
//! says of the start. A dead spyc's mark names no owner meanwhile, so a jar no
//! saved session leads to is offered as before.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use super::JarProcess;
use super::place::Place;
use crate::pane::earlier::{Forget, LeftToEnd};
use crate::proc_group::Exact;
use crate::proc_group::table::{self, Table, Whereabouts};
use crate::state::sessions::{Manifest, OtherSaves, SavedProgramState, SavedTab};

mod asked;
pub use asked::{AskedMarks, mark_asked};
mod by_a_save;
use by_a_save::{taken_beside, taken_by_a_save};
mod elsewhere;
pub use elsewhere::{RunElsewhere, run_by_no_other};
#[cfg(test)]
mod elsewhere_tests;
mod ours;
use ours::{Last, Writer, written};
#[cfg(test)]
mod two_starts_tests;
mod unbegun;
pub use unbegun::beside;
#[cfg(test)]
mod unbegun_tests;
mod waiting;
pub use waiting::mark_waiting;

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
    /// The process table the pid above is in, none on an older spyc's mark:
    /// only a pid of this one can be told to have gone (#1848).
    #[serde(flatten)]
    table: Table,
}

impl Starter {
    /// This spyc, starting `start`.
    fn this(start: Start) -> Self {
        Self {
            pid: std::process::id(),
            started: crate::proc_group::own_start_secs(),
            exact: crate::proc_group::own_exact(),
            start,
            table: table::here(),
        }
    }

    /// Whether a fact shows that the spyc that made it has gone: it ran in this
    /// process table, or in an earlier boot of this machine. An `:upgrade` in
    /// place keeps the pid and its start, and ends every start of the spyc it
    /// replaced: a mark of this process, at `path`, that this one never wrote.
    fn starter_gone(&self, path: &Path) -> bool {
        match table::judge(&self.table, &table::here()) {
            Whereabouts::Here if self.is_this() => !written().contains_key(path),
            Whereabouts::Here => {
                !crate::state::sessions::another_spyc_runs(Some(self.pid), self.started, self.exact)
            }
            Whereabouts::EarlierBoot => true,
            Whereabouts::Elsewhere => false,
        }
    }

    /// Its spyc's pid, when that is another one, still running.
    fn names_another_running(&self) -> Option<u32> {
        crate::state::sessions::another_spyc_runs(Some(self.pid), self.started, self.exact)
            .then_some(self.pid)
    }

    fn is_this(&self) -> bool {
        self.pid == std::process::id() && self.exact == crate::proc_group::own_exact()
    }

    /// Whether a fact shows that its jar has gone: this spyc started it, and it
    /// has been reaped, or nothing holds its lock file, which is there (SPYC-TRAP
    /// `jar-gone-on-evidence`). Waits for nothing.
    fn jar_gone(&self) -> bool {
        let reaped = |jar: JarProcess| self.is_this() && !super::runs(jar);
        self.start.jar.is_some_and(reaped) || self.start.socket.as_deref().is_some_and(lock_is_free)
    }

    /// Whether a save may take a failed start's mark, and its jar's token: its
    /// jar has gone, and so has the program it names. A save that names that
    /// program is not enough: once its tab is closed, no save does.
    fn may_go(&self) -> bool {
        self.of_an_earlier_boot() && !self.shows_life()
            || self.jar_gone() && self.start.program.is_none_or(ended)
    }

    /// Whether what it names is seen to run here: a cloned machine that shares
    /// this one's home has its name, so its marks read as an earlier boot's.
    fn shows_life(&self) -> bool {
        let held = |s: &Path| spyc_jar::lock::state(s) == spyc_jar::lock::LockState::Held;
        self.start.jar.is_some_and(super::runs)
            || self.start.program.is_some_and(|program| !ended(program))
            || self.start.socket.as_deref().is_some_and(held)
    }

    /// Whether the machine has started again since: nothing it names runs, though
    /// the folder its jar's lock was in has gone too (#2639).
    fn of_an_earlier_boot(&self) -> bool {
        table::judge(&self.table, &table::here()) == Whereabouts::EarlierBoot
    }

    /// Whether it is a failed start's of an earlier boot that no session's file in
    /// `others` leads to, by the tab's id or one it had before: no spyc that
    /// made it is left to take it.
    fn left_by_an_earlier_boot(&self, others: &OtherSaves) -> bool {
        self.start.told && self.of_an_earlier_boot() && {
            let mut ids = self.start.replaces.clone();
            ids.push(self.start.tab.clone());
            !others.name(&ids)
        }
    }
}

fn lock_is_free(socket: &Path) -> bool {
    spyc_jar::lock::state(socket) == spyc_jar::lock::LockState::Free
}

/// Whether nothing of `program` runs.
fn ended(program: JarProcess) -> bool {
    crate::proc_group::left_of_exactly(program.pid, program.started, program.exact).is_empty()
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
    /// The jar's socket: none for a start outside a jar, as a spyc before 3.1
    /// made one, or where its path isn't text.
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
    /// The start failed once its jar ran, and the jar was told to end. An
    /// older spyc reads past it, and takes the jar for any other.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub told: bool,
    /// The spyc that made the mark, its pid and exact start, as [`left_in`]
    /// reads them beside this.
    #[serde(skip)]
    pub by: Option<(u32, Exact)>,
}

impl Start {
    /// A start of `tab`, which had the ids `replaces` before, in a jar at
    /// `socket` that no owner has asked.
    fn unasked_at(socket: &Path, tab: &str, replaces: Vec<String>) -> Self {
        Self {
            tab: tab.to_string(),
            replaces,
            socket: socket.to_str().map(PathBuf::from),
            unasked: true,
            ..Self::default()
        }
    }

    /// Whether it may have started anything: a spyc that crashed between the
    /// mark and the jar started nothing, and the tab is still the one the
    /// save names. A jar it had no time to name has bound its socket since.
    pub fn began(&self) -> bool {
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
        self.jar.is_some_and(|jar| !super::runs(jar)) && self.left_no_trace()
    }

    /// Whether the start got no further than its mark: it names no jar, and
    /// none is where its jar would be. The mark is written once the program the
    /// tab had is found ended, so nothing of the tab runs, once the spyc that
    /// made the mark has gone too, as it has for a start [`left_in`] gives
    /// (#2563).
    pub fn got_no_further(&self) -> bool {
        let locked = |s: &PathBuf| spyc_jar::lock::state(s) == spyc_jar::lock::LockState::Held;
        self.jar.is_none() && self.left_no_trace() && !self.socket.as_ref().is_some_and(locked)
    }

    /// Whether no spyc asked its jar for a program, and no jar's socket or
    /// record is where it would be.
    fn left_no_trace(&self) -> bool {
        let no_trace = |s: &PathBuf| {
            super::socket_state(s) == super::SocketState::Missing
                && spyc_jar::record::path(s).symlink_metadata().is_err()
        };
        self.unasked && self.program.is_none() && self.socket.as_ref().is_some_and(no_trace)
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
            "can't restore the tab: spyc can't write {}",
            self.0.display()
        )
    }
}

/// An owner's hello is about to go to the jar at `socket`, which may start its
/// program on it: its start's mark, in the tokens directory `dir`, stops
/// saying that none has. No hello goes when it can't be written, nor when that
/// mark is of a jar whose token isn't `token`, the asker's: one started in the
/// place of the jar it was to ask ([`ours::Replaced`]).
pub(super) fn asking(dir: &Path, socket: &Path, token: &[u8]) -> anyhow::Result<()> {
    let Some(path) = path_in(dir, socket) else {
        return Ok(());
    };
    let _step = crate::handover_fault::step();
    let _changing = changing();
    let Some(mut said) = read(&path).filter(|said| said.start.unasked) else {
        return Ok(());
    };
    ours::still_its(dir, socket, token)?;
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
    /// It is a jar's start, no take-back of one, and may have begun something.
    starts: bool,
    kept: bool,
    writer: Writer,
}

impl Drop for Marked {
    fn drop(&mut self) {
        let Some(path) = self.path.as_deref() else {
            return;
        };
        // Before the marks are held, which other starts write to.
        let link = (!self.kept).then(|| unbegun::links(path, &self.starter.start));
        let _changing = changing();
        if !self.writer.lets_go(path) || self.kept {
            return;
        }
        match self.before.take() {
            Some(before) => _ = mark_held(path, &before, self.writer.over()),
            None if self.starts && read(path).is_some_and(|said| said.start.asked()) => {}
            None => unbegun::is_over(path, link.flatten()),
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
            writer: Writer::new(),
        }
    }

    /// Say in it what has come since, or go on without. A mark another start has
    /// written there meanwhile is that one's.
    fn write(&self) {
        let _changing = changing();
        if (self.path.as_deref()).is_some_and(|path| self.writer.has(path)) {
            let _ = self.takes_its_path();
        }
    }

    /// Write it, whatever is there, [`CHANGING`] held.
    fn takes_its_path(&self) -> anyhow::Result<()> {
        let path = self.path.as_deref().context("a socket without a name")?;
        let said = serde_json::to_vec(&self.starter)?;
        mark_held(path, &said, self.writer.goes_on())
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

    /// The start failed and `jar::spawn` has reaped its jar. One that no
    /// owner's hello had gone to, as the mark on disk says, ran nothing, nor
    /// did one that `ran_nothing`, by its refusal or its exit
    /// (`welcome::start_refused`, `welcome::ran_nothing`): the mark goes. Else
    /// what it ran may run on, and the mark on disk, which says that it was
    /// asked, is never taken off it. Its token is `start_token`'s to give back.
    pub(super) fn jar_ended(mut self, forget: &Forget, ran_nothing: bool) {
        let own = (self.path.as_deref()).filter(|path| self.writer.has(path));
        if !ran_nothing && !own.and_then(read).is_some_and(|said| said.start.unasked) {
            self.keep();
            return;
        }
        self.starts &= !ran_nothing;
        forget.never_asked();
    }

    /// The jar of this start, at `socket` in `place`, has welcomed it as the
    /// process `jar`, its program running as `program`, and `connect` takes that
    /// jar. The mark names the program first: a spyc that crashes now leaves it
    /// running. Where `connect` fails, the jar is told to end ([`Unfinished`]).
    pub(super) fn connects(
        mut self,
        (place, socket): (&Place, &Path),
        (jar, program): (Option<JarProcess>, Option<JarProcess>),
        forget: &Forget,
        connect: impl FnOnce() -> anyhow::Result<super::Jarred>,
    ) -> anyhow::Result<super::Jarred> {
        self.runs(program);
        let unfinished = Unfinished(Some(Started {
            place: place.clone(),
            socket: socket.to_path_buf(),
            signals: None,
            left: LeftToEnd { jar, program },
            forget: forget.clone(),
        }));
        let jarred = connect()?;
        unfinished.finished();
        self.keep();
        Ok(jarred)
    }

    /// The start succeeded: the mark stays until a save of this spyc's
    /// session lists the tab ([`taken_by_a_save`]), so no look finds the jar
    /// unmarked and unlisted while this spyc runs, though it stops before it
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
    let start = Start::unasked_at(socket, tab, replaces);
    let mut marked = Marked::new(path_in(&place.tokens, socket), start, None);
    marked.starts = true;
    let written = {
        let _changing = changing();
        marked.takes_its_path()
    };
    if let Err(e) = written {
        // A mark there now is an earlier start's: this one wrote nothing. The
        // token is `start_token`'s to give back.
        marked.keep();
        return Err(e.context("can't start the tab's jar: spyc can't save a record of it"));
    }
    // A test holds the start here, marked and its jar not yet started.
    crate::pause::at("jar-marked");
    Ok(marked)
}

/// Mark the jar at `socket` whose token is `token` as this spyc's to take back,
/// keeping what a mark there says of its start. Where another start has the
/// place of that jar by now, the mark is that one's, and this writes none.
pub(super) fn mark_taken(place: &Place, socket: &Path, token: &[u8]) -> Marked {
    let _changing = changing();
    let path = path_in(&place.tokens, socket)
        .filter(|_| ours::still_its(&place.tokens, socket, token).is_ok());
    let said = path.as_deref().and_then(super::tokens::read_own);
    let start = said.as_deref().and_then(starter_in).map(|s| s.start);
    let before = said.filter(|_| start.as_ref().is_some_and(|s| !s.tab.is_empty()));
    // Taken back, its program is a tab's again.
    let start = Start {
        told: false,
        ..start.unwrap_or_default()
    };
    let marked = Marked::new(path, start, before);
    let _ = marked.takes_its_path();
    marked
}

#[cfg(test)]
pub mod before_3_1 {
    use super::{JarProcess, Marked, Start, path_of_tab};

    /// The mark a spyc before 3.1 left of a start outside a jar, of `tab`,
    /// which had the ids `replaces` before: beside no token, and it names
    /// `program`.
    pub fn mark_outside_a_jar(tab: &str, replaces: Vec<String>, program: Option<JarProcess>) {
        let dir = crate::pane::jar::place::tokens_dir().expect("a tokens directory");
        let start = Start {
            tab: tab.to_string(),
            replaces,
            ..Start::default()
        };
        let mut marked = Marked::new(Some(path_of_tab(&dir, tab)), start, None);
        {
            let _changing = super::changing();
            marked.takes_its_path().unwrap();
        }
        marked.runs(program);
        marked.keep();
    }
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

/// The ids the tab `tab` had before, as the mark of its last start in `place`
/// (this user's when `None`) says: a stand-in for a tab restored started
/// nothing that read them (#2540).
pub fn replaced_before(place: Option<&Place>, tab: &str) -> Vec<String> {
    let dir = match place {
        Some(place) => Some(place.tokens.clone()),
        None => super::place::tokens_dir().ok(),
    };
    let said = dir.and_then(|dir| read(&path_of_tab(&dir, tab)));
    said.map_or_else(Vec::new, |said| said.start.replaces)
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
/// of a spyc that crashed before a save named them among them: each that may
/// have started something, and each that shows it started nothing.
pub fn left_beside(sessions: &Path) -> Vec<Start> {
    left_in(&sessions.with_file_name("jar-tokens"))
}

/// [`left_beside`], in the tokens directory `dir`.
pub fn left_in(dir: &Path) -> Vec<Start> {
    left((marks_in(dir).into_iter()).filter_map(|path| read(&path).map(|said| (path, said))))
}

fn left(marks: impl IntoIterator<Item = (PathBuf, Starter)>) -> Vec<Start> {
    (marks.into_iter())
        .filter(|(_, said)| !said.start.tab.is_empty())
        .filter(|(path, said)| {
            said.start.began() || (said.start.got_no_further() && said.starter_gone(path))
        })
        .map(|(_, said)| Start {
            by: Some((said.pid, said.exact)),
            ..said.start
        })
        .collect()
}

/// Every mark's path in the tokens directory `dir`.
fn marks_in(dir: &Path) -> Vec<PathBuf> {
    (crate::state::private::list(dir).into_iter().flatten())
        .filter(|e| e.name.to_str().is_some_and(is_mark))
        .map(|e| e.path)
        .collect()
}

/// Whether `name` is a mark's file name ([`path_in`]).
fn is_mark(name: &str) -> bool {
    name.starts_with('.') && name.ends_with(".starting")
}

/// A save has taken what the mark at `path` says, `said`, [`CHANGING`] held:
/// the mark goes, but a failed start's only once it may ([`Starter::may_go`]),
/// its jar's token before it, so the last to go is what names the program. The
/// mark of another spyc that runs stays: that spyc is starting the tab, and
/// only its own save says as much (#2743). So does one whose start is still under
/// way in this spyc, which this save may be older than.
fn take_mark(dir: &Path, path: &Path, said: Option<Starter>) {
    let another = said.as_ref().and_then(Starter::names_another_running);
    if another.is_some() || ours::is_under_way(path) {
        return;
    }
    if let Some(said) = said.filter(|s| s.start.told) {
        if !said.may_go() {
            return;
        }
        if let Some(socket) = said.start.socket.as_deref() {
            return forget_told(dir, socket, path, false);
        }
    }
    remove(path);
}

/// The jar at `socket`, told to end by its failed start, has gone: its token
/// goes, then its mark at `path`, unless that one [`links`], [`CHANGING`] held.
fn forget_told(dir: &Path, socket: &Path, path: &Path, links: bool) {
    let _step = crate::handover_fault::step();
    if !super::tokens::forget_token_in(dir, socket) {
        return;
    }
    crate::handover_fault::reached(crate::handover_fault::Point::StartForgotten);
    if !links {
        remove(path);
    }
}

/// The end of the jar at `socket` was seen: one its failed start told to end
/// needs no token in `place`, nor its mark.
pub(super) fn end_seen(place: &Place, socket: &Path) {
    let Some(path) = path_in(&place.tokens, socket) else {
        return;
    };
    let links = links(&place.tokens, &path);
    let _changing = changing();
    if read(&path).is_some_and(|said| said.start.told) {
        forget_told(&place.tokens, socket, &path, links);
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

/// A start from when its jar has welcomed it until its pane is made, or a
/// capture's host is ready to land (#2050, #2137). Dropped before then,
/// because the start failed or panicked on its worker, it tells the jar to end
/// its program, over another connection where its own is what failed. The
/// jar's token and the start's mark stay until the jar is known gone, the mark
/// saying that it was told, so no look offers it; where the jar and its
/// program have gone by now, both go at once. A capture's follow the same
/// rule. A jar the start took back is not its own: it is left running, its
/// token kept. A panic that ends spyc is a crash and does neither (SPYC-TRAP
/// `panic-severs-jars`).
#[must_use = "dropping it ends the jar it holds at once"]
pub struct Unfinished(Option<Started>);

/// The jar a start started, and what reaches its program.
struct Started {
    place: Place,
    socket: PathBuf,
    /// The start's own connection to it; none where that is what failed.
    signals: Option<super::Signals>,
    left: LeftToEnd,
    /// The tab's, or the capture's, which says what this start left.
    forget: Forget,
}

impl super::Jarred {
    /// What the start that made this leaves if it fails from here.
    pub(in crate::pane) const fn left_to_end(&self) -> LeftToEnd {
        LeftToEnd {
            jar: self.process,
            program: self.program,
        }
    }
}

impl Unfinished {
    /// A start that holds no jar of its own: one with no jar, or one that
    /// took a program back.
    pub const NONE: Self = Self(None);

    /// The start `forget` is of, in `place`, whose jar is at `socket`, `left`
    /// if it fails, its program reached through `signals`: armed unless it
    /// `took_back` a program already in that jar.
    pub fn for_started_jar(
        place: Option<&Place>,
        socket: Option<&Path>,
        signals: Option<super::Signals>,
        took_back: bool,
        left: LeftToEnd,
        forget: &Forget,
    ) -> Self {
        match (place, socket, signals) {
            (Some(place), Some(socket), Some(signals)) if !took_back => Self(Some(Started {
                place: place.clone(),
                socket: socket.to_path_buf(),
                signals: Some(signals),
                left,
                forget: forget.clone(),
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
        let Started {
            place,
            socket,
            signals,
            left,
            forget,
        } = started;
        forget.leaves(left, socket.clone());
        let gone = left.jar.is_some_and(|jar| !super::runs(jar)) || lock_is_free(&socket);
        if gone && left.program.is_some_and(ended) {
            super::tokens::forget(&place, &socket);
        } else {
            // On disk before the kill goes: a spyc that died between the two
            // would leave a program that ends as one to take back.
            say_told(&place.tokens, &socket);
            // A test holds the start here, its jar's kill not yet queued.
            crate::pause::at("jar-told-marked");
            match signals {
                Some(signals) => _ = signals.send(spyc_jar::proto::JarSignal::Kill),
                None => end_over_another(&place, socket.clone(), left),
            }
        }
        crate::spyc_debug!(
            "jar start: {} told to end: the start failed once the jar ran",
            socket.display()
        );
        crate::handover_fault::kept();
    }
}

/// The start's connection to the jar at `socket` has failed: end what it `left`
/// there over another, asked for as long as a jar may be silent. A jar still
/// untold then has its mark and its token, by which a `spyc -r` tells it.
fn end_over_another(place: &Place, socket: PathBuf, left: LeftToEnd) {
    let jar = super::LeftJar::new(socket, left.jar, left.program, place.tokens.clone());
    if let Err(e) = jar.end_its_program(std::time::Duration::ZERO, || None) {
        crate::spyc_debug!("jar start: {} not seen to end: {e:#}", jar.socket.display());
    }
}

/// The start of the jar at `socket` failed, and the jar is told to end: its
/// mark, in the tokens directory `dir`, says so. Where that can't be written, a
/// look may offer the jar: its token is kept all the same.
fn say_told(dir: &Path, socket: &Path) {
    let Some(path) = path_in(dir, socket) else {
        return;
    };
    let _changing = changing();
    let Some(mut said) = read(&path) else {
        return;
    };
    said.start.told = true;
    let written = serde_json::to_vec(&said)
        .map_err(std::io::Error::from)
        .and_then(|said| crate::state::private::write(&path, &said));
    if let Err(e) = written {
        crate::spyc_debug!("jar start: {} doesn't say it failed: {e:#}", path.display());
    }
}

/// Whether the jar at `socket` was told to end by a start of it that failed,
/// as its mark in `place` (this user's when `None`) says, whether or not the
/// spyc that wrote it runs.
pub fn told_to_end(place: Option<&Place>, socket: &Path) -> bool {
    let dir = match place {
        Some(place) => place.tokens.clone(),
        None => match super::place::tokens_dir() {
            Ok(dir) => dir,
            Err(_) => return false,
        },
    };
    (path_in(&dir, socket).and_then(|path| read(&path))).is_some_and(|said| said.start.told)
}

/// Whether the mark of the jar at `socket`, one of `place`'s, names a program of
/// which something still runs: for one no save names, the last word of it.
pub(super) fn names_what_runs(place: &Place, socket: &Path) -> bool {
    path_in(&place.tokens, socket)
        .and_then(|path| read(&path)?.start.program)
        .is_some_and(|program| !ended(program))
}

/// [`taken_by_a_save`] `place`'s tokens directory, else this user's: what
/// `App::listed_in_a_save` does after a save of this spyc's session. The other
/// sessions' files, `others` where they were read ahead, which may name a tab by
/// an id it had before; `None` where this user's directory can't be told.
pub fn listed_in_a_save(
    place: Option<&Place>,
    manifest: &Manifest,
    others: Option<OtherSaves>,
) -> Option<OtherSaves> {
    let dir = tokens_of(place)?;
    Some(match others {
        Some(others) => taken_beside(&dir, manifest, others),
        None => taken_by_a_save(&dir, manifest),
    })
}

/// The files of the sessions but `own`, which has just been saved, read where a
/// mark in the tokens directory `dir` may have that save ask them ([`listed_in_a_save`]): up to as many as there
/// may be sessions, so the autosave's worker reads them and not the loop.
pub fn others_read_ahead(dir: &Path, own: u64) -> OtherSaves {
    let others = OtherSaves::beside(dir, Some(own));
    if !marks_in(dir).is_empty() {
        others.read_ahead();
    }
    others
}

/// `place`'s tokens directory, else this user's, where that can be told.
pub fn tokens_of(place: Option<&Place>) -> Option<PathBuf> {
    match place {
        Some(place) => Some(place.tokens.clone()),
        None => (super::place::tokens_dir())
            .inspect_err(|e| crate::spyc_debug!("jar start marks: none looked for: {e:#}"))
            .ok(),
    }
}

/// The mark at `path` says `said`.
#[cfg(test)]
fn mark(path: &Path, said: &[u8]) -> std::io::Result<()> {
    let _changing = changing();
    mark_held(path, said, Writer::new().over())
}

/// The mark at `path` says `said`, as `last` wrote it, [`CHANGING`] held: every
/// mark is written here but what a jar's asker or its failed start's end adds
/// ([`asking`], [`say_told`]).
fn mark_held(path: &Path, said: &[u8], last: Last) -> std::io::Result<()> {
    written().insert(path.to_path_buf(), last);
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
/// directory `dir`: its token is forgotten. A mark that [`links`] stays.
pub(super) fn forget_in(dir: &Path, socket: &Path) {
    if let Some(path) = path_in(dir, socket).filter(|path| !links(dir, path)) {
        unmark(&path);
    }
}

/// Whether the mark at `path`, in the tokens directory `dir`, is of a tab whose
/// program has ended, or began none, and that a session's file names by an id it
/// had before.
///
/// SPYC-TRAP(restarts-mark-outlives-its-save): without it that session and the
/// tab's own would each start the tab.
fn links(dir: &Path, path: &Path) -> bool {
    read(path).is_some_and(|said| {
        (said.start.program.map_or(!said.start.asked(), ended))
            && OtherSaves::beside(dir, None).name(&said.start.replaces)
    })
}

/// The pid of the spyc starting the jar at `socket`, when its mark names one
/// that still runs: judged by its pid, start and exact start as a saved
/// session's spyc is (`sessions::another_spyc_runs`), so the mark of a spyc
/// that died, or whose pid another process has since, names none. This
/// spyc's own mark is no other's, and a mark that doesn't read names none.
pub(super) fn starter_running(place: &Place, socket: &Path) -> Option<u32> {
    starter_running_in(&place.tokens, socket)
}

/// [`starter_running`], its mark in the tokens directory `dir`.
pub(super) fn starter_running_in(dir: &Path, socket: &Path) -> Option<u32> {
    read(&path_in(dir, socket)?)?.names_another_running()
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
                table: super::table::here(),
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

        let marked = super::mark_taken(&place, &socket, b"t");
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
        let marked = super::mark_taken(&place, &socket, b"t");
        super::super::tokens::forget(&place, &socket);
        assert!(!mark.exists(), "the mark outlived the token");
        drop(marked);
        super::mark_taken(&place, &socket, b"t").keep();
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
    /// mark goes with a save that lists its tab, by its jar or, as a spyc
    /// before 3.1 could run it with none, by its id.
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
        super::taken_by_a_save(
            &place.tokens,
            &session(serde_json::json!({"pane_id": "old"})),
        );
        assert!(
            path.exists(),
            "a save of the tab before its restart took it"
        );
        super::taken_by_a_save(&place.tokens, &as_saved("starting"));
        assert!(path.exists(), "a save made mid-start took its start's mark");
        let mut marked = super::mark_start(&place, &socket, "tab", vec!["old".into()]).unwrap();
        marked.runs(program);
        marked.keep();
        super::taken_by_a_save(&place.tokens, &as_saved("starting"));
        assert!(
            path.exists(),
            "a save that names no program took one's mark"
        );
        super::taken_by_a_save(&place.tokens, &as_saved("running"));
        assert!(!path.exists(), "a save that lists the jar left its mark");
        super::mark_start(&place, &socket, "tab", Vec::new())
            .unwrap()
            .keep();
        super::taken_by_a_save(
            &place.tokens,
            &session(serde_json::json!({"pane_id": "tab"})),
        );
        assert!(!path.exists(), "a save that lists the tab left its mark");
    }

    /// #2743: a save that lists a tab or a task another running spyc is
    /// starting leaves that spyc's mark, of the tab as it is and as it was
    /// before a restart: only that spyc's own save says as much. Once that spyc
    /// has gone, the save takes the mark.
    #[test]
    fn a_save_leaves_the_mark_of_another_spyc_that_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        let mut other = std::process::Command::new("sleep")
            .arg("60")
            .fork_spawn()
            .unwrap();
        let spyc = crate::pane::jar::process_of(other.id()).expect("premise: its start reads");
        let mark = |tab: &str, replaces: &[&str]| {
            let starter = super::Starter {
                pid: spyc.pid,
                started: Some(spyc.started),
                exact: spyc.exact,
                start: super::Start {
                    replaces: replaces.iter().map(ToString::to_string).collect(),
                    ..super::Start::unasked_at(&place.socket(tab), tab, Vec::new())
                },
                table: super::table::here(),
            };
            let path = super::path_of_tab(&place.tokens, tab);
            crate::state::private::make_dir(&place.tokens).unwrap();
            crate::state::private::write(&path, &serde_json::to_vec(&starter).unwrap()).unwrap();
            path
        };
        let marks = [mark("tab", &["old"]), mark("old", &[]), mark("task", &[])];
        let mut saved = session(serde_json::json!({
            "pane_id": "tab", "jar_socket": place.socket("tab"), "program_state": "ended",
        }));
        saved.tasks.push(crate::state::sessions::SavedTask {
            title: "task".into(),
            cmd_display: "task".into(),
            jar_socket: place.socket("task"),
        });
        let left = || marks.each_ref().map(|path| path.exists());
        super::taken_by_a_save(&place.tokens, &saved);
        assert_eq!(left(), [true; 3], "(tab, before its restart, task)");
        other.kill().unwrap();
        other.wait().unwrap();
        super::taken_by_a_save(&place.tokens, &saved);
        assert_eq!(left(), [false; 3], "its spyc gone");
    }

    /// #2540: a restarted tab's program ends, as at a quit, and its jar's token is
    /// forgotten. The mark stays while a session's file names the tab by the id
    /// before, or that session and the tab's own would each start it.
    #[test]
    fn an_ended_restarts_mark_stays_while_a_session_names_the_id_before() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        let sessions = place.tokens.with_file_name("sessions");
        crate::state::private::make_dir(&sessions).unwrap();
        crate::state::private::make_dir(&place.tokens).unwrap();
        let named = sessions.join("7.json");
        let path = super::path_of_tab(&place.tokens, "new");
        let start = super::Start {
            program: Some(crate::pane::jar::test_dir::gone_jar()),
            ..super::Start::unasked_at(&place.socket("new"), "new", vec!["old".into()])
        };
        let said = serde_json::to_vec(&super::Starter::this(start)).unwrap();
        super::mark(&path, &said).unwrap();
        std::fs::write(&named, r#"{"pane_id":"old"}"#).unwrap();
        super::forget_in(&place.tokens, &place.socket("new"));
        assert!(path.exists(), "nothing links the two sessions' tab");
        std::fs::remove_file(&named).unwrap();
        super::forget_in(&place.tokens, &place.socket("new"));
        assert!(!path.exists(), "no session names it so");
    }

    /// #2571: another session's file names the tab by the id it has. Once the
    /// tab's own save says that its program ended, a mark of that start says no
    /// more, and left there it is read into the other file: a tab saved ended
    /// would start its command, and one whose program ended before spyc could
    /// read which it was could never start again.
    #[test]
    fn a_mark_goes_once_its_own_save_says_that_its_program_ended() {
        use crate::pane::earlier::Earlier;
        use crate::state::sessions::SavedProgramState;
        let gone = crate::pane::jar::test_dir::gone_jar();
        for (program, older_state) in [(Some(gone), "ended"), (None, "running")] {
            let tmp = tempfile::tempdir().unwrap();
            let place = place_in(tmp.path());
            let sessions = place.tokens.with_file_name("sessions");
            crate::state::private::make_dir(&sessions).unwrap();
            crate::state::private::make_dir(&place.tokens).unwrap();
            let before = crate::pane::jar::JarProcess { started: 2, ..gone };
            let older = session(serde_json::json!({
                "pane_id": "tab", "jar_socket": place.socket("tab"),
                "program_state": older_state, "jar_process": before, "jar_program": before,
            }));
            crate::state::sessions::save_session_in(&sessions, &older).unwrap();
            let path = super::path_of_tab(&place.tokens, "tab");
            let start = super::Start {
                jar: Some(gone),
                program,
                unasked: false,
                ..super::Start::unasked_at(&place.socket("tab"), "tab", Vec::new())
            };
            let said = serde_json::to_vec(&super::Starter::this(start)).unwrap();
            super::mark(&path, &said).unwrap();
            let own = |state: &str| {
                let mut own = session(serde_json::json!({
                    "pane_id": "tab", "jar_socket": place.socket("tab"),
                    "program_state": state, "jar_process": gone, "jar_program": program,
                }));
                own.id = 8;
                own
            };
            super::taken_by_a_save(&place.tokens, &own("running"));
            assert!(path.exists(), "premise: it stays while its program may run");
            super::taken_by_a_save(&place.tokens, &own("ended"));
            let read = crate::state::sessions::load_manifests_in(&sessions);
            let tab = &read[0].projects[0].tabs[0];
            assert_eq!(
                tab.program_state == SavedProgramState::Ended,
                older_state == "ended",
                "how the older save reads"
            );
            let starts = Earlier::of_saved(tab).shown_ended();
            assert!(starts.is_ok(), "withheld for good: {starts:?}");
        }
    }

    /// #2563: a start that waits for `spyc-jar` is marked as one that got no
    /// further. The mark stays over a save older than the tab and one made as it
    /// waits, goes if the start does, and says so no longer, and stays, once the
    /// jar is asked. An earlier start's mark is left as it is.
    #[test]
    fn a_start_that_waits_is_marked_until_it_fails_or_its_jar_is_asked() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        let socket = place.socket("tab");
        let path = super::path_in(&place.tokens, &socket).unwrap();
        let forget = crate::pane::earlier::Forget::default();
        forget.of_tab("tab");
        forget.replacing(["old".to_string()]);
        let waits = || super::mark_waiting(Some(&place), &forget, None);
        let said = || super::read(&path).map(|said| said.start);

        let waiting = waits().expect("a mark");
        let marked = said().expect("on disk");
        assert_eq!(
            (marked.tab.as_str(), &marked.replaces[..]),
            ("tab", &["old".to_string()][..])
        );
        assert!(marked.got_no_further() && !marked.began(), "{marked:?}");
        assert_eq!(super::left_in(&place.tokens), [], "its spyc runs");
        super::written().remove(&path);
        let marked = super::Start {
            by: Some((std::process::id(), crate::proc_group::own_exact())),
            ..marked
        };
        assert_eq!(super::left_in(&place.tokens), [marked], "upgraded since");
        let another = serde_json::json!({"pane_id": "another"});
        let starting = serde_json::json!({"pane_id": "tab", "program_state": "starting"});
        for save in [another, starting] {
            super::taken_by_a_save(&place.tokens, &session(save.clone()));
            assert!(path.exists(), "taken by a save of {save}");
        }
        drop(waiting);
        assert!(!path.exists(), "a start that failed left its mark");

        let waiting = waits().expect("a mark");
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        super::mark_start(&place, &socket, "tab", vec!["old".into()])
            .unwrap()
            .keep();
        super::asking(&place.tokens, &socket, b"t").unwrap();
        drop(waiting);
        let marked = said().expect("a jar that was asked left no mark");
        assert!(!marked.got_no_further(), "{marked:?}");

        assert!(
            waits().is_none(),
            "an earlier start's mark was written over"
        );
        assert_eq!(said(), Some(marked));

        // A jar's that was asked, or taken back, and has gone: no start's.
        let asked_by = |starter: &super::Starter| {
            super::mark(&path, &serde_json::to_vec(starter).unwrap()).unwrap();
        };
        let mut starter = super::Starter::this(super::Start::default());
        asked_by(&starter);
        let waiting = waits().expect("the mark of a jar asked says nothing of a start");
        assert!(said().is_some_and(|said| said.got_no_further()));
        drop(waiting);
        // A start that waited in a spyc gone since: this one waits now.
        let start = super::Start::unasked_at(&socket, "tab", vec!["older".into()]);
        let mut gone = super::Starter::this(start);
        gone.pid = u32::MAX / 2;
        asked_by(&gone);
        let waiting = waits().expect("a gone spyc's waiting start is made again");
        let marked = super::read(&path).expect("on disk");
        assert!(marked.is_this(), "{marked:?}");
        assert_eq!(marked.start.replaces, ["old", "older"]);
        drop(waiting);
        let runs = crate::pane::jar::process_of(std::os::unix::process::parent_id());
        let runs = runs.expect("premise: this test's parent's start is read");
        (starter.pid, starter.started, starter.exact) = (runs.pid, Some(runs.started), runs.exact);
        asked_by(&starter);
        assert!(waits().is_none(), "another running spyc's was written over");
        std::fs::remove_dir_all(&place.tokens).unwrap();
        std::fs::write(&place.tokens, "in the way").unwrap();
        assert!(waits().is_none(), "nothing could be written");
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
                super::super::place::connect_owner(
                    &place.tokens,
                    socket,
                    Duration::from_secs(5),
                    b"t",
                )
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
        drop(super::mark_taken(&place, &socket, b"t"));
        assert_eq!(left(), said, "a take that failed took the mark");
        super::mark_taken(&place, &socket, b"t").keep();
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
        super::asking(&place.tokens, &socket, b"t").unwrap();
        drop(marked);
        let said = left();
        assert_eq!(said.len(), 1, "the mark went with the start");
        assert!(said[0].asked(), "{said:?}");
        let marked = started();
        super::asking(&place.tokens, &socket, b"t").unwrap();
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        marked.jar_ended(&forget, false);
        super::super::tokens::put_back(&place, &socket, None).unwrap();
        assert_eq!(left().len(), 1, "the mark went with the token");
        assert!(super::super::tokens::load(&place, &socket).is_none());
        assert!(!forget.ran_nothing());
        // Asked, and its jar refused: it couldn't start the program.
        let marked = started();
        super::asking(&place.tokens, &socket, b"t").unwrap();
        marked.jar_ended(&forget, true);
        assert_eq!(left(), [], "a refused start left its mark");
        assert!(forget.ran_nothing());
    }

    /// A failed start's mark, `starter`'s, beside its jar's token.
    fn failed(place: &Place, socket: &Path, starter: &super::Starter) -> PathBuf {
        let path = super::path_in(&place.tokens, socket).unwrap();
        super::super::tokens::save(place, socket, b"t").unwrap();
        std::fs::write(&path, serde_json::to_vec(starter).unwrap()).unwrap();
        path
    }

    /// The start of `tab` at `socket`, in place of `old`, which failed.
    fn told(tab: &str, socket: &Path, jar: Option<crate::pane::jar::JarProcess>) -> super::Start {
        super::Start {
            tab: tab.into(),
            replaces: vec!["old".into()],
            socket: Some(socket.into()),
            jar,
            told: true,
            ..super::Start::default()
        }
    }

    /// A failed start's mark and token stay over every save until its jar is known
    /// gone, and go with the first after that, whether the save lists the tab or
    /// the tab was closed: by its end, for a jar of this spyc's, or by its lock.
    /// A lock file that isn't there says nothing.
    #[test]
    fn a_failed_starts_mark_goes_once_its_jar_has() {
        let runs = crate::pane::jar::process_of(std::process::id());
        let gone = Some(crate::pane::jar::test_dir::gone_jar());
        // A tab listed, one closed, and a capture, which has no id.
        for (id, listed) in [("tab", true), ("tab", false), ("", false)] {
            let tmp = tempfile::tempdir().unwrap();
            let place = place_in(tmp.path());
            place.prepare().unwrap();
            let socket = place.socket("tab");
            let save = if listed {
                session(serde_json::json!({
                    "pane_id": "tab", "jar_socket": socket, "program_state": "told_to_end",
                }))
            } else {
                session(serde_json::json!({"pane_id": "another"}))
            };
            let own = |jar| super::Starter::this(told(id, &socket, jar));
            let token = || super::super::tokens::load(&place, &socket).is_some();
            let path = failed(&place, &socket, &own(runs));
            for n in 1..=2 {
                super::taken_by_a_save(&place.tokens, &save);
                assert!(
                    path.exists() && token(),
                    "save {n}, its jar running: {listed}"
                );
            }
            failed(&place, &socket, &own(gone));
            super::taken_by_a_save(&place.tokens, &save);
            assert!(
                !path.exists() && !token(),
                "outlived its jar's end: {listed}"
            );
            failed(&place, &socket, &own(None));
            super::taken_by_a_save(&place.tokens, &save);
            assert!(path.exists(), "with no lock file nothing says so: {listed}");
            std::fs::write(spyc_jar::lock::path(&socket), "").unwrap();
            super::taken_by_a_save(&place.tokens, &save);
            assert!(!path.exists(), "its lock is free: {listed}");
        }
    }

    /// #2639: the machine has started again since a start failed, and the runtime
    /// folder came back empty, no lock file in it: a save takes the mark and the
    /// token, by whichever spyc, unless another session's file names the tab.
    #[test]
    fn a_failed_starts_mark_goes_once_the_machine_has_started_again() {
        let table = crate::proc_group::table::here();
        let first_ns = crate::proc_group::table::INITIAL_PID_NS;
        // A container can't tell an earlier boot of its own from another machine.
        if table.place.is_none() || table.pid_ns.is_some_and(|ns| ns != first_ns) {
            return;
        }
        let save = session(serde_json::json!({"pane_id": "another"}));
        for (earlier, named) in [
            (true, None),
            (true, Some("tab")),
            (true, Some("old")),
            (false, None),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let place = place_in(tmp.path());
            place.prepare().unwrap();
            let socket = place.socket("tab");
            if let Some(id) = named {
                let sessions = place.tokens.with_file_name("sessions");
                std::fs::create_dir_all(&sessions).unwrap();
                let names = format!(r#"{{"tabs": [{{"pane_id": "{id}"}}]}}"#);
                std::fs::write(sessions.join("8.json"), names).unwrap();
            }
            let gone = Some(crate::pane::jar::test_dir::gone_jar());
            let mut starter = super::Starter::this(told("tab", &socket, gone));
            starter.pid = 1;
            if earlier {
                starter.table.boot = Some(uuid::Uuid::from_u128(1));
            }
            let path = failed(&place, &socket, &starter);
            super::taken_by_a_save(&place.tokens, &save);
            let token = super::super::tokens::load(&place, &socket).is_some();
            let stays = !earlier || named.is_some();
            assert_eq!(
                (path.exists(), token),
                (stays, stays),
                "(its mark, its token): earlier boot {earlier}, named {named:?}"
            );
        }
    }

    /// The program a failed start's mark names runs on past its jar: the mark
    /// stays over every save, one that names the program too, until it has ended.
    #[test]
    fn a_failed_starts_mark_stays_while_its_program_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        place.prepare().unwrap();
        let socket = place.socket("tab");
        let gone = Some(crate::pane::jar::test_dir::gone_jar());
        // A program leads its group, which is what is looked for.
        let mut runs = std::os::unix::process::CommandExt::process_group(
            std::process::Command::new("sleep").arg("60"),
            0,
        )
        .fork_spawn()
        .unwrap();
        let program = crate::pane::jar::process_of(runs.id());
        assert!(program.is_some(), "premise: its start is read");
        let start = super::Start {
            program,
            ..told("tab", &socket, gone)
        };
        let path = failed(&place, &socket, &super::Starter::this(start));
        let save = |named| {
            session(serde_json::json!({
                "pane_id": "tab", "jar_socket": socket, "program_state": "told_to_end",
                "jar_program": named,
            }))
        };
        let closed = session(serde_json::json!({"pane_id": "another"}));
        let token = || super::super::tokens::load(&place, &socket).is_some();
        let kept = [save(program), save(None), closed].map(|save| {
            super::taken_by_a_save(&place.tokens, &save);
            path.exists() && token()
        });
        runs.kill().unwrap();
        runs.wait().unwrap();
        assert_eq!(kept, [true; 3], "(named by the save, unnamed, closed)");
        super::taken_by_a_save(&place.tokens, &save(program));
        assert!(!path.exists() && !token(), "it has ended");
    }

    /// A tab restarted once its start had failed, that start's jar standing: a save
    /// that lists the tab leaves the mark and the token of that jar, by the id the
    /// tab had, until the jar has gone.
    #[test]
    fn a_save_of_a_restarted_tab_leaves_its_failed_starts_mark() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        place.prepare().unwrap();
        let (old, new) = (place.socket("old"), place.socket("tab"));
        let left = |jar| {
            super::Starter::this(super::Start {
                replaces: Vec::new(),
                ..told("old", &old, jar)
            })
        };
        let runs = crate::pane::jar::process_of(std::process::id());
        let path = failed(&place, &old, &left(runs));
        super::super::tokens::save(&place, &new, b"t").unwrap();
        super::mark_start(&place, &new, "tab", vec!["old".into()])
            .unwrap()
            .keep();
        let saved = session(serde_json::json!({
            "pane_id": "tab", "jar_socket": new, "program_state": "running",
        }));
        super::taken_by_a_save(&place.tokens, &saved);
        let mark = super::path_in(&place.tokens, &new).unwrap();
        assert!(!mark.exists(), "premise: the save lists the restart");
        let token = || super::super::tokens::load(&place, &old).is_some();
        assert!(path.exists() && token(), "taken, its jar running");
        let gone = Some(crate::pane::jar::test_dir::gone_jar());
        failed(&place, &old, &left(gone));
        super::taken_by_a_save(&place.tokens, &saved);
        assert!(!path.exists() && !token(), "outlived its jar");
    }

    /// A jar its failed start told to end is taken back: its program is a tab's
    /// again, which the mark says while the take goes on and once it has. A take
    /// that fails puts back that it was told.
    #[test]
    fn a_take_back_of_a_jar_told_to_end_says_so_no_longer() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        let socket = place.socket("tab");
        failed(
            &place,
            &socket,
            &super::Starter::this(told("tab", &socket, None)),
        );
        let says = || super::told_to_end(Some(&place), &socket);
        assert!(says(), "premise");
        let taking = super::mark_taken(&place, &socket, b"t");
        assert!(!says(), "while it is taken back");
        drop(taking);
        assert!(says(), "the take failed");
        super::mark_taken(&place, &socket, b"t").keep();
        assert!(!says(), "taken back");
    }

    /// A program that runs, leading its group, which is what is looked for.
    pub(super) fn sleeping() -> std::process::Child {
        std::os::unix::process::CommandExt::process_group(
            std::process::Command::new("sleep").arg("60"),
            0,
        )
        .fork_spawn()
        .unwrap()
    }

    /// The sweep of a gone jar's socket leaves all that is left of the jar while
    /// the program its mark names runs, its start failed or not, and takes it all
    /// once that has ended.
    #[test]
    fn a_sweep_leaves_a_mark_whose_program_runs() {
        for start_failed in [true, false] {
            let tmp = crate::pane::jar::test_dir::TestDir::new("swept");
            let place = place_in(tmp.path());
            place.prepare().unwrap();
            let socket = place.socket("tab");
            super::super::test_dir::dead_socket(&socket);
            let lock = spyc_jar::lock::path(&socket);
            std::fs::write(&lock, "").unwrap();
            let mut runs = sleeping();
            let program = crate::pane::jar::process_of(runs.id());
            assert!(program.is_some(), "premise: its start is read");
            let gone = Some(crate::pane::jar::test_dir::gone_jar());
            let start = super::Start {
                program,
                told: start_failed,
                ..told("tab", &socket, gone)
            };
            let mark = failed(&place, &socket, &super::Starter::this(start));
            let sweeps = || {
                let swept = super::super::place::sweep(&place, Duration::ZERO);
                let token = super::super::tokens::load(&place, &socket).is_some();
                (
                    swept,
                    [socket.exists(), lock.exists(), mark.exists(), token],
                )
            };
            let beside_it = sweeps();
            runs.kill().unwrap();
            runs.wait().unwrap();
            assert_eq!(beside_it, (0, [true; 4]), "failed: {start_failed}");
            assert_eq!(sweeps(), (1, [false; 4]), "failed: {start_failed}");
        }
    }

    /// Spyc 3.0.0 reads a failed start's mark, and past what it doesn't know.
    #[test]
    fn a_3_0_0_spyc_reads_a_failed_starts_mark() {
        /// `Starter` and `Start` as 3.0.0 has them.
        #[derive(serde::Deserialize)]
        struct Starter {
            pid: u32,
            #[serde(default)]
            started: Option<u64>,
            #[serde(flatten)]
            exact: crate::proc_group::Exact,
            #[serde(default)]
            start: Start,
        }
        #[derive(Default, serde::Deserialize)]
        struct Start {
            #[serde(default)]
            tab: String,
            #[serde(default)]
            replaces: Vec<String>,
            #[serde(default)]
            socket: Option<PathBuf>,
            #[serde(default)]
            jar: Option<crate::pane::jar::JarProcess>,
            #[serde(default)]
            program: Option<crate::pane::jar::JarProcess>,
            #[serde(default)]
            unasked: bool,
        }
        let jar = crate::pane::jar::process_of(std::process::id());
        let socket = Path::new("/j/tab.sock");
        let now = super::Starter::this(told("tab", socket, jar));
        let text = serde_json::to_vec(&now).unwrap();
        assert!(String::from_utf8_lossy(&text).contains("\"told\":true"));
        let old: Starter = serde_json::from_slice(&text).expect("a mark 3.0.0 reads");
        assert_eq!(
            (old.pid, old.started, old.exact),
            (now.pid, now.started, now.exact)
        );
        assert_eq!(
            (old.start.tab.as_str(), old.start.replaces, old.start.jar),
            ("tab", vec!["old".to_string()], jar)
        );
        assert_eq!(old.start.socket.as_deref(), Some(socket));
        assert!(old.start.program.is_none() && !old.start.unasked);
    }

    /// Another spyc's failed start is judged by its jar's lock alone, where the
    /// save lists its tab, and is that spyc's where it doesn't.
    #[test]
    fn another_spycs_failed_start_is_judged_by_its_jars_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        place.prepare().unwrap();
        let socket = place.socket("tab");
        let listed = session(serde_json::json!({
            "pane_id": "tab", "jar_socket": socket, "program_state": "running",
        }));
        let gone = crate::pane::jar::test_dir::gone_jar();
        let other = super::Starter {
            pid: 1,
            ..super::Starter::this(told("tab", &socket, Some(gone)))
        };
        let path = failed(&place, &socket, &other);
        super::taken_by_a_save(&place.tokens, &listed);
        assert!(path.exists(), "taken with nothing shown of its jar's lock");
        std::fs::write(spyc_jar::lock::path(&socket), "").unwrap();
        super::taken_by_a_save(
            &place.tokens,
            &session(serde_json::json!({"pane_id": "another"})),
        );
        assert!(path.exists(), "another spyc's was taken");
        super::taken_by_a_save(&place.tokens, &listed);
        assert!(!path.exists(), "its lock is free");
    }

    /// A save made before a start failed, naming its tab as it was before the
    /// start or as starting, leaves its mark though its jar has gone.
    #[test]
    fn a_save_from_before_a_start_failed_leaves_its_mark() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        place.prepare().unwrap();
        let socket = place.socket("tab");
        let gone = Some(crate::pane::jar::test_dir::gone_jar());
        let path = failed(
            &place,
            &socket,
            &super::Starter::this(told("tab", &socket, gone)),
        );
        for before in [
            serde_json::json!({"pane_id": "old", "program_state": "running"}),
            serde_json::json!({"pane_id": "tab", "program_state": "starting"}),
        ] {
            super::taken_by_a_save(&place.tokens, &session(before.clone()));
            assert!(path.exists(), "{before}");
        }
    }

    /// A start that can't write its mark leaves one an earlier start left there,
    /// and the token, which `start_token` gives back. The name is too long for
    /// the file it is written through.
    #[test]
    fn a_start_that_cant_be_marked_leaves_an_earlier_mark() {
        let tmp = tempfile::tempdir().unwrap();
        let place = place_in(tmp.path());
        let socket = place.sockets().join(format!("{}.sock", "a".repeat(244)));
        let earlier = super::Starter::this(told("tab", &socket, None));
        super::super::tokens::save(&place, &place.socket("other"), b"t").unwrap();
        let path = super::path_in(&place.tokens, &socket).unwrap();
        let token = place.tokens.join("a".repeat(244));
        for unasked in [false, true] {
            let said = super::Starter {
                start: super::Start {
                    unasked,
                    ..earlier.start.clone()
                },
                ..super::Starter::this(super::Start::default())
            };
            std::fs::write(&path, serde_json::to_vec(&said).unwrap()).unwrap();
            std::fs::write(&token, "t").unwrap();
            assert!(super::mark_start(&place, &socket, "tab", Vec::new()).is_err());
            assert!(token.exists(), "it forgot a token it didn't save");
            let left = super::read(&path).map(|s| s.start);
            assert_eq!(left, Some(said.start), "unasked: {unasked}");
        }
    }
}
