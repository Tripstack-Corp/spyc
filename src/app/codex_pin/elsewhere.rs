//! The codexes in other spycs' tabs, as their saved sessions name them. One a
//! `:detach` moved away, or left behind, was a tab of this spyc a moment ago,
//! and goes on in the same directory: what it writes is as little a tab's here
//! as a tab's beside it ([`super::whose`]).
//!
//! A save is a couple of seconds behind. One whose codex has ended since its
//! save still says whose a conversation was: what that codex wrote as it ended
//! is newer than any tab here that was open meanwhile.

use std::collections::HashSet;
use std::path::PathBuf;

use super::whose::CodexRun;
use crate::pane::jar;
use crate::proc_group::table::Whereabouts;
use crate::state::sessions::{AgentKind, JarProcess, Manifest, SavedTab};

/// A codex in another session's tab.
#[derive(Debug, Clone)]
pub(super) struct Elsewhere {
    pub pane: String,
    /// Its program, where the save names one that can be looked for here.
    pub program: Option<JarProcess>,
    pub cwd: String,
    pub anywhere: bool,
    pub home: Option<PathBuf>,
    pub conversation: Option<String>,
}

/// The codexes in the tabs of `sessions`, but the one saved as `own`. One that
/// no longer runs counts only if its session was saved since `since`, when this
/// spyc's first codex started: an older one left its conversation before any
/// here could be in it.
pub(super) fn codexes(sessions: &[Manifest], own: Option<u64>, since: u64) -> Vec<Elsewhere> {
    let mut out = Vec::new();
    for session in sessions.iter().filter(|session| Some(session.id) != own) {
        // Another machine's process ids name nothing here.
        let far = session.whereabouts() == Some(Whereabouts::Elsewhere);
        let tabs = session.projects.iter().flat_map(|project| &project.tabs);
        for tab in tabs.filter(|tab| runs_codex(tab)) {
            let program = tab.jar_program.filter(|_| !far);
            if session.epoch_secs >= since || program.is_some_and(jar::program_runs) {
                out.push(Elsewhere::of(tab, program));
            }
        }
    }
    out
}

/// Whether `tab`'s session started a codex here in it: not a record it
/// couldn't open, nor a copy's of the original's tab.
fn runs_codex(tab: &SavedTab) -> bool {
    let started = !tab.unopened && tab.copy_of.is_none() && tab.remote.is_none();
    started && tab.effective_kind() == AgentKind::Codex
}

impl Elsewhere {
    fn of(tab: &SavedTab, program: Option<JarProcess>) -> Self {
        let cwd = std::fs::canonicalize(&tab.cwd).unwrap_or_else(|_| tab.cwd.clone());
        Self {
            pane: tab.pane_id.clone(),
            program,
            cwd: cwd.to_string_lossy().into_owned(),
            anywhere: tab.agent_hint.is_some() || super::whose::told_a_directory(&tab.command),
            home: tab.codex_home.clone(),
            conversation: tab.agent_session_id.clone(),
        }
    }
}

/// Take a look's codexes `elsewhere` into `known`, those this spyc knows of
/// already, but the ones it has or had itself: `own` programs, and `panes` it
/// has open. `starts_hold` is whether a program's start can be held against
/// the times codex notes.
pub(super) fn note(
    known: &mut Vec<CodexRun>,
    elsewhere: Vec<Elsewhere>,
    own: &HashSet<JarProcess>,
    panes: &HashSet<&str>,
    starts_hold: bool,
    now: u64,
) {
    let ours = |program: Option<JarProcess>| program.is_some_and(|program| own.contains(&program));
    // One that can't be looked for is known for as long as a save names it.
    known.retain(|run| run.process().is_some() && !ours(run.process()));
    for codex in elsewhere {
        if ours(codex.program) || panes.contains(codex.pane.as_str()) {
            continue;
        }
        let same = |run: &&mut CodexRun| codex.program.is_some() && run.process() == codex.program;
        if let Some(run) = known.iter_mut().find(same) {
            run.is_saved_as(&codex);
        } else {
            known.push(CodexRun::elsewhere(&codex, starts_hold));
        }
    }
    for run in known {
        run.leaves(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn this_process() -> JarProcess {
        jar::process_of(std::process::id()).expect("premise: this process is known")
    }

    /// A session saved at `at`, with one codex tab running `program`.
    fn session(id: u64, at: u64, program: Option<JarProcess>) -> Manifest {
        let dir = Path::new("/repo");
        let mut tab = crate::state::sessions::elsewhere::tab("codex", dir, "pane", dir);
        tab.agent_kind = AgentKind::Codex;
        tab.agent_session_id = Some("its".into());
        tab.jar_program = program;
        Manifest::one_project(id, at, "S", dir.to_path_buf(), vec![tab])
    }

    /// Another session's codex counts while it runs, and after it ended if it
    /// ran beside one here; never this session's own.
    #[test]
    fn a_codex_counts_while_it_may_have_written_beside_one_here() {
        let ended = Some(jar::test_dir::gone_jar());
        let count = |session: Manifest| codexes(&[session], Some(1), 100).len();
        assert_eq!(count(session(2, 50, Some(this_process()))), 1, "it runs");
        assert_eq!(count(session(2, 100, ended)), 1, "it ran beside one here");
        assert_eq!(count(session(2, 99, ended)), 0, "it had ended before");
        assert_eq!(count(session(1, 100, Some(this_process()))), 0, "its own");
    }

    /// One that runs as another user may still write.
    #[test]
    fn a_codex_that_runs_as_another_user_counts() {
        let Some(program) = crate::proc_group::other_user_tests::others_program() else {
            return;
        };
        let saved = session(2, 50, Some(program));
        assert_eq!(codexes(&[saved], Some(1), 100).len(), 1);
    }

    /// A record a spyc couldn't open, or a copy's of its original's tab, runs
    /// nothing.
    #[test]
    fn a_tab_that_runs_nothing_has_no_codex() {
        let mut unopened = session(2, 100, None);
        unopened.projects[0].tabs[0].unopened = true;
        let mut copy = session(3, 100, None);
        copy.projects[0].tabs[0].copy_of = Some("here".into());
        assert!(codexes(&[unopened, copy], None, 0).is_empty());
    }

    /// A save made before a tab moved here still names it: it is this spyc's.
    /// One no save names any more is known while its program can be looked for.
    #[test]
    fn a_codex_that_is_here_is_not_elsewhere() {
        let here = this_process();
        let look = |program| codexes(&[session(2, 100, program)], None, 0);
        let mut known = Vec::new();
        let (none, nowhere) = (HashSet::new(), HashSet::new());
        note(&mut known, look(Some(here)), &none, &nowhere, true, 200);
        note(&mut known, look(Some(here)), &none, &nowhere, true, 210);
        assert_eq!(known.len(), 1, "one codex, however often it is seen");
        note(&mut known, Vec::new(), &none, &nowhere, true, 220);
        assert_eq!(known.len(), 1, "it runs on");
        let own = HashSet::from([here]);
        note(&mut known, look(Some(here)), &own, &nowhere, true, 230);
        assert!(known.is_empty(), "it came here");
        let open = HashSet::from(["pane"]);
        note(&mut known, look(None), &none, &open, true, 240);
        assert!(known.is_empty(), "its tab is open here");
        note(&mut known, look(None), &none, &nowhere, true, 250);
        assert_eq!(known.len(), 1);
        note(&mut known, Vec::new(), &none, &nowhere, true, 260);
        assert!(known.is_empty(), "nothing names it");
    }
}
