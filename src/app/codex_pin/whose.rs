//! Whose a codex conversation is, from its file's two times. Each codex this
//! spyc has had in a tab is remembered ([`CodexRun`]), the closed ones too: a
//! conversation goes to a tab only when no other of them can have begun it, or
//! gone on in it.
//!
//! A codex that is in a conversation is taken to stay there: spyc sees a
//! `/new` only through codex's hooks. One that no tab of this spyc runs, in a
//! terminal or another spyc, leaves nothing here to know it by, unless it goes
//! on in an older conversation, which leaves every tab beside it in doubt.

use std::collections::HashSet;
use std::path::PathBuf;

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
    /// hook.
    guessed: Option<String>,
    /// When its tab last had it, once that closed, ended or started another.
    left: Option<u64>,
    /// When its program was seen to have ended.
    gone: Option<u64>,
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
        }
    }

    pub(super) fn of(entry: &TabEntry) -> Self {
        let info = &entry.info;
        let cwd = std::fs::canonicalize(&info.cwd).unwrap_or_else(|_| info.cwd.clone());
        let own = info.launched_agent().kind() == AgentKind::Codex && !info.wraps_agent();
        let told = |word: &str| word.starts_with("-C") || word.starts_with("--cd");
        Self {
            anywhere: !own || info.command.split_whitespace().any(told),
            ..Self::new(
                &info.id,
                info.agent_epoch_secs(),
                cwd.to_string_lossy().into_owned(),
            )
        }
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

    fn is_in(&mut self, id: &str) {
        if self.had.last().is_none_or(|last| last != id) {
            self.had.retain(|had| had != id);
            self.had.push(id.to_owned());
        }
    }

    /// The conversation it is in was worked out to be `id`.
    pub(super) fn guess(&mut self, id: &str) {
        self.is_in(id);
        self.guessed = Some(id.to_owned());
    }

    /// Its tab no longer has it, or it has ended there. One a jar still runs
    /// may be in use elsewhere, so it hasn't ended until it is seen to have.
    pub(super) fn leaves(&mut self, now: u64) {
        self.left.get_or_insert(now);
        if self.gone.is_none() && !self.process.is_some_and(crate::pane::jar::runs) {
            self.gone = Some(now);
        }
    }

    /// The conversation this one was worked out to be in, if it is another's
    /// of `runs`, which was told so.
    pub(super) fn wrongly_in(&self, runs: &[Self]) -> Option<String> {
        let id = self.guessed.as_ref()?;
        let present = |run: &Self| run.had.last() == Some(id);
        let told = |run: &Self| present(run) && run.guessed.as_ref() != Some(id);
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
            cwd: self.cwd.clone(),
            anywhere: self.anywhere,
            start: self.start,
            from: self.from,
            left: self.gone.and(self.left),
            gone: self.gone,
            known: self.had.iter().filter_map(begun).min(),
        }
    }
}

/// A [`CodexRun`], for one scan.
#[derive(Debug, Clone)]
pub(super) struct Seen {
    pub tab: Option<usize>,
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
}

impl Seen {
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
}

/// The matching of one scan, as far as it has come.
struct Matching<'a> {
    unpinned: &'a [UnpinnedTab],
    seen: Vec<Seen>,
    claimed: HashSet<String>,
    /// The files that may be an unpinned tab's.
    files: Vec<&'a RolloutMeta>,
}

/// The one item of `all`, if there is just one.
fn only<T>(mut all: impl Iterator<Item = T>) -> Option<T> {
    let one = all.next()?;
    all.next().is_none().then_some(one)
}

impl Matching<'_> {
    /// The files in `cwd` that nobody is known in.
    fn free(&self, cwd: &str) -> impl Iterator<Item = &RolloutMeta> {
        let free = move |r: &&RolloutMeta| !self.claimed.contains(&r.uuid) && cwd_eq(&r.cwd, cwd);
        self.files.iter().copied().filter(free)
    }

    /// Conversations in `cwd` older than a tab of `start` that somebody went
    /// on in since: it may be in one, by codex's `/resume`.
    fn gone_on(&self, cwd: &str, start: u64) -> impl Iterator<Item = &RolloutMeta> {
        let on = move |r: &&RolloutMeta| r.started_secs < start && start < r.mtime_secs;
        self.free(cwd).filter(on)
    }

    /// The one codex `can` holds for in `r`'s directory, if that is its own and
    /// spyc doesn't know its conversation.
    fn only_one(&self, r: &RolloutMeta, can: impl Fn(&Seen) -> bool) -> Option<usize> {
        let could = |(_, seen): &(usize, &Seen)| seen.works_in(&r.cwd) && can(seen);
        let (index, one) = only(self.seen.iter().enumerate().filter(could))?;
        (one.known.is_none() && cwd_eq(&r.cwd, &one.cwd)).then_some(index)
    }

    /// The codex that began `r`, one that has gone since among them.
    fn began(&self, r: &RolloutMeta) -> Option<usize> {
        let index = self.only_one(r, |seen| seen.can_begin(r.started_secs))?;
        let one = &self.seen[index];
        let nothing_else = self.gone_on(&one.cwd, one.start).next().is_none();
        (one.start <= r.started_secs && nothing_else).then_some(index)
    }

    /// The codex that went back to `r`, in a tab whose person has reason to.
    fn went_back(&self, r: &RolloutMeta) -> Option<usize> {
        let index = self.only_one(r, |seen| seen.can_write(r.mtime_secs))?;
        let tab = self.tab(index).filter(|tab| tab.resuming)?;
        let since = tab.spawn..=r.mtime_secs;
        let nothing_else = !(self.free(&tab.cwd)).any(|n| since.contains(&n.started_secs));
        let back = only(self.gone_on(&tab.cwd, tab.spawn))?;
        (nothing_else && back.uuid == r.uuid).then_some(index)
    }

    /// The unpinned tab the codex `index` is in.
    fn tab(&self, index: usize) -> Option<&UnpinnedTab> {
        let tab = self.seen[index].tab?;
        self.unpinned.iter().find(|unpinned| unpinned.idx == tab)
    }
}

/// The conversation of each tab of `unpinned` that one can be named for, as
/// `(tab index, uuid)`. `seen` is every codex this spyc has had that may be in
/// the snapshot's home, and `claimed` every conversation one of them was known
/// in.
///
/// The files' times are gone through in order, so a late look comes to what one
/// after each would have. A person can begin several in a tab: the first is
/// kept, as a look before the second would have.
pub(super) fn assign_codex_sessions(
    unpinned: &[UnpinnedTab],
    seen: &[Seen],
    claimed: &HashSet<String>,
    snapshot: &[RolloutMeta],
) -> Vec<(usize, String)> {
    let since = seen.iter().map(|seen| seen.from).min();
    let files = snapshot.iter().filter(|r| {
        since.is_some_and(|since| since <= r.started_secs.max(r.mtime_secs))
            && unpinned.iter().any(|tab| cwd_eq(&r.cwd, &tab.cwd))
    });
    let mut matching = Matching {
        unpinned,
        seen: seen.to_vec(),
        claimed: claimed.clone(),
        files: files.collect(),
    };
    let mut times: Vec<(u64, bool, &RolloutMeta)> = (matching.files.iter())
        .flat_map(|r| [(r.started_secs, false, *r), (r.mtime_secs, true, *r)])
        .collect();
    times.sort_by(|a, b| (a.0, a.1, &a.2.uuid).cmp(&(b.0, b.1, &b.2.uuid)));
    let mut out = Vec::new();
    for (_, written, r) in times {
        if matching.claimed.contains(&r.uuid) {
            continue;
        }
        let codex = if written {
            matching.went_back(r)
        } else {
            matching.began(r)
        };
        let Some(codex) = codex else { continue };
        matching.claimed.insert(r.uuid.clone());
        matching.seen[codex].known = Some(r.started_secs);
        if let Some(tab) = matching.tab(codex) {
            out.push((tab.idx, r.uuid.clone()));
        }
    }
    out
}

#[cfg(test)]
mod tests;
