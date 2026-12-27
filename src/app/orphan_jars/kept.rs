//! What this spyc holds of the jars its look finds, and what it keeps for a
//! later restore: its tabs', capture's and tasks' jars, those a restore here
//! left alone as they didn't answer (#2239), and those of a session it or
//! another spyc took over (#2238). `app::orphan_jars` says why each is kept.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::state::sessions::{ClosedProject, Judged, Manifest, SavedTab, SavedTask};

use super::same_jar;
use crate::app::App;
use crate::app::state::restore::DeferredTab;
use crate::pane::jar::place::tokens_of;
use crate::pane::jar::start_mark::{self, AskedMarks};

/// Why session info lists a tab or a task a restore here kept.
const KEPT: &str = "its jar didn't answer: kept for a later restore, which takes it back";

impl App {
    /// The jars this spyc never offers though none of its tabs has them: a
    /// later restore's, or those of a session it or another spyc took over.
    pub(super) fn jars_left_to_a_restore(&self) -> Vec<PathBuf> {
        let jars = &self.runtime.orphan_jars;
        [&jars.kept, &jars.claimed, &jars.refused]
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    }

    /// The record of `session`, which this spyc took over, is this spyc's
    /// now: its jars are too, until its restore has them.
    pub(in crate::app) fn claimed_the_jars_of(&mut self, session: &Manifest) {
        let jars = session.jar_sockets().map(Path::to_path_buf);
        self.runtime.orphan_jars.claimed.extend(jars);
    }

    /// `session` is restored now, its jars its tabs' from here.
    pub(in crate::app) fn restoring_the_jars_of(&mut self, session: &Manifest) {
        let claimed = &mut self.runtime.orphan_jars.claimed;
        claimed.retain(|c| !session.jar_sockets().any(|s| s == c));
    }

    /// This spyc was refused `session`: its jars are the spyc's that took it.
    pub(in crate::app) fn refused_the_jars_of(&mut self, session: &Manifest) {
        let jars = session.jar_sockets().map(Path::to_path_buf);
        self.runtime.orphan_jars.refused.extend(jars);
    }

    /// `manifest` as its restore brings it back, given what its jars said
    /// (`judged`): without what a running spyc's session holds, and without
    /// the tasks of the jars that didn't answer. The restore says it keeps
    /// those jars saved for a later restore of their session: this spyc holds
    /// them for it (#2239), and their tabs stay, for the restore to keep
    /// saved, unopened ([`Self::keeps_for_a_later_restore`], #2325).
    pub(in crate::app) fn kept_for_a_later_restore(
        &mut self,
        manifest: &Manifest,
        judged: &Judged,
    ) -> Manifest {
        let left_out = judged.left_out();
        let kept: HashSet<PathBuf> = left_out.intersection(&judged.unanswered).cloned().collect();
        let gone: HashSet<PathBuf> = left_out.difference(&kept).cloned().collect();
        let mut restored = manifest.without_jars(&gone);
        restored.tasks.retain(|t| !kept.contains(&t.jar_socket));
        self.runtime.orphan_jars.kept.extend(kept);
        restored
    }

    /// Whether a restore here kept `tab`'s jar for a later restore: the
    /// restore keeps the tab saved, unopened, and leaves its jar alone.
    pub(in crate::app) fn keeps_for_a_later_restore(&self, tab: &SavedTab) -> bool {
        let kept = &self.runtime.orphan_jars.kept;
        (tab.jar_socket.as_deref()).is_some_and(|s| kept.iter().any(|k| same_jar(k, s)))
    }

    /// Keep `tab`, the restored project's tab at `index`, saved and
    /// unopened, its jar kept for a later restore: this spyc's saves list it,
    /// and `:session` info says why.
    pub(in crate::app) fn keep_unopened_for_a_later_restore(
        &mut self,
        index: usize,
        tab: &SavedTab,
    ) {
        self.state
            .active_project_mut()
            .deferred_tabs
            .push(DeferredTab {
                saved_index: index,
                tab: tab.clone(),
                reason: KEPT.into(),
            });
    }

    /// Keep what `read` has beside its open projects' tabs in the jars that
    /// were `unanswered`, for a later restore: this spyc's saves name each of
    /// those tasks, and each closed project with such a tab, that tab
    /// unopened, so a handover carries them (#2339).
    pub(in crate::app) fn keep_tasks_and_closed_projects(
        &mut self,
        read: &Manifest,
        unanswered: &HashSet<PathBuf>,
    ) {
        let tasks = (read.tasks.iter()).filter(|t| unanswered.contains(&t.jar_socket));
        self.runtime.orphan_jars.kept_tasks.extend(tasks.cloned());
        let mut closed = read.closed_projects.clone();
        closed.retain_mut(|c| {
            let mut keeps = false;
            for tab in &mut c.project.tabs {
                if (tab.jar_socket.as_ref()).is_some_and(|s| unanswered.contains(s)) {
                    tab.unopened = true;
                    keeps = true;
                }
            }
            keeps
        });
        self.state.adopt_closed(&closed);
    }

    /// The closed projects of a session this spyc adopted are its own now: a
    /// tab one of them keeps unopened keeps its jar, as the spyc that saved
    /// it did (#2339).
    pub(in crate::app) fn keep_the_unopened_of(&mut self, closed: &[ClosedProject]) {
        let tabs = closed.iter().flat_map(|c| &c.project.tabs);
        let jars = tabs
            .filter(|t| t.unopened)
            .filter_map(|t| t.jar_socket.clone());
        self.runtime.orphan_jars.kept.extend(jars);
    }

    /// The tasks kept for a later restore, for a save to name.
    pub(in crate::app) fn tasks_kept_for_a_later_restore(&self) -> &[SavedTask] {
        &self.runtime.orphan_jars.kept_tasks
    }

    /// Session info's lines on the tasks kept for a later restore, which no
    /// other list here has; none when there are none.
    pub(in crate::app) fn kept_task_lines(&self) -> Vec<String> {
        let tasks = self.tasks_kept_for_a_later_restore();
        if tasks.is_empty() {
            return Vec::new();
        }
        let mut lines = vec![String::new(), "tasks not taken back (kept saved):".into()];
        lines.extend(tasks.iter().map(|t| {
            let command = crate::app::capture_starts::at_quit::shown(&t.cmd_display);
            format!("  {command} — {KEPT}")
        }));
        lines
    }

    /// The later restore of the jars at `sockets` is here: they aren't kept
    /// any more.
    pub(in crate::app) fn no_longer_kept(&mut self, sockets: &[&Path]) {
        let taken = |jar: &Path| sockets.iter().any(|s| same_jar(jar, s));
        let jars = &mut self.runtime.orphan_jars;
        jars.kept_tasks.retain(|t| !taken(&t.jar_socket));
        jars.kept.retain(|k| !taken(k));
    }

    /// Save the session at once when a restore here has kept a tab's or a
    /// task's jar for a later restore, not at the autosave's debounce (#2340). Until a
    /// save of this spyc's lists the jar, only the record of the spyc that
    /// crashed does, and the look of a spyc started meanwhile that finds the
    /// jar answering offers it as no running spyc's. A restore that leaves
    /// some of the session it claimed (`leaves_some`, #1882) is saved at once
    /// too; any other leaves its save to the autosave. Whether this saved it.
    pub(in crate::app) fn save_what_a_restore_kept(&mut self, leaves_some: bool) -> bool {
        let deferred = (self.state.open_projects()).flat_map(|p| &p.deferred_tabs);
        let closed = (self.state.closed_projects.iter()).flat_map(|c| &c.project.tabs);
        let kept = (deferred.map(|d| &d.tab).chain(closed))
            .any(|tab| self.keeps_for_a_later_restore(tab))
            || !self.runtime.orphan_jars.kept_tasks.is_empty();
        (kept || leaves_some) && self.autosave_now()
    }

    /// Mark the jars of `session` this spyc's before they are asked (#2360).
    pub(in crate::app) fn mark_the_jars_of(&self, session: &Manifest) -> AskedMarks {
        let place = self.runtime.jar_place.as_ref();
        tokens_of(place).map_or_else(AskedMarks::default, |dir| {
            start_mark::mark_asked(&dir, session.jar_sockets())
        })
    }

    /// A restore is made: the `marks` of the jars this spyc has now or keeps
    /// stay for the save that lists them, which may have been made, and the
    /// others go. A `copy` has none of them, and none of its saves lists one
    /// it kept before: all go, so other spycs' looks find the original's.
    pub(in crate::app) fn settle_the_marks(&self, marks: AskedMarks, copy: bool) {
        if copy {
            return;
        }
        let mut has = self.held_jar_sockets();
        has.extend(self.runtime.orphan_jars.kept.iter().cloned());
        marks.settle(|jar| has.iter().any(|h| same_jar(h, jar)));
    }

    /// Whether this spyc holds each of the jars at `asked`, as another
    /// spyc's look asks (`spyc/holds`, #2037): one of its tabs, its capture
    /// or a task has it, running or being started or taken back, a restore
    /// here kept it for a later restore (#2239), or it is one of a session
    /// this spyc took over and hasn't restored (#2238), by the same name or
    /// the same file. A tab or a task detached from it, its jar running on
    /// for another spyc, doesn't hold it.
    pub(in crate::app) fn holds_jars(&self, asked: &[PathBuf]) -> Vec<bool> {
        let detached: Vec<&Path> = self
            .runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs().iter())
            .filter(|e| e.pane.detached())
            .filter_map(crate::app::session::listed_jar)
            .chain(
                (self.runtime.background_tasks.tasks.iter())
                    .filter(|t| t.status.let_go())
                    .filter_map(|t| t.host.jar_socket()),
            )
            .collect();
        let held: Vec<PathBuf> = self
            .held_jar_sockets()
            .into_iter()
            .filter(|s| !detached.contains(&s.as_path()))
            .chain(self.runtime.orphan_jars.kept.iter().cloned())
            .chain(self.runtime.orphan_jars.claimed.iter().cloned())
            .collect();
        asked
            .iter()
            .map(|a| held.iter().any(|h| same_jar(a, h)))
            .collect()
    }

    /// The jar sockets this spyc's tabs, capture and tasks hold: each that a
    /// save of this spyc's lists, a tab's start that hasn't landed included
    /// (#2387).
    pub(super) fn held_jar_sockets(&self) -> Vec<PathBuf> {
        let tabs: Vec<PathBuf> = self
            .runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs().iter())
            .filter_map(|e| crate::app::session::listed_jar(e).map(Path::to_path_buf))
            .collect();
        let capture = self
            .runtime
            .pending_capture
            .iter()
            .filter_map(|c| c.host.jar_socket().map(Path::to_path_buf));
        let tasks = self
            .runtime
            .background_tasks
            .tasks
            .iter()
            .filter_map(|t| t.host.jar_socket().map(Path::to_path_buf));
        tabs.into_iter().chain(capture).chain(tasks).collect()
    }
}
