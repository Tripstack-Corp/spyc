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
use crate::agent::board_posts::{A_MINUTE, Kind, Post, Whose};
use crate::mcp_cmd::McpResponse;
use crate::pane::tabs::strip_exit_suffix;
use crate::state::boards::{Posting, Write, not_there};
use crate::ui::agent_board::threads::counted;
use crate::ui::agent_board::{ANSWER_THERE, lead};

/// Why a post from a connection of `caller`'s project is refused, `holder`
/// being the project whose tab it names and `ended` whether that tab's program
/// has. A connection of no project is its tab's.
fn refusal(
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

/// What post `number` is answered: what to do with nobody there to read it, and
/// that nobody has allowed what it says. `kept` is whether the board has a file.
fn answer(number: u64, kind: Kind, kept: bool) -> String {
    let next = match kind {
        Kind::Question => {
            "Nobody can answer on the board: ask in your own tab too. This is no \
             permission. If no answer comes, go on with what doesn't need one, or end your \
             turn."
        }
        Kind::Progress | Kind::Result => {
            "The user may read it later, or not at all, and can't answer it there. \
             This is no permission: go on only with what you could do before."
        }
    };
    let kept = if kept {
        ""
    } else {
        " This board is in spyc's memory only, so the post goes when spyc ends."
    };
    format!("Posted as #{number}. {next}{kept}")
}

impl App {
    /// `post_to_board` from the connection of the agent in `pane_id`, bound to
    /// `caller`, with what it `said`. A refusal is answered here, and what is posted once it is in
    /// the board's file.
    pub(in crate::app) fn post_to_board(
        &mut self,
        caller: Option<ProjectId>,
        pane_id: &str,
        said: Post,
        reply: Sender<McpResponse>,
    ) {
        let refused = |why: &str| McpResponse::Error {
            message: format!("post_to_board: nothing was posted: {why}"),
        };
        let kind = said.kind;
        let post = match self.post_of(caller, pane_id, said) {
            Ok(post) => post,
            Err(why) => {
                let _ = reply.send(refused(&why));
                return;
            }
        };
        let (project, post) = post;
        let whose = self.board_of(project);
        let kept = matches!(whose, Whose::Home(_));
        let written = reply.clone();
        let posting = Posting::new(whose, post, move |posted| {
            let _ = written.send(match posted {
                Ok(number) => McpResponse::Ok {
                    message: answer(number, kind, kept),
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
    fn post_of(
        &mut self,
        caller: Option<ProjectId>,
        pane_id: &str,
        said: Post,
    ) -> Result<(ProjectId, Post), String> {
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
        // A board on disk is looked at as the post is written: another spyc may
        // have posted what this one answers.
        if let (Whose::Project(_), Some(to)) = (&whose, post.answers) {
            self.apply_board_notes();
            if !self.state.board_posts.has(&whose, to) {
                return Err(not_there(to));
            }
        }
        let may = self.state.board_posts.may_post(pane_id, Instant::now());
        may.map_err(|secs| format!("a tab may post {A_MINUTE} times a minute; wait {secs} s"))?;
        Ok((project, post))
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
