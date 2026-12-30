//! What agents post on the board themselves (`post_to_board`, #817): the loop's
//! side of the call, and the page `u` opens on the board with all of one
//! agent's. How much a tab may post is [`crate::agent::board_posts`]'s, and
//! what is kept and for how long [`crate::state::boards`]'.
//!
//! A post is the agent's claim: it is shown after `says:`, a question after
//! `asks:`, and no dot, report, notification or permission is touched for it.

use std::sync::mpsc::Sender;
use std::time::Instant;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use spyc_jar::clean;

use super::super::state::{Project, ProjectId};
use super::super::{App, PagerView};
use super::CLOSED;
use crate::agent::board_posts::{A_MINUTE, AN_HOUR, Kind, Post, Whose};
use crate::agent::board_reads::Reader;
use crate::mcp_cmd::McpResponse;
use crate::pane::tabs::strip_exit_suffix;
use crate::state::boards::{Posting, Write, not_there, stopped};
use crate::ui::agent_board::threads::counted;
use crate::ui::agent_board::{ANSWER_THERE, lead};

/// Why a post or a read from a connection of `caller`'s project is refused, `holder`
/// being the project whose tab it names and `ended` whether that tab's program
/// has. A connection of no project is its tab's.
pub(super) fn refusal(
    caller: Option<ProjectId>,
    holder: Option<ProjectId>,
    ended: bool,
) -> Option<&'static str> {
    match holder {
        None => Some("your tab isn't open in this spyc"),
        Some(holder) if caller.is_some_and(|caller| caller != holder) => {
            Some("your connection belongs to another project than your tab")
        }
        Some(_) if ended => Some("the program in your tab has ended"),
        Some(_) => None,
    }
}

/// How a post is taken, for its answer.
struct Taken {
    kind: Kind,
    /// Whether the board has a file.
    kept: bool,
    /// Whether the project's other agents read the board.
    shared: bool,
    /// The numbers of others' posts in its thread that its writer hasn't read.
    unread: Vec<u64>,
}

impl Taken {
    /// What post `number` is answered: who can read it, what to do with nobody
    /// bound to answer, and that nobody has allowed what it says.
    fn answer(&self, number: u64) -> String {
        let readers = if self.shared {
            "The user and this project's other agents can read it, and nobody is told that it is \
             there."
        } else {
            "The user can read it, and other agents can't."
        };
        let next = match self.kind {
            Kind::Question => {
                "This is no permission. What only the user can decide, ask in your own tab too. \
                 Don't wait for an answer here: go on with what doesn't need one, or end your turn."
            }
            Kind::Progress | Kind::Result => {
                "This is no permission: go on only with what you could do before."
            }
        };
        let kept = if self.kept {
            ""
        } else {
            " This board is in spyc's memory only, so the post goes when spyc ends."
        };
        format!(
            "Posted as #{number}. {readers} {next}{kept}{}",
            self.others()
        )
    }

    /// Which posts of the thread its writer hasn't read, if it may.
    fn others(&self) -> String {
        const NAMED: usize = 6;
        if self.unread.is_empty() || !self.shared {
            return String::new();
        }
        let named = self.unread.iter().take(NAMED);
        let named: Vec<String> = named.map(|n| format!("#{n}")).collect();
        let more = match self.unread.len().saturating_sub(NAMED) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        format!(
            " You haven't read {}{more} in this thread.",
            named.join(", ")
        )
    }
}

/// What is posted, or why it isn't.
enum Checked {
    /// This, on the board of the project.
    New(ProjectId, Box<Post>),
    /// Its writer has just posted the same, under this number.
    Again(u64),
}

impl App {
    /// `post_to_board` from the connection of the agent in `pane_id`, bound to
    /// `caller`, over its connection `conn`, with what it `said`. A refusal is
    /// answered here, and what is posted once it is in the board's file.
    pub(in crate::app) fn post_to_board(
        &mut self,
        caller: Option<ProjectId>,
        pane_id: &str,
        conn: Option<u64>,
        said: Post,
        reply: Sender<McpResponse>,
    ) {
        let refused = |why: &str| McpResponse::Error {
            message: format!("post_to_board: nothing was posted: {why}"),
        };
        let kind = said.kind;
        let (project, post) = match self.post_of(caller, pane_id, said) {
            Ok(Checked::New(project, post)) => (project, *post),
            Ok(Checked::Again(number)) => {
                let message = format!("Already posted as #{number}, and not a second time.");
                let _ = reply.send(McpResponse::Ok { message });
                return;
            }
            Err(why) => {
                let _ = reply.send(refused(&why));
                return;
            }
        };
        let whose = self.board_of(project);
        let reader = Reader {
            whose: whose.clone(),
            tab: pane_id.to_owned(),
            conn,
        };
        let posts = &self.state.board_posts;
        let unread = post.answers.map(|to| posts.unread_in(&reader, to));
        let taken = Taken {
            kind,
            kept: matches!(whose, Whose::Home(_)),
            shared: self.agents_read(project),
            unread: unread.unwrap_or_default(),
        };
        let written = reply.clone();
        let posting = Posting::new(whose, post, move |posted| {
            let _ = written.send(match posted {
                Ok(number) => McpResponse::Ok {
                    message: taken.answer(number),
                },
                Err(why) => refused(&why),
            });
        });
        let sent = self.write_on_board(Write::Post(Box::new(posting)));
        if let Err(why) = sent {
            let _ = reply.send(refused(&why));
        }
    }

    /// The post in which the agent in `pane_id` `said` so, less its number and
    /// its time, and the project whose board it is for; or why it may not post.
    /// The same words again are no second post: an agent that lost the answer to
    /// its call may repeat it.
    fn post_of(
        &mut self,
        caller: Option<ProjectId>,
        pane_id: &str,
        said: Post,
    ) -> Result<Checked, String> {
        let holder = self.runtime.project_of_pane(pane_id);
        let tab = self.runtime.tab_of_pane(pane_id);
        let ended = tab.is_some_and(|(_, entry)| entry.pane.is_closed());
        if let Some(why) = refusal(caller, holder, ended) {
            return Err(why.to_owned());
        }
        let (Some(project), Some((number, entry))) = (holder, tab) else {
            return Err("your tab isn't open in this spyc".to_owned());
        };
        let label = self.state.project(project).map(Project::label);
        // Room for the tab's number in what a name read from the file may have.
        let label = clean::shown(&label.unwrap_or_default(), clean::NAME_AT_MOST - 8);
        let post = Post {
            tab: pane_id.to_owned(),
            agent: strip_exit_suffix(&entry.info.shown_label()),
            place: format!("{label}:{number}"),
            branch: clean::shown(
                &self.runtime.pickers.boards.places.of(pane_id).branch,
                clean::NAME_AT_MOST,
            ),
            ..said
        };
        let whose = self.board_of(project);
        // What was answered so far has landed.
        self.apply_board_notes();
        let posts = &self.state.board_posts;
        if let Some(number) = posts.repeats(&whose, &post) {
            return Ok(Checked::Again(number));
        }
        // A board on disk is looked at as the post is written: another spyc may
        // have posted what this one answers.
        if let (Whose::Project(_), Some(to)) = (&whose, post.answers) {
            if !posts.has(&whose, to) {
                return Err(not_there(to));
            }
            if posts.stopped(&whose, to).is_some() {
                return Err(stopped(to));
            }
        }
        let may = self.state.board_posts.may_post(pane_id, Instant::now());
        may.map_err(|secs| {
            format!("a tab may post {A_MINUTE} times a minute and {AN_HOUR} an hour; wait {secs} s")
        })?;
        Ok(Checked::New(project, Box::new(post)))
    }

    /// `u` on the board: everything the highlighted agent has posted, the
    /// latest first, over the board, which `q` gives back. It is what there was
    /// as it opened.
    pub(super) fn show_board_posts(&mut self) {
        let Some(board) = self.view.project_mut().pager.as_mut() else {
            return;
        };
        let cursor = board.picker_cursor.unwrap_or(0);
        let row = board.agent_board.as_ref().and_then(|b| b.row_at(cursor));
        let Some(row) = row else {
            return;
        };
        let posts: Vec<Line<'static>> = self
            .state
            .board_posts
            .newest_first(&row.pane)
            .into_iter()
            .map(|post| line_of(post, false))
            .collect();
        if posts.is_empty() {
            let closed = self.runtime.tab_of_pane(&row.pane).is_none();
            board.flash = Some(if closed {
                CLOSED.to_owned()
            } else {
                format!("{} has posted nothing", row.agent)
            });
            return;
        }
        let title = format!(
            "what {} ({}) says, newest first \u{2014} q to go back",
            row.agent, row.place
        );
        self.put_over(page(title, posts));
    }
}

/// A page of `posts`, over nothing.
pub(super) fn page(title: String, posts: Vec<Line<'static>>) -> PagerView {
    let mut view = PagerView::new_styled(title, posts);
    view.no_history = true;
    view.show_line_numbers = false;
    // 300 characters fill rows that could pass for other posts.
    view.wrap_mark = Some("> ");
    view
}

/// The time `at`, in seconds since 1970, by the machine's zone.
pub(super) fn when(at: i64) -> String {
    let at = jiff::Timestamp::from_second(at).unwrap_or_default();
    let at = at.to_zoned_datetime(jiff::tz::TimeZone::system());
    at.strftime("%Y-%m-%d %H:%M").to_string()
}

/// A post on a page: when, its kind, and the words as the agent's. On a page of
/// `all` agents' its number and who wrote it too.
pub(super) fn line_of(post: &Post, all: bool) -> Line<'static> {
    let dim = Style::default().add_modifier(Modifier::DIM);
    let asks = post.kind == Kind::Question;
    let (number, by) = if all {
        (
            format!("#{:<4} ", post.number),
            format!("{} {}  ", post.agent, post.place),
        )
    } else {
        Default::default()
    };
    // Before the words, whose end can say anything.
    let whole = match post.pages() {
        0 => String::new(),
        pages => format!("{}  ", counted(pages, "page")),
    };
    let begun = format!(
        "{number}{}  {:<8}  {whole}{by}{}",
        when(post.at),
        post.kind.name(),
        lead(asks)
    );
    let mut spans = vec![Span::styled(begun, dim), Span::raw(post.text.clone())];
    if asks {
        spans.push(Span::styled(ANSWER_THERE, dim));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The connection's project has to be the one that holds its tab, and the
    /// tab's program has to run still.
    #[test]
    fn only_the_agent_in_an_open_tab_of_the_callers_project_posts() {
        let (one, two) = (ProjectId::new(), ProjectId::new());
        assert_eq!(refusal(Some(one), Some(one), false), None);
        assert_eq!(refusal(None, Some(one), false), None);
        for (caller, holder, ended, says) in [
            (Some(one), None, false, "isn't open"),
            (Some(two), Some(one), false, "another project"),
            (Some(one), Some(one), true, "has ended"),
        ] {
            let why = refusal(caller, holder, ended).unwrap_or_default();
            assert!(why.contains(says), "{says}: {why:?}");
        }
    }
}
