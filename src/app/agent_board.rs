//! The agent board (`Space b`, #2424): every agent in every open project, under
//! what it needs from you, and why it needs you (#2425). Enter goes to one.
//!
//! A pager picker, made as `Space j`'s is. [`App::agent_board`] gathers the
//! rows: those needing you are exactly the agents `Space !` walks, in its order
//! (`attention`), so the two can't disagree; the rest follow in switcher and
//! tab order, which doesn't move as time passes. It reads what the hooks, the
//! program and the screen scan have already put on each tab, and no screen,
//! transcript or directory of its own.
//!
//! The board is kept on its pager ([`PagerView::agent_board`]) beside the
//! lines drawn from it. A project switched away from keeps its pager, so rows
//! kept anywhere else could come to belong to another project's lines. While it
//! is in view [`App::settle_agent_board`] brings it up to date before every
//! wait, the highlight staying on its agent: a row is a pane id, and one whose
//! tab has closed or whose agent has ended stays, marked, until the highlight
//! leaves it. One [`Deadline`] is armed, for when an age next reads
//! differently; with the board closed there is none.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};

use super::run::RunCtx;
use super::scheduler::Deadline;
use super::state::ProjectId;
use super::{App, Effect, PagerView, attention};
use crate::pane::{AgentActivity, PaneTabs, TabEntry, TabInfo};
use crate::state::sessions::AgentKind;
use crate::ui::agent_board::{Board, Dot, Group, Row, age, next_age};
use crate::ui::pager::{PickerKind, pager_inner_area};
use crate::ui::project_chips::ProjectAttention;

const TITLE: &str = "agents — j/k+Enter to go, / to search, q to close";

/// Whether the board lists a tab: it runs an agent, or its program has said
/// what it is doing (OSC 7501), as `Space !` goes to such a tab too.
fn listed(info: &TabInfo) -> bool {
    info.agent().kind() != AgentKind::Other || info.activity != AgentActivity::Unknown
}

/// Which group a tab that doesn't need the user is in.
const fn quiet_group(info: &TabInfo, closed: bool) -> Group {
    match info.activity {
        AgentActivity::Working | AgentActivity::Waiting if !info.suspended && !closed => {
            Group::Working
        }
        _ => Group::Seen,
    }
}

/// Why a tab needs the user, or what it is doing. It says no more than the
/// tab's dot does: a blocked one that named nothing just "needs you".
fn why(info: &TabInfo, group: Group, closed: bool) -> String {
    let note = |status| {
        let said = info.reported.as_ref().filter(|r| r.status == status);
        said.and_then(|r| r.note.as_deref())
    };
    let word = match info.activity {
        AgentActivity::Error if group == Group::NeedsYou => return "error".to_owned(),
        AgentActivity::Blocked if group == Group::NeedsYou => {
            return blocked_why(info).unwrap_or_else(|| {
                note(AgentActivity::Blocked)
                    .map_or_else(|| "needs you".to_owned(), |n| format!("needs you: {n}"))
            });
        }
        _ if group == Group::NeedsYou => "finished",
        _ if closed => "ended",
        _ if info.suspended => "suspended",
        AgentActivity::Waiting => {
            return note(AgentActivity::Waiting)
                .map_or_else(|| "waiting".to_owned(), |n| format!("waiting: {n}"));
        }
        AgentActivity::Working => "working",
        AgentActivity::Done => "finished",
        AgentActivity::Error => "error",
        _ => "idle",
    };
    word.to_owned()
}

/// What a blocked tab waits on, by its kind first: a question, a plan, a
/// permission and what for, or the error its turn ended on. Its label is
/// [`TabInfo::blocked_on`]'s: a kind by name, else the tool or the action a
/// permission is asked for.
fn blocked_why(info: &TabInfo) -> Option<String> {
    let label = info.blocked_on()?;
    let on = info.waiting_for()?;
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

/// The tab's dot, for one with something to show.
const fn dot(info: &TabInfo, group: Group) -> Option<Dot> {
    Some(Dot::As(match (group, info.activity) {
        (Group::NeedsYou, AgentActivity::Error) => return Some(Dot::Failed),
        (Group::NeedsYou, AgentActivity::Blocked) => ProjectAttention::Blocked,
        (Group::NeedsYou, _) => ProjectAttention::UnseenDone,
        (Group::Working, AgentActivity::Waiting) => ProjectAttention::Waiting,
        (Group::Working, _) => ProjectAttention::Working,
        (Group::Seen, _) => return None,
    }))
}

/// Collects the rows, and the soonest any of their ages reads differently.
struct Rows<'a> {
    /// Each open project's id and label, in switcher order.
    projects: &'a [(ProjectId, String)],
    now: Instant,
    list: Vec<Row>,
    next_age: Option<Instant>,
}

impl Rows<'_> {
    /// Add `entry`, tab `tab` of the project at `project`, as it has been
    /// since `since`.
    fn add(
        &mut self,
        (project, tab): (usize, usize),
        entry: &TabEntry,
        group: Group,
        since: Option<Instant>,
    ) {
        let info = &entry.info;
        let closed = entry.pane.is_closed();
        let age = since.map_or_else(String::new, |since| {
            let secs = self.now.saturating_duration_since(since).as_secs();
            let next = since + Duration::from_secs(next_age(secs));
            self.next_age = Some(self.next_age.map_or(next, |at| at.min(next)));
            age(secs)
        });
        let label = &self.projects[project].1;
        self.list.push(Row {
            pane: info.id.clone(),
            group,
            dot: dot(info, group),
            agent: crate::pane::tabs::strip_exit_suffix(&info.shown_label()),
            place: if self.projects.len() > 1 {
                format!("{label}:{}", tab + 1)
            } else {
                format!("tab {}", tab + 1)
            },
            age,
            why: why(info, group, closed),
            gone: false,
        });
    }
}

impl App {
    /// The board as it is at `now`, and when an age on it next changes.
    fn agent_board(&self, now: Instant) -> (Board, Option<Instant>) {
        let projects: Vec<(ProjectId, String)> = self
            .state
            .open_projects()
            .map(|p| (p.id, p.label()))
            .collect();
        let ids: Vec<ProjectId> = projects.iter().map(|(id, _)| *id).collect();
        let tabs: HashMap<ProjectId, &PaneTabs> = self.runtime.every_tab_set().collect();
        let mut rows = Rows {
            projects: &projects,
            now,
            list: Vec::new(),
            next_age: None,
        };
        let mut needing = HashSet::new();
        for w in attention::in_order(&self.waiting_agents(&ids)) {
            let at = (w.project, w.tab);
            if let Some(entry) = tabs.get(&ids[w.project]).and_then(|t| t.tabs().get(w.tab)) {
                needing.insert(at);
                // Not `w.since`, which for a finish is the first one not seen.
                let since = entry.info.state_began().or(w.since);
                rows.add(at, entry, Group::NeedsYou, since);
            }
        }
        for (project, id) in ids.iter().enumerate() {
            let Some(tabs) = tabs.get(id) else {
                continue;
            };
            for (tab, entry) in tabs.tabs().iter().enumerate() {
                if needing.contains(&(project, tab)) || !listed(&entry.info) {
                    continue;
                }
                let group = quiet_group(&entry.info, entry.pane.is_closed());
                rows.add((project, tab), entry, group, entry.info.state_began());
            }
        }
        (Board::new(rows.list), rows.next_age)
    }

    /// `Space b`: open the board, the most urgent agent highlighted, or say
    /// that no agent runs.
    pub(super) fn open_agent_board(&mut self) {
        let (board, _) = self.agent_board(Instant::now());
        if board.is_empty() {
            self.state.flash_info("no agents are running");
            return;
        }
        self.clear_pending_pickers();
        let mut view = PagerView::new_styled(TITLE, Vec::new());
        view.picker = Some(PickerKind::Agents);
        view.no_history = true;
        view.show_line_numbers = false;
        view.wrap = false;
        view.lines = board.lines(self.board_room(&view), &self.view.theme);
        view.picker_cursor = board.step(0, false);
        view.agent_board = Some(board);
        self.set_pager(view);
    }

    /// The columns the board's rows have: the pager's frame, less its border.
    fn board_room(&self, view: &PagerView) -> usize {
        let (w, h) = self.view.term_size;
        let frame = pager_inner_area(ratatui::layout::Rect::new(0, 0, w, h), view);
        usize::from(frame.width.saturating_sub(2))
    }

    /// Bring a board in view up to date with its agents, and arm the wake for
    /// its next change of age; disarm it with none in view. Runs after the
    /// activity walk, whose states it shows. Returns whether the frame changed.
    pub(super) fn settle_agent_board(&mut self, now: Instant, ctx: &mut RunCtx) -> bool {
        if !self.picker_in_view(PickerKind::Agents) {
            ctx.scheduler.disarm(Deadline::AgentBoard);
            return false;
        }
        let (board, next_age) = self.agent_board(now);
        match next_age {
            Some(at) => ctx.scheduler.arm(Deadline::AgentBoard, at),
            None => ctx.scheduler.disarm(Deadline::AgentBoard),
        }
        let Some(view) = self.view.project().pager.as_ref() else {
            return false;
        };
        let room = self.board_room(view);
        let cursor = view.picker_cursor.unwrap_or(0);
        let viewport = view.last_viewport_h.get().max(1);
        let shown = (view.scroll..view.scroll + usize::from(viewport)).contains(&cursor);
        let old = view.agent_board.as_ref();
        let on = old.and_then(|old| Some((old, old.row_at(cursor)?.pane.clone())));
        let (board, line) = match on {
            Some((old, pane)) => {
                let open = self.runtime.tab_of_pane(&pane).is_some();
                let board = board.keeping(old, &pane, open);
                let line = board.line_of(&pane);
                (board, line)
            }
            None => (board, None),
        };
        let line = line.or_else(|| board.step(0, false));
        let lines = board.lines(room, &self.view.theme);
        if old == Some(&board) && view.lines == lines && view.picker_cursor == line {
            return false;
        }
        if let Some(view) = self.view.project_mut().pager.as_mut() {
            view.lines = lines;
            view.agent_board = Some(board);
            view.picker_cursor = line;
            view.find_matches_again();
            view.clamp_state_to_lines();
            if shown {
                view.picker_move(0, viewport);
            } else {
                view.clamp_scroll_auto();
            }
        }
        true
    }

    /// The board's keys: `j`/`k` (or arrows) step from agent to agent, over
    /// the headings, and Enter goes to the one highlighted. Other keys fall
    /// through to the pager's; one that leaves the cursor on a heading stands
    /// for the agent under it, which the next settle highlights.
    pub(super) fn handle_pager_agent_board(
        &mut self,
        key: KeyEvent,
        viewport: u16,
    ) -> Option<Vec<Effect>> {
        self.picker_in_view(PickerKind::Agents).then_some(())?;
        match key.code {
            KeyCode::Char('j' | 'k') | KeyCode::Down | KeyCode::Up => {
                let down = matches!(key.code, KeyCode::Char('j') | KeyCode::Down);
                let view = self.view.project_mut().pager.as_mut()?;
                let cursor = view.picker_cursor.unwrap_or(0);
                if let Some(to) = view.agent_board.as_ref()?.step(cursor, down) {
                    let delta = to as isize - cursor as isize;
                    // Going up, the line above comes into view too: a group's
                    // first agent brings its heading.
                    let above = isize::from(!down);
                    view.picker_move(delta - above, viewport);
                    view.picker_move(above, viewport);
                }
            }
            KeyCode::Enter => self.go_to_board_agent(),
            _ => return None,
        }
        Some(Vec::new())
    }

    /// Go to the highlighted agent, wherever its tab is by now, and close the
    /// board, the pager of the project being left. One whose tab has closed is
    /// said to have, and the board stays.
    fn go_to_board_agent(&mut self) {
        let Some(view) = self.view.project_mut().pager.as_mut() else {
            return;
        };
        let cursor = view.picker_cursor.unwrap_or(0);
        let row = view.agent_board.as_ref().and_then(|b| b.row_at(cursor));
        let Some(pane) = row.map(|row| row.pane.clone()) else {
            return;
        };
        let found = self
            .runtime
            .project_of_pane(&pane)
            .zip(self.runtime.tab_of_pane(&pane).map(|(number, _)| number));
        let Some((project, number)) = found else {
            view.flash = Some("that tab has closed".to_owned());
            return;
        };
        self.clear_pager();
        self.view.needs_full_repaint = true;
        self.go_to_agent(project, number - 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::ReportedStatus;

    fn blocked(on: Option<&str>) -> TabInfo {
        let mut info = TabInfo::new("claude", "/tmp");
        info.activity = AgentActivity::Blocked;
        let at = info.spawn_at;
        let mut report = ReportedStatus::new(AgentActivity::Blocked, at, at);
        report.blocked_on = on.map(str::to_owned);
        info.reported = Some(report);
        info
    }

    /// Each label a hook, a program or the screen scan gives reads as its
    /// kind: a question, a plan, a sign-in, an error, else a permission and
    /// what for. One that named nothing claims no kind.
    #[test]
    fn a_blocked_agent_says_what_kind_of_answer_it_needs() {
        for (on, says) in [
            (Some("Bash"), "permission: Bash"),
            (Some("file edit"), "permission: file edit"),
            (Some("permission"), "permission"),
            (Some("question"), "question"),
            (Some("a question"), "question"),
            (Some("plan"), "plan"),
            (Some("sign-in"), "sign-in"),
            (Some("stopped: rate limit"), "error: rate limit"),
            (None, "needs you"),
        ] {
            assert_eq!(why(&blocked(on), Group::NeedsYou, false), says, "{on:?}");
        }
    }

    /// What the tool acts on follows it, when `[notify] blocked_detail` kept
    /// it, and an agent's own note stands in where no hook named the wait.
    #[test]
    fn a_blocked_agent_shows_the_detail_and_the_note_it_gave() {
        let mut info = blocked(Some("Bash"));
        let detail = crate::agent::status_hook::BlockedDetail::from_text("Run the tests");
        info.reported.as_mut().expect("a report").blocked_detail = detail;
        assert_eq!(
            why(&info, Group::NeedsYou, false),
            "permission: Bash \u{b7} Run the tests"
        );
        let mut info = blocked(None);
        info.reported.as_mut().expect("a report").note = Some("which branch?".to_owned());
        assert_eq!(
            why(&info, Group::NeedsYou, false),
            "needs you: which branch?"
        );
    }

    /// A tab that needs nothing says what it is doing, and a suspended or
    /// ended one that, whatever its state underneath.
    #[test]
    fn a_quiet_agent_says_what_it_is_doing() {
        let of = |activity, suspended, closed| {
            let mut info = TabInfo::new("claude", "/tmp");
            info.activity = activity;
            info.suspended = suspended;
            let group = quiet_group(&info, closed);
            (group, why(&info, group, closed))
        };
        use AgentActivity::{Blocked, Done, Idle, Waiting, Working};
        let said = |group, why: &str| (group, why.to_owned());
        assert_eq!(of(Working, false, false), said(Group::Working, "working"));
        assert_eq!(of(Waiting, false, false), said(Group::Working, "waiting"));
        assert_eq!(of(Done, false, false), said(Group::Seen, "finished"));
        assert_eq!(of(Idle, false, false), said(Group::Seen, "idle"));
        assert_eq!(of(Working, true, false), said(Group::Seen, "suspended"));
        assert_eq!(of(Blocked, true, false), said(Group::Seen, "suspended"));
        assert_eq!(of(Working, false, true), said(Group::Seen, "ended"));
    }

    /// A shell tab isn't an agent, until it runs one or its program reports.
    #[test]
    fn a_shell_tab_is_listed_once_its_program_reports() {
        let mut shell = TabInfo::new("zsh", "/tmp");
        assert!(!listed(&shell));
        shell.activity = AgentActivity::Working;
        assert!(listed(&shell));
        assert!(listed(&TabInfo::new("claude", "/tmp")));
    }
}
