//! The other column's host, on the status bar (#2182). The bar describes the
//! column the keys are in, so without this nothing on the screen says that the
//! other one shows a folder on another host. It is drawn over that column's own
//! part of the row, dim, in what the bar's segments leave blank: they are never
//! cut for it. The bar starts over the left column and often fills that half, so
//! the left one's host then stands at the bar's right end, over the other column,
//! with a mark that points left.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use crate::app::{App, FrameLayout, View, state::Side};
use crate::remote::far_path;
use crate::ui::display_width;
use crate::ui::other_column::{fitted, marked};
use crate::ui::status::StatusLine;

/// The columns between it and the segments before it, and those a list's names
/// start at, so that it stands over them.
const INDENT: usize = 2;

impl App {
    /// Name the other column's host on the drawn bar `line`, if it is on one
    /// and there is room. In a full-height split the bar ends with the left
    /// column, and has no place over the right one.
    pub(super) fn name_other_host(
        &self,
        line: &mut StatusLine,
        frame_area: Rect,
        layout: &FrameLayout,
    ) {
        let side = self.state.focused_side().other();
        let other = self.state.get_col(side).filter(|c| c.view == View::Dir);
        let Some((host, path)) = other.and_then(|c| far_path::split(&c.listing.dir)) else {
            return;
        };
        let (Some(right), Some(divider)) = (layout.right, layout.vdivider) else {
            return;
        };
        let bar = layout.status;
        let (from, to) = match side {
            Side::Left => (bar.x, divider.x),
            Side::Right => (right.x, right.right()),
        };
        // The `A` overlay is drawn over the row's end, and would cut it.
        let overlay = self.activity_hud_span(frame_area, bar.y);
        let end = overlay.map_or(bar.right(), |(x, _)| x.min(bar.right()));
        let to = to.min(end);
        let column = |x: u16| usize::from(x.saturating_sub(bar.x));
        let at = column(from).max(line.end) + INDENT;
        let room = |to: u16| column(to).saturating_sub(1).saturating_sub(at);
        let seen = spyc_jar::clean::seen;
        let (host, path) = (seen(host), seen(&path.to_string_lossy()));
        let (at, text) = if let Some(text) = fitted(&host, &path, room(to)) {
            (at, text)
        } else if side == Side::Left
            && let Some(text) = marked(&host, &path, room(end))
        {
            (column(end) - 1 - display_width(&text), text)
        } else {
            return;
        };
        let theme = &self.view.theme;
        let dim = if theme.mono {
            Style::default().add_modifier(Modifier::DIM)
        } else {
            Style::default().fg(theme.status_suffix)
        };
        line.put(at, text, dim);
    }
}
