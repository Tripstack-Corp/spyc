//! What a save of this spyc's session says of each start's mark, beside the
//! other sessions' files: whether it goes.

use std::path::{Path, PathBuf};

use super::{
    JarProcess, Start, Starter, changing, ended, marks_in, mid_start, ours, path_in, path_of_tab,
    read, take_mark, unbegun, unmark,
};
use crate::state::sessions::{Manifest, OtherSaves, SavedProgramState, SavedTab};

impl Starter {
    fn named_in(&self, others: &OtherSaves) -> bool {
        self.start.named_in(others)
    }
}

impl Start {
    /// Whether a session's file in `others` names its tab, by an id the tab had
    /// before or by the one it has. That one counts for what the mark says of the
    /// program, so not of a start that failed or that began none.
    fn named_in(&self, others: &OtherSaves) -> bool {
        let says_a_program = !self.told && self.began();
        others.name(&self.replaces)
            || (says_a_program && others.name(std::slice::from_ref(&self.tab)))
    }

    /// Whether one session's file in `others` names its tab by an id it had before
    /// and one by the id it has: each would start the tab, closed here or not.
    fn links_others(&self, others: &OtherSaves) -> bool {
        others.name(&self.replaces) && others.name(std::slice::from_ref(&self.tab))
    }

    /// Whether `tab` is saved as this start left it, its program seen to end:
    /// nothing is left for the mark to name.
    fn saved_ended(&self, tab: &SavedTab) -> bool {
        let same = |a: Option<JarProcess>, b| a.is_some() && a == b;
        tab.program_state == SavedProgramState::Ended
            && (same(self.jar, tab.jar_process) || same(self.program, tab.jar_program))
    }
}

/// The tabs and tasks in `manifest` are in a save of this spyc's session: a
/// look finds each jar by that session now, and a restore each tab, so no
/// mark need say this spyc is starting it (#1793). A save made as a tab's
/// start was still going says nothing of what that start began, so the mark
/// that does stays for a later one (#2539, #2585).
///
/// SPYC-TRAP(restarts-mark-outlives-its-save): so does a restart's while
/// another session's file names the tab by an id it had before (#2540): the
/// mark alone says which program that file's tab is now. So does one of a tab
/// another file names by the id it has, as the tab may be made a task, whose
/// record names no program (#2571), until its own save says that its program
/// ended. Those files.
pub(super) fn taken_by_a_save(dir: &Path, manifest: &Manifest) -> OtherSaves {
    taken_beside(dir, manifest, OtherSaves::beside(dir, Some(manifest.id)))
}

/// [`taken_by_a_save`], `others` the other sessions' files as read since that save.
pub(super) fn taken_beside(dir: &Path, manifest: &Manifest, others: OtherSaves) -> OtherSaves {
    let tabs = || {
        let closed = manifest.closed_projects.iter().map(|c| &c.project);
        (manifest.projects.iter().chain(closed)).flat_map(|p| &p.tabs)
    };
    for tab in tabs() {
        let jar = tab.jar_socket.as_deref().and_then(|s| path_in(dir, s));
        let own = (!tab.pane_id.is_empty()).then(|| path_of_tab(dir, &tab.pane_id));
        let own = own.filter(|own| Some(own) != jar.as_ref());
        for path in jar.into_iter().chain(own) {
            // Before the marks are held, which starts write to.
            let _ = read(&path).is_some_and(|said| said.named_in(&others));
            let _changing = changing();
            let said = read(&path);
            let replaces = (said.as_ref()).map_or_else(Vec::new, |s| s.start.replaces.clone());
            let older = (said.as_ref()).is_some_and(|s| ours::saved_before(tab, &s.start));
            let named = said.as_ref().is_some_and(|said| {
                if said.start.saved_ended(tab) {
                    return others.name(&replaces);
                }
                said.named_in(&others)
            });
            if !mid_start(tab) && !older && !named {
                take_mark(dir, &path, said);
            }
            // The tab's starts between that save and this one, all over.
            for id in &replaces {
                let path = path_of_tab(dir, id);
                let said = read(&path);
                take_mark(dir, &path, said);
            }
        }
    }
    for task in &manifest.tasks {
        let Some(path) = path_in(dir, &task.jar_socket) else {
            continue;
        };
        // One that was a tab may be named so in another session's file.
        let said = read(&path);
        let stays =
            |said: &Starter| said.names_another_running().is_some() || said.named_in(&others);
        if !said.as_ref().is_some_and(stays) {
            unmark(&path);
        }
    }
    // A failed start's whose tab no save lists, closed since, or one's with no
    // jar, once the program it names has ended. A save made before the start
    // failed says nothing of it, and one that links two others' tabs stays.
    let stays = |start: &Start| {
        start.links_others(&others)
            || tabs().any(|t| {
                start.replaces.contains(&t.pane_id)
                    || (t.pane_id == start.tab && (mid_start(t) || start.named_in(&others)))
            })
    };
    for path in marks_in(dir) {
        // Before the marks are held, as above.
        let of_none = |said: &Starter| {
            said.left_by_an_earlier_boot(&others) || unbegun::links_nothing(said, &path, &others)
        };
        let left = read(&path).as_ref().is_some_and(|said| {
            let _ = said.start.links_others(&others);
            of_none(said)
        });
        let _changing = changing();
        let said = read(&path).filter(|s| {
            // One whose jar `jar::spawn` reaped has no token. Nor has one that
            // waits yet, whose tab this save may be older than.
            let gone_to = s.start.jar.is_some() || s.start.asked();
            let failed = |at: &PathBuf| gone_to && super::super::tokens::load_in(dir, at).is_none();
            let over = match &s.start.socket {
                Some(at) => failed(at),
                None => s.start.program.is_some_and(ended),
            };
            let ours = s.is_this() && (s.start.told || over);
            (ours || left && of_none(s)) && !stays(&s.start)
        });
        if said.is_some() {
            take_mark(dir, &path, said);
        }
    }
    others
}
