//! When each message of a transcript view was written (#2287): a local
//! `HH:MM` in the pager's time gutter beside a message's first line of text
//! (not a code block's rule, a table's border or a diagram's banner), wherever
//! the minute differs from the last time shown, and a date line above the
//! message wherever the day does. A message whose record carries no time shows
//! none and changes nothing. The time is drawn beside the text, never in it, so
//! the text wraps, copies and searches as it would with no time.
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
    /// The date lines' style.
    style: Style,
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
    /// Times in `tz`, with date lines muted in the theme's grey.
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
    /// when the message pushed no line, `at` is no time, or `at` is in the
    /// minute last shown.
    pub fn mark(&mut self, out: &mut TranscriptDoc, first: usize, at: Option<&str>) {
        let Some(minute) = at
            .and_then(|at| self.minute(at))
            .filter(|minute| self.shown.map(|shown| shown.instant) != Some(minute.instant))
        else {
            return;
        };
        let Some(top) = (first..out.lines.len()).find(|&i| !is_blank(&out.lines[i])) else {
            return;
        };
        // The time goes beside the first line of text, not a code block's
        // rule, a table's border or a diagram's banner; the date line above
        // them all.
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
        out.display_only
            .set_time(line, minute.local.strftime("%H:%M").to_string());
        self.shown = Some(minute);
    }

    /// Whether a time has been shown, so that the next is shown by it.
    pub const fn any_shown(&self) -> bool {
        self.shown.is_some()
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
            out.shown_with_times(),
            [
                "      ── Fri 2026-12-18 ──",
                "",
                "09:00 a",
                "      b",
                "09:05 c",
                "      d"
            ]
        );
    }

    /// At the fall-back, 01:30 comes twice an hour apart in Toronto: the
    /// second is a new minute and shows its time, though the date doesn't
    /// change. A message later in that second 01:30 shows none. Toronto's
    /// rule is given as a POSIX string, since a test host may have no tz
    /// database.
    #[test]
    fn a_time_an_hour_later_at_the_fall_back_still_shows() {
        let toronto = TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").expect("Toronto's POSIX rule");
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
            out.shown_with_times(),
            [
                "      ── Sun 2026-11-01 ──",
                "",
                "01:30 edt",
                "01:30 est",
                "      est later"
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
            out.lines[out.mermaid_blocks[0].line_range.start].to_string(),
            "diagram"
        );
    }
}
