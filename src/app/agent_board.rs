//! The agent board (`Space b`, #2424): every agent in every open project, under
//! what it needs from you, and why it needs you (#2425). Enter goes to one,
//! `s` marks its finished turn seen and `<` puts it off (#2426).
//!
//! A pager picker, made as `Space j`'s is. [`App::agent_board`] gathers the
//! rows: those needing you are exactly the agents `Space !` walks, in its order
//! (`attention`), so the two can't disagree; the rest follow in switcher and
//! tab order, which doesn't move as time passes. It reads what the hooks, the
//! program and the screen scan have already put on each tab, and no screen or
//! transcript. The branch each agent is on it has looked up off the loop
//! ([`places`]), and what each agent has posted itself is in the Model
//! ([`posts`]), which a thread keeps on disk ([`files`]) and other agents may
//! read ([`reads`]). Under the agents come
//! the threads of the board of the project in view ([`thread`]).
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

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::run::RunCtx;
use super::scheduler::Deadline;
use super::state::ProjectId;
use super::{App, Effect, PagerView, attention};
use crate::agent::board_posts::{Kind, Posts};
use crate::agent::status_hook::Background;
use crate::pane::{AgentActivity, PaneTabs, TabEntry, TabInfo};
use crate::state::sessions::AgentKind;
use crate::ui::agent_board::{At, Board, Dot, Group, Row, Says, age, next_age};
use crate::ui::pager::list_keys::ListKeys;
use crate::ui::pager::{PickerKind, pager_inner_area};
use crate::ui::project_chips::ProjectAttention;

pub(super) mod files;
pub(super) mod places;
mod posts;
mod reads;
mod thread;

/// What of the boards isn't the Model's.
#[derive(Default)]
pub(super) struct Boards {
    /// The branch and worktree of each agent on the board in view, landed with
    /// `Wake::BoardPlaces`; `settle_agent_board` drains it.
    pub(super) places: places::Places,
    /// The thread that keeps the boards on disk, and what it says of them.
    pub(super) files: files::BoardFiles,
}

/// What a key on a row says once its tab is gone.
pub(super) const CLOSED: &str = "that tab has closed";

/// Whether the board lists a tab: it runs an agent, or its program has said
/// what it is doing (OSC 7501), as `Space !` goes to such a tab too.
pub(super) fn listed(info: &TabInfo) -> bool {
    info.agent().kind() != AgentKind::Other || info.activity != AgentActivity::Unknown
}

/// Which group a tab `Space !` doesn't go to is in.
fn quiet_group(info: &TabInfo, closed: bool) -> Group {
    match info.activity {
        _ if attention::put_off(info) => Group::Later,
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
    let needed = matches!(group, Group::NeedsYou | Group::Later);
    let with_note = |attention: ProjectAttention, note: Option<&str>| {
        let words = attention.words();
        note.map_or_else(|| words.to_owned(), |n| format!("{words}: {n}"))
    };
    let word = match info.activity {
        AgentActivity::Blocked if needed && info.blocked_on().is_none() => {
            return with_note(ProjectAttention::Blocked, note(AgentActivity::Blocked));
        }
        _ if needed => return attention::reason(info),
        _ if closed => return info.end_words().unwrap_or_else(|| "ended".to_owned()),
        _ if info.suspended => "suspended",
        AgentActivity::Waiting => {
            return with_note(ProjectAttention::Waiting, note(AgentActivity::Waiting));
        }
        AgentActivity::Working => ProjectAttention::Working.words(),
        AgentActivity::Done => ProjectAttention::UnseenDone.words(),
        AgentActivity::Error => "error",
        // Listed for what it posted alone.
        _ if !listed(info) => "posted",
        _ => "idle",
    };
    word.to_owned()
}

/// [`why`], and the background work the agent has running where that doesn't
/// say so already, as a `waiting` with the hook's own note does.
fn why_and_work(info: &TabInfo, group: Group, closed: bool) -> String {
    let why = why(info, group, closed);
    let work = info.background().filter(|_| !closed);
    match work.and_then(Background::words) {
        Some(work) if !why.contains(&work) => format!("{why} \u{b7} {work}"),
        _ => why,
    }
}

/// The tab's dot, for one with something to show.
const fn dot(info: &TabInfo, group: Group) -> Option<Dot> {
    let needed = matches!(group, Group::NeedsYou | Group::Later);
    Some(Dot::As(match info.activity {
        AgentActivity::Error if needed => return Some(Dot::Failed),
        AgentActivity::Blocked if needed => ProjectAttention::Blocked,
        _ if needed => ProjectAttention::UnseenDone,
        _ if matches!(group, Group::Seen) => return None,
        AgentActivity::Waiting => ProjectAttention::Waiting,
        _ => ProjectAttention::Working,
    }))
}

/// Collects the rows, and the soonest any of their ages reads differently.
struct Rows<'a> {
    /// Each open project's id and label, in switcher order.
    projects: &'a [(ProjectId, String)],
    places: &'a places::Places,
    posts: &'a Posts,
    /// Whether a tab is on a production host.
    production: &'a dyn Fn(&TabEntry) -> bool,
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
            news: info.later.news(),
            dot: dot(info, group),
            agent: info.shown_label(),
            place: if self.projects.len() > 1 {
                format!("{label}:{}", tab + 1)
            } else {
                format!("tab {}", tab + 1)
            },
            production: (self.production)(entry),
            age,
            why: why_and_work(info, group, closed),
            checkout: self.places.of(&info.id),
            says: self.posts.newest(&info.id).map(|post| Says {
                text: post.text.clone(),
                asks: post.kind == Kind::Question,
            }),
            gone: false,
        });
    }
}

/// The keys of `board` with the highlight on `line`.
fn keys(board: &Board, line: Option<usize>) -> ListKeys {
    match board.at(line.unwrap_or(0)) {
        Some(At::Thread(row)) if row.stopped => ListKeys::ON_A_STOPPED_THREAD,
        Some(At::Thread(_)) => ListKeys::ON_A_THREAD,
        _ => ListKeys::ON_AN_AGENT,
    }
}

fn with_ctrl_or_alt(key: KeyEvent) -> bool {
    key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
}

impl App {
    /// Whether the board has a row for a tab: it is [`listed`], or what runs in
    /// it has posted, which can be read nowhere else.
    fn on_board(&self, info: &TabInfo) -> bool {
        listed(info) || self.state.board_posts.newest(&info.id).is_some()
    }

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
            places: &self.runtime.pickers.boards.places,
            posts: &self.state.board_posts,
            production: &|tab| self.is_on_production(tab),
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
                if needing.contains(&(project, tab)) || !self.on_board(&entry.info) {
                    continue;
                }
                let group = quiet_group(&entry.info, entry.pane.is_closed());
                rows.add((project, tab), entry, group, entry.info.state_began());
            }
        }
        (Board::new(rows.list), rows.next_age)
    }

    /// `Space b`: open the board, the most urgent agent highlighted, or with none
    /// the first thread, or say that no agent runs.
    pub(super) fn open_agent_board(&mut self) {
        let now = Instant::now();
        let mut view = PagerView::new_styled("agents", Vec::new());
        let room = self.board_room(&view);
        let (board, _) = self.agent_board(now);
        let board = board.with(self.board_threads(room, None, now).0);
        if board.is_empty() {
            self.state.flash_info("no agents are running");
            return;
        }
        self.clear_pending_pickers();
        view.picker = Some(PickerKind::Agents);
        view.no_history = true;
        view.show_line_numbers = false;
        view.wrap = false;
        view.lines = board.lines(room, &self.view.theme).into();
        view.picker_cursor = board.step(0, false);
        view.list_keys = Some(keys(&board, view.picker_cursor));
        view.column_names = board.column_names(view.picker_cursor.unwrap_or(0), room);
        view.agent_board = Some(board);
        self.set_pager(view);
    }

    /// The columns the board's rows have: the pager's frame, less its border.
    fn board_room(&self, view: &PagerView) -> usize {
        let (w, h) = self.view.term_size;
        let frame = pager_inner_area(ratatui::layout::Rect::new(0, 0, w, h), view);
        usize::from(frame.width.saturating_sub(2))
    }

    /// Bring a board in view up to date with its agents and its threads, or a
    /// thread's page in view with its thread, and arm the wake for
    /// its next change of age; disarm it with none in view. Runs after the
    /// activity walk, whose states it shows. Returns whether the frame changed.
    pub(super) fn settle_agent_board(&mut self, now: Instant, ctx: &mut RunCtx) -> bool {
        let shown = self.picker_in_view(PickerKind::Agents);
        // Under its help, or an agent's posts, it keeps the branches it has.
        let open = self.is_open_under(|view| view.picker == Some(PickerKind::Agents));
        self.settle_board_places(open, now);
        if !shown {
            ctx.scheduler.disarm(Deadline::AgentBoard);
            return self.picker_in_view(PickerKind::Thread) && self.settle_thread_page();
        }
        let Some(view) = self.view.project().pager.as_ref() else {
            return false;
        };
        let room = self.board_room(view);
        let threads = view.agent_board.as_ref().and_then(Board::threads);
        let (threads, thread_age) = self.board_threads(room, threads, now);
        let (board, agent_age) = self.agent_board(now);
        let board = board.with(threads);
        match agent_age.into_iter().chain(thread_age).min() {
            Some(at) => ctx.scheduler.arm(Deadline::AgentBoard, at),
            None => ctx.scheduler.disarm(Deadline::AgentBoard),
        }
        let cursor = view.picker_cursor.unwrap_or(0);
        let viewport = view.last_viewport_h.get().max(1);
        let shown = (view.scroll..view.scroll + usize::from(viewport)).contains(&cursor);
        let old = view.agent_board.as_ref();
        let (board, line) = match old.and_then(|old| Some((old, old.at(cursor)?))) {
            Some((old, At::Agent(row))) => {
                let open = self.runtime.tab_of_pane(&row.pane).is_some();
                let board = board.keeping(old, &row.pane, open);
                let line = board.line_of(&row.pane);
                (board, line)
            }
            Some((old, At::Thread(row))) => {
                // One taken off leaves the highlight to the thread in its place.
                let place = old.place_of_thread(row.root).unwrap_or(0);
                let place = board.place_of_thread(row.root).unwrap_or(place);
                let line = board.line_of_nth_thread(place);
                (board, line)
            }
            None => (board, None),
        };
        let line = line.or_else(|| board.step(0, false));
        let keys = Some(keys(&board, line));
        let names = board.column_names(line.unwrap_or(0), room);
        // The threads' lines are equal where the boards are: there may be
        // thousands, and this runs at each pass.
        let agents = board.agent_lines(room, &self.view.theme);
        if old == Some(&board)
            && view.picker_cursor == line
            && view.list_keys == keys
            && view.column_names == names
            && agents.iter().eq(view.lines.iter().take(agents.len()))
        {
            // Kept all the same: it knows until when its rows are right.
            if let Some(view) = self.view.project_mut().pager.as_mut() {
                view.agent_board = Some(board);
            }
            return false;
        }
        let lines = board.with_threads(agents);
        if let Some(view) = self.view.project_mut().pager.as_mut() {
            view.list_keys = keys;
            view.column_names = names;
            view.lines = lines.into();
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

    /// The board's keys: `j`/`k` (or arrows) step from agent to agent, and on to
    /// the threads, over the headings. Enter goes to the agent highlighted, `u`
    /// shows what it has posted, `s` marks its finished turn seen and `<` puts it
    /// off, the highlight going on to the next that needs the user. On a thread
    /// Enter opens it, `x` takes it off and `+` lets it go on. Other keys fall
    /// through to the pager's; one that leaves the cursor on a heading stands
    /// for the agent under it, which the next settle highlights.
    pub(super) fn handle_pager_agent_board(
        &mut self,
        key: KeyEvent,
        viewport: u16,
    ) -> Option<Vec<Effect>> {
        self.picker_in_view(PickerKind::Agents).then_some(())?;
        let thread = self.thread_highlighted();
        match key.code {
            KeyCode::Enter if let Some(root) = thread => self.open_thread(root),
            KeyCode::Char('x') if !with_ctrl_or_alt(key) => {
                let whose = self.board_of(self.state.active_project().id);
                self.ask_to_take_off(whose, thread?);
            }
            KeyCode::Char('+') if !with_ctrl_or_alt(key) => {
                let whose = self.board_of(self.state.active_project().id);
                self.let_go_on(whose, thread?);
            }
            KeyCode::Char('u' | 's' | '<') if thread.is_some() && !with_ctrl_or_alt(key) => {
                let view = self.view.project_mut().pager.as_mut()?;
                view.flash = Some("that key needs an agent; Enter opens the thread".to_owned());
            }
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
            KeyCode::Char('u') if !with_ctrl_or_alt(key) => self.show_board_posts(),
            KeyCode::Char(c @ ('s' | '<')) if !with_ctrl_or_alt(key) => {
                let done = self.settle_board_agent(c == '<');
                let view = self.view.project_mut().pager.as_mut()?;
                let cursor = view.picker_cursor.unwrap_or(0);
                match done {
                    Ok(true) => {
                        if let Some(to) = view.agent_board.as_ref()?.after(cursor) {
                            view.picker_move(to as isize - cursor as isize, viewport);
                        }
                    }
                    Ok(false) => {}
                    Err(why) => view.flash = Some(why),
                }
            }
            _ => return None,
        }
        Some(Vec::new())
    }

    /// Mark the highlighted agent's finished turn seen, or for `later` put the
    /// agent off, one already put off being brought back. It acts on what the
    /// row shows: one with something newer to say is left as it is. Returns
    /// whether the agent needs the user no longer, or why nothing was done.
    fn settle_board_agent(&mut self, later: bool) -> Result<bool, String> {
        let view = self.view.project().pager.as_ref();
        let row = view.and_then(|view| {
            let cursor = view.picker_cursor.unwrap_or(0);
            view.agent_board.as_ref()?.row_at(cursor)
        });
        let Some(row) = row.cloned() else {
            return Ok(false);
        };
        let mut tabs = self
            .runtime
            .every_tab_set_mut()
            .flat_map(|(_, tabs)| tabs.tabs_mut());
        let Some(entry) = tabs.find(|entry| entry.info.id == row.pane) else {
            return Err(CLOSED.to_owned());
        };
        let info = &mut entry.info;
        if row.gone {
            return Err("that agent has ended".to_owned());
        }
        if info.later.news() != row.news {
            return Err("it has changed: look again".to_owned());
        }
        let wants = attention::wants(info, false);
        if later {
            if wants.is_none() {
                return Err("it doesn't need you now".to_owned());
            }
            let back = info.later.is_put_off();
            if back {
                info.later.bring_back();
            } else {
                info.later.put_off();
            }
            return Ok(!back);
        }
        match wants {
            Some(ProjectAttention::UnseenDone) => {
                info.mark_seen();
                Ok(true)
            }
            Some(_) => Err(format!("not a finished turn: {}", attention::reason(info))),
            None => Err("no finished turn to mark".to_owned()),
        }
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
        let Some((project, tab)) = self.runtime.place_of_pane(&pane) else {
            view.flash = Some(CLOSED.to_owned());
            return;
        };
        self.clear_pager();
        self.view.needs_full_repaint = true;
        self.go_to_agent(project, tab);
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
