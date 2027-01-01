//! Whose a codex conversation is, from its file's two times. Each codex this
//! spyc has had in a tab is remembered ([`CodexRun`]), the closed ones too: a
//! conversation goes to a tab only when no other of them can have begun it, or
//! gone on in it. How a tab was opened makes no difference: `/resume` in any
//! goes back to an older one.
//!
//! codex notes a conversation's start when it is started itself, or at
//! `/new`, and makes the file at the first prompt.
//!
//! A codex that is in a conversation is taken to stay there: spyc sees a
//! `/new`, or another `/resume`, only through codex's hooks. One in another
//! spyc's tab is known by that session's save ([`super::elsewhere`]). One in a
//! terminal leaves nothing here to know it by: what it writes looks like the
//! only waiting tab's. A file some codex still has open isn't asked about here:
//! that settles whose it is ([`super::writers`]).

use std::path::PathBuf;

use super::elsewhere::Elsewhere;
use super::{UnpinnedTab, cwd_eq};
use crate::pane::{TabEntry, TabInfo};
use crate::state::codex_transcript::RolloutMeta;
use crate::state::sessions::{AgentKind, JarProcess};

/// A codex this spyc has or had in a tab.
#[derive(Debug, Clone)]
pub(super) struct CodexRun {
    /// Its tab's pane id, and when it started there: a shell's second codex is
    /// another.
    pane: String,
    start: u64,
    /// When its program started, if that was before the tab took it back.
    from: u64,
    cwd: String,
    /// Whether it may work in another directory than its tab's.
    anywhere: bool,
    /// `None` until its launch tells: it may be in any.
    pub(super) home: Option<PathBuf>,
    /// The program, where that is codex and spyc can look for it.
    process: Option<JarProcess>,
    /// The conversations it has been known in, the present one last.
    pub(super) had: Vec<String>,
    /// The one of them that was worked out here, not told by its command or a
    /// hook, and when the file was last written then.
    guessed: Option<(String, u64)>,
    /// When its tab last had it, once that closed, ended or started another.
    left: Option<u64>,
    /// When its program was seen to have ended.
    gone: Option<u64>,
    /// Whether another spyc's tab has it, or had it last: it was in use until
    /// it ended, whenever a tab here let go of it.
    pub(super) moved: bool,
}

/// Whether `command` tells codex which directory to work in.
pub(super) fn told_a_directory(command: &str) -> bool {
    let told = |word: &str| word.starts_with("-C") || word.starts_with("--cd");
    command.split_whitespace().any(told)
}

impl CodexRun {
    fn new(pane: &str, start: u64, cwd: String) -> Self {
        Self {
            pane: pane.to_owned(),
            start,
            from: start,
            cwd,
            anywhere: false,
            home: None,
            process: None,
            had: Vec::new(),
            guessed: None,
            left: None,
            gone: None,
            moved: false,
        }
    }

    pub(super) fn of(entry: &TabEntry) -> Self {
        let info = &entry.info;
        let cwd = std::fs::canonicalize(&info.cwd).unwrap_or_else(|_| info.cwd.clone());
        let own = info.launched_agent().kind() == AgentKind::Codex && !info.wraps_agent();
        Self {
            anywhere: !own || told_a_directory(&info.command),
            ..Self::new(
                &info.id,
                info.agent_epoch_secs(),
                cwd.to_string_lossy().into_owned(),
            )
        }
    }

    /// `codex` in another spyc's tab. When it started isn't known where its
    /// program can't be looked for, and then only its conversation counts; nor
    /// where starts don't hold, and then it may have been there all along.
    pub(super) fn elsewhere(codex: &Elsewhere, starts_hold: bool) -> Self {
        let from = match codex.program {
            Some(program) if starts_hold => program.started,
            Some(_) => 0,
            None => u64::MAX,
        };
        let mut run = Self {
            anywhere: codex.anywhere,
            process: codex.program,
            moved: true,
            ..Self::new(&codex.pane, from, codex.cwd.clone())
        };
        run.is_saved_as(codex);
        run
    }

    /// Take in what its session's save says of it now.
    pub(super) fn is_saved_as(&mut self, codex: &Elsewhere) {
        if let Some(id) = &codex.conversation {
            self.is_in(id);
        }
        if codex.home.is_some() {
            self.home.clone_from(&codex.home);
        }
    }

    pub(super) const fn started(&self) -> u64 {
        self.from
    }

    /// Whether a tab here has it.
    pub(super) const fn open(&self) -> bool {
        self.left.is_none()
    }

    pub(super) const fn process(&self) -> Option<JarProcess> {
        self.process
    }

    /// This one, back in a tab here, is the codex `before` was: what that one
    /// was in, it was.
    pub(super) fn was(&mut self, before: Self) {
        let mut had = before.had;
        had.retain(|id| !self.had.contains(id));
        had.append(&mut self.had);
        self.had = had;
    }

    pub(super) fn is(&self, info: &TabInfo) -> bool {
        self.pane == info.id && self.start == info.agent_epoch_secs()
    }

    pub(super) fn may_be_in(&self, home: &std::path::Path) -> bool {
        self.home.as_deref().is_none_or(|own| own == home)
    }

    /// Take in what its tab `entry` knows of it now.
    pub(super) fn note(&mut self, entry: &TabEntry, now: u64) {
        let info = &entry.info;
        if self.home != info.codex_home {
            self.home.clone_from(&info.codex_home);
        }
        if info.launched_agent().kind() == AgentKind::Codex
            && let Some(program) = entry.pane.host.jar_facts().program()
        {
            self.process = Some(program);
            if entry.pane.adopted() {
                self.from = self.start.min(program.started);
            }
        }
        if let Some(id) = &info.codex_session_id {
            self.is_in(id);
        }
        if info.held() || info.came_back_ended {
            // It never ran here.
            (self.left, self.gone) = (Some(self.start), Some(self.start));
        } else if entry.pane.is_closed() {
            self.leaves(now);
        } else {
            (self.left, self.gone) = (None, None);
        }
    }

    pub(super) fn is_in(&mut self, id: &str) {
        if self.had.last().is_none_or(|last| last != id) {
            self.had.retain(|had| had != id);
            self.had.push(id.to_owned());
        }
    }

    /// The conversation it is in was worked out to be `id`, from its file as
    /// last written at `at`.
    pub(super) fn guess(&mut self, id: &str, at: u64) {
        self.is_in(id);
        self.guessed = Some((id.to_owned(), at));
    }

    /// Its tab no longer has it, or it has ended there. One a jar still runs
    /// may be in use elsewhere, so it hasn't ended until it is seen to have.
    pub(super) fn leaves(&mut self, now: u64) {
        self.left.get_or_insert(now);
        if self.gone.is_none() && !self.process.is_some_and(crate::pane::jar::program_runs) {
            self.gone = Some(now);
        }
    }

    /// When what it was in is free for another to go on in: once its program
    /// was seen to have ended. One spyc can't look for may still write.
    fn lets_go(&self) -> Option<u64> {
        self.gone.filter(|_| self.process.is_some())
    }

    /// The conversation this one was worked out to be in, if it is another's
    /// of `runs`, which was told so and could have written it then.
    pub(super) fn wrongly_in(&self, runs: &[Self]) -> Option<String> {
        let (id, at) = self.guessed.as_ref()?;
        let present = |run: &Self| run.had.last() == Some(id);
        let told = |run: &Self| {
            let guessed = run
                .guessed
                .as_ref()
                .is_some_and(|(guessed, _)| guessed == id);
            present(run) && !guessed && run.lets_go().is_none_or(|gone| *at <= gone)
        };
        let another = |run: &&Self| run.home == self.home && told(run);
        (present(self) && runs.iter().any(|run| another(&run))).then(|| id.clone())
    }

    /// It was never in `id`.
    pub(super) fn never_in(&mut self, id: &str) {
        self.had.retain(|had| had != id);
        self.guessed = None;
    }

    /// This one as the matching sees it, in the tab `tab` if in any.
    pub(super) fn seen(&self, tab: Option<usize>, snapshot: &[RolloutMeta]) -> Seen {
        let begun = |id: &String| {
            let file = snapshot.iter().find(|r| r.uuid == *id);
            file.map(|r| r.started_secs)
        };
        Seen {
            tab,
            elsewhere: false,
            cwd: self.cwd.clone(),
            anywhere: self.anywhere,
            start: self.start,
            from: self.from,
            left: self
                .gone
                .and(if self.moved { self.gone } else { self.left }),
            gone: self.gone,
            known: self.had.iter().filter_map(begun).min(),
            had: self.had.clone(),
            lets_go: self.lets_go(),
        }
    }
}

/// A [`CodexRun`], for one scan.
#[derive(Debug, Clone)]
pub(super) struct Seen {
    pub tab: Option<usize>,
    /// Whether another spyc's tab has it.
    pub elsewhere: bool,
    pub cwd: String,
    pub anywhere: bool,
    /// When its tab started, and when its program did.
    pub start: u64,
    pub from: u64,
    /// When it left its tab, and when it was seen to have ended: `None` for one
    /// that may still run.
    pub left: Option<u64>,
    pub gone: Option<u64>,
    /// When the first conversation it is known in began.
    pub known: Option<u64>,
    /// Those it is known to have been in, and when they were free for another
    /// again.
    pub had: Vec<String>,
    pub lets_go: Option<u64>,
}

impl Seen {
    /// Whether it noted the start of a conversation begun at `at` as its
    /// program started.
    fn notes_as_it_starts(&self, at: u64) -> bool {
        let after = at.checked_sub(self.from);
        after.is_some_and(|after| after <= NOTES_WITHIN)
    }

    fn works_in(&self, cwd: &str) -> bool {
        self.anywhere || cwd_eq(cwd, &self.cwd)
    }

    /// Whether it can have begun a conversation at `at`. The second its tab let
    /// go of it is the next one's, which `^a R` starts at once.
    fn can_begin(&self, at: u64) -> bool {
        self.from <= at
            && self.left.is_none_or(|left| at < left)
            && self.known.is_none_or(|known| at < known)
    }

    /// Whether it can have written at `at`: into any conversation, for
    /// `/resume` goes to any.
    fn can_write(&self, at: u64) -> bool {
        self.from <= at && self.gone.is_none_or(|gone| at <= gone)
    }

    /// Whether `r` is one of its own as last written.
    fn holds(&self, r: &RolloutMeta) -> bool {
        self.had.contains(&r.uuid) && self.lets_go.is_none_or(|gone| r.mtime_secs <= gone)
    }
}

/// How long after its program starts codex may note the start of its first
/// conversation, in seconds. One that takes longer is given nothing by it.
const NOTES_WITHIN: u64 = 2;

/// The matching of one scan, as far as it has come.
struct Matching<'a> {
    unpinned: &'a [UnpinnedTab],
    seen: Vec<Seen>,
    /// The files that may be an unpinned tab's.
    files: Vec<&'a RolloutMeta>,
    /// Whether a program's start and what codex noted then are by one clock.
    starts_hold: bool,
}

/// The one item of `all`, if there is just one.
fn only<T>(mut all: impl Iterator<Item = T>) -> Option<T> {
    let one = all.next()?;
    all.next().is_none().then_some(one)
}

impl Matching<'_> {
    /// Whether somebody is known to have been in `r`.
    fn known(&self, r: &RolloutMeta) -> bool {
        self.seen.iter().any(|seen| seen.had.contains(&r.uuid))
    }

    /// The conversations in `cwd` last written after `start` by nobody known.
    fn written_since(&self, cwd: &str, start: u64) -> impl Iterator<Item = &RolloutMeta> {
        let on = move |r: &&RolloutMeta| {
            let held = || self.begun_elsewhere(r) || self.seen.iter().any(|s| s.holds(r));
            cwd_eq(&r.cwd, cwd) && start < r.mtime_secs && !held()
        };
        self.files.iter().copied().filter(on)
    }

    /// The one codex of this spyc's `can` holds for in `r`'s directory, if that
    /// is its own and spyc doesn't know its conversation.
    fn only_one(&self, r: &RolloutMeta, can: impl Fn(&Seen) -> bool) -> Option<usize> {
        let could =
            |(_, seen): &(usize, &Seen)| !seen.elsewhere && seen.works_in(&r.cwd) && can(seen);
        let (index, one) = only(self.seen.iter().enumerate().filter(could))?;
        (one.known.is_none() && cwd_eq(&r.cwd, &one.cwd)).then_some(index)
    }

    /// Whether `can` holds for a codex elsewhere, so `r` may be that one's as
    /// well as `index`'s. Asked only of a tab taken back from its jar, which
    /// may have been beside that one: spyc makes that case itself, by a
    /// `:detach`. A tab opened here is taken to be the one in use here.
    fn may_be_elsewheres(
        &self,
        index: usize,
        r: &RolloutMeta,
        can: impl Fn(&Seen) -> bool,
    ) -> bool {
        let one = &self.seen[index];
        let could = |seen: &Seen| seen.elsewhere && seen.works_in(&r.cwd) && can(seen);
        one.from < one.start && self.seen.iter().any(could)
    }

    /// Whether `r` was begun as a codex elsewhere started that isn't known in
    /// another begun then: its spyc may not have saved so, or saved only where
    /// it went after.
    fn begun_elsewhere(&self, r: &RolloutMeta) -> bool {
        let began = |seen: &Seen| {
            let known = seen.known.is_some_and(|at| seen.notes_as_it_starts(at));
            seen.elsewhere
                && !known
                && seen.works_in(&r.cwd)
                && seen.notes_as_it_starts(r.started_secs)
        };
        self.starts_hold && self.seen.iter().any(began)
    }

    /// The codex that began `r`, one that has gone since among them.
    fn began(&self, r: &RolloutMeta) -> Option<usize> {
        let can = |seen: &Seen| seen.can_begin(r.started_secs);
        let index = self.only_one(r, can)?;
        let one = &self.seen[index];
        let as_it_started = self.began_as_it_started(index, r);
        if !as_it_started && self.may_be_elsewheres(index, r, can) {
            return None;
        }
        let since = if one.start <= r.started_secs {
            one.start
        } else {
            as_it_started.then_some(one.from)?
        };
        // It may be in an older one, by codex's `/resume`.
        let older = |n: &RolloutMeta| n.started_secs < since;
        let nothing_else = !self.written_since(&one.cwd, one.start).any(older);
        (nothing_else && !self.known(r) && !self.begun_elsewhere(r)).then_some(index)
    }

    /// Whether the codex `index`, taken back since, noted the start of `r` as
    /// its program started, and made the file here. One made before may be
    /// anybody's, for which codexes ran then isn't known. No other known now may
    /// have started in those seconds, and a clock set since says nothing.
    fn began_as_it_started(&self, index: usize, r: &RolloutMeta) -> bool {
        let as_it_started = |one: &Seen| one.notes_as_it_starts(r.started_secs);
        let mut others = self.seen.iter().enumerate().filter(|(at, _)| *at != index);
        let one = &self.seen[index];
        self.starts_hold
            && as_it_started(one)
            && r.made_secs.is_some_and(|made| one.start < made)
            && !others.any(|(_, other)| other.works_in(&r.cwd) && as_it_started(other))
    }

    /// The codex that last wrote `r`, whoever began it, where that is the only
    /// one it can have gone on in and none was begun meanwhile.
    fn went_on(&self, r: &RolloutMeta) -> Option<usize> {
        let alone = |r: &RolloutMeta| {
            let can = |seen: &Seen| seen.can_write(r.mtime_secs);
            let index = self.only_one(r, can)?;
            (!self.may_be_elsewheres(index, r, can)).then_some(index)
        };
        let index = alone(r)?;
        let tab = self.tab(index)?;
        let since = tab.spawn..=r.mtime_secs;
        let begun = |n: &&RolloutMeta| {
            n.uuid != r.uuid && cwd_eq(&n.cwd, &tab.cwd) && since.contains(&n.started_secs)
        };
        let nothing_else = !self.files.iter().any(|n| begun(n) && !self.known(n));
        let its = |n: &&RolloutMeta| alone(n) == Some(index);
        let one = only(self.written_since(&tab.cwd, tab.spawn).filter(its))?;
        (nothing_else && one.uuid == r.uuid).then_some(index)
    }

    /// The unpinned tab the codex `index` is in.
    fn tab(&self, index: usize) -> Option<&UnpinnedTab> {
        let tab = self.seen[index].tab?;
        self.unpinned.iter().find(|unpinned| unpinned.idx == tab)
    }
}

/// The conversation of each tab of `unpinned` that one can be named for, as
/// `(tab index, uuid)`. `seen` is every codex this spyc has had that may be in
/// the snapshot's home, and those in other spycs' tabs. `starts_hold` is
/// whether a program's start is counted by the clock codex notes its own by.
///
/// The files' times are gone through in order, so a late look comes to what one
/// after each would have, or to less. A person can begin several in a tab: the
/// first is kept, as a look before the second would have.
pub(super) fn assign_codex_sessions(
    unpinned: &[UnpinnedTab],
    seen: &[Seen],
    snapshot: &[RolloutMeta],
    starts_hold: bool,
) -> Vec<(usize, String)> {
    let since = seen.iter().map(|seen| seen.from).min();
    let files = snapshot.iter().filter(|r| {
        since.is_some_and(|since| since <= r.started_secs.max(r.mtime_secs))
            && unpinned.iter().any(|tab| cwd_eq(&r.cwd, &tab.cwd))
    });
    let mut matching = Matching {
        unpinned,
        seen: seen.to_vec(),
        files: files.collect(),
        starts_hold,
    };
    let mut times: Vec<(u64, bool, &RolloutMeta)> = (matching.files.iter())
        .flat_map(|r| [(r.started_secs, false, *r), (r.mtime_secs, true, *r)])
        .collect();
    times.sort_by(|a, b| (a.0, a.1, &a.2.uuid).cmp(&(b.0, b.1, &b.2.uuid)));
    let mut out = Vec::new();
    for (_, written, r) in times {
        let codex = if written {
            matching.went_on(r)
        } else {
            matching.began(r)
        };
        let Some(codex) = codex else { continue };
        matching.seen[codex].had.push(r.uuid.clone());
        matching.seen[codex].known = Some(r.started_secs);
        if let Some(tab) = matching.tab(codex) {
            out.push((tab.idx, r.uuid.clone()));
        }
    }
    out
}

#[cfg(test)]
mod tests;
