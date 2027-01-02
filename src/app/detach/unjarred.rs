//! What a handover would end, or must wait for: a tab, `!` capture or
//! background task running outside a jar, or a tab whose jar is still
//! starting (its stand-in, `Pane::starting`), which runs in that jar a moment
//! later. `^d`, `:upgrade` and `spyc/release` refuse for the first kind, in
//! words that say which, and wait for the second (`start_wait`); `:detach
//! project` refuses for either in its project.
//!
//! In spyc's own jar a `^d` only frees the terminal, so it asks nothing here.
//! An upgrade in place replaces spyc, which closes the terminal of whatever
//! runs outside a jar, so it refuses for that ([`App::ends_in_place`]),
//! and for one still being taken back from the spyc the session came from
//! ([`App::still_taken_back`]). Each waits too for a Claude tab whose
//! `/resume` hasn't been typed and checked ([`App::not_in_its_conversation`]).
//!
//! A tab outside a jar whose terminal has closed (`TabEnd::Unseen`) counts while
//! its program runs on, since a handover ends that program too; once its end
//! was seen the tab holds nothing (`Pane::outlived_its_terminal`).

use super::super::App;
use super::super::state::{AppState, ProjectId};
use super::super::tasks::TaskStatus;
use crate::pane::Pane;
use crate::pane::tabs::TabEntry;

/// Where a tab's program runs, as a handover sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabJar {
    /// In a jar: a handover keeps it.
    Jarred,
    /// Its jar is starting, its pane a stand-in until the start lands.
    Starting,
    /// Outside a jar: it would end with spyc.
    Outside,
    /// The same, its terminal closed and its end not seen.
    Unseen,
}

impl TabJar {
    /// A pane's: `jarred` and `starting` as `PtyHost::jarred` and
    /// `Pane::starting` say.
    const fn of(jarred: bool, starting: bool) -> Self {
        match (jarred, starting) {
            (true, _) => Self::Jarred,
            (false, true) => Self::Starting,
            (false, false) => Self::Outside,
        }
    }

    /// `pane`'s, `None` once its program has ended.
    fn of_pane(pane: &mut Pane) -> Option<Self> {
        if pane.is_closed() {
            return pane.outlived_its_terminal().then_some(Self::Unseen);
        }
        let starting = pane.starting() || lands_unended(pane);
        Some(Self::of(pane.host.jarred(), starting))
    }
}

/// Whether `pane` stands in for a program that didn't start here, its start
/// landed and the stand-in's own end not read yet: nothing runs in it, and its
/// tab reads as ended a moment later.
pub(in crate::app) fn lands_unended(pane: &Pane) -> bool {
    !pane.is_closed() && !pane.starting() && !pane.host.jarred() && pane.process_id().is_none()
}

/// The tab a handover refuses for, of `tabs`, and how it runs: the first
/// outside a jar, else the first whose jar is still starting. One outside a
/// jar goes first, since asking again won't change it.
fn refused_for<T>(tabs: impl IntoIterator<Item = (T, TabJar)>) -> Option<(T, TabJar)> {
    let mut starting = None;
    for (tab, jar) in tabs {
        match jar {
            TabJar::Outside | TabJar::Unseen => return Some((tab, jar)),
            TabJar::Starting if starting.is_none() => starting = Some((tab, jar)),
            _ => {}
        }
    }
    starting
}

/// The longest name of another project a refusal says: with a longer one, what
/// to do about its tab might be cut from an 80-column line.
const PROJECT_AT_MOST: usize = 30;

/// Whose tab a refusal names, before `tab X`: `the` for the project in view's.
fn whose(state: &AppState, project: ProjectId) -> String {
    if project == state.active {
        return "the".into();
    }
    (state.label_of(project))
        .map(|label| spyc_jar::clean::shown_name(&label))
        .filter(|label| label.chars().count() <= PROJECT_AT_MOST)
        .map_or_else(|| "another project's".into(), |label| format!("{label}'s"))
}

/// The most of an open file's name, or a command, a refusal says.
const SHOWS_AT_MOST: usize = 40;

/// `whose` tab, as a refusal names it.
fn tab_named(whose: &str, entry: &TabEntry) -> String {
    format!("{whose} tab {}", entry.info.shown_label())
}

/// The capture `title`, as a refusal names it.
fn capture_named(title: &str) -> String {
    let name = crate::pane::tabs::task_name(title);
    format!("the capture {}", crate::pane::tabs::shown_label(&name))
}

/// What a handover would end, or must wait for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum Unjarred {
    /// It runs outside a jar and would end with spyc: `the tab X`, or
    /// `PROJECT's tab X` out of view, `the capture X` or `task N`.
    Outside(String),
    /// `the tab X`, `the capture X` or `task N`, whose jar is still
    /// starting.
    Starting(String),
    /// `the tab X`, outside a jar, whose terminal has closed and whose
    /// program may still run.
    Unseen(String),
}

impl Unjarred {
    /// A capture or task with no jar yet: one on its way when `starting`.
    const fn of_task(what: String, starting: bool) -> Self {
        if starting {
            Self::Starting(what)
        } else {
            Self::Outside(what)
        }
    }

    /// It, said with `outside` after one that runs outside a jar, or may, and
    /// `starting` after a tab whose jar is still starting. What to do about a
    /// tab comes first: the status line is one row, and cuts what is longer.
    pub(in crate::app) fn said(&self, outside: &str, starting: &str) -> String {
        match self {
            Self::Outside(what) => format!("{what} runs outside a jar{outside}"),
            Self::Starting(what) => format!("{what}'s jar is still starting{starting}"),
            Self::Unseen(what) => format!("close {what} first, as it may still run{outside}"),
        }
    }

    /// The first of `tabs`, each with its project, a handover refuses for
    /// ([`refused_for`]); `whose` says a project's as [`whose`] does.
    fn tab_of<'a, P>(
        tabs: impl Iterator<Item = (P, &'a mut TabEntry)>,
        whose: impl FnOnce(P) -> String,
    ) -> Option<Self> {
        let tabs = tabs.filter_map(|(project, e)| {
            let jar = TabJar::of_pane(&mut e.pane)?;
            Some(((project, e), jar))
        });
        let ((project, entry), jar) = refused_for(tabs)?;
        let whose = whose(project);
        let what = tab_named(&whose, entry);
        Some(match jar {
            TabJar::Starting => Self::Starting(what),
            TabJar::Unseen => Self::Unseen(what),
            _ => Self::Outside(what),
        })
    }

    /// [`Self::tab_of`] the tabs of one project, named already.
    pub(in crate::app) fn tab_in(tabs: &mut [TabEntry]) -> Option<Self> {
        let tabs = tabs.iter_mut().filter(|e| !e.waits_for_its_host());
        Self::tab_of(tabs.map(|e| ((), e)), |()| "the".into())
    }
}

/// Of `tabs`, the first whose `/resume` is still to be typed or checked
/// (`TabEntry::awaits_its_conversation`): the next spyc would find it saved as
/// in a conversation it was never given.
pub(in crate::app) fn not_in_its_conversation<'a>(
    tabs: impl IntoIterator<Item = &'a TabEntry>,
) -> Option<String> {
    (tabs.into_iter().find(|e| e.awaits_its_conversation())).map(|e| {
        let label = e.info.shown_label();
        format!("the tab {label} is still resuming its conversation")
    })
}

impl App {
    /// [`not_in_its_conversation`] of every project's tabs, as `^d` and
    /// `:upgrade` say it.
    pub(in crate::app) fn not_in_its_conversation(&self) -> Option<String> {
        let sets = self.runtime.every_tab_set();
        not_in_its_conversation(sets.flat_map(|(_, tabs)| tabs.tabs().iter()))
            .map(|what| format!("{what}; try again in a moment"))
    }

    /// What a handover would end, or must wait for: a tab, a `!` capture or
    /// a background task outside a jar, or one whose jar is still starting.
    pub(in crate::app) fn unjarred(&mut self) -> Option<Unjarred> {
        self.unjarred_tab().or_else(|| self.unjarred_work().next())
    }

    /// What an upgrade in place would end: the first of those outside a jar.
    /// One whose jar is still starting holds up no upgrade in place, as the
    /// spyc it becomes takes that jar back.
    pub(in crate::app) fn ends_in_place(&mut self) -> Option<Unjarred> {
        let ends = |what: &Unjarred| !matches!(what, Unjarred::Starting(_));
        // A tab outside a jar comes before one whose jar is starting.
        self.unjarred_tab()
            .filter(ends)
            .or_else(|| self.unjarred_work().find(ends))
    }

    /// How many tabs of any project have a program that is running and runs on
    /// through a detach: in a jar, or anywhere once spyc has one of its own,
    /// since spyc then stays as it is.
    pub(super) fn tabs_that_run_on(&mut self) -> usize {
        let spyc_stays = self.runtime.own_jar.is_some();
        (self.runtime.every_tab_set_mut())
            .flat_map(|(_, tabs)| tabs.tabs_mut())
            .map(|e| match TabJar::of_pane(&mut e.pane) {
                _ if e.info.suspended || e.pane.starting() => false,
                Some(TabJar::Jarred) => true,
                Some(TabJar::Outside) => spyc_stays,
                _ => false,
            })
            .filter(|runs_on| *runs_on)
            .count()
    }

    /// The tab of any project a handover refuses for.
    fn unjarred_tab(&mut self) -> Option<Unjarred> {
        let state = &self.state;
        let tabs = self
            .runtime
            .every_tab_set_mut()
            .flat_map(|(id, tabs)| tabs.tabs_mut().iter_mut().map(move |e| (id, e)))
            .filter(|(_, e)| !e.waits_for_its_host());
        Unjarred::tab_of(tabs, |id| whose(state, id))
    }

    /// The `!` capture and each background task that runs in no jar yet.
    fn unjarred_work(&self) -> impl Iterator<Item = Unjarred> {
        let capture = (self.runtime.pending_capture.as_ref())
            .filter(|c| !c.finished && !c.host.jarred())
            .map(|c| {
                let what = capture_named(&c.title);
                let starting = c.jar_start.is_some() || c.host.process_id().is_none();
                Unjarred::of_task(what, starting)
            });
        let tasks = (self.runtime.background_tasks.tasks.iter())
            .filter(|t| matches!(t.status, TaskStatus::Running) && !t.host.jarred())
            .map(|t| {
                let starting = t.jar_start.is_some() || t.host.process_id().is_none();
                Unjarred::of_task(format!("task {}", t.id), starting)
            });
        capture.into_iter().chain(tasks)
    }

    /// Whether `what`, as a refusal named it, runs in a jar: a tab by its
    /// label, whose project may have come into view or left it since.
    pub(super) fn runs_in_a_jar(&mut self, what: &str) -> bool {
        let tab = (self.runtime.every_tab_set_mut()).any(|(_, tabs)| {
            tabs.tabs_mut().iter_mut().any(|e| {
                matches!(TabJar::of_pane(&mut e.pane), Some(TabJar::Jarred))
                    && what.ends_with(&tab_named("", e))
            })
        });
        let capture = (self.runtime.pending_capture.iter())
            .any(|c| c.host.jarred() && what == capture_named(&c.title));
        let mut tasks = self.runtime.background_tasks.tasks.iter();
        tab || capture || tasks.any(|t| t.host.jarred() && what == format!("task {}", t.id))
    }

    /// A closed tab, or a closed capture or task, whose start hasn't ended:
    /// spyc gone, nothing would name what it begins, nor end it.
    pub(in crate::app) fn closed_start(&self) -> Option<&'static str> {
        if self.a_closed_tab_starts() {
            return Some("a closed tab");
        }
        self.a_closed_capture_starts().then_some("a closed capture")
    }

    /// Why a handover, which would end it, is refused for an editor, or any
    /// program, open in the top pane or column `b` of a project: to close it. Or
    /// for a restore that waits for a disk, or asks its jars after that: what
    /// spyc has until then is saved nowhere, and would be handed over as the
    /// session.
    pub(in crate::app) fn open_in_front(&self) -> Option<String> {
        if self.runtime.disks.restores.waits() {
            return Some(
                "its session waits for a disk to be restored; Esc there goes on without it".into(),
            );
        }
        if self.restore_goes_on() {
            return Some("its session is being restored; try again in a moment".into());
        }
        (self.state.open_projects()).find_map(|p| self.open_in_front_of(p.id))
    }

    /// [`Self::open_in_front`], in project `id`.
    pub(in crate::app) fn open_in_front_of(&self, id: ProjectId) -> Option<String> {
        let what = self.shown_in_front(id)?;
        let place = if id == self.state.active {
            String::new()
        } else {
            format!(" in {}", whose(&self.state, id).trim_end_matches("'s"))
        };
        Some(format!("close {what} first: it is still open{place}"))
    }

    /// The file, or the command, open there in any project, by name.
    pub(in crate::app) fn what_is_open_in_front(&self) -> Option<String> {
        (self.state.open_projects()).find_map(|p| self.shown_in_front(p.id))
    }

    fn shown_in_front(&self, id: ProjectId) -> Option<String> {
        let shows = self.runtime.shown_in_front(id)?;
        Some(if shows.is_empty() {
            "the editor".to_string()
        } else {
            spyc_jar::clean::shown(shows, SHOWS_AT_MOST)
        })
    }

    /// The tab whose start has failed and whose end isn't read yet: an upgrade
    /// in place saves it once it reads as ended.
    pub(super) fn landed_unended(&self) -> Option<String> {
        self.runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs().iter())
            .find(|e| lands_unended(&e.pane))
            .map(|e| format!("the tab {}", e.info.shown_label()))
    }

    /// The tab or task whose jar is still being taken back, while a spyc
    /// this one took a session from runs and may hold it: an upgrade in
    /// place would leave it detached (#2153). With that spyc gone, or a tab
    /// only starting, which names no jar yet, there is nothing to wait for,
    /// so a jar that never answers doesn't hold every upgrade up.
    pub(in crate::app) fn still_taken_back(&self) -> Option<String> {
        let tab = self
            .runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs().iter())
            .find(|e| e.pane.starting() && !e.pane.is_closed() && e.pane.jar_socket().is_some())
            .map(|e| format!("the tab {}", e.info.shown_label()));
        let what = tab.or_else(|| {
            let mut tasks = self.runtime.background_tasks.tasks.iter();
            tasks
                .find(|t| t.jar_start.is_some() && t.host.jar_socket().is_some())
                .map(|t| format!("task {}", t.id))
        })?;
        crate::pane::jar::a_giver_runs().then_some(what)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tab whose jar is still starting is refused for only when no tab runs
    /// outside a jar, whichever comes first; a jarred tab never is.
    #[test]
    fn a_tab_outside_a_jar_is_refused_for_before_one_whose_jar_starts() {
        use TabJar::{Jarred, Outside, Starting};
        assert_eq!(refused_for([("a", Jarred), ("b", Jarred)]), None);
        assert_eq!(
            refused_for([("a", Jarred), ("b", Starting), ("c", Starting)]),
            Some(("b", Starting))
        );
        assert_eq!(
            refused_for([("a", Starting), ("b", Jarred), ("c", Outside)]),
            Some(("c", Outside))
        );
        assert_eq!(
            refused_for([("a", Outside), ("b", Starting)]),
            Some(("a", Outside))
        );
        assert_eq!(refused_for::<&str>([]), None);
    }

    /// One whose program may still run is refused for as one that runs is.
    #[test]
    fn a_tab_whose_program_may_still_run_is_refused_for_as_one_outside_a_jar() {
        use TabJar::{Jarred, Outside, Starting, Unseen};
        assert_eq!(
            refused_for([("a", Starting), ("b", Jarred), ("c", Unseen)]),
            Some(("c", Unseen))
        );
        assert_eq!(
            refused_for([("a", Unseen), ("b", Outside)]),
            Some(("a", Unseen))
        );
    }

    /// A pane in a jar is jarred whatever else it says; a stand-in, not yet
    /// jarred, is starting; any other pane runs outside a jar.
    #[test]
    fn a_pane_is_jarred_starting_or_outside() {
        assert_eq!(TabJar::of(true, false), TabJar::Jarred);
        assert_eq!(TabJar::of(true, true), TabJar::Jarred);
        assert_eq!(TabJar::of(false, true), TabJar::Starting);
        assert_eq!(TabJar::of(false, false), TabJar::Outside);
    }

    /// A tab whose jar is still starting is never said to run outside a jar.
    #[test]
    fn a_starting_tab_is_said_to_be_starting() {
        let tab = || "the tab sh".to_string();
        let (outside, starting) = (" and would end with spyc", "; try again in a moment");
        assert_eq!(
            Unjarred::Starting(tab()).said(outside, starting),
            "the tab sh's jar is still starting; try again in a moment"
        );
        assert_eq!(
            Unjarred::Outside(tab()).said(outside, starting),
            "the tab sh runs outside a jar and would end with spyc"
        );
        assert_eq!(
            Unjarred::Unseen(tab()).said(outside, starting),
            "close the tab sh first, as it may still run and would end with spyc"
        );
    }
}
