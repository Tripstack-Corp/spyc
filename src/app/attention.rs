//! Which agents need the user, in every project (#99): `Space !` / `^a !`
//! going to one, and each project's roll-up for the status bar, the title and
//! `Space j`.
//!
//! [`needs_user`] says whether a tab needs the user, for all of them.
//! [`pick`] orders every agent waiting on the user: blocked ones first, the
//! longest-waiting first, then failed ones, then dones not yet seen. It goes on
//! from the agent the user is at, so pressing again walks through them all,
//! even as a done just visited stops counting. [`App::go_to_attention`] goes there: the
//! project, the tab, and the keyboard in its pane, which is brought into view
//! first. [`rollup`] is a project's most urgent agent, its chip's glyph.

use std::borrow::Cow;
use std::collections::HashMap;
use std::time::Instant;

use ratatui::style::Color;

use super::App;
use super::state::{self, ProjectId};
use crate::pane::{AgentActivity, PaneTabs, TabInfo};
use crate::ui::project_chips::{ProjectAttention, ProjectChip, ProjectChips};

/// An agent waiting on the user: where it is, and since when.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Waiting {
    /// Its project's place in switcher order.
    pub project: usize,
    pub tab: usize,
    /// Blocked or failed, rather than a done not yet seen.
    pub blocked: bool,
    /// When its wait began. `None` sorts after every known time: when a program
    /// failed isn't recorded, and a blocked report lands before the walk that
    /// times it.
    pub since: Option<Instant>,
}

/// A waiting agent's place in urgency order: blocked before an unseen done,
/// the longest-waiting first, then switcher and tab order. Unique per tab, so
/// the order doesn't depend on the order the projects are walked in.
pub(super) type WaitKey = (bool, bool, Option<Instant>, usize, usize);

impl Waiting {
    pub(super) const fn key(&self) -> WaitKey {
        (
            !self.blocked,
            self.since.is_none(),
            self.since,
            self.project,
            self.tab,
        )
    }
}

/// `waiting` in urgency order: the order `Space !` walks and the agent board
/// lists.
pub(super) fn in_order(waiting: &[Waiting]) -> Vec<Waiting> {
    let mut order = waiting.to_vec();
    order.sort_by_key(Waiting::key);
    order
}

/// The agent to go to: the first after `after` in urgency order, wrapping,
/// or the most urgent when the user isn't at one. `after` needn't be listed
/// any more: a done the user has just seen has dropped out.
pub(super) fn pick(waiting: &[Waiting], after: Option<WaitKey>) -> Option<Waiting> {
    let order = in_order(waiting);
    after
        .and_then(|key| order.iter().find(|w| w.key() > key))
        .or_else(|| order.first())
        .copied()
}

/// Whether a tab needs the user, and for what: it is blocked, or its program
/// reported an error, or it is done and not yet `seen`. A `^z`-suspended tab
/// doesn't, as its dot shows 💤 in place of its state, nor does one put off.
/// The one answer for the roll-up, `Space !` and the title's count, so none
/// says "nothing needs you" beside another's red `■`.
fn needs_user(info: &TabInfo, seen: bool) -> Option<ProjectAttention> {
    wants(info, seen).filter(|_| !info.later.is_put_off())
}

/// [`needs_user`]'s answer for a tab whether or not the user has put it off.
pub(super) fn wants(info: &TabInfo, seen: bool) -> Option<ProjectAttention> {
    if info.suspended {
        return None;
    }
    match info.shown_activity(seen) {
        AgentActivity::Blocked | AgentActivity::Error => Some(ProjectAttention::Blocked),
        AgentActivity::Done if !seen && info.unseen_done.is_some() => {
            Some(ProjectAttention::UnseenDone)
        }
        AgentActivity::Done
        | AgentActivity::Working
        | AgentActivity::Waiting
        | AgentActivity::Idle
        | AgentActivity::Unknown => None,
    }
}

/// Whether the user has put off an agent that needs them.
pub(super) fn put_off(info: &TabInfo) -> bool {
    info.later.is_put_off() && wants(info, false).is_some()
}

/// Why a tab that needs the user does, as the board, its menu and the flash
/// on going to it say: what it is blocked on, by its kind, an error, or a turn
/// that finished. An agent's own note isn't in it.
pub(super) fn reason(info: &TabInfo) -> String {
    reason_of(info, info.waiting_for())
}

/// [`reason`] as the event log has it, without what a blocked tool acts on:
/// the log is kept.
fn kept_reason(info: &TabInfo) -> String {
    reason_of(info, info.blocked_on().map(Cow::Borrowed))
}

fn reason_of(info: &TabInfo, on: Option<Cow<'_, str>>) -> String {
    match info.activity {
        AgentActivity::Error => "error".to_owned(),
        AgentActivity::Blocked => {
            blocked_why(info, on).unwrap_or_else(|| ProjectAttention::Blocked.words().to_owned())
        }
        _ => ProjectAttention::UnseenDone.words().to_owned(),
    }
}

/// What a blocked tab waits on, by its kind first: a question, a plan, a
/// permission and what for (`on`), or the error its turn ended on. Its label is
/// [`TabInfo::blocked_on`]'s: a kind by name, else the tool or the action a
/// permission is asked for.
fn blocked_why(info: &TabInfo, on: Option<Cow<'_, str>>) -> Option<String> {
    let (label, on) = (info.blocked_on()?, on?);
    Some(match label {
        "question" | "a question" | "plan" | "permission" | "sign-in" => {
            on.strip_prefix("a ").unwrap_or(&on).to_owned()
        }
        _ => on.strip_prefix("stopped: ").map_or_else(
            || format!("permission: {on}"),
            |error| format!("error: {error}"),
        ),
    })
}

/// What one project's agents most need from the user, from each tab and
/// whether it is in view: [`needs_user`]'s answer, then at work, then waiting
/// on work of its own. `None` while every agent is idle or its done is seen,
/// and for a project running none. A `^z`-suspended tab counts for nothing.
pub(super) fn rollup<'a>(
    tabs: impl IntoIterator<Item = (&'a TabInfo, bool)>,
) -> Option<ProjectAttention> {
    tabs.into_iter()
        .filter(|(info, _)| !info.suspended)
        .filter_map(|(info, seen)| {
            needs_user(info, seen).or(match info.activity {
                AgentActivity::Working => Some(ProjectAttention::Working),
                AgentActivity::Waiting => Some(ProjectAttention::Waiting),
                _ => None,
            })
        })
        .max()
}

impl App {
    /// Every open project's chip for the status bar, in switcher order, while
    /// several are open. With one, the bar reads as it always has.
    pub(super) fn project_chips(&self, pulse: Color) -> Option<ProjectChips> {
        let attention = self.project_attention();
        let chips: Vec<ProjectChip> = self
            .state
            .open_projects()
            .map(|p| ProjectChip {
                label: p.label(),
                attention: attention.get(&p.id).copied(),
                active: p.id == self.state.active,
            })
            .collect();
        let held = self.held_project();
        let held = held.and_then(|id| self.state.open_projects().position(|p| p.id == id));
        (chips.len() > 1).then_some(ProjectChips { chips, pulse, held })
    }

    /// Each open project's [`rollup`], the tab in view counted as seen.
    /// Projects with nothing to say are left out.
    pub(super) fn project_attention(&self) -> HashMap<ProjectId, ProjectAttention> {
        let in_view = self.in_view_tab();
        self.runtime
            .every_tab_set()
            .filter_map(|(id, tabs)| {
                let seen = |i| id == self.state.active && in_view == Some(i);
                let tabs = tabs.tabs().iter().enumerate();
                Some((id, rollup(tabs.map(|(i, e)| (&e.info, seen(i))))?))
            })
            .collect()
    }

    /// How many tabs are blocked or failed in the projects out of view,
    /// `^z`-suspended ones aside: the title's count, for a user looking at
    /// another window.
    pub(super) fn blocked_elsewhere(&self) -> usize {
        self.runtime
            .every_tab_set()
            .filter(|(id, _)| *id != self.state.active)
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|e| needs_user(&e.info, false) == Some(ProjectAttention::Blocked))
            .count()
    }

    /// `Space !`: go to the agent that needs you ([`pick`]), or say that none
    /// does.
    pub(super) fn go_to_attention(&mut self) {
        let ids: Vec<ProjectId> = self.state.open_projects().map(|p| p.id).collect();
        let here = ids.iter().position(|id| *id == self.state.active);
        let waiting = self.waiting_agents(&ids);
        let Some(to) = pick(&waiting, self.attention_from(here, &waiting)) else {
            let tabs = self.runtime.every_tab_set().flat_map(|(_, t)| t.tabs());
            let later = tabs.filter(|e| put_off(&e.info)).count();
            self.state.flash_info(match later {
                0 => "nothing needs you".to_owned(),
                n => format!("nothing else needs you ({n} for later, Space b)"),
            });
            return;
        };
        self.go_to_agent(ids[to.project], to.tab);
    }

    /// Go to the agent in `tab` of `project`: its project, its tab, and the
    /// keyboard in its pane. If the agent needs the user, it flashes the tab
    /// and why: "tab 2: permission: Bash". `Space !` goes on from it if it was
    /// waiting.
    pub(super) fn go_to_agent(&mut self, project: ProjectId, tab: usize) {
        let ids: Vec<ProjectId> = self.state.open_projects().map(|p| p.id).collect();
        let waited = self
            .waiting_agents(&ids)
            .iter()
            .find(|w| (ids[w.project], w.tab) == (project, tab))
            .map(Waiting::key);
        if project != self.state.active {
            self.switch_project(project);
        }
        self.bring_pane_into_view();
        self.go_to_tab(|tabs| tabs.switch_to(tab));
        let pane = self.runtime.project().pane_tabs.as_ref();
        if let Some(key) = waited {
            self.view.attention_last = pane.map(|tabs| (tabs.active_info().id.clone(), key));
        }
        let info = pane.map(PaneTabs::active_info);
        if let Some(info) = info.filter(|info| wants(info, false).is_some()) {
            let went = |why| format!("tab {}: {why}", tab + 1);
            let (shown, kept) = (went(reason(info)), went(kept_reason(info)));
            self.state.flash_info_noting(shown, &kept);
        }
    }

    /// Whether an agent in any project is waiting on the user: whether
    /// `Space !` has one to go to.
    pub(super) fn someone_waits(&self) -> bool {
        let ids: Vec<ProjectId> = self.state.open_projects().map(|p| p.id).collect();
        !self.waiting_agents(&ids).is_empty()
    }

    /// Where the walk goes on from: the agent in view if it is waiting, else
    /// the last one `Space !` went to while the user is still at it, though it
    /// may have stopped waiting; else nowhere, so the walk starts at the top.
    fn attention_from(&self, here: Option<usize>, waiting: &[Waiting]) -> Option<WaitKey> {
        let tab = self.in_view_tab()?;
        let project = here?;
        if let Some(w) = waiting
            .iter()
            .find(|w| (w.project, w.tab) == (project, tab))
        {
            return Some(w.key());
        }
        let pane = &self.runtime.project().pane_tabs.as_ref()?.active_info().id;
        self.view
            .attention_last
            .as_ref()
            .filter(|(last, _)| last == pane)
            // Its place is where the tab is by now.
            .map(|&(_, (calm, untimed, since, ..))| (calm, untimed, since, project, tab))
    }

    /// Every agent waiting on the user, in every project ([`needs_user`]). An
    /// agent that has gone back to work keeps its unseen done but isn't
    /// waiting, as its dot shows. `ids` is the switcher's order.
    pub(super) fn waiting_agents(&self, ids: &[ProjectId]) -> Vec<Waiting> {
        let mut waiting = Vec::new();
        for (id, tabs) in self.runtime.every_tab_set() {
            let Some(project) = ids.iter().position(|p| *p == id) else {
                continue;
            };
            for (tab, entry) in tabs.tabs().iter().enumerate() {
                let info = &entry.info;
                let Some(need) = needs_user(info, false) else {
                    continue;
                };
                let blocked = need == ProjectAttention::Blocked;
                waiting.push(Waiting {
                    project,
                    tab,
                    blocked,
                    since: if blocked {
                        info.blocked_since
                    } else {
                        info.unseen_done
                    },
                });
            }
        }
        waiting
    }

    /// The pane the user is sent to, drawn: shown, not zoomed onto the right
    /// column, and not under a modal pager, closed as `q` would close a
    /// picker. A list zoom becomes the agent's pane zoomed, in
    /// [`App::go_to_tab`].
    fn bring_pane_into_view(&mut self) {
        if self.modal_pager_open() {
            self.clear_pending_pickers();
            self.clear_pager();
        }
        let pane = &mut self.state.active_project_mut().pane;
        pane.pane_hidden = false;
        if pane.zoom == state::ZoomTarget::RightColumn {
            pane.zoom = state::ZoomTarget::None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Waiting, pick, rollup};
    use crate::pane::{AgentActivity, TabInfo};
    use crate::ui::project_chips::ProjectAttention;
    use std::time::{Duration, Instant};

    fn tab(activity: AgentActivity, unseen: bool) -> TabInfo {
        let mut info = TabInfo::new("claude", "/tmp");
        info.activity = activity;
        info.unseen_done = unseen.then(Instant::now);
        info
    }

    /// The most urgent tab speaks for its project: blocked, then a done not
    /// yet seen, then work, then a wait on its own work.
    #[test]
    fn a_project_shows_its_most_urgent_agent() {
        use AgentActivity::{Blocked, Done, Idle, Waiting, Working};
        let of = |tabs: &[TabInfo]| rollup(tabs.iter().map(|t| (t, false)));
        let all = [
            tab(Waiting, false),
            tab(Working, false),
            tab(Idle, true),
            tab(Blocked, false),
        ];
        assert_eq!(of(&all), Some(ProjectAttention::Blocked));
        assert_eq!(of(&all[..3]), Some(ProjectAttention::UnseenDone));
        assert_eq!(of(&all[..2]), Some(ProjectAttention::Working));
        assert_eq!(of(&all[..1]), Some(ProjectAttention::Waiting));
        assert_eq!(of(&[tab(Idle, false), tab(Done, false)]), None);
    }

    /// A done counts only while unseen: not on the tab in view, nor once
    /// seen, and an agent back at work shows its work.
    #[test]
    fn a_seen_done_or_one_back_at_work_says_nothing_new() {
        use AgentActivity::{Done, Idle, Unknown, Working};
        let one = |t: TabInfo, seen| rollup([(&t, seen)]);
        assert_eq!(
            one(tab(Done, true), false),
            Some(ProjectAttention::UnseenDone)
        );
        assert_eq!(one(tab(Idle, true), true), None);
        assert_eq!(one(tab(Done, true), true), None);
        assert_eq!(
            one(tab(Working, true), false),
            Some(ProjectAttention::Working)
        );
        assert_eq!(one(tab(Unknown, false), false), None, "a shell tab");
    }

    /// A suspended agent's dot is 💤, so it says nothing for its project,
    /// whatever its state underneath.
    #[test]
    fn a_suspended_agent_says_nothing() {
        let mut blocked = tab(AgentActivity::Blocked, false);
        blocked.suspended = true;
        assert_eq!(rollup([(&blocked, false)]), None);
    }

    fn at(project: usize, tab: usize, blocked: bool, since: Option<Instant>) -> Waiting {
        Waiting {
            project,
            tab,
            blocked,
            since,
        }
    }

    /// Where each press lands, starting from nowhere, for `n` presses.
    fn walk(all: &[Waiting], n: usize) -> Vec<(usize, usize)> {
        let mut after = None;
        (0..n)
            .map(|_| {
                let w = pick(all, after).expect("an agent");
                after = Some(w.key());
                (w.project, w.tab)
            })
            .collect()
    }

    /// Blocked before an unseen done whatever their times, the longest wait
    /// first, an untimed wait last, and switcher then tab order on a tie;
    /// then it wraps.
    #[test]
    fn the_most_urgent_comes_first() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_secs(1);
        let all = [
            at(0, 0, false, Some(t0)),
            at(2, 0, true, Some(t1)),
            at(1, 3, true, Some(t0)),
            at(0, 1, true, None),
            at(1, 0, true, Some(t0)),
        ];
        assert_eq!(
            walk(&all, 6),
            [(1, 0), (1, 3), (2, 0), (0, 1), (0, 0), (1, 0)]
        );
    }

    /// Two equal waits go in switcher order, whatever order they're listed
    /// in: the walk over the projects has none of its own.
    #[test]
    fn a_tie_goes_in_switcher_order() {
        let t0 = Instant::now();
        let all = [at(1, 0, true, Some(t0)), at(0, 0, true, Some(t0))];
        assert_eq!(walk(&all, 2), [(0, 0), (1, 0)]);
        assert_eq!(pick(&[], None), None);
    }

    /// From a done the user has just seen, which no longer waits, the walk
    /// goes on to the next, rather than back to the top.
    #[test]
    fn it_goes_on_past_an_agent_no_longer_waiting() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_secs(1);
        let seen = at(1, 0, false, Some(t0)).key();
        let all = [at(0, 0, true, Some(t1)), at(1, 1, false, Some(t1))];
        assert_eq!(
            pick(&all, Some(seen)).map(|w| (w.project, w.tab)),
            Some((1, 1))
        );
    }
}
