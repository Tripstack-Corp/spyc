//! When each message of a transcript view was written (#2287): a dim local
//! `HH:MM` at the end of a message's first line wherever the minute differs
//! from the last time shown, and a date line above it wherever the day does.
//! A message whose record carries no time shows none and changes nothing.
//!
//! The claude, codex and agy renderers mark each message as they push it, so
//! the times are worked out on their worker thread with the rest of the view.

use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::state::TranscriptDoc;
use crate::ui::theme::Theme;

/// The times shown so far in one transcript view, and how to show the next.
pub struct TranscriptTimes {
    tz: TimeZone,
    style: Style,
    /// The local minute last shown.
    shown: Option<DateTime>,
}

impl TranscriptTimes {
    /// Times in `tz`, muted in the theme's grey.
    pub fn new(tz: &TimeZone, theme: &Theme) -> Self {
        Self {
            tz: tz.clone(),
            // status_suffix's grey, not Modifier::DIM, as the views' other
            // muted lines: DIM over it is near-invisible on dark backgrounds.
            style: Style::default().fg(theme.status_suffix),
            shown: None,
        }
    }

    /// Mark the message whose lines begin at `first` in `out` with `at`, the
    /// time its record carries (RFC 3339, or a zoneless UTC time). Does nothing
    /// when the message pushed no line or `at` is no time.
    pub fn mark(&mut self, out: &mut TranscriptDoc, first: usize, at: Option<&str>) {
        let Some(minute) = at.and_then(|at| self.local_minute(at)) else {
            return;
        };
        let Some(mut line) = (first..out.lines.len()).find(|&i| !is_blank(&out.lines[i])) else {
            return;
        };
        if self.shown == Some(minute) {
            return;
        }
        if self.shown.map(DateTime::date) != Some(minute.date()) {
            let mut date = Vec::with_capacity(3);
            if line > 0 && !is_blank(&out.lines[line - 1]) {
                date.push(Line::from(""));
            }
            date.push(Line::from(Span::styled(
                minute.strftime("── %a %Y-%m-%d ──").to_string(),
                self.style,
            )));
            date.push(Line::from(""));
            let added = date.len();
            out.insert_lines(line, date);
            line += added;
        }
        out.lines[line].spans.push(Span::styled(
            minute.strftime("  %H:%M").to_string(),
            self.style,
        ));
        self.shown = Some(minute);
    }

    /// `at` as a local date and time, to the minute.
    fn local_minute(&self, at: &str) -> Option<DateTime> {
        let secs = crate::state::sessions::parse_iso8601_to_epoch_secs(at)?;
        let ts = jiff::Timestamp::from_second(i64::try_from(secs).ok()?).ok()?;
        let local = ts.to_zoned_datetime(self.tz.clone()).datetime();
        local.with().second(0).subsec_nanosecond(0).build().ok()
    }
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
        let mut times = TranscriptTimes::new(&TimeZone::UTC, &Theme::default());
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
        let mut times = TranscriptTimes::new(&toronto, &Theme::default());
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
        let mut times = TranscriptTimes::new(&TimeZone::UTC, &Theme::default());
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
}
