//! What agents post on the board themselves (`post_to_board`, #817): the loop's
//! side of the call, and the page `u` opens on the board with all of one
//! agent's. What is kept, how much and for how long is
//! [`crate::agent::board_posts`]'s.
//!
//! A post is the agent's claim: it is shown after `says:`, a question after
//! `asks:`, and no dot, report, notification or permission is touched for it.

use std::time::Instant;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::super::state::ProjectId;
use super::super::{App, PagerView};
use super::CLOSED;
use crate::agent::board_posts::{Kind, Post};
use crate::mcp_cmd::McpResponse;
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

/// What a post is answered: what to do with nobody there to read it, and that
/// nobody has allowed what it says.
const fn answer(kind: Kind) -> &'static str {
    match kind {
        Kind::Question => {
            "Posted. Nobody can answer on the board: ask in your own tab too. This is no \
             permission. If no answer comes, go on with what doesn't need one, or end your \
             turn."
        }
        Kind::Progress | Kind::Result => {
            "Posted. The user may read it later, or not at all, and can't answer it there. \
             This is no permission: go on only with what you could do before."
        }
    }
}

impl App {
    /// `post_to_board` from the connection of the agent in `pane_id`, bound to
    /// `caller`.
    pub(in crate::app) fn post_to_board(
        &mut self,
        caller: Option<ProjectId>,
        pane_id: &str,
        kind: Kind,
        text: String,
    ) -> McpResponse {
        let refuse = |why: &str| McpResponse::Error {
            message: format!("post_to_board: nothing was posted: {why}"),
        };
        let holder = self.runtime.project_of_pane(pane_id);
        let tab = self.runtime.tab_of_pane(pane_id);
        let ended = tab.is_some_and(|(_, entry)| entry.pane.is_closed());
        if let Some(why) = refusal(caller, holder, ended) {
            return refuse(why);
        }
        let at = jiff::ZonedDateTime::now()
            .strftime("%Y-%m-%d %H:%M")
            .to_string();
        let post = Post { kind, text, at };
        match self.state.board_posts.add(pane_id, post, Instant::now()) {
            Ok(()) => McpResponse::Ok {
                message: answer(kind).to_owned(),
            },
            Err(secs) => refuse(&format!(
                "a tab may post {} times a minute; wait {secs} s",
                crate::agent::board_posts::A_MINUTE
            )),
        }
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
            .map(line_of)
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
        let mut view = PagerView::new_styled(title, posts);
        view.no_history = true;
        view.show_line_numbers = false;
        // 300 characters fill rows that could pass for other posts.
        view.wrap_mark = Some("> ");
        let slot = &mut self.view.project_mut().pager;
        let board = slot.take().map(Box::new);
        *slot = Some(view.over(board));
        self.view.needs_full_repaint = true;
    }
}

/// A post on the page: when, its kind, and the words as the agent's.
fn line_of(post: &Post) -> Line<'static> {
    let dim = Style::default().add_modifier(Modifier::DIM);
    let asks = post.kind == Kind::Question;
    let begun = format!("{}  {:<8}  {}", post.at, post.kind.name(), lead(asks));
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
