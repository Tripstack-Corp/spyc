//! A transcript handed to its view in parts, the newest first, so `^a v` can
//! show the end of a long conversation before the rest of it is read.

use jiff::tz::TimeZone;

use crate::state::TranscriptDoc;
use crate::ui::theme::Theme;

/// How a transcript view is to look.
#[derive(Clone, Copy)]
pub struct TranscriptLook<'a> {
    pub theme: &'a Theme,
    /// The pager's body width (cells), which prose is wrapped at; `None` falls
    /// back to the Markdown viewer's own.
    pub width: Option<usize>,
    /// Whether tool calls and their results show (`t`).
    pub show_tool_calls: bool,
    /// The zone the times beside each message are shown in.
    pub tz: &'a TimeZone,
}

/// A piece of a rendered transcript, which goes above the ones before it.
pub struct TranscriptPart {
    pub doc: TranscriptDoc,
    /// How many lines are still to come above it: 0 for the last part, `None`
    /// while that isn't known.
    pub above: Option<usize>,
}

/// How many of a transcript's newest lines go to the view first, at least: more
/// than any screen shows.
const NEWEST_LINES: usize = 500;

/// The most lines a view of a transcript that comes in parts holds, the newest.
pub const MAX_LINES: usize = crate::state::MAX_TRANSCRIPT_LINES;

/// A transcript rendered whole, as the view gets it: its newest lines, then
/// those above them.
pub fn newest_first(mut doc: TranscriptDoc) -> impl Iterator<Item = TranscriptPart> {
    let older = doc.take_older(NEWEST_LINES);
    let above = older.lines.len();
    let older = (above > 0).then_some(TranscriptPart {
        doc: older,
        above: Some(0),
    });
    let above = Some(above);
    std::iter::once(TranscriptPart { doc, above }).chain(older)
}
