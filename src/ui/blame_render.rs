//! Pure renderer: a [`BlameModel`] → styled `ratatui` lines.
//!
//! The in-house replacement for piping `git blame` bytes through the pager.
//! Each file line gets a fixed-width gutter — short commit id, author, date —
//! followed by the syntax-highlighted line content. The gutter is coloured by a
//! stable hash of the commit id, so consecutive lines from the same commit
//! share a colour (mirroring `git blame --color-lines`, making churn visible at
//! a glance). Line numbers come free from the pager's own line-number toggle.
//!
//! Pure: `model + &Theme → lines`, no IO, no gix. Wired into the pager by
//! PR 8b (via the git-view session in `app/git_view_session.rs`).

use std::ops::Range;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::git::model::{BlameLine, BlameModel};
use crate::ui::syntax::Highlighter;
use crate::ui::theme::Theme;
use crate::ui::{display_pad_right, display_truncate};

/// Author-name column width in the blame gutter.
const AUTHOR_W: usize = 12;
/// Date column width (`YYYY-MM-DD`).
const DATE_W: usize = 10;

/// Distinguishable hues for per-commit gutter colouring (Tokyo-Night palette).
/// A commit's id hashes to one of these; same commit → same colour.
const BLAME_PALETTE: [Color; 6] = [
    Color::Rgb(0x7a, 0xa2, 0xf7), // blue
    Color::Rgb(0x9e, 0xce, 0x6a), // green
    Color::Rgb(0xe0, 0xaf, 0x68), // amber
    Color::Rgb(0xbb, 0x9a, 0xf7), // lavender
    Color::Rgb(0x73, 0xda, 0xca), // teal
    Color::Rgb(0xf7, 0x76, 0x8e), // red
];

/// Render a whole-file blame to styled lines: one line per file line, each a
/// `short-id author date │ <highlighted content>` row. A view lays its rows
/// out plain first ([`blame_rows`]) and again as its colours are found.
#[cfg(test)]
pub fn render_blame(model: &BlameModel, theme: &Theme) -> Vec<Line<'static>> {
    let mut colours = BlameColours::new(model);
    let all = 0..model.lines.len();
    colours.advance(model, all.end, &|| false);
    let mut out = blame_rows(model, all, Some(&colours), theme);
    out.extend(blame_note(model, theme));
    out
}

/// A blame's syntax colours, found from its first line on: syntect is stateful
/// across lines.
pub struct BlameColours {
    /// `None` when syntect doesn't know the language, or has failed on a line.
    highlighter: Option<Highlighter>,
    lines: Vec<Line<'static>>,
}

impl BlameColours {
    pub fn new(model: &BlameModel) -> Self {
        let first = model.lines.first().map(|l| l.text.as_str());
        Self {
            highlighter: Highlighter::for_file(&model.path, first),
            lines: Vec::new(),
        }
    }

    /// Find the colours of the lines before the `upto`th. `false` when syntect
    /// fails on one: the file is then plain, the lines coloured already too.
    /// Also `false` once `stopped`, asked before each line, which keeps those.
    pub fn advance(&mut self, model: &BlameModel, upto: usize, stopped: &dyn Fn() -> bool) -> bool {
        let Some(highlighter) = self.highlighter.as_mut() else {
            return true;
        };
        for bl in model.lines.iter().take(upto).skip(self.lines.len()) {
            if stopped() {
                return false;
            }
            let Some(line) = highlighter.line(&bl.text) else {
                self.highlighter = None;
                self.lines = Vec::new();
                return false;
            };
            self.lines.push(line);
        }
        true
    }

    /// Whether every colour of the lines before the `upto`th is known.
    pub const fn reach(&self, upto: usize) -> bool {
        self.highlighter.is_none() || self.lines.len() >= upto
    }
}

/// The rows of the file lines `range`, one each, plain where `colours` is
/// `None`.
pub fn blame_rows(
    model: &BlameModel,
    range: Range<usize>,
    colours: Option<&BlameColours>,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let rows = range.map(|i| {
        super::diff_render::count_row();
        let bl = &model.lines[i];
        let mut spans = vec![blame_gutter(bl, theme)];
        match colours.and_then(|c| c.lines.get(i)) {
            Some(line) => spans.extend(line.spans.iter().cloned()),
            None => spans.push(Span::raw(bl.text.clone())),
        }
        Line::from(spans)
    });
    rows.collect()
}

/// What a blame says below its lines: that there are none, or not all.
pub fn blame_note(model: &BlameModel, theme: &Theme) -> Option<Line<'static>> {
    let note = if model.lines.is_empty() {
        "No blame data."
    } else if model.truncated {
        "… blame truncated (file too large to display in full)"
    } else {
        return None;
    };
    Some(Line::styled(note, theme.diff_meta_style()))
}

/// The fixed-width `short-id author date │ ` gutter span for one blame line.
/// An author's hidden characters are spelt out as their marks before it is cut
/// to fit, so the gutter keeps its width.
fn blame_gutter(bl: &BlameLine, theme: &Theme) -> Span<'static> {
    let author = crate::ui::hidden::title(&bl.author);
    let author = display_pad_right(display_truncate(&author, AUTHOR_W), AUTHOR_W);
    let date = display_pad_right(display_truncate(&bl.date, DATE_W), DATE_W);
    Span::styled(
        format!("{:<7} {author} {date} │ ", bl.short_id),
        blame_style(theme, &bl.short_id),
    )
}

/// Gutter style for a commit: a palette colour keyed by the id hash, or a dim
/// terminal default in `mono`.
fn blame_style(theme: &Theme, short_id: &str) -> Style {
    if theme.mono {
        Style::default().add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(blame_color(short_id))
    }
}

/// Map a commit short id to a stable palette colour via FNV-1a, so all lines
/// from one commit share a hue.
fn blame_color(short_id: &str) -> Color {
    let mut hash: u32 = 0x811c_9dc5;
    for b in short_id.bytes() {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    BLAME_PALETTE[hash as usize % BLAME_PALETTE.len()]
}

#[cfg(test)]
mod tests {
    use super::render_blame;
    use crate::git::model::{BlameLine, BlameModel};
    use crate::ui::theme::Theme;
    use ratatui::text::Line;

    fn line(short: &str, author: &str, date: &str, no: u32, text: &str) -> BlameLine {
        BlameLine {
            short_id: short.into(),
            author: author.into(),
            date: date.into(),
            lineno: no,
            text: text.into(),
        }
    }

    fn sample() -> BlameModel {
        BlameModel {
            path: "f.rs".into(),
            lines: vec![
                line("abc1234", "Ada", "2026-01-02", 1, "fn main() {"),
                line("abc1234", "Ada", "2026-01-02", 2, "    let x = 1;"),
                line("def5678", "Bob", "2026-03-04", 3, "    let y = 2;"),
                line("abc1234", "Ada", "2026-01-02", 4, "}"),
            ],
            truncated: false,
        }
    }

    fn text(lines: &[Line]) -> String {
        lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn blame_gutter_layout() {
        let out = render_blame(&sample(), &Theme::default());
        assert_eq!(
            text(&out),
            "abc1234 Ada          2026-01-02 │ fn main() {\n\
             abc1234 Ada          2026-01-02 │     let x = 1;\n\
             def5678 Bob          2026-03-04 │     let y = 2;\n\
             abc1234 Ada          2026-01-02 │ }"
        );
    }

    /// A hidden character in an author's name is drawn as its mark, in a
    /// gutter as wide as every other row's (#2684).
    #[test]
    fn a_hidden_character_in_an_author_keeps_the_gutter_in_line() {
        let mut model = sample();
        model.lines[2].author = "Bo\u{200B}b".into();
        let out = render_blame(&model, &Theme::default());
        let gutter = |i: usize| crate::ui::hidden::row_width(&out[i].spans[..1]);
        assert_eq!(gutter(2), gutter(0));
    }

    #[test]
    fn gutter_color_groups_by_commit() {
        let theme = Theme::default();
        let out = render_blame(&sample(), &theme);
        let gutter_fg = |i: usize| out[i].spans[0].style.fg;
        // Lines 0, 1, 3 are Ada's commit → same colour; line 2 is Bob's → differs.
        assert_eq!(gutter_fg(0), gutter_fg(1));
        assert_eq!(gutter_fg(0), gutter_fg(3));
        assert_ne!(gutter_fg(0), gutter_fg(2));
    }

    #[test]
    fn mono_gutter_is_dim_no_color() {
        let theme = Theme::default().toggled(); // mono
        let out = render_blame(&sample(), &theme);
        assert_eq!(out[0].spans[0].style.fg, None);
    }

    #[test]
    fn empty_blame_message() {
        let theme = Theme::default();
        let out = render_blame(
            &BlameModel {
                path: "x".into(),
                lines: Vec::new(),
                truncated: false,
            },
            &theme,
        );
        assert_eq!(text(&out), "No blame data.");
    }

    #[test]
    fn truncated_model_appends_note() {
        let mut model = sample();
        model.truncated = true;
        let out = render_blame(&model, &Theme::default());
        assert_eq!(out.len(), 5, "4 lines + 1 truncation note");
        let last = out.last().unwrap();
        let note: String = last.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(
            note.contains("truncated"),
            "truncation note missing: {note:?}"
        );
    }
}
