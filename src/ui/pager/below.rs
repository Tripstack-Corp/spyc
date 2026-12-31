//! Lines that arrive below the ones a view shows, as a large file is read. The
//! view says what it can't know while they do, as one whose older lines are
//! still to come does ([`super::above`]).

use std::sync::{Arc, Weak};

use ratatui::text::Line;

use super::above::LOADING_ABOVE;
use super::scroll_search::hits_in;
use super::tall::Inside;
use super::{DisplayOnly, NOT_UTF8, PagerView, Search, TOO_MUCH, VisualKind, VisualSelection};
use crate::ui::markdown::MermaidBlock;

/// What a view has yet to get.
pub(super) const LOADING: &str = "the rest is still loading";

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
    /// What to copy once all the lines are in.
    copy: Option<WaitingCopy>,
}

impl Loading {
    /// Whether text is still to come, or the side of it to show.
    pub const fn has_text_to_come(&self) -> bool {
        self.more || self.side
    }
}

/// What a key or a drag asked to copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Copied {
    /// The whole view, by `y` or `Y`.
    Whole(char),
    /// What `V` or `^v` selects.
    Selection,
    /// What the mouse selects.
    Drag,
}

/// A copy that waits for lines still to come. It is of what was selected when
/// it was asked for, whatever the user does in the view meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaitingCopy {
    pub what: Copied,
    selects: Option<VisualSelection>,
    /// The selection was to go on to the end, wherever that turns out to be.
    to_the_end: bool,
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
    /// A line and a byte in it.
    Line(usize, usize),
    End,
    /// A table's row.
    Row(usize),
    /// What the search finds first.
    Hit,
}

/// A file's other side, for `m`: its markdown rendered, its JSON laid out.
pub struct OtherSide {
    pub lines: Vec<Line<'static>>,
    pub mermaid_blocks: Vec<MermaidBlock>,
    pub fold: Option<Box<super::outline::MarkdownFold>>,
    /// [`PagerView::holds_hidden`] of `lines`, looked for where they are laid
    /// out: there can be a million, too many for the main thread.
    pub holds_hidden: bool,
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
            copy: None,
        });
    }

    /// Mark a view that has all its text as the one load `id` gives its colours
    /// and its other side. `side` says whether that is the one to show.
    pub const fn start_laying_out(&mut self, id: u32, side: bool) {
        self.loading = Some(Loading {
            id,
            more: false,
            side,
            wanted: None,
            copy: None,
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
        let waits = self.loading.as_ref().and_then(|loading| loading.copy);
        let [marked, copied] = [self.visual, waits.and_then(|copy| copy.selects)]
            .map(|sel| sel.filter(|sel| first_again && self.takes_in_the_last_character(sel)));
        if first_again {
            self.lines.pop_back();
        }
        let (above, tabs) = (self.lines.len(), self.tab_rule());
        if let Search::Active {
            query,
            matches,
            cursor,
            ..
        } = &mut self.search
        {
            matches.truncate(matches.first_from((above, 0)));
            matches.append(hits_in(&lines, query, tabs), above);
            *cursor = (*cursor).min(matches.len().saturating_sub(1));
        }
        self.holds_hidden = self.holds_hidden
            || if above == 0 {
                crate::ui::hidden::any_marked_from_the_start(&lines)
            } else {
                crate::ui::hidden::any_marked(&lines)
            };
        self.lines.extend(lines);
        let to_its_end = |sel: VisualSelection| VisualSelection {
            cursor_col: self.placement_row_len(sel.cursor).saturating_sub(1),
            ..sel
        };
        let (marked, copied) = (marked.map(to_its_end), copied.map(to_its_end));
        self.visual = marked.or(self.visual);
        if let Some(copy) = self.loading.as_mut().and_then(|l| l.copy.as_mut()) {
            copy.selects = copied.or(copy.selects);
        }
        self.keep_n_near_the_reader();
        self.go_on_to_what_is_wanted();
    }

    /// Whether `sel` is the mouse's, to the last character of the last line or
    /// past it.
    fn takes_in_the_last_character(&self, sel: &VisualSelection) -> bool {
        sel.kind == VisualKind::Char
            && sel.cursor + 1 == self.lines.len()
            && sel.cursor_col + 1 >= self.placement_row_len(sel.cursor)
    }

    /// All the lines are in.
    pub fn no_more_below(&mut self) {
        self.streaming = false;
        if let Some(loading) = &mut self.loading {
            loading.more = false;
        }
        self.unsay(LOADING);
        self.go_on_to_what_is_wanted();
        self.say_if_nothing_was_found();
        self.copy_due = self.loading.as_mut().and_then(|l| l.copy.take());
        let last = self.lines.len().saturating_sub(1);
        if let Some(copy) = self.copy_due.as_mut().filter(|copy| copy.to_the_end)
            && let Some(sel) = &mut copy.selects
        {
            sel.cursor = last;
        }
    }

    /// Take back what is said, if it ends in `why`.
    pub(super) fn unsay(&mut self, why: &str) {
        if self.flash.as_deref().is_some_and(|f| f.ends_with(why)) {
            self.flash = None;
        }
    }

    /// End a search that has no hit, now that all the lines are in.
    pub(super) fn say_if_nothing_was_found(&mut self) {
        let found_none =
            matches!(&self.search, Search::Active { matches, .. } if matches.is_empty());
        if found_none {
            self.cancel_search();
            let said = self.nothing_found();
            self.flash.get_or_insert(said);
        }
    }

    /// The rest isn't coming, so what waits for it doesn't happen. Whether a
    /// copy did.
    #[must_use]
    pub fn wait_no_more(&mut self) -> bool {
        let held = self.holds_a_copy();
        self.held_keys = None;
        self.forget_what_is_wanted();
        self.drop_copy() || held
    }

    /// Give up the copy that waits, if one does.
    pub fn drop_copy(&mut self) -> bool {
        let waits = self
            .loading
            .as_mut()
            .and_then(|loading| loading.copy.take());
        self.copy_due.take().or(waits).is_some()
    }

    /// Add `more` to what the view says.
    pub fn say_too(&mut self, more: &str) {
        self.flash = Some(match self.flash.take() {
            Some(said) => format!("{said} · {more}"),
            None => more.to_owned(),
        });
    }

    /// A last line, for display only, that says why the text ends there.
    pub fn say_it_ends_here(&mut self, why: Line<'static>) {
        if let Some(table) = &mut self.table {
            table.end_with(why.to_string());
            return;
        }
        for line in [Line::from(""), why] {
            self.display_only.add_line(self.lines.len());
            self.lines.push_back(line);
        }
    }

    /// The view's other side is in. It is shown if it was the one asked for
    /// and the user has done nothing with this one yet.
    pub fn add_other_side(&mut self, side: OtherSide) {
        // A laid-out JSON string shows what its escapes stand for.
        self.holds_hidden |= side.holds_hidden;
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
        let on_a_line = |w: &Wanted| w.asked && matches!(w.to, Goal::Line(..));
        let waits = self.copy_due.or(loading.copy);
        let untouched = self.top_place() == from
            && waits.is_none_or(|copy| copy.selects.is_none())
            && !wanted.as_ref().is_some_and(on_a_line)
            && self.visual.is_none()
            && self.placement.is_none()
            && self.jump_buf.is_none()
            && matches!(self.search, Search::Off);
        if untouched {
            self.open_on_its_other_side();
            if let Some(wanted) = wanted {
                self.want(wanted.to, wanted.asked);
            }
        } else {
            self.flash = Some("the laid-out view is in: press m".to_owned());
        }
        self.go_on_to_what_is_wanted();
    }

    /// Show the other side from the start.
    pub fn open_on_its_other_side(&mut self) {
        self.toggle_markdown();
        // The source wasn't visited: `m` goes to the same part of it.
        self.saved_alt_scroll = None;
    }

    /// The other side isn't coming.
    pub fn no_other_side(&mut self) {
        if let Some(loading) = &mut self.loading {
            loading.side = false;
        }
        self.go_on_to_what_is_wanted();
    }

    /// Show the file's own text and no other side, as that or the colours would
    /// take too much: the title says so. `lines` are the text without colours,
    /// if it has some.
    pub fn show_plain(&mut self, lines: Option<Vec<Line<'static>>>) {
        if self.markdown_rendered {
            self.toggle_markdown();
            // What was selected isn't here.
            self.cancel_visual();
            self.cancel_placement();
        }
        self.alt_lines = None;
        self.markdown_rendered = false;
        self.saved_alt_scroll = None;
        self.mermaid_blocks = Vec::new();
        self.md_fold = None;
        self.md_kept = Vec::new();
        if let Some(lines) = lines {
            self.lines = lines.into();
        }
        let name = self.title.strip_suffix(NOT_UTF8);
        self.title = match name {
            Some(name) => format!("{name}{TOO_MUCH}{NOT_UTF8}"),
            None => format!("{}{TOO_MUCH}", self.title),
        };
        self.no_other_side();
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
        self.want(Goal::Line(line, 0), false);
        self.go_on_to_what_is_wanted();
    }

    /// Open on `place`, a line and a byte in it, once it is in, or on the end if
    /// that comes first.
    pub fn open_at_place(&mut self, (line, byte): (usize, usize)) {
        if self.loading.is_some() {
            self.want(Goal::Line(line, byte), false);
            self.go_on_to_what_is_wanted();
        } else {
            self.go_to_place(line, byte);
        }
    }

    fn go_to_place(&mut self, line: usize, byte: usize) {
        if let Some(table) = &mut self.table {
            table.go_to_line(line, byte);
            return;
        }
        self.go_to_line(line);
        if byte > 0 && self.scroll == line {
            self.inside = Some(Inside {
                line,
                byte,
                columns: 0,
            });
            self.settle_inside();
        }
    }

    fn want(&mut self, to: Goal, asked: bool) {
        let from = self.top_place();
        match &mut self.loading {
            Some(loading) => loading.wanted = Some(Wanted { to, from, asked }),
            None => {
                if let Goal::Line(line, byte) = to {
                    if self.table.is_some() {
                        self.go_to_place(line, byte);
                    } else {
                        self.scroll = line;
                    }
                }
            }
        }
    }

    /// The user did something here, so the view stays with it.
    pub(super) const fn stop_wanting(&mut self) {
        self.forget_what_is_wanted();
    }

    /// The line the reader is on, or is still to be put on.
    pub fn reading_line(&self) -> usize {
        self.reading_place().0
    }

    /// That line, and the byte in it that is on the top row.
    pub(super) fn reading_place(&self) -> (usize, usize) {
        match self.wanted() {
            Some(Goal::Line(line, byte)) => (line, byte),
            _ => self.top_place(),
        }
    }

    /// Whether the view shows its other side, or will once that is in.
    pub fn is_on_its_other_side(&self) -> bool {
        self.markdown_rendered
            || self.table.is_some()
            || self.loading.as_ref().is_some_and(|loading| loading.side)
    }

    /// Where to go on to, unless the user went somewhere else meanwhile. A
    /// selection's end stays where it is when the view scrolls.
    fn wanted(&self) -> Option<Goal> {
        let wanted = self.loading.as_ref()?.wanted?;
        let selects = self.visual.is_some() || self.placement.is_some();
        (selects || wanted.from == self.top_place()).then_some(wanted.to)
    }

    /// Whether the view is still to go to a line it was opened on or sent to.
    pub(super) fn is_on_its_way_to_a_line(&self) -> bool {
        matches!(self.wanted(), Some(Goal::Line(..)))
    }

    /// Until the search has gone to a hit, `n` goes to the one nearest to the
    /// reader.
    pub(super) fn keep_n_near_the_reader(&mut self) {
        if self.no_hit_yet {
            self.put_search_before_the_reader();
        }
    }

    /// The search went to one of its hits.
    pub(super) const fn has_gone_to_a_hit(&mut self) {
        self.no_hit_yet = false;
        self.hit_wanted = None;
    }

    /// Go on with a search that found nothing in the lines there are, if more
    /// are to come. Whether they are.
    pub(super) fn search_goes_on(&mut self) -> bool {
        if self.more_below() {
            self.want(Goal::Hit, true);
        } else if !self.wants_a_hit_above() {
            return false;
        }
        self.no_hit_yet = true;
        true
    }

    /// Have a table's search go on in the rows still to come.
    pub(super) fn want_a_hit(&mut self) {
        if self.more_below() {
            self.want(Goal::Hit, true);
        }
    }

    /// Go on to what is wanted of a table, whose rows from `first_new` on have
    /// just come.
    pub(super) fn go_on_in_the_table(&mut self, first_new: usize) {
        let more = self.more_below();
        let wanted = self.wanted();
        let (Some(table), Some(wanted)) = (&mut self.table, wanted) else {
            return;
        };
        let there = match wanted {
            Goal::Line(line, col) => {
                let there = !more || table.has_line(line);
                if there {
                    table.go_to_line(line, col);
                }
                there
            }
            Goal::Row(row) => {
                let there = !more || row < table.rows();
                if there {
                    table.go_to(row, table.cell().1);
                }
                there
            }
            Goal::End => {
                if !more {
                    table.go_to_last_row();
                }
                !more
            }
            Goal::Hit => {
                self.forget_what_is_wanted();
                self.search_new_rows(first_new);
                return;
            }
        };
        if there {
            self.forget_what_is_wanted();
        }
    }

    fn go_on_to_what_is_wanted(&mut self) {
        if let Some(table) = &self.table {
            self.go_on_in_the_table(table.rows());
            return;
        }
        let Some(loading) = &self.loading else { return };
        let more = loading.more;
        let asked = loading.wanted.is_some_and(|wanted| wanted.asked);
        // Where the reader was is a line of the side still to come.
        if loading.side && !asked {
            return;
        }
        match self.wanted() {
            Some(Goal::Line(line, byte)) => {
                // With a screen of lines below it, it can be the top one.
                let height = usize::from(self.last_viewport_h.get()).max(100);
                if more && self.lines.len() <= line + height {
                    return;
                }
                self.go_to_place(line, byte);
            }
            Some(Goal::End) if more => return,
            Some(Goal::End) => self.go_to_the_last_line(),
            Some(Goal::Hit) => {
                let Search::Active {
                    matches, backward, ..
                } = &self.search
                else {
                    self.forget_what_is_wanted();
                    return;
                };
                // Backward, the first hit is the last of them all.
                if more && (matches.is_empty() || *backward) {
                    return;
                }
                if !matches.is_empty() {
                    self.go_to_the_first_hit(self.height_or_a_guess());
                    self.unsay(LOADING);
                }
            }
            Some(Goal::Row(_)) | None => {}
        }
        self.forget_what_is_wanted();
    }

    const fn forget_what_is_wanted(&mut self) {
        if let Some(loading) = &mut self.loading {
            loading.wanted = None;
        }
    }

    /// What `G` goes on to: the cursor or the selection's end on the last line,
    /// or the view at its bottom.
    fn go_to_the_last_line(&mut self) {
        let (last, height) = (self.lines.len().saturating_sub(1), self.height_or_a_guess());
        if self.placement.is_some() {
            self.put_placement_on(last, height);
        } else if self.visual.is_some() {
            self.put_selection_end_on(last, height);
        } else {
            self.scroll_to_bottom_auto();
        }
    }

    /// Say, after going to the bottom, that it isn't the last of it, and go on
    /// to the end once that has come.
    pub fn say_if_more_below(&mut self) {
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
        if let Some(table) = &mut self.table {
            let waits = line >= table.rows();
            table.go_to(line, table.cell().1);
            if waits && self.more_below() {
                self.flash = Some(format!(":{} waits: {LOADING}", line + 1));
                self.want(Goal::Row(line), true);
            } else {
                self.stop_wanting();
            }
            return;
        }
        if line < self.lines.len() || !self.more_below() {
            self.stop_wanting();
            self.go_to_line(line);
        } else {
            self.flash = Some(format!(":{} waits: {LOADING}", line + 1));
        }
        // With less than a screen below it, it isn't the top line yet.
        if self.more_below() && self.scroll != line {
            self.want(Goal::Line(line, 0), true);
        }
    }

    /// Whether a copy has to wait for lines still to come, which it then says:
    /// what lasts as long as the view does.
    /// Once they are in, [`Self::copy_due`] is `what`. A selection waits if it
    /// is to go on to the end, or has the last line in, which may be only the
    /// start of one. One that a key copies ends now, as it does in a view at
    /// rest, so the next key acts on the view.
    pub fn copy_waits(&mut self, what: Copied) -> Option<Weak<()>> {
        let to_the_end = matches!(
            self.loading.as_ref().and_then(|loading| loading.wanted),
            Some(Wanted { to: Goal::End, .. })
        );
        let waits = match what {
            Copied::Whole(key) => self.waits_for_the_rest(key.encode_utf8(&mut [0; 4])),
            Copied::Selection | Copied::Drag => {
                let last = self.lines.len().saturating_sub(1);
                let has_last = |v: VisualSelection| v.anchor.max(v.cursor) >= last;
                self.visual.is_some_and(|v| to_the_end || has_last(v))
                    && self.more_below()
                    && self.waits_for_the_rest(if what == Copied::Drag {
                        "the copy"
                    } else {
                        "y"
                    })
            }
        };
        let selects = self.visual.filter(|_| !matches!(what, Copied::Whole(_)));
        if let Some(loading) = &mut self.loading {
            // Made now, a copy takes the place of one that waits.
            loading.copy = waits.then_some(WaitingCopy {
                what,
                selects,
                to_the_end,
            });
        }
        if waits && what == Copied::Selection {
            self.visual = None;
        }
        waits.then(|| {
            let asked = self.copy_asked.insert(Arc::default());
            Arc::downgrade(asked)
        })
    }

    /// Whether a copy waits, or is due.
    pub fn awaits_a_copy(&self) -> bool {
        self.copy_due.is_some() || self.loading.as_ref().is_some_and(|l| l.copy.is_some())
    }

    /// Select what `copy` is of, now that it is all in. What was selected till
    /// then.
    pub const fn select_for(&mut self, copy: &WaitingCopy) -> Option<VisualSelection> {
        std::mem::replace(&mut self.visual, copy.selects)
    }

    /// Be as `old` was, the same file as it was, with the reader where they were
    /// in it: as wide, folded and searched, as far as the file still has it.
    pub fn go_on_from(&mut self, old: &Self) {
        self.look_like(old);
        // The next frame says how much room this has.
        self.last_body_w.set(0);
        if let Some(table) = &mut self.table {
            match &old.table {
                Some(old) => table.stay_on(old),
                None => table.go_to_line(old.reading_line(), 0),
            }
            return;
        }
        self.fold_as(old);
        let last = self.lines.len().saturating_sub(1);
        self.scroll = self.row_read_in(old).min(last);
        self.inside = old.inside.filter(|inside| inside.line == self.scroll);
        self.settle_inside();
        self.take_the_outline_of(old);
        let same_side = self.markdown_rendered == old.markdown_rendered;
        self.saved_alt_scroll = old.saved_alt_scroll.filter(|_| same_side);
        if let Search::Typing { query, backward } = &old.search {
            let (query, backward) = (query.clone(), *backward);
            self.search = Search::Typing { query, backward };
        } else if let Some(searched) = old.searched() {
            self.search_again(searched);
        }
    }

    /// What a search that found nothing says, or has yet to find something.
    pub fn nothing_found(&self) -> String {
        if self.is_searching_a_table() {
            super::table::SEARCHING.to_owned()
        } else if self.more_below() {
            format!("no matches so far: {LOADING}")
        } else if self.has_more_to_come_above() {
            format!("no matches so far: {LOADING_ABOVE}")
        } else {
            "no matches".to_owned()
        }
    }

    /// Show `other` here in place of what the view has, which turned out not
    /// to be text.
    pub fn show_instead(&mut self, other: Self) {
        self.title = other.title;
        self.lines = other.lines;
        self.holds_hidden = other.holds_hidden;
        self.table = None;
        self.source_path = other.source_path;
        self.display_only = DisplayOnly::default();
        self.scroll_to_top();
        self.cancel_search();
        self.cancel_visual();
        self.cancel_placement();
        self.no_other_side();
        // What was selected isn't here.
        let selects = |copy: &WaitingCopy| copy.selects.is_some();
        let waits = self.loading.as_ref().and_then(|loading| loading.copy);
        if waits.as_ref().is_some_and(selects) && self.drop_copy() {
            self.say_too("nothing was copied: press y again");
        }
        self.no_more_below();
    }
}
