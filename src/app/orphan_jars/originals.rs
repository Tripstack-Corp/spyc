//! The jars of a session this spyc has a copy of, and whose session a jar no
//! spyc owns is.
//!
//! A copy restored with no claim (`Taken::Unclaimed`, #2476) may have an
//! original no spyc runs, its jars with no owner: the copy's look finds them
//! as any crash's, but they are the original's, which `spyc -r` takes back
//! once spyc can write its claim. So the look leaves out every jar the
//! original's record names. The restore that made the copy notes them
//! ([`App::leave_what_is_an_originals`]); a spyc that has the copy's own record, after
//! a `^d`, an `:upgrade` or a crash, knows the original by the program a held
//! tab of the copy names ([`of_originals`]), so no record says more.
//!
//! A spyc nothing tells of the original offers such a jar as any other, and
//! says of each whose it is ([`named_by_session`]).

use std::path::{Path, PathBuf};

use crate::app::App;
use crate::pane::jar::JarProcess;
use crate::pane::jar::orphans::Orphan;
use crate::state::sessions::{Manifest, SavedTab, Taken};

use super::same_jar;

impl App {
    /// The restore of `session` is a copy, as `taken` says: while its claim is
    /// another spyc's, or can't be made, no record names a spyc to ask of its
    /// jars. Its codex tabs' conversations stay its own in any copy.
    pub(in crate::app) fn leave_what_is_an_originals(
        &mut self,
        session: &Manifest,
        taken: Option<Taken>,
    ) {
        if matches!(taken, Some(Taken::Claimed | Taken::Unclaimed)) {
            self.refused_the_jars_of(session);
        }
        if taken.is_some() || session.saved_elsewhere() {
            self.leave_an_originals_conversations(session);
        }
    }

    /// The programs of the originals that this spyc's tabs are held beside.
    pub(super) fn programs_of_originals(&self) -> Vec<JarProcess> {
        let open = (self.runtime.every_tab_set())
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|e| e.info.copy_of.is_some())
            .filter_map(|e| e.pane.saved_program());
        let deferred = (self.state.open_projects())
            .flat_map(|p| &p.deferred_tabs)
            .map(|d| &d.tab);
        let closed = (self.state.closed_projects.iter()).flat_map(|c| &c.project.tabs);
        let kept = (deferred.chain(closed))
            .filter(|t| t.copy_of.is_some())
            .filter_map(|t| t.jar_program);
        open.chain(kept).collect()
    }
}

/// The jars of each session in `saved` that ran one of `programs` in a tab
/// of its own, not a copy's.
pub(super) fn of_originals(saved: &[Manifest], programs: &[JarProcess]) -> Vec<PathBuf> {
    let ran =
        |t: &SavedTab| t.copy_of.is_none() && t.jar_program.is_some_and(|p| programs.contains(&p));
    let is_original = |m: &&Manifest| {
        let closed = m.closed_projects.iter().map(|c| &c.project);
        (m.projects.iter().chain(closed)).any(|p| p.tabs.iter().any(ran))
    };
    (saved.iter().filter(is_original))
        .flat_map(Manifest::jar_sockets)
        .map(Path::to_path_buf)
        .collect()
}

/// `offered`, each jar no spyc holds with the session in `saved` that lists
/// it, which no spyc runs.
pub(super) fn named_by_session(mut offered: Vec<Orphan>, saved: &[Manifest]) -> Vec<Orphan> {
    for orphan in offered.iter_mut().filter(|o| o.held_by.is_none()) {
        let lists = |m: &&Manifest| m.jar_sockets().any(|s| same_jar(s, &orphan.socket));
        let session = saved.iter().find(|m| lists(m) && !m.running());
        orphan.session = session.map_or_else(String::new, |m| m.name.clone());
    }
    offered
}

/// The jar `o` as the two pop-ups name it: whose it is after its name. A
/// flash, which has one row, names it without.
pub(super) fn with_session(o: &Orphan) -> String {
    super::named(o) + &of_sessions(std::slice::from_ref(o), " of")
}

/// `jars` so, in one line.
pub(super) fn all_with_sessions(jars: &[&Orphan]) -> String {
    let names: Vec<String> = jars.iter().map(|o| with_session(o)).collect();
    names.join(", ")
}

/// The sessions `found` are of, `of` before them; nothing when none is.
pub(super) fn of_sessions(found: &[Orphan], of: &str) -> String {
    let mut names: Vec<String> = (found.iter())
        .filter(|o| !o.session.is_empty())
        .map(|o| spyc_jar::clean::shown_name(&o.session))
        .collect();
    names.sort();
    names.dedup();
    match names.as_slice() {
        [] => String::new(),
        [one] => format!("{of} session {one}"),
        many => format!("{of} sessions {}", super::some_of(many)),
    }
}
