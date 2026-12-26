//! Lines that arrive below the ones a view shows, as a large file is read. The
//! view says what it can't know while they do, as one whose older lines are
//! still to come does ([`super::above`]).

use ratatui::text::Line;

use super::scroll_search::hits_in;
use super::{DisplayOnly, Hit, PagerView, Search};
use crate::ui::markdown::MermaidBlock;

/// What a view has yet to get.
const LOADING: &str = "the rest is still loading";

/// A view whose file a worker reads.
#[derive(Debug, Clone)]
pub struct Loading {
    /// The load, for the loop to find its view by.
    pub id: u32,
    /// Lines are still to come below the last one, which may be the start of
    /// a longer one.
    more: bool,
    /// The view's other side (`m`) is still to come and is the one to show.
    side: bool,
    /// Where to go once that is in.
    wanted: Option<Wanted>,
}

/// Where the view goes once what is there is in, if it is still on `from`.
#[derive(Debug, Clone, Copy)]
struct Wanted {
    to: Goal,
    from: (usize, usize),
    /// A key asked for it, on the side then shown.
    asked: bool,
}

#[derive(Debug, Clone, Copy)]
enum Goal {
    Line(usize),
    End,
}

/// A file's other side, for `m`: its markdown rendered, its JSON laid out.
pub struct OtherSide {
    pub lines: Vec<Line<'static>>,
    pub mermaid_blocks: Vec<MermaidBlock>,
    pub fold: Option<Box<super::outline::MarkdownFold>>,
}

impl PagerView {
    /// Mark an empty view as the one load `id` fills. `side` says whether its
    /// other side is the one to show.
    pub const fn start_loading(&mut self, id: u32, side: bool) {
        self.streaming = true;
        self.loading = Some(Loading {
            id,
            more: true,
            side,
            wanted: None,
        });
    }

    /// Whether lines are still to come below the last one.
    pub fn more_below(&self) -> bool {
        self.loading.as_ref().is_some_and(|loading| loading.more)
    }

    /// Put `lines` below the view's own, the last of which was only the start
    /// of `lines`' first if `first_again`. An active search finds its hits in
    /// `lines` too.
    pub fn append(&mut self, lines: Vec<Line<'static>>, first_again: bool) {
        if first_again {
            self.lines.pop_back();
        }
        let above = self.lines.len();
        if let Search::Active {
            query,
            matches,
            cursor,
            ..
        } = &mut self.search
        {
            matches.truncate(matches.partition_point(|hit| hit.line < above));
            matches.extend(hits_in(&lines, query).into_iter().map(|hit| Hit {
                line: hit.line + above,
                ..hit
            }));
            *cursor = (*cursor).min(matches.len().saturating_sub(1));
        }
        self.lines.extend(lines);
        self.go_on_to_what_is_wanted();
    }

    /// All the lines are in.
    pub fn no_more_below(&mut self) {
        self.streaming = false;
        if let Some(loading) = &mut self.loading {
            loading.more = false;
        }
        if self.flash.as_deref().is_some_and(|f| f.ends_with(LOADING)) {
            self.flash = None;
        }
        self.go_on_to_what_is_wanted();
    }

    /// A last line, for display only, that says why the text ends there.
    pub fn say_it_ends_here(&mut self, why: Line<'static>) {
        for line in [Line::from(""), why] {
            self.display_only.add_line(self.lines.len());
            self.lines.push_back(line);
        }
    }

    /// The view's other side is in. It is shown if it was the one asked for
    /// and the user has done nothing with this one yet.
    pub fn add_other_side(&mut self, side: OtherSide) {
        self.alt_lines = Some(side.lines);
        self.markdown_rendered = false;
        self.mermaid_blocks = side.mermaid_blocks;
        self.md_fold = side.fold;
        let Some(loading) = &mut self.loading else {
            return;
        };
        if !std::mem::take(&mut loading.side) {
            return;
        }
        let wanted = loading.wanted;
        let from = wanted.map_or((0, 0), |wanted| wanted.from);
        let on_a_line = |w: &Wanted| w.asked && matches!(w.to, Goal::Line(_));
        let untouched = self.top_place() == from
            && !wanted.as_ref().is_some_and(on_a_line)
            && self.visual.is_none()
            && self.placement.is_none()
            && self.jump_buf.is_none()
            && matches!(self.search, Search::Off);
        if untouched {
            self.toggle_markdown();
            // The source wasn't visited: `m` goes to the same part of it.
            self.saved_alt_scroll = None;
            if let Some(wanted) = wanted {
                self.want(wanted.to, wanted.asked);
            }
        } else {
            self.flash = Some("the laid-out view is in: press m".to_owned());
        }
        self.go_on_to_what_is_wanted();
    }

    /// The other side isn't coming.
    pub fn no_other_side(&mut self) {
        if let Some(loading) = &mut self.loading {
            loading.side = false;
        }
        self.go_on_to_what_is_wanted();
    }

    /// Give the lines from `from` on, of the file's own text or its `other`
    /// side, their colours. Whether one of them is on the screen.
    pub fn colour(&mut self, other: bool, from: usize, lines: Vec<Line<'static>>) -> bool {
        let to = from + lines.len();
        if other != self.markdown_rendered && self.alt_lines.is_some() {
            let hidden = self.alt_lines.iter_mut().flatten().skip(from);
            hidden.zip(lines).for_each(|(line, new)| *line = new);
            return false;
        }
        let shown = self.lines.iter_mut().skip(from);
        shown.zip(lines).for_each(|(line, new)| *line = new);
        // A line takes a row at least.
        let last = self.scroll + usize::from(self.last_viewport_h.get());
        from <= last && to > self.scroll
    }

    /// Open on line `line`, from 0, once it is in: at once if all is.
    pub fn open_at(&mut self, line: usize) {
        self.want(Goal::Line(line), false);
        self.go_on_to_what_is_wanted();
    }

    fn want(&mut self, to: Goal, asked: bool) {
        let from = self.top_place();
        match &mut self.loading {
            Some(loading) => loading.wanted = Some(Wanted { to, from, asked }),
            None => {
                if let Goal::Line(line) = to {
                    self.scroll = line;
                }
            }
        }
    }

    /// The user did something here, so the view stays with it.
    pub(super) const fn stop_wanting(&mut self) {
        if let Some(loading) = &mut self.loading {
            loading.wanted = None;
        }
    }

    /// The line the reader is on, or is still to be put on.
    pub fn reading_line(&self) -> usize {
        match self.wanted() {
            Some(Goal::Line(line)) => line,
            _ => self.scroll,
        }
    }

    /// Where to go on to, unless the user went somewhere else meanwhile.
    fn wanted(&self) -> Option<Goal> {
        let wanted = self.loading.as_ref()?.wanted?;
        (wanted.from == self.top_place()).then_some(wanted.to)
    }

    fn go_on_to_what_is_wanted(&mut self) {
        let Some(loading) = &self.loading else { return };
        let more = loading.more;
        let asked = loading.wanted.is_some_and(|wanted| wanted.asked);
        // Where the reader was is a line of the side still to come.
        if loading.side && !asked {
            return;
        }
        match self.wanted() {
            Some(Goal::Line(line)) => {
                // With a screen of lines below it, it can be the top one.
                let height = usize::from(self.last_viewport_h.get()).max(100);
                if more && self.lines.len() <= line + height {
                    return;
                }
                self.go_to_line(line);
            }
            Some(Goal::End) if more => return,
            Some(Goal::End) => self.scroll_to_bottom_auto(),
            None => {}
        }
        self.stop_wanting();
    }

    /// Say, after going to the bottom, that it isn't the last of it, and go on
    /// to the end once that has come.
    pub(super) fn say_if_more_below(&mut self) {
        if self.more_below() {
            self.flash = Some(format!("the end so far: {LOADING}"));
            self.want(Goal::End, true);
        }
    }

    /// Whether what `key` does has to wait for lines still to come, below or
    /// above, which it then says: it takes the whole view.
    pub fn waits_for_the_rest(&mut self, key: &str) -> bool {
        if self.more_below() {
            self.flash = Some(format!("{key} waits: {LOADING}"));
            return true;
        }
        self.waits_for_the_first_line(key)
    }

    /// Go to line `line`, from 0, for `:N`; if it isn't in yet, say so and go
    /// there once it is.
    pub fn jump_to_line(&mut self, line: usize) {
        if line < self.lines.len() || !self.more_below() {
            self.stop_wanting();
            self.go_to_line(line);
        } else {
            self.flash = Some(format!(":{} waits: {LOADING}", line + 1));
        }
        // With less than a screen below it, it isn't the top line yet.
        if self.more_below() && self.scroll != line {
            self.want(Goal::Line(line), true);
        }
    }

    /// Whether a copy of the selection has to wait, which it then says: the
    /// last line in may be only the start of one.
    pub fn selection_waits(&mut self) -> bool {
        let last = self.lines.len().saturating_sub(1);
        self.more_below()
            && self.visual.is_some_and(|v| v.anchor.max(v.cursor) >= last)
            && self.waits_for_the_rest("y")
    }

    /// Put the reader where they were in `old`, the same file as it was.
    pub fn go_on_from(&mut self, old: &Self) {
        let last = self.lines.len().saturating_sub(1);
        self.scroll = old.reading_line().min(last);
        self.inside = old.inside.filter(|inside| inside.line == self.scroll);
        self.settle_inside();
    }

    /// What a search that found nothing says.
    pub fn nothing_found(&self) -> String {
        if self.more_below() {
            format!("no matches so far: {LOADING}")
        } else if self.more_above {
            "no matches so far: older lines are still loading".to_owned()
        } else {
            "no matches".to_owned()
        }
    }

    /// Show `other` here in place of what the view has, which turned out not
    /// to be text.
    pub fn show_instead(&mut self, other: Self) {
        self.title = other.title;
        self.lines = other.lines;
        self.source_path = other.source_path;
        self.display_only = DisplayOnly::default();
        self.scroll_to_top();
        self.cancel_search();
        self.cancel_visual();
        self.cancel_placement();
        self.no_other_side();
        self.no_more_below();
    }
}
