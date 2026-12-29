//! A builder for many agents in several projects, each reporting at a set
//! time: what the tests of the walk to the agent that needs you, of the status
//! bar's chips and of the agent board start from.
//!
//! Times are seconds after the first agent's tab opened, so an order by how long each
//! has waited is the test's to set, never the machine's. Reports go in the
//! order of their times, as they would land: each settles every tab at its own
//! moment.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::jar_start::short_dir;
use super::project_tabs::{agent_tab_in, report_at};
use super::*;
use crate::pane::jar::test_dir::TestDir;
use crate::pane::{AgentActivity, TabInfo};

/// The name the builder gives the session.
pub(super) const SESSION: &str = "SAFFRON_CUMIN";

/// Projects open in one `App`, in switcher order, and their agents.
pub(super) struct Many {
    pub(super) app: App,
    pub(super) ids: Vec<state::ProjectId>,
    pub(super) homes: Vec<PathBuf>,
    /// When the first agent's tab opened.
    start: Option<Instant>,
    /// The latest report's time, which the next may not come before.
    latest: Duration,
}

impl Many {
    /// `homes` open as projects in that order, the user in the one at `in_view`,
    /// with stand-in jars in `jars`.
    fn over(homes: Vec<PathBuf>, in_view: usize, jars: &TestDir) -> Self {
        let mut app = App::test_app_in_jars(homes[0].clone(), jars);
        let first = app.state.active;
        app.ready_test_project(first, &homes[0]);
        let mut ids = vec![first];
        ids.extend(homes[1..].iter().map(|home| app.add_test_project(home)));
        app.make_active(ids[in_view]);
        app.state.session_name = Some(SESSION.to_string());
        Self {
            app,
            ids,
            homes,
            start: None,
            latest: Duration::ZERO,
        }
    }

    /// Another spyc on the same projects, with the same state directory and
    /// jars of its own.
    pub(super) fn beside(&self) -> (Self, TestDir) {
        let jars = short_dir();
        (Self::over(self.homes.clone(), 0, &jars), jars)
    }

    /// Give project `i` an agent tab, and return its tab index.
    pub(super) fn agent(&mut self, i: usize) -> usize {
        self.opened(i).0
    }

    /// Give project `i` an agent tab: its index, and when it opened.
    fn opened(&mut self, i: usize) -> (usize, Instant) {
        agent_tab_in(&mut self.app, self.ids[i], &self.homes[i], "claude");
        let (tab, opened) = self.app.as_project(self.ids[i], |app| {
            let tabs = app.runtime.project().pane_tabs.as_ref();
            let tabs = tabs.expect("the agent's tab is open").tabs();
            let last = tabs.len() - 1;
            (last, tabs[last].info.spawn_at)
        });
        self.start.get_or_insert(opened);
        (tab, opened)
    }

    /// Project `i`'s new agent reports `status` as its tab opens, and the walk
    /// sees it.
    pub(super) fn reports(&mut self, i: usize, status: AgentActivity) {
        let (tab, opened) = self.opened(i);
        report_at(&mut self.app, self.ids[i], tab, status, opened);
    }

    /// Where project `i` is.
    pub(super) fn home(&self, i: usize) -> PathBuf {
        self.homes[i].clone()
    }

    /// `secs` seconds after the first agent's tab opened.
    pub(super) fn at(&self, secs: u64) -> Instant {
        self.start.expect("premise: an agent's tab is open") + Duration::from_secs(secs)
    }

    /// Project `i`'s agent in `tab` reports `status` at `secs`, and the walk
    /// sees it.
    pub(super) fn says_at(&mut self, i: usize, tab: usize, status: AgentActivity, secs: u64) {
        let at = Duration::from_secs(secs);
        assert!(at >= self.latest, "premise: reports go in time order");
        self.latest = at;
        let at = self.at(secs);
        report_at(&mut self.app, self.ids[i], tab, status, at);
    }

    /// Read or change the tab at `tab` of project `i`.
    pub(super) fn edit<R>(&mut self, i: usize, tab: usize, f: impl FnOnce(&mut TabInfo) -> R) -> R {
        self.app.as_project(self.ids[i], |app| {
            let tabs = app.runtime.project_mut().pane_tabs.as_mut();
            f(&mut tabs.expect("a tab").tabs_mut()[tab].info)
        })
    }

    /// Close the tab at `tab` of project `i`, one of several.
    pub(super) fn close(&mut self, i: usize, tab: usize) {
        self.app.as_project(self.ids[i], |app| {
            let tabs = app.runtime.project_mut().pane_tabs.as_mut();
            let left = tabs
                .expect("a tab")
                .remove_at(tab, &crate::pane::Closes::default());
            assert!(left, "premise: the project keeps a tab");
        });
    }

    /// A new agent in project `i` for each of `reports`, a project's place,
    /// a status and its time. Returns each one's tab index. A project that had
    /// a tab stays on it.
    pub(super) fn all_say(&mut self, reports: &[(usize, AgentActivity, u64)]) -> Vec<usize> {
        let was: Vec<(state::ProjectId, usize)> = self
            .app
            .runtime
            .every_tab_set()
            .map(|(id, tabs)| (id, tabs.active_index()))
            .collect();
        let tabs: Vec<usize> = reports.iter().map(|&(i, ..)| self.agent(i)).collect();
        for (id, tab) in was {
            self.app.as_project(id, |app| {
                let own = app.runtime.project_mut().pane_tabs.as_mut();
                own.expect("it had a tab").switch_to(tab);
            });
        }
        let mut by_time: Vec<usize> = (0..reports.len()).collect();
        by_time.sort_by_key(|&n| reports[n].2);
        for n in by_time {
            let (i, status, secs) = reports[n];
            self.says_at(i, tabs[n], status, secs);
        }
        tabs
    }
}

/// `names` open as projects in that order, the user in the one at `in_view`,
/// the session named [`SESSION`].
pub(super) fn with_projects(names: &[&str], in_view: usize, test: impl FnOnce(&mut Many)) {
    let tmp = short_dir();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let [state_dir, rc_home] = ["state", "home"].map(|d| base.join(d));
    let homes: Vec<PathBuf> = names.iter().map(|d| base.join(d)).collect();
    for d in [&state_dir, &rc_home].into_iter().chain(&homes) {
        std::fs::create_dir_all(d).unwrap();
    }
    crate::state::with_state_root(&state_dir, || {
        crate::config::with_home_root(&rc_home, || {
            test(&mut Many::over(homes, in_view, &tmp));
        });
    });
}

/// Where the user is: the project's place and its active tab.
pub(super) fn whereabouts(t: &Many) -> (usize, usize) {
    let project = t.ids.iter().position(|id| *id == t.app.state.active);
    let tabs = t.app.runtime.project().pane_tabs.as_ref();
    (
        project.expect("the project in view is one of the builder's"),
        tabs.map_or(0, crate::pane::PaneTabs::active_index),
    )
}

/// Twelve agents in three projects, told in no order: `Space !` walks them
/// blocked first, then the unseen dones, the longest wait first in each, and
/// passes over those at work.
#[test]
fn space_bang_walks_many_agents_in_the_order_they_have_waited() {
    use AgentActivity::{Blocked, Done, Working};
    with_projects(&["aproj", "bproj", "cproj"], 0, |t| {
        t.agent(0);
        let tabs = t.all_say(&[
            (0, Working, 2),
            (0, Blocked, 40),
            (0, Done, 7),
            (1, Blocked, 10),
            (1, Done, 3),
            (1, Working, 11),
            (1, Blocked, 30),
            (2, Done, 5),
            (2, Blocked, 20),
            (2, Working, 1),
            (2, Blocked, 50),
        ]);
        let walk = [
            (1, tabs[3]),
            (2, tabs[8]),
            (1, tabs[6]),
            (0, tabs[1]),
            (2, tabs[10]),
            (1, tabs[4]),
            (2, tabs[7]),
            (0, tabs[2]),
        ];
        let walked: Vec<(usize, usize)> = walk
            .iter()
            .map(|_| {
                t.app.go_to_attention();
                whereabouts(t)
            })
            .collect();
        assert_eq!(walked, walk);
    });
}
