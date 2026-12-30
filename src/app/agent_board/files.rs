//! The loop's side of the boards on disk (#817): the thread that reads and
//! writes them ([`crate::state::boards`]) told of each project, post and change
//! the watcher hears, and what it says taken into the Model.
//!
//! The thread starts with the first project that has a home, and is started
//! again after it ended. `:board` shows all that is on the project's board,
//! whoever wrote it, and `:board clear` takes it off.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Line;

use super::super::landing::Landing;
use super::super::state::ProjectId;
use super::super::{App, Effect, Mode, Prompt, PromptKind, Wake};
use super::posts::{line_of, page};
use super::reads::Reads;
use crate::agent::board_posts::{ANSWERS, Post, Said, Whose};
use crate::state::boards::{self, Note, TakeOff, Write, newer};
use crate::ui::agent_board::threads::counted;

/// How long spyc on its way out waits for what it was given to post to be in
/// the file: an append to a local file.
const FLUSH_WAIT: Duration = Duration::from_secs(2);

/// The boards' thread, as the loop knows it.
#[derive(Default)]
pub(in crate::app) struct BoardFiles {
    /// Told what to do; `None` until it starts.
    writer: Option<Sender<Write>>,
    notes: Landing<Note>,
    /// The board of each open project that the thread was told of.
    opened: HashMap<ProjectId, Whose>,
    /// Why a board's file can't be read, until it can.
    unread: HashMap<Whose, String>,
    /// The folder the files are in, once it is there.
    folder: Option<PathBuf>,
    /// Whether what the thread did was flashed since the last pass.
    has_said: bool,
    /// What agents asked to read, until the thread has looked at the board.
    pub(super) reads: Reads,
    /// The board that `:board` asked for with none of it known: shown once it has
    /// been looked at.
    asked: Option<Whose>,
}

impl BoardFiles {
    /// The folder to watch.
    pub(in crate::app) fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    /// Whether `event` may be a board's file changing. The lock's is none:
    /// every look opens that file to write and closes it, which inotify tells,
    /// so each look would ask for the next.
    pub(in crate::app) fn hears(&self, event: &notify::Event) -> bool {
        self.folder().is_some_and(|folder| {
            event.need_rescan()
                || event.paths.iter().any(|path| {
                    path.parent() == Some(folder) && path.extension().is_some_and(|e| e == "jsonl")
                })
        })
    }
}

impl App {
    /// Whose board the project `id` posts on.
    pub(super) fn board_of(&self, id: ProjectId) -> Whose {
        let home = self.state.project(id).and_then(|p| p.home.clone());
        match home.filter(|_| crate::state::state_root().is_some()) {
            Some(home) => Whose::Home(home),
            None => Whose::Project(id),
        }
    }

    /// Have the thread do `what`, started if it doesn't run. `Err` says why it
    /// can't.
    pub(super) fn write_on_board(&mut self, what: Write) -> Result<(), String> {
        let what = match &self.runtime.pickers.boards.files.writer {
            Some(writer) => match writer.send(what) {
                Ok(()) => return Ok(()),
                Err(unsent) => unsent.0,
            },
            None => what,
        };
        let dir = crate::state::state_root().map(|root| root.join("boards"));
        let notes = &self.runtime.pickers.boards.files.notes;
        let notes = notes.sender_waking(self.loop_waker(Wake::BoardFiles));
        let writer =
            boards::spawn(dir, boards::clock(), notes).map_err(|e| crate::threads::refused(&e))?;
        let sent = writer.send(what);
        self.runtime.pickers.boards.files.writer = Some(writer);
        sent.map_err(|_| "the thread that writes the boards has stopped".to_owned())
    }

    /// Take what the thread said, and have it read the board of each project
    /// opened, or given another home, since the last pass. `tabs` are the ids
    /// of those open. Returns whether it said something, which needs a frame.
    pub(in crate::app) fn settle_boards(&mut self, tabs: &HashSet<String>) -> bool {
        self.apply_board_notes();
        let open = self.state.open_projects().map(|p| p.id);
        let mut opened: HashMap<_, _> = open.map(|id| (id, self.board_of(id))).collect();
        opened.retain(|id, whose| {
            // Refused a thread, it asks again at the next pass.
            self.runtime.pickers.boards.files.opened.get(id) == Some(&*whose)
                || matches!(whose, Whose::Project(_))
                || self.write_on_board(Write::Open(whose.clone())).is_ok()
        });
        let here = opened.values().cloned().collect();
        self.runtime.pickers.boards.files.opened = opened;
        self.state.board_posts.keep_only(tabs, &here);
        std::mem::take(&mut self.runtime.pickers.boards.files.has_said)
    }

    /// Take what the thread said into the Model. A board in view asks for its
    /// own frame (`App::settle_agent_board`).
    pub(in crate::app) fn apply_board_notes(&mut self) {
        for note in self.runtime.pickers.boards.files.notes.drain() {
            // The frame for the key that asked was drawn before the disk answered.
            let says = matches!(
                note,
                Note::TakenOff(..) | Note::Cleared(..) | Note::WentOn(..)
            );
            self.runtime.pickers.boards.files.has_said |= says;
            let posts = &mut self.state.board_posts;
            let unread = &mut self.runtime.pickers.boards.files.unread;
            if let Note::Whole(whose, _) | Note::More(whose, _) | Note::Posted(whose, _) = &note {
                unread.remove(whose);
            }
            match note {
                Note::Folder(folder) => self.runtime.pickers.boards.files.folder = Some(folder),
                Note::Whole(whose, said) => posts.replace(&whose, said),
                Note::More(whose, said) => posts.add(&whose, said),
                Note::Posted(whose, post) => {
                    self.note_post(&post);
                    self.state.board_posts.add(&whose, vec![Said::Post(*post)]);
                }
                Note::Unread(whose, why) => {
                    if unread.get(&whose) != Some(&why) {
                        self.state.flash_error(format!("board: {why}"));
                        unread.insert(whose, why);
                        self.runtime.pickers.boards.files.has_said = true;
                    }
                }
                Note::Looked(number, looked) => self.answer_read(number, looked),
                Note::WentOn(whose, root, went) => self.note_went_on(&whose, root, went),
                Note::LookedFor(whose) => self.note_looked(&whose),
                Note::TakenOff(thread, gone) => self.note_taken_off(&thread, gone),
                Note::Cleared(whose, Ok(in_file)) => {
                    let gone = in_file.max(posts.on(&whose).count());
                    posts.replace(&whose, Vec::new());
                    self.state
                        .flash_info(format!("board: cleared of {}", counted(gone, "post")));
                }
                Note::Cleared(_, Err(why)) => self
                    .state
                    .flash_error(format!("board: nothing was taken off: {why}")),
            }
        }
    }

    /// The board of `whose`, that `:board` asked for, was looked at: its page, if it is
    /// still in view, has what came, and one with nothing to show till now opens.
    fn note_looked(&mut self, whose: &Whose) {
        let files = &mut self.runtime.pickers.boards.files;
        let asked = files.asked.take_if(|asked| asked == whose).is_some();
        if self.board_of(self.state.active) != *whose {
            return;
        }
        match self.view.project().pager.as_ref() {
            Some(view) if view.board_page.as_ref() == Some(whose) => {
                let posts = self.state.board_posts.on(whose);
                let same = posts
                    .map(|post| line_of(post, true))
                    .eq(view.lines.iter().cloned());
                if !same && self.state.board_posts.on(whose).next().is_some() {
                    self.reopen_in_place(|app| app.show_board(false));
                }
            }
            None if asked && matches!(self.state.mode, Mode::Normal) => self.show_board(false),
            _ => return,
        }
        self.runtime.pickers.boards.files.has_said = true;
    }

    /// Show the project's board, the latest post first, or say that there is nothing
    /// on it. `more` is whether it is being looked at.
    fn show_board(&mut self, more: bool) {
        let project = self.state.active_project();
        let (id, label) = (project.id, spyc_jar::clean::shown_name(&project.label()));
        let whose = self.board_of(id);
        let posts = self.state.board_posts.on(&whose);
        let posts: Vec<Line<'static>> = posts.map(|post| line_of(post, true)).collect();
        let files = &mut self.runtime.pickers.boards.files;
        let why = files.unread.get(&whose).cloned();
        let empty = posts.is_empty();
        files.asked = (empty && more).then(|| whose.clone());
        if !empty {
            let title = format!("the board of {label}, newest first \u{2014} q to close");
            let mut view = page(title, posts);
            view.board_page = Some(whose);
            self.set_pager(view);
        }
        match why {
            Some(why) => self.state.flash_error(format!("board: {why}")),
            None if empty && more => {
                let said = format!("reading the board of {label}");
                self.state.flash_info(said);
            }
            None if empty => {
                let said = format!("nothing is on the board of {label}");
                self.state.flash_info(said);
            }
            None => {}
        }
    }

    /// Say that `thread` went, `gone` posts of its file, or why it didn't.
    fn note_taken_off(&mut self, thread: &TakeOff, gone: Result<usize, String>) {
        let posts = &mut self.state.board_posts;
        let (root, number) = (thread.root, thread.number);
        let gone = match &thread.whose {
            // One not in the file under this number is still shown if it was.
            Whose::Home(_) => gone.inspect(|gone| {
                if *gone > 0 {
                    posts.take_off(&thread.whose, root);
                }
            }),
            Whose::Project(_) => match posts.last_of(&thread.whose, root) {
                Some(last) if last > thread.newest => Err(newer(last)),
                _ => Ok(posts.take_off(&thread.whose, root)),
            },
        };
        let (said, failed) = match gone {
            Ok(0) => (format!("#{number} had gone already"), false),
            Ok(1) => (format!("#{number} taken off"), false),
            Ok(n) => {
                let answers = counted(n - 1, "answer");
                (format!("#{number} taken off with {answers}"), false)
            }
            Err(why) => (format!("#{number} wasn't taken off: {why}"), true),
        };
        self.say_on_the_board(&said, failed);
    }

    /// Say that the thread of `root` takes answers again, or why it doesn't.
    fn note_went_on(&mut self, whose: &Whose, root: u64, went: Result<(), String>) {
        let posts = &mut self.state.board_posts;
        let shown = posts.thread(whose, root);
        let number = shown.map_or(root, |thread| thread.posts[0].number);
        match went {
            Ok(()) => {
                posts.add(whose, vec![Said::GoOn { number: root }]);
                self.say_on_the_board(&format!("#{number} takes {ANSWERS} more answers"), false);
            }
            Err(why) => self.say_on_the_board(&format!("#{number} stays stopped: {why}"), true),
        }
    }

    /// Note a post in the session's event log, which has no word of it.
    fn note_post(&mut self, post: &Post) {
        let origin = self.tab_origin(&post.tab);
        let long = post.text.chars().count() + post.body.chars().count();
        let said = format!("#{} {}, {long} characters", post.number, post.kind.name());
        self.noting_from(Some(origin), |app| app.state.note_event(&said));
    }

    /// Look at the open projects' boards again.
    pub(in crate::app) fn look_at_boards(&mut self) {
        let opened = self.runtime.pickers.boards.files.opened.values();
        let kept = opened.filter(|whose| matches!(whose, Whose::Home(_)));
        let kept: Vec<Whose> = kept.cloned().collect();
        if !kept.is_empty() {
            // With no thread the next pass opens them.
            let _ = self.write_on_board(Write::Look(kept));
        }
    }

    /// The tab `was` goes on under the id `tab`, as `^a R` has it: so do its
    /// posts, here and in the files.
    pub(in crate::app) fn rename_poster(&mut self, was: &str, tab: &str) {
        let mut on = self.state.board_posts.renamed(was, tab);
        // A post of its that waits for the disk is on no board here yet. Whether
        // there is one the thread sees, once it has written it.
        let own = self.board_of(self.state.active);
        let writes = self.runtime.pickers.boards.files.writer.is_some();
        if writes && matches!(own, Whose::Home(_)) && !on.contains(&own) {
            on.push(own);
        }
        for whose in on {
            // One that isn't written costs its old posts their place on the
            // row after a restart of spyc, not the posts.
            let _ = self.write_on_board(Write::Renamed {
                whose,
                was: was.to_owned(),
                tab: tab.to_owned(),
            });
        }
    }

    /// On the way out: wait until every post taken is in its file and its agent
    /// answered, or [`FLUSH_WAIT`] on a disk that hangs. Note them for the log.
    pub(in crate::app) fn flush_boards(&mut self) {
        let Some(writer) = &self.runtime.pickers.boards.files.writer else {
            return;
        };
        let (done, written) = std::sync::mpsc::channel();
        if writer.send(Write::Flush(done)).is_ok() {
            let _ = written.recv_timeout(FLUSH_WAIT);
        }
        self.apply_board_notes();
    }

    /// `:board clear`'s confirm: `y` clears it, anything else leaves it.
    pub(in crate::app) fn handle_board_clear_confirm_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let asked = std::mem::replace(&mut self.state.mode, Mode::Normal);
        if let Mode::Prompting(Prompt {
            kind: PromptKind::BoardClearConfirm(whose),
            ..
        }) = asked
            && matches!(key.code, KeyCode::Char('y' | 'Y'))
            && let Err(why) = self.write_on_board(Write::Clear(whose))
        {
            self.state
                .flash_error(format!("board: nothing was taken off: {why}"));
        }
        Vec::new()
    }
}

/// `:board`: all that is on the project's board, the latest first. `:board
/// clear` takes every post off it, after a question.
pub(in crate::app) fn cmd_board(app: &mut App, args: &str) -> Vec<Effect> {
    let args = args.trim();
    if !matches!(args, "" | "clear") {
        let got = crate::shell::assignments::without_values(args);
        app.state
            .flash_error(format!("usage: :board [clear]  (got `{got}`)"));
        return Vec::new();
    }
    let whose = app.board_of(app.state.active);
    if args == "clear" {
        // The watcher tells of another spyc's posts; without one this does.
        app.look_at_boards();
        let label = spyc_jar::clean::shown_name(&app.state.active_project().label());
        let posts = app.state.board_posts.on(&whose).count();
        // Asked with nothing read, too: a file may hold what this spyc can't
        // show.
        app.state.mode = Mode::Prompting(Prompt::simple(
            PromptKind::BoardClearConfirm(whose),
            format!(
                "take {} off the board of {label}, for every agent and for good? [y/N] ",
                counted(posts, "post")
            ),
        ));
        return Vec::new();
    }
    let in_a_file = matches!(whose, Whose::Home(_));
    let more = in_a_file && app.write_on_board(Write::LookFor(whose)).is_ok();
    app.show_board(more);
    Vec::new()
}
