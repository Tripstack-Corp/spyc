//! The threads of the project's board (#817): the rows under the agents, the
//! page a thread opens on, over the board, the one a body opens on, over that,
//! `x`, which takes a thread off after a question, and `+`, which lets one go on
//! that stopped at its bound of answers.
//!
//! What an agent wrote is drawn as text and nothing more. A body's page is
//! plain lines with no file behind them: not read as Markdown, so it has no
//! picture, no diagram and no link, and the keys that open one find none.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::posts::when;
use super::with_ctrl_or_alt;
use crate::agent::board_posts::Whose;
use crate::app::{App, Effect, Mode, PagerView, Prompt, PromptKind};
use crate::state::boards::{TakeOff, Write};
use crate::ui::agent_board::At;
use crate::ui::agent_board::threads::{MadeFor, ThreadPage, Threads, counted, page};
use crate::ui::pager::PickerKind;
use crate::ui::pager::list_keys::ListKeys;

/// What a key that needs a thread says once that has gone.
const GONE: &str = "it isn't on the board any more";

impl App {
    /// The threads of the board of the project in view, as rows of `room`
    /// columns, and when an age on them next changes. `old` is given back where
    /// nothing has changed, so an open board isn't laid out at each pass.
    pub(super) fn board_threads(
        &self,
        room: usize,
        old: Option<&Arc<Threads>>,
        now: Instant,
    ) -> (Option<Arc<Threads>>, Option<Instant>) {
        let project = self.state.active_project();
        let made_for = MadeFor {
            whose: self.board_of(project.id),
            changes: self.state.board_posts.changes(),
            label: spyc_jar::clean::shown_name(&project.label()),
            room,
            heading: self.view.theme.prompt_prefix,
        };
        let clock = jiff::Timestamp::now().as_second();
        let threads = if let Some(old) = old.filter(|old| old.are_for(&made_for, clock)) {
            Arc::clone(old)
        } else {
            let threads = self.state.board_posts.threads(&made_for.whose);
            if threads.is_empty() {
                return (None, None);
            }
            Arc::new(Threads::new(&threads, made_for, clock))
        };
        let left = u64::try_from(threads.until().saturating_sub(clock)).unwrap_or(1);
        let next = now.checked_add(Duration::from_secs(left));
        (Some(threads), next)
    }

    /// Open the thread of `root` on a page over the board.
    pub(super) fn open_thread(&mut self, root: u64) {
        let project = self.state.active_project();
        let (whose, label) = (self.board_of(project.id), project.label());
        let label = spyc_jar::clean::shown_name(&label);
        let mut view = PagerView::new_styled("", Vec::new());
        view.picker = Some(PickerKind::Thread);
        view.picker_cursor = Some(0);
        view.no_history = true;
        view.show_line_numbers = false;
        view.wrap = false;
        view.board_thread = Some(ThreadPage {
            whose,
            label,
            root,
            number: root,
            answers: 0,
            stopped: false,
            made_for: (0, 0),
            of: Vec::new(),
        });
        self.put_over(view);
        self.settle_thread_page();
    }

    /// Show `view` over the pager in view, which `q` gives back.
    pub(super) fn put_over(&mut self, view: PagerView) {
        let slot = &mut self.view.project_mut().pager;
        let under = slot.take().map(Box::new);
        *slot = Some(view.over(under));
        self.view.needs_full_repaint = true;
    }

    /// Lay the thread in view out again if its board has changed, or its width.
    /// The highlight stays on its line. Returns whether the frame changed. A
    /// thread that has gone stays as it was read, and the title says so.
    pub(super) fn settle_thread_page(&mut self) -> bool {
        let Some(view) = self.view.project().pager.as_ref() else {
            return false;
        };
        let Some(old) = &view.board_thread else {
            return false;
        };
        let made_for = (self.state.board_posts.changes(), self.board_room(view));
        if old.made_for == made_for {
            return false;
        }
        let mut shown = old.clone();
        let first = shown.made_for == (0, 0);
        shown.made_for = made_for;
        let thread = self.state.board_posts.thread(&shown.whose, shown.root);
        let laid_out = thread.map(|thread| {
            shown.number = thread.posts[0].number;
            shown.answers = thread.posts.len() - 1;
            shown.stopped = thread.stopped;
            page(&thread, made_for.1, when)
        });
        let Some(view) = self.view.project_mut().pager.as_mut() else {
            return false;
        };
        let (number, label) = (shown.number, &shown.label);
        let Some((lines, of)) = laid_out else {
            view.title = format!("#{number} was taken off the board of {label}");
            view.list_keys = Some(ListKeys::THREAD_GONE);
            view.board_thread = Some(shown);
            return true;
        };
        let keys = if shown.stopped {
            ListKeys::STOPPED_THREAD
        } else {
            ListKeys::THREAD
        };
        let (title, keys) = (format!("#{number} on the board of {label}"), Some(keys));
        if view.lines == lines && view.title == title && view.list_keys == keys {
            view.board_thread = Some(shown);
            return false;
        }
        // The same line of the same post: more or fewer rows are before it in
        // another width.
        let cursor = view.picker_cursor.unwrap_or(0);
        let start = |of: &[usize], post| of.partition_point(|n| *n < post);
        let post = shown.of.get(cursor).copied().unwrap_or(0);
        let into = cursor - start(&shown.of, post).min(cursor);
        let end = start(&of, post + 1).max(1);
        let to = (start(&of, post) + into).min(end - 1);
        shown.of = of;
        view.title = title;
        view.list_keys = keys;
        view.lines = lines.into();
        view.board_thread = Some(shown);
        view.picker_cursor = Some(to);
        if !first {
            let viewport = view.last_viewport_h.get().max(1);
            view.find_matches_again();
            view.clamp_state_to_lines();
            view.picker_move(0, viewport);
        }
        true
    }

    /// The keys of a thread's page: `j`/`k` and the keys that page move the
    /// highlight, Enter opens the whole body of the post it is on, `x` takes the
    /// thread off and `+` lets it go on. `v` does nothing on it or on a body's page. Others fall
    /// through to the pager's, and all but `v` while it selects.
    pub(in crate::app) fn handle_pager_thread(
        &mut self,
        key: KeyEvent,
        viewport: u16,
    ) -> Option<Vec<Effect>> {
        let view = self.active_pager_ref()?;
        let on_thread = view.picker == Some(PickerKind::Thread);
        let under = view.covered.as_ref();
        let on_body = under.is_some_and(|under| under.board_thread.is_some());
        if !on_thread && !on_body {
            return None;
        }
        // With Alt it is the pager's `v` too; `^v` marks a block.
        if key.code == KeyCode::Char('v') && !key.modifiers.contains(KeyModifiers::CONTROL) {
            // An editor's return would leave these titles over any text.
            let instead = if on_thread {
                "Enter opens a body, and s there saves it"
            } else {
                "s saves it to a file, to edit there"
            };
            self.set_active_pager_flash(instead.to_owned());
            return Some(Vec::new());
        }
        if on_body || view.is_placement() || view.is_visual() {
            return None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let page = isize::try_from(viewport.max(1)).unwrap_or(1);
        let half = (page / 2).max(1);
        let by = match key.code {
            KeyCode::Char('d') if ctrl => half,
            KeyCode::Char('u') if ctrl => -half,
            KeyCode::Char('f') if ctrl => page,
            KeyCode::Char('b') if ctrl => -page,
            KeyCode::PageDown => page,
            KeyCode::PageUp => -page,
            KeyCode::Down => 1,
            KeyCode::Up => -1,
            _ if with_ctrl_or_alt(key) => return None,
            KeyCode::Char('j') => 1,
            KeyCode::Char('k') => -1,
            // The rows are laid out for the whole width.
            KeyCode::Char('l') => 0,
            KeyCode::Char(' ') => page,
            KeyCode::Char('b') => -page,
            KeyCode::Enter => {
                self.open_body();
                0
            }
            KeyCode::Char(c @ ('x' | '+')) => {
                let view = self.view.project().pager.as_ref()?;
                let shown = view.board_thread.as_ref()?;
                let (whose, root) = (shown.whose.clone(), shown.root);
                if c == 'x' {
                    self.ask_to_take_off(whose, root);
                } else {
                    self.let_go_on(whose, root);
                }
                0
            }
            _ => return None,
        };
        if by != 0 {
            let view = self.view.project_mut().pager.as_mut()?;
            view.picker_move(by, viewport);
        }
        Some(Vec::new())
    }

    /// Enter on a thread's page: the body of the post under the highlight, whole
    /// and as it was posted, on a page of its own where search, copy and save
    /// work as in any other text.
    fn open_body(&mut self) {
        self.settle_thread_page();
        let Some(view) = self.view.project_mut().pager.as_mut() else {
            return;
        };
        // The wheel moves the page and leaves the highlight behind.
        let cursor = view.picker_cursor.unwrap_or(0);
        let height = usize::from(view.last_viewport_h.get().max(1));
        let in_view = view.scroll..view.scroll + height;
        let line = cursor.clamp(in_view.start, in_view.end - 1);
        let Some(shown) = &view.board_thread else {
            return;
        };
        let post = shown.of.get(line).or_else(|| shown.of.last());
        let thread = self.state.board_posts.thread(&shown.whose, shown.root);
        let post = thread.and_then(|thread| thread.posts.get(*post?).copied());
        let Some(post) = post else {
            view.flash = Some(GONE.to_owned());
            return;
        };
        if post.body.is_empty() {
            view.flash = Some(format!("#{} is its title and no more", post.number));
            return;
        }
        let title = format!(
            "#{}, all that {} wrote \u{2014} y copies it, s saves it, q back",
            post.number, post.agent
        );
        let lines = post.body.split('\n').map(str::to_owned).collect();
        let mut body = PagerView::new_plain(title, lines);
        body.no_history = true;
        body.saveable = true;
        body.wrap_mark = Some("> ");
        self.put_over(body);
    }

    /// Ask whether to take the thread of `root` off `whose` board, which is in
    /// view. The question has none of an agent's words.
    pub(super) fn ask_to_take_off(&mut self, whose: Whose, root: u64) {
        let label = spyc_jar::clean::shown_name(&self.state.active_project().label());
        let Some(thread) = self.state.board_posts.thread(&whose, root) else {
            if let Some(view) = self.view.project_mut().pager.as_mut() {
                view.flash = Some(GONE.to_owned());
            }
            return;
        };
        let answers = match thread.posts.len() - 1 {
            0 => String::new(),
            n => format!(" and its {}", counted(n, "answer")),
        };
        let number = thread.posts[0].number;
        let question =
            format!("Take #{number}{answers} off the board of {label}, for good? [Y/n] ");
        let newest = thread.posts.last().map_or(root, |post| post.number);
        let thread = TakeOff {
            whose,
            root,
            number,
            newest,
        };
        self.state.mode = Mode::Prompting(Prompt::simple(
            PromptKind::BoardTakeOffConfirm(thread),
            question,
        ));
    }

    /// The question's answer: `y` or Enter takes the thread off and closes its
    /// page, anything else leaves it.
    pub(in crate::app) fn handle_board_take_off_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let asked = std::mem::replace(&mut self.state.mode, Mode::Normal);
        let yes = matches!(key.code, KeyCode::Char('y' | 'Y') | KeyCode::Enter);
        let Mode::Prompting(Prompt {
            kind: PromptKind::BoardTakeOffConfirm(thread),
            ..
        }) = asked
        else {
            return Vec::new();
        };
        if !yes || with_ctrl_or_alt(key) {
            return Vec::new();
        }
        if let Err(why) = self.write_on_board(Write::TakeOff(thread.clone())) {
            self.say_on_the_board(&format!("nothing was taken off: {why}"), true);
            return Vec::new();
        }
        let slot = &mut self.view.project_mut().pager;
        let on_it = |view: &PagerView| {
            let shown = view.board_thread.as_ref();
            shown.is_some_and(|t| t.root == thread.root && t.whose == thread.whose)
        };
        if slot.as_ref().is_some_and(on_it) {
            *slot = slot.take().and_then(|view| view.covered).map(|view| *view);
            self.view.needs_full_repaint = true;
        }
        Vec::new()
    }

    /// `+`: let the thread of `root` on `whose` board take more answers, if it has
    /// stopped. Only this key does.
    pub(super) fn let_go_on(&mut self, whose: Whose, root: u64) {
        let thread = self.state.board_posts.thread(&whose, root);
        let why = match thread.map(|thread| (thread.stopped, thread.posts[0].number)) {
            None => GONE.to_owned(),
            Some((false, number)) => format!("#{number} hasn't stopped: it takes answers"),
            Some((true, _)) => match self.write_on_board(Write::GoOn(whose, root)) {
                Ok(()) => return,
                Err(why) => why,
            },
        };
        self.set_active_pager_flash(why);
    }

    /// Say `what` of a board in the title of the one in view, or on the status
    /// line with none, which a pager covers.
    pub(super) fn say_on_the_board(&mut self, what: &str, failed: bool) {
        let what = format!("board: {what}");
        if failed {
            self.state.flash_error(what);
        } else {
            self.state.flash_info(what);
        }
        if self.picker_in_view(PickerKind::Agents) || self.picker_in_view(PickerKind::Thread) {
            self.relocate_flash_into_pager();
        }
    }

    /// What the highlight on the board in view is on.
    pub(super) fn thread_highlighted(&self) -> Option<u64> {
        let view = self.view.project().pager.as_ref()?;
        let board = view.agent_board.as_ref()?;
        match board.at(view.picker_cursor.unwrap_or(0))? {
            At::Thread(row) => Some(row.root),
            At::Agent(_) => None,
        }
    }
}
