//! What `examples/perf_probe.rs` times: the hot paths of the 3.1 performance
//! plan (`docs/drafts/PERFORMANCE_3_1_PLAN.md`), one [`Scenario`] each.
//!
//! A facade like [`crate::fuzz`]: the crate's modules are private, so each
//! scenario hands back a closure and no internal type leaks out. Nothing here
//! reads a clock or judges a time; the example does, and only prints it.
//! `app::run::perf` has the scenarios that need an `App`.

use std::path::Path;

use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::text::Line;
use ratatui::widgets::Widget as _;
use ratatui::{Terminal, style::Style};

use crate::pane::engine::{Engine as _, TerminalScreen as _};
use crate::pane::{PaneEngine, PaneWidget};
use crate::ui::color_depth::ColorDepth;
use crate::ui::pager::PagerView;
use crate::ui::theme::Theme;

mod transcripts;

/// The screen every frame scenario draws on.
pub const COLS: u16 = 200;
/// See [`COLS`].
pub const ROWS: u16 = 60;

/// One timed path.
pub struct Scenario {
    pub name: &'static str,
    /// How often to run it: fewer for one that takes milliseconds.
    pub iters: usize,
    /// The files its directory holds, name and text: the example writes them,
    /// so that nothing in spyc does.
    pub files: fn() -> Vec<(String, String)>,
    /// Builds its fixture, given a directory of its own with `files` in it,
    /// and hands back the step to time.
    pub build: fn(&Path) -> Box<dyn FnMut()>,
}

/// Every scenario, in the plan's order, then the ones that need an `App`.
pub fn scenarios() -> Vec<Scenario> {
    let mut all = vec![
        scenario("vt_extract_1row_200x60", 500, |_| vt_extract(false)),
        scenario("vt_extract_full_200x60", 500, |_| vt_extract(true)),
        scenario("pane_widget_200x60", 500, |_| pane_widget()),
        scenario("emoji_pin_ascii_200x60", 1_000, |_| emoji_pin()),
        scenario("downgrade_ansi256_200x60", 500, |_| downgrade_frame()),
        scenario("pager_scroll_1mb_line", 20, |_| pager_scroll()),
        scenario("pager_render_200x60", 300, |_| pager_render()),
        scenario("pager_search_10k_lines", 200, |_| pager_search()),
        scenario("syntax_minified_js_30kb", 20, |_| syntax_minified()),
        scenario("diff_intraline_overlay_1k_ranges", 20, |_| diff_overlay()),
        scenario("markdown_outline_10k_lines_500h", 50, |_| {
            markdown_outline()
        }),
    ];
    all.extend(transcripts::scenarios());
    all.extend(crate::app::App::perf_scenarios());
    all
}

pub(crate) const fn scenario(
    name: &'static str,
    iters: usize,
    build: fn(&Path) -> Box<dyn FnMut()>,
) -> Scenario {
    Scenario {
        name,
        iters,
        files: Vec::new,
        build,
    }
}

const FRAME: Rect = Rect::new(0, 0, COLS, ROWS);

/// An engine showing a full screen of coloured text.
fn filled_engine() -> PaneEngine {
    let mut engine = <PaneEngine as crate::pane::engine::Engine>::new(ROWS, COLS, 1_000);
    for row in 0..ROWS {
        engine.process(coloured_row(row, 0).as_bytes());
    }
    engine
}

/// Row `row` rewritten in place, its text varied by `turn`.
fn coloured_row(row: u16, turn: usize) -> String {
    let text = format!("row {row:02} turn {turn:06} the quick brown fox jumps over the lazy dog ");
    let text: String = text.chars().cycle().take(usize::from(COLS) - 1).collect();
    format!("\x1b[{};1H\x1b[38;2;120;200;255m{text}\x1b[0m", row + 1)
}

/// Output lands, on one row or on all, and the screen is read again.
fn vt_extract(full: bool) -> Box<dyn FnMut()> {
    let mut engine = filled_engine();
    let mut turn = 0;
    Box::new(move || {
        turn += 1;
        for row in 0..if full { ROWS } else { 1 } {
            engine.process(coloured_row(row, turn).as_bytes());
        }
        std::hint::black_box(engine.screen().cell_style(0, 0));
    })
}

fn pane_widget() -> Box<dyn FnMut()> {
    let engine = filled_engine();
    let mut buf = Buffer::empty(FRAME);
    Box::new(move || {
        PaneWidget {
            screen: engine.screen(),
            focused: true,
            dimmed: false,
            selection: None,
        }
        .render(FRAME, &mut buf);
    })
}

/// A frame's buffer full of coloured ASCII.
fn filled_buffer() -> Buffer {
    let mut buf = Buffer::empty(FRAME);
    for y in 0..ROWS {
        for x in 0..COLS {
            buf[(x, y)]
                .set_char('a')
                .set_fg(Color::Rgb((x % 256) as u8, y as u8, 128));
        }
    }
    buf
}

fn emoji_pin() -> Box<dyn FnMut()> {
    let mut buf = filled_buffer();
    Box::new(move || crate::ui::emoji_diff::pin_emoji_widths(&mut buf))
}

fn downgrade_frame() -> Box<dyn FnMut()> {
    let filled = filled_buffer();
    Box::new(move || {
        let mut buf = filled.clone();
        crate::ui::color_depth::downgrade_buffer(&mut buf, ColorDepth::Ansi256);
        std::hint::black_box(&buf);
    })
}

fn pager_scroll() -> Box<dyn FnMut()> {
    let lines = vec![Line::from("header"), Line::from("x".repeat(1_000_000))];
    let mut view = PagerView::new_styled("minified.js", lines);
    let mut terminal = test_terminal();
    let theme = Theme::default();
    let mut down = true;
    Box::new(move || {
        view.scroll_by(if down { 1 } else { -1 }, ROWS - 2);
        down = !down;
        draw_pager(&mut terminal, &view, &theme);
    })
}

/// A search committed over a file of ASCII lines, few of which have it.
fn pager_search() -> Box<dyn FnMut()> {
    let lines = (0..10_000)
        .map(|i| {
            Line::from(format!(
                "{i:05} fn Example(argument: usize) -> Result<String>"
            ))
        })
        .collect();
    let mut view = PagerView::new_styled("example.rs", lines);
    Box::new(move || {
        view.begin_search();
        for c in "0042 fn example".chars() {
            view.search_push_char(c);
        }
        assert!(view.commit_search(ROWS - 2), "the text is there");
    })
}

fn pager_render() -> Box<dyn FnMut()> {
    let lines = (0..10_000)
        .map(|i| {
            Line::styled(
                format!("{i:05} fn example(argument: usize) -> Result<Vec<String>>"),
                Style::default().fg(Color::Rgb(120, 200, 255)),
            )
        })
        .collect();
    let mut view = PagerView::new_styled("example.rs", lines);
    let mut terminal = test_terminal();
    let theme = Theme::default();
    Box::new(move || {
        view.scroll_by(1, ROWS - 2);
        draw_pager(&mut terminal, &view, &theme);
    })
}

pub(crate) fn test_terminal() -> Terminal<TestBackend> {
    Terminal::new(TestBackend::new(COLS, ROWS)).expect("a test backend never fails")
}

fn draw_pager(terminal: &mut Terminal<TestBackend>, view: &PagerView, theme: &Theme) {
    terminal
        .draw(|frame| crate::ui::pager::render(frame, frame.area(), view, theme))
        .expect("a test backend never fails");
}

fn syntax_minified() -> Box<dyn FnMut()> {
    let source = format!("const a = {{{}}};\n", "\"k\":1,".repeat(5_000));
    Box::new(move || {
        std::hint::black_box(crate::ui::syntax::highlight_to_lines(
            "bundle.min.js",
            &source,
        ));
    })
}

/// One changed line whose every other token differs (1,000 changed ranges
/// under `Intraline::Char`, within its 4,096-grapheme cap).
fn diff_overlay() -> Box<dyn FnMut()> {
    use crate::git::model::{
        DiffKind, DiffLine, DiffModel, FileDiff, FileStatus, Hunk, LineOrigin,
    };
    use crate::ui::diff_render::{
        DiffHighlight, DiffLayout, DiffOpts, highlight_file, render_diff_highlighted,
    };

    let line = |origin, changed: &str| DiffLine {
        origin,
        text: format!("a {changed} ").repeat(1_000),
        no_newline: false,
    };
    let model = DiffModel {
        files: vec![FileDiff {
            old_path: Some("a.txt".into()),
            new_path: Some("a.txt".into()),
            status: FileStatus::Modified,
            kind: DiffKind::Text(vec![Hunk {
                old_start: 1,
                old_lines: 1,
                new_start: 1,
                new_lines: 1,
                lines: vec![line(LineOrigin::Remove, "o"), line(LineOrigin::Add, "n")],
            }]),
            lang_hint: String::new(),
        }],
        truncated: false,
    };
    let highlight = DiffHighlight::from_files(model.files.iter().map(highlight_file).collect());
    let theme = Theme::default();
    Box::new(move || {
        std::hint::black_box(render_diff_highlighted(
            &model,
            &highlight,
            &theme,
            DiffLayout::Unified,
            usize::from(COLS),
            DiffOpts {
                tab_width: 4,
                intraline: crate::config::Intraline::Char,
            },
        ));
    })
}

fn markdown_outline() -> Box<dyn FnMut()> {
    use crate::ui::markdown::{Heading, outline};

    let lines: Vec<Line<'static>> = (0..10_000)
        .map(|i| Line::from(format!("line {i}")))
        .collect();
    let headings: Vec<Heading> = (0..500)
        .map(|i| Heading {
            level: 2,
            line: i * 20,
            text: format!("heading {i}"),
        })
        .collect();
    let folded = (0..500).step_by(2).collect();
    Box::new(move || {
        std::hint::black_box(outline::apply(&lines, &headings, &folded, Style::default()));
    })
}
