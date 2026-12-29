//! What a view holds in memory, counted from its allocations, and the row that
//! is left of a closed view whose text was let go of to save it.

use ratatui::text::{Line, Span};

use super::{DisplayOnly, OnHost, PagerView, Search};
use crate::ui::markdown::MermaidBlock;

/// What a closed view whose text was let go of needs to be shown again.
#[derive(Debug, Clone, Copy)]
pub struct LetGo {
    /// The line on the top row, from 0, and the byte in it. In a table, the
    /// line and the column of its cursor.
    pub place: (usize, usize),
    /// Whether it showed its other side (`m`).
    pub other_side: bool,
}

/// A search, to be taken up in the same text read again.
pub(super) struct Searched {
    pub query: String,
    pub backward: bool,
    /// The hit it was on, and of how many.
    pub hit: Option<(usize, usize)>,
}

/// The bytes the heap gives for an allocation of `bytes`: macOS and glibc both
/// deal in sixteens.
pub(super) const fn heap(bytes: usize) -> usize {
    bytes.next_multiple_of(16)
}

fn of_line(line: &Line<'_>) -> usize {
    let text = line.spans.iter().map(|span| match &span.content {
        std::borrow::Cow::Owned(text) => heap(text.capacity()),
        std::borrow::Cow::Borrowed(_) => 0,
    });
    heap(line.spans.capacity() * size_of::<Span<'_>>()) + text.sum::<usize>()
}

/// `room` lines' worth of a list, and what `lines`, those in it, hold.
fn of_lines<'a>(room: usize, lines: impl Iterator<Item = &'a Line<'static>>) -> usize {
    heap(room * size_of::<Line<'_>>()) + lines.map(of_line).sum::<usize>()
}

fn of_blocks(blocks: &[MermaidBlock]) -> usize {
    let source = |block: &MermaidBlock| size_of::<MermaidBlock>() + heap(block.source.capacity());
    blocks.iter().map(source).sum()
}

impl PagerView {
    /// The bytes of the view's text, rows, colours, folds and search hits. It
    /// looks at each line but reads no text.
    pub fn held(&self) -> usize {
        let shown = of_lines(self.lines.capacity(), self.lines.iter());
        let other = self
            .alt_lines
            .as_ref()
            .map_or(0, |alt| of_lines(alt.capacity(), alt.iter()));
        let folds = self.md_fold.as_ref().map_or(0, |fold| {
            of_lines(fold.lines.capacity(), fold.lines.iter()) + of_blocks(&fold.mermaid_blocks)
        });
        let hits = match &self.search {
            Search::Active { matches, .. } => matches.held(),
            _ => 0,
        };
        let kept = heap(self.md_kept.capacity() * size_of::<usize>());
        let start = self.output.as_ref().map_or(0, |output| {
            let lines = output.start_kept();
            of_lines(lines.len(), lines.iter()) + heap(output.escape_held())
        });
        let table = self.table.as_ref().map_or(0, |table| table.held());
        let text = shown + start + other + folds;
        text + table + hits + kept + of_blocks(&self.mermaid_blocks)
    }

    /// Whether the view is of a file that can be read again.
    pub const fn can_be_read_again(&self) -> bool {
        self.source_path.is_some() && self.file.is_some()
    }

    /// Take the view's text out of it and leave its row: a file is read again
    /// when the row is shown, one of a host's says how the user can, and what
    /// can't be read again says that it is gone. Gives what was taken, which may
    /// take milliseconds to drop.
    #[must_use]
    pub fn let_go(&mut self) -> Self {
        let mut row = Self::new_styled(self.title.clone(), Vec::new());
        row.look_like(self);
        if self.can_be_read_again() {
            row.source_path.clone_from(&self.source_path);
            row.position_key.clone_from(&self.position_key);
            row.file = self.file;
            let (line, byte) = self.reading_place();
            row.let_go = Some(LetGo {
                // A folded document opens unfolded.
                place: (self.md_kept.get(line).copied().unwrap_or(line), byte),
                other_side: self.is_on_its_other_side(),
            });
        } else if let Some(OnHost { host, path, .. }) = &self.far {
            row.far.clone_from(&self.far);
            // The name is last, to be copied from there.
            row.show_only(format!(
                "[this was too large to keep once closed, and its text is gone. To read it \
                 again, press `q`, then `J`, and type {host}:{}]",
                path.display()
            ));
        } else {
            row.show_only("[this was too large to keep once closed, and its text is gone]".into());
        }
        std::mem::replace(self, row)
    }

    /// Show `why`, for display only, and nothing else.
    pub fn show_only(&mut self, why: String) {
        self.lines.clear();
        self.display_only = DisplayOnly::default();
        self.say_it_ends_here(Line::from(why));
    }

    /// Be shown as `old` was: wrapped, numbered, sized and placed alike.
    pub fn look_like(&mut self, old: &Self) {
        self.show_line_numbers = old.show_line_numbers;
        self.show_whitespace = old.show_whitespace;
        self.tab_width = old.tab_width;
        self.full_width = old.full_width;
        self.fit_to_content = old.fit_to_content;
        self.columns = old.columns;
        self.wrap = old.wrap;
        self.mount = old.mount;
        self.last_viewport_h.set(old.last_viewport_h.get());
        self.last_body_w.set(old.last_body_w.get());
    }
}
