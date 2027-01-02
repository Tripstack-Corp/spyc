//! The mark a restart that began nothing leaves (#2878): the tab's new id and
//! the ids it had before are one tab's, and nothing of it runs.
//!
//! SPYC-TRAP(restarts-mark-outlives-its-save): `^a R` gives the tab its new id
//! however the start ends. With no mark, a session that names the old id and the
//! tab's own would each start the tab once the other's spyc has gone.

use std::path::{Path, PathBuf};

use super::super::tokens;
use super::ours::{self, Writer};
use super::{OtherSaves, Start, Starter, ended, left, mark_held, marks_in, read, remove};

/// Whether a session's file beside the mark at `path` names the tab of `start`
/// by an id it had before. Its own spyc's may, until the next save.
fn named_before(path: &Path, start: &Start) -> bool {
    (path.parent()).is_some_and(|dir| OtherSaves::beside(dir, None).name(&start.replaces))
}

/// What the mark at `path` is to say once `start` began nothing; none where it
/// links the tab to nothing.
pub(super) fn links(path: &Path, start: &Start) -> Option<Start> {
    let socket = start.socket.as_deref()?;
    let link = || Start::unasked_at(socket, &start.tab, start.replaces.clone());
    named_before(path, start).then(link)
}

/// The mark at `path` is over, its start having begun nothing: it says `link`,
/// or goes. [`super::CHANGING`] held.
pub(super) fn is_over(path: &Path, link: Option<Start>) {
    let said = link.and_then(|link| serde_json::to_vec(&Starter::this(link)).ok());
    if said.is_none_or(|said| mark_held(path, &said, Writer::new().over()).is_err()) {
        remove(path);
    }
}

/// Whether `said`, the mark at `path`, links a tab of which nothing runs, and that
/// no session's file in `others` names, by its id or one it had before, to nothing,
/// and is no other running spyc's: closed, or its session gone.
pub(super) fn links_nothing(said: &Starter, path: &Path, others: &OtherSaves) -> bool {
    let start = &said.start;
    // As [`super::forget_in`] leaves one: its jar's token goes once that has gone.
    let tokenless = || {
        let socket = start.socket.as_deref().zip(path.parent());
        socket.is_some_and(|(socket, dir)| tokens::load_in(dir, socket).is_none())
    };
    let over_with = || start.program.is_some_and(ended) && tokenless();
    let nothing_runs = start.unasked && !start.began() || over_with();
    let link = !start.replaces.is_empty() && !start.told && nothing_runs;
    // This process's from before its `:upgrade` stays: a save may be older.
    let over = if said.is_this() {
        ours::is_known_over(path)
    } else {
        said.starter_gone(path)
    };
    link && over && {
        let mut ids = start.replaces.clone();
        ids.push(start.tab.clone());
        !others.name(&ids)
    }
}

/// What the marks beside the saved sessions say, read once.
pub struct Beside {
    /// As [`super::left_beside`] gives them.
    pub starts: Vec<Start>,
    /// The restarts that have begun nothing yet, whether or not their spyc runs:
    /// each tab's id and those it had before.
    pub unbegun: Vec<Start>,
}

/// Every mark beside the saved sessions in `sessions`.
pub fn beside(sessions: &Path) -> Beside {
    let dir = sessions.with_file_name("jar-tokens");
    let said: Vec<(PathBuf, Starter)> = (marks_in(&dir).into_iter())
        .filter_map(|path| read(&path).map(|said| (path, said)))
        .collect();
    let restarts = said.iter().map(|(_, said)| &said.start);
    Beside {
        unbegun: restarts
            .filter(|s| !s.tab.is_empty() && !s.replaces.is_empty() && !s.began())
            .cloned()
            .collect(),
        starts: left(said),
    }
}
