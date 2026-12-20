//! When each message of a transcript view was written (#2287): a dim local
//! `HH:MM` at the end of a message's first line of text (not a code block's
//! rule, a table's border or a diagram's banner) wherever the minute differs
//! from the last time shown, and a date line above it wherever the day does.
//! A message whose record carries no time shows none and changes nothing.
//!
//! The claude, codex and agy renderers mark each message as they push it, so
//! the times are worked out on their worker thread with the rest of the view.
//!
//! The view wraps at its width, so a time that took its line past it would
//! wrap onto a row of its own. A renderer asks [`TranscriptTimes::reserve`]
//! for the columns to leave free at the end of a reply's first row, and
//! [`TranscriptTimes::mark`] re-wraps any other line the time wouldn't fit.

use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::state::TranscriptDoc;
use crate::ui::theme::Theme;

/// Columns a time takes at the end of its line: `  HH:MM`.
pub const TIME_COLS: usize = 7;

/// The times shown so far in one transcript view, and how to show the next.
pub struct TranscriptTimes {
    tz: TimeZone,
    style: Style,
    /// The width the view wraps at, when known.
    width: Option<usize>,
    /// The minute last shown.
    shown: Option<Minute>,
}

/// The minute a message was written in: as an instant, by which two messages
/// share a minute (at the fall-back a local minute comes twice, an hour
/// apart), and as the local time it shows and the date it falls on.
#[derive(Clone, Copy)]
struct Minute {
    /// Minutes since the Unix epoch.
    instant: i64,
    local: DateTime,
}

impl TranscriptTimes {
    /// Times in `tz`, muted in the theme's grey, for a view that wraps at
    /// `width`.
    pub fn new(tz: &TimeZone, theme: &Theme, width: Option<usize>) -> Self {
        Self {
            tz: tz.clone(),
            // status_suffix's grey, not Modifier::DIM, as the views' other
            // muted lines: DIM over it is near-invisible on dark backgrounds.
            style: Style::default().fg(theme.status_suffix),
            width,
            shown: None,
        }
    }

    /// The columns a message written at `at` needs at the end of its first
    /// line for its time: [`TIME_COLS`] when it will show one, else 0.
    pub fn reserve(&self, at: Option<&str>) -> usize {
        if self.minute_to_show(at).is_some() {
            TIME_COLS
        } else {
            0
        }
    }

    /// The minute to show for a message written at `at`: `None` when `at` is
    /// no time or is in the minute last shown.
    fn minute_to_show(&self, at: Option<&str>) -> Option<Minute> {
        at.and_then(|at| self.minute(at))
            .filter(|minute| self.shown.map(|shown| shown.instant) != Some(minute.instant))
    }

    /// Mark the message whose lines begin at `first` in `out` with `at`, the
    /// time its record carries (RFC 3339, or a zoneless UTC time). Does nothing
    /// when the message pushed no line or `at` is no time.
    pub fn mark(&mut self, out: &mut TranscriptDoc, first: usize, at: Option<&str>) {
        let Some(minute) = self.minute_to_show(at) else {
            return;
        };
        let Some(top) = (first..out.lines.len()).find(|&i| !is_blank(&out.lines[i])) else {
            return;
        };
        // The time goes on the first line of text, not a code block's rule, a
        // table's border or a diagram's banner; the date line above them all.
        let mut line = (top..out.lines.len())
            .find(|&i| holds_text(out, i))
            .unwrap_or(top);
        if self.shown.map(|shown| shown.local.date()) != Some(minute.local.date()) {
            let mut date = Vec::with_capacity(3);
            if top > 0 && !is_blank(&out.lines[top - 1]) {
                date.push(Line::from(""));
            }
            date.push(Line::from(Span::styled(
                minute.local.strftime("── %a %Y-%m-%d ──").to_string(),
                self.style,
            )));
            date.push(Line::from(""));
            let added = date.len();
            out.insert_lines(top, date);
            for i in top..top + added {
                out.display_only.add_line(i);
            }
            line += added;
        }
        self.make_room(out, line);
        out.lines[line].spans.push(Span::styled(
            minute.local.strftime("  %H:%M").to_string(),
            self.style,
        ));
        out.display_only.add_last_span(line);
        self.shown = Some(minute);
    }

    /// Re-wrap line `i` of `out` when a time at its end would take it past
    /// the width: its first row [`TIME_COLS`] narrower, the rest hanging
    /// under its text after any leading glyph (`❯ `, `⚙ `, `• `).
    fn make_room(&self, out: &mut TranscriptDoc, i: usize) {
        let Some(width) = self.width else {
            return;
        };
        let line = &out.lines[i];
        if line.width() + TIME_COLS <= width {
            return;
        }
        let plain: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        let indent = plain
            .find(char::is_alphanumeric)
            .map_or(0, |at| plain[..at].width())
            .min(width / 2);
        let ranges = crate::ui::wrap::word_wrap_ranges_first(
            &plain,
            width.saturating_sub(TIME_COLS).max(1),
            width.saturating_sub(indent).max(1),
        );
        let mut rows = ranges
            .into_iter()
            .map(|(start, end)| crate::ui::markdown::slice_spans(&line.spans, start, end));
        let first = Line::from(rows.next().unwrap_or_default()).style(line.style);
        let rest: Vec<Line<'static>> = rows
            .map(|mut spans| {
                spans.insert(0, Span::raw(" ".repeat(indent)));
                Line::from(spans).style(line.style)
            })
            .collect();
        out.lines[i] = first;
        out.insert_lines(i + 1, rest);
    }

    /// The minute `at` falls in.
    fn minute(&self, at: &str) -> Option<Minute> {
        let secs = crate::state::sessions::parse_iso8601_to_epoch_secs(at)?;
        let secs = i64::try_from(secs).ok()?;
        let ts = jiff::Timestamp::from_second(secs).ok()?;
        Some(Minute {
            instant: secs.div_euclid(60),
            local: ts.to_zoned_datetime(self.tz.clone()).datetime(),
        })
    }
}

/// Whether line `i` of `out` holds text: a letter or digit, and isn't a
/// diagram's banner.
fn holds_text(out: &TranscriptDoc, i: usize) -> bool {
    out.lines[i]
        .spans
        .iter()
        .any(|s| s.content.chars().any(char::is_alphanumeric))
        && !out.mermaid_blocks.iter().any(|b| b.line_range.start == i)
}

/// Whether `line` shows nothing.
fn is_blank(line: &Line<'_>) -> bool {
    line.spans.iter().all(|s| s.content.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(lines: &[&str]) -> TranscriptDoc {
        TranscriptDoc {
            lines: lines.iter().map(|l| Line::from(l.to_string())).collect(),
            mermaid_blocks: Vec::new(),
            display_only: crate::ui::pager::DisplayOnly::default(),
        }
    }

    fn shown(out: &TranscriptDoc) -> Vec<String> {
        out.lines.iter().map(ToString::to_string).collect()
    }

    /// A message written in the minute last shown shows no time, even when
    /// earlier in that minute; one that pushed no line shows none and leaves
    /// the next to show it; one with no readable time shows none.
    #[test]
    fn a_time_shows_once_per_minute_and_only_on_a_message_that_shows() {
        let mut times = TranscriptTimes::new(&TimeZone::UTC, &Theme::default(), None);
        let mut out = doc(&[]);
        let mut push = |line: Option<&str>, at: &str| {
            let first = out.lines.len();
            out.lines.extend(line.map(|l| Line::from(l.to_owned())));
            times.mark(&mut out, first, Some(at));
        };
        push(Some("a"), "2026-12-18T09:00:59Z");
        push(Some("b"), "2026-12-18T09:00:01Z");
        push(None, "2026-12-18T09:05:00Z");
        push(Some("c"), "2026-12-18T09:05:00Z");
        push(Some("d"), "not a time");
        assert_eq!(
            shown(&out),
            ["── Fri 2026-12-18 ──", "", "a  09:00", "b", "c  09:05", "d"]
        );
    }

    /// At the fall-back, 01:30 comes twice an hour apart in Toronto: the
    /// second is a new minute and shows its time, though the date doesn't
    /// change. A message later in that second 01:30 shows none.
    #[test]
    fn a_time_an_hour_later_at_the_fall_back_still_shows() {
        let toronto = TimeZone::get("America/Toronto").expect("the tz database's Toronto");
        let mut times = TranscriptTimes::new(&toronto, &Theme::default(), None);
        let mut out = doc(&[]);
        for (line, at) in [
            ("edt", "2026-11-01T05:30:00Z"),
            ("est", "2026-11-01T06:30:10Z"),
            ("est later", "2026-11-01T06:30:50Z"),
        ] {
            let first = out.lines.len();
            out.lines.push(Line::from(line));
            times.mark(&mut out, first, Some(at));
        }
        assert_eq!(
            shown(&out),
            [
                "── Sun 2026-11-01 ──",
                "",
                "edt  01:30",
                "est  01:30",
                "est later"
            ]
        );
    }

    /// A date line moves the diagrams below it down with their lines.
    #[test]
    fn a_date_line_moves_the_diagrams_below_it() {
        let mut times = TranscriptTimes::new(&TimeZone::UTC, &Theme::default(), None);
        let mut out = doc(&["", "prose", "diagram"]);
        out.mermaid_blocks.push(crate::ui::markdown::MermaidBlock {
            source: "graph TD".to_owned(),
            line_range: 2..3,
        });
        times.mark(&mut out, 0, Some("2026-12-18T09:00:00Z"));
        assert_eq!(
            shown(&out)[out.mermaid_blocks[0].line_range.start],
            "diagram"
        );
    }

    /// A line the time re-wraps inside a diagram keeps all its rows in the
    /// diagram's range, and the diagram below moves down past them.
    #[test]
    fn a_line_rewrapped_for_its_time_stays_inside_its_diagram() {
        let mut times = TranscriptTimes::new(&TimeZone::UTC, &Theme::default(), Some(20));
        let mut out = doc(&["banner", "graph TD and more text", "rule", "", "next"]);
        for range in [0..4, 4..5] {
            out.mermaid_blocks.push(crate::ui::markdown::MermaidBlock {
                source: "graph TD".to_owned(),
                line_range: range,
            });
        }
        // A time shown earlier that day, so this one adds no date line.
        times.shown = times.minute("2026-12-18T08:00:00Z");
        times.mark(&mut out, 1, Some("2026-12-18T09:00:00Z"));
        assert_eq!(
            shown(&out),
            [
                "banner",
                "graph TD and  09:00",
                "more text",
                "rule",
                "",
                "next"
            ]
        );
        let ranges: Vec<_> = out
            .mermaid_blocks
            .iter()
            .map(|b| b.line_range.clone())
            .collect();
        assert_eq!(ranges, [0..5, 5..6]);
    }
}
