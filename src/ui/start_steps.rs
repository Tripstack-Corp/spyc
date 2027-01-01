//! What a tab shows while it waits for its program (#2874): what its start is
//! for, or the last that start said; its steps, each with its time; a bar of the
//! bytes sent, or one the heat runs along; when the last answer came; and
//! what the keys do.
//!
//! Pure: a [`StartSteps`] and the pane's size → its lines. `app::start_steps`
//! makes it, a frame at a time. Where the pane is small, what the user has to
//! read stays: the text, the step under way and how it goes, then the keys.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::loader::{self, SMALL_W};
use super::theme::Theme;
use super::wrap::word_wrap_ranges;
use super::{display_truncate, display_width};

/// How a step stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Done,
    Runs,
    Failed,
}

/// One step: what it is, and its time in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub mark: Mark,
    pub text: String,
    pub time: String,
}

/// What the bar shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bar {
    /// So much of what is sent, 0 to 1.
    Sent(f64),
    /// Something is asked, and answers: the heat runs along it.
    Moves,
    /// It is asked, and nothing has answered for some time.
    Still,
    /// Nothing is asked: spyc waits for a time, or for the user.
    None,
}

/// A start as its tab shows it this frame.
#[derive(Debug, Clone, PartialEq)]
pub struct StartSteps {
    /// Frames since it was first shown, while it moves.
    pub frame: u64,
    pub said: String,
    pub steps: Vec<Row>,
    pub bar: Bar,
    /// How it goes: the bytes sent, when the last answer came.
    pub going: String,
    /// What the keys do.
    pub keys: String,
}

/// The least a pane has for the pepper beside the text.
const PEPPER_ROOM: (usize, usize) = (64, 9);
/// The columns between them.
const GAP: usize = 3;

/// The lines for a pane `width` × `height`, never more than it has rows.
pub fn render(
    start: &StartSteps,
    width: usize,
    height: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    if width < PEPPER_ROOM.0 || height < PEPPER_ROOM.1 {
        return text(start, width, height, theme);
    }
    let moves = matches!(start.bar, Bar::Sent(_) | Bar::Moves);
    let mut pepper = loader::small(moves.then_some(start.frame), theme).into_iter();
    let beside = SMALL_W + GAP;
    text(start, width - beside, height, theme)
        .into_iter()
        .map(|line| {
            let mut spans = (pepper.next())
                .map_or_else(|| vec![Span::raw(" ".repeat(SMALL_W))], |line| line.spans);
            spans.push(Span::raw(" ".repeat(GAP)));
            spans.extend(line.spans);
            Line::from(spans)
        })
        .collect()
}

/// How many rows each part has.
struct Shares {
    said: usize,
    steps: usize,
    bar: bool,
    keys: usize,
    /// An empty row after the text and one before the keys.
    gaps: bool,
}

/// What a pane of `height` rows gives each part, which wants so many: the text
/// first, but for a row each to the step under way and how it goes.
fn shares(height: usize, said: usize, steps: usize, bar: bool, keys: usize) -> Shares {
    let kept = usize::from(steps > 0) + 1;
    let said = said.min(height.saturating_sub(kept).max(1));
    let mut left = height.saturating_sub(said + kept);
    let mut take = |wanted: usize| {
        let given = if wanted <= left { wanted } else { 0 };
        left -= given;
        given
    };
    // Their first rows where not all have room: `cut` says that there is more.
    let keys = take(keys.min(height.saturating_sub(said + kept)));
    let bar = take(usize::from(bar)) > 0;
    let gaps = left >= steps.saturating_sub(1) + 2;
    if gaps {
        left -= 2;
    }
    let steps = usize::from(steps > 0) + steps.saturating_sub(1).min(left);
    Shares {
        said,
        steps,
        bar,
        keys,
        gaps,
    }
}

fn text(start: &StartSteps, width: usize, height: usize, theme: &Theme) -> Vec<Line<'static>> {
    let bold = Style::default().fg(theme.file).add_modifier(Modifier::BOLD);
    let plain = Style::default().fg(theme.file);
    let dim = Style::default().fg(theme.status_suffix);
    let (said, keys) = (wrapped(&start.said, width), wrapped(&start.keys, width));
    // The first line says what is wrong, or what the start is for.
    let head = wrapped(start.said.lines().next().unwrap_or_default(), width).len();
    let bar = start.bar != Bar::None && width >= loader::BAR_W;
    let shares = shares(height, said.len(), start.steps.len(), bar, keys.len());
    let mut lines: Vec<Line<'static>> = Vec::with_capacity(height);
    lines.extend(
        cut(said, shares.said, width)
            .into_iter()
            .enumerate()
            .map(|(at, l)| Line::styled(l, if at < head { bold } else { plain })),
    );
    if shares.gaps {
        lines.push(Line::default());
    }
    let first = start.steps.len() - shares.steps.min(start.steps.len());
    lines.extend(start.steps[first..].iter().map(|s| row(s, width, theme)));
    if shares.bar {
        lines.push(match start.bar {
            Bar::Sent(done) => loader::bar(done, theme),
            Bar::Moves => loader::sweep(Some(start.frame), theme),
            Bar::Still | Bar::None => loader::sweep(None, theme),
        });
    }
    if lines.len() < height {
        let going = fitted(&start.going, width);
        lines.push(Line::styled(going, Style::default().fg(theme.file)));
    }
    if shares.gaps {
        lines.push(Line::default());
    }
    lines.extend(
        cut(keys, shares.keys, width)
            .into_iter()
            .map(|l| Line::styled(l, dim)),
    );
    lines.truncate(height);
    lines
}

/// A step's row: its mark, what it is, cut before its time is, and its time.
fn row(step: &Row, width: usize, theme: &Theme) -> Line<'static> {
    let (mark, tint) = match step.mark {
        Mark::Done => ("\u{2713} ", theme.diff_add_fg),
        Mark::Runs => ("\u{25b8} ", theme.prompt_prefix),
        Mark::Failed => ("\u{2717} ", theme.diff_del_fg),
    };
    let style = |tint| {
        if theme.mono {
            Style::default()
        } else {
            Style::default().fg(tint)
        }
    };
    let time = format!("  {}", step.time);
    let marked = display_width(mark) + display_width(&time);
    if width <= marked {
        return Line::styled(fitted(&step.time, width), style(tint));
    }
    let room = width - marked;
    let mut what = Style::default().fg(theme.file);
    if step.mark == Mark::Runs {
        what = what.add_modifier(Modifier::BOLD);
    }
    Line::from(vec![
        Span::styled(mark, style(tint)),
        Span::styled(fitted(&step.text, room), what),
        Span::styled(time, Style::default().fg(theme.status_suffix)),
    ])
}

/// `text` in at most `width` columns, `…` where it is cut: after a whole word, but
/// for a first one that is too long itself.
fn fitted(text: &str, width: usize) -> String {
    if display_width(text) <= width {
        return text.to_string();
    }
    let cut = display_truncate(text, width.saturating_sub(1));
    let ends_a_word = text[cut.len()..].starts_with([' ', '\u{2026}']);
    let words = cut.rfind(' ').filter(|_| !ends_a_word);
    format!("{}\u{2026}", cut[..words.unwrap_or(cut.len())].trim_end())
}

fn wrapped(text: &str, width: usize) -> Vec<String> {
    (text.lines())
        .flat_map(|line| {
            word_wrap_ranges(line, width)
                .into_iter()
                .map(|(from, to)| line[from..to].to_string())
        })
        .collect()
}

/// The first `most` of `lines`, the last of them ended with `…` when more were cut.
fn cut(mut lines: Vec<String>, most: usize, width: usize) -> Vec<String> {
    if lines.len() > most {
        lines.truncate(most);
        if let Some(last) = lines.last_mut() {
            *last = fitted(&format!("{last}\u{2026}"), width);
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(mark: Mark, text: &str, time: &str) -> Row {
        let (text, time) = (text.into(), time.into());
        Row { mark, text, time }
    }

    fn start(steps: usize) -> StartSteps {
        let done = |n| step(Mark::Done, &format!("step {n}"), "0.2 s");
        let mut steps: Vec<Row> = (1..steps).map(done).collect();
        steps.push(step(
            Mark::Runs,
            "sending spyc to it, all of it there is",
            "12 s",
        ));
        StartSteps {
            frame: 7,
            said: "Taking this tab's program back from its jar on shop…".into(),
            steps,
            bar: Bar::Sent(0.5),
            going: "20.1 of 40.3 MB sent \u{b7} last answer 0 s ago".into(),
            keys: "^a x closes the tab.".into(),
        }
    }

    fn drawn(start: &StartSteps, width: usize, height: usize) -> Vec<String> {
        let theme = Theme::default().toggled();
        let lines = render(start, width, height, &theme);
        assert!(lines.len() <= height, "{width}x{height}: {lines:?}");
        for line in &lines {
            assert!(line.width() <= width, "{width}x{height}: {line:?}");
        }
        lines.iter().map(ToString::to_string).collect()
    }

    /// In the smallest pane the step under way, how it goes and the keys are
    /// all there, and the time is never what is cut.
    #[test]
    fn it_fits_a_pane_of_forty_by_eight() {
        let rows = drawn(&start(6), 40, 8);
        let has = |text: &str| rows.iter().any(|row| row.contains(text));
        assert!(
            has("sending spyc") && has("12 s") && has("20.1 of 40.3 MB"),
            "{rows:#?}"
        );
        assert!(has("^a x closes") && has("\u{25b0}\u{25b1}"), "{rows:#?}");
    }

    #[test]
    fn it_never_takes_more_room_than_it_has() {
        for steps in [1, 3, 12] {
            for width in [1, 2, 10, 24, 40, 63, 64, 100, 200] {
                for height in 1..24 {
                    drawn(&start(steps), width, height);
                }
            }
        }
    }

    /// What the user has to do is read whole before anything else has room.
    #[test]
    fn a_long_text_comes_before_the_steps() {
        let mut start = start(6);
        start.said = "ssh would ask you for something there, and spyc never asks for it here: \
                      log in with ssh in a terminal, then press ^a R to try again"
            .into();
        let rows = drawn(&start, 40, 8);
        assert!(
            rows.iter().any(|row| row.contains("to try again")),
            "{rows:#?}"
        );
        assert!(!rows.concat().contains("step 1"), "{rows:#?}");
    }

    /// One that waits with no answer stands still, whatever the frame.
    #[test]
    fn only_a_start_that_is_answered_moves() {
        let theme = Theme::default();
        let at = |bar, frame| {
            render(
                &StartSteps {
                    frame,
                    bar,
                    ..start(2)
                },
                100,
                12,
                &theme,
            )
        };
        assert_ne!(at(Bar::Moves, 3), at(Bar::Moves, 9));
        assert_ne!(at(Bar::Moves, 9), at(Bar::Still, 9));
        assert_eq!(at(Bar::Still, 3), at(Bar::Still, 9));
        assert_eq!(at(Bar::None, 3), at(Bar::None, 9));
    }
}
