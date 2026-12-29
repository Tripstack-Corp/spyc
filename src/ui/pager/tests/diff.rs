//! A diff's files and hunks in the pager: the outline as drawn, folds against a
//! page that is folded the slow way, and what a key costs in a large one.

use std::collections::BTreeSet;
use std::sync::Arc;

use super::*;
use crate::git::model::{DiffKind, DiffLine, DiffModel, FileDiff, FileStatus, Hunk, LineOrigin};
use crate::ui::diff_outline::{Entries, Map};
use crate::ui::diff_render::pieces::{Look as Layout, lay_out_file};
use crate::ui::diff_render::{DiffLayout, DiffOpts, lay_out_diff};
use crate::ui::markdown::outline::looked_at;
use crate::ui::pager::diff::{Laid, Stop};
use crate::ui::pager::panel::Look;

fn hunk(start: u32, lines: usize) -> Hunk {
    let line = |i: usize| DiffLine {
        origin: match i % 7 {
            3 => LineOrigin::Remove,
            4 | 5 => LineOrigin::Add,
            _ => LineOrigin::Context,
        },
        text: format!("the text of line {i} of the hunk at {start}"),
        no_newline: false,
    };
    let count = |other: usize| (0..lines).filter(|i| i % 7 != other).count();
    Hunk {
        old_start: start,
        old_lines: u32::try_from(count(4)).unwrap(),
        new_start: start,
        new_lines: u32::try_from(count(3)).unwrap(),
        lines: (0..lines).map(line).collect(),
    }
}

fn file(path: &str, status: FileStatus, kind: DiffKind) -> FileDiff {
    FileDiff {
        old_path: Some(path.into()),
        new_path: Some(path.into()),
        status,
        lang_hint: String::new(),
        kind,
    }
}

fn some_files() -> DiffModel {
    let text = |hunks: &[(u32, usize)]| {
        DiffKind::Text(hunks.iter().map(|(at, lines)| hunk(*at, *lines)).collect())
    };
    let moved = FileStatus::Renamed { similarity: 100 };
    let long = "crates/a-crate/src/one/directory/and/another/the_module.rs";
    DiffModel {
        files: vec![
            file("README.md", FileStatus::Modified, text(&[(1, 6), (40, 3)])),
            file("docs/a \u{202e}name.md", moved, text(&[])),
            file(
                long,
                FileStatus::Modified,
                text(&[(10, 8), (120, 9), (1300, 2)]),
            ),
            file("logo.png", FileStatus::Modified, DiffKind::Binary),
            file("src/new.rs", FileStatus::Added, text(&[(1, 12)])),
        ],
        truncated: true,
    }
}

/// `model` laid out in `layout`, `head` rows above it.
struct Page {
    entries: Arc<Entries>,
    map: Map,
    rows: Vec<Line<'static>>,
}

fn page_of(model: &DiffModel, layout: DiffLayout, width: usize, head: usize) -> Page {
    let look = Layout {
        theme: Theme::default(),
        layout,
        width,
        opts: DiffOpts::default(),
    };
    let mut rows = vec![Line::from("commit 1234"); head];
    let plans = lay_out_diff(model, &look.theme, &mut rows, |_, file, out| {
        lay_out_file(file, None, &look, || false, out)
    });
    Page {
        entries: Arc::new(Entries::of(model)),
        map: Map::of(plans.unwrap().iter()),
        rows,
    }
}

impl Page {
    fn show(&self, view: &mut PagerView, wrap: bool) {
        let laid = Laid {
            entries: Arc::clone(&self.entries),
            map: self.map.clone(),
            marker: Style::default(),
        };
        let _ = view.show_rows(Some(laid), self.rows.clone().into(), wrap);
    }
}

/// `some_files` in a pager `width` columns wide, its outline open.
fn view(width: u16) -> PagerView {
    let look = Look {
        open: true,
        ..Look::default()
    };
    let mut view = PagerView::new_plain("git diff HEAD", Vec::new());
    view.mount = Mount::TopPane;
    view.show_line_numbers = false;
    view.outline.look = look;
    let text = width - 2 - look.width(width - 2).unwrap_or(0);
    page_of(&some_files(), DiffLayout::SideBySide, text.into(), 0).show(&mut view, false);
    view
}

/// The screen, and under it the rows whose outline is marked.
fn picture(view: &PagerView, (width, height): (u16, u16)) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let theme = Theme::default();
    terminal
        .draw(|f| super::super::render(f, f.area(), view, &theme))
        .unwrap();
    let buf = terminal.backend().buffer();
    let (mut out, mut marks) = (String::new(), String::new());
    for y in 0..height {
        let row: String = (0..width).map(|x| buf[(x, y)].symbol()).collect();
        out = out + row.trim_end() + "\n";
        for (bg, name) in [(theme.cursor_bg, "cursor"), (theme.cursor_bg_dim, "read")] {
            if buf[(width - 4, y)].bg == bg {
                marks = marks + name + ": row " + &y.to_string() + "\n";
            }
        }
    }
    out + &marks
}

#[test]
fn a_diffs_files_beside_it_in_a_wide_pager() {
    let mut view = view(200);
    picture(&view, (200, 24));
    assert!(view.go_in_diff(Stop::Hunk, true));
    assert!(view.go_in_diff(Stop::Hunk, true));
    insta::assert_snapshot!(picture(&view, (200, 24)));
}

#[test]
fn a_diffs_files_beside_it_in_a_pager_of_100_columns() {
    let mut view = view(100);
    picture(&view, (100, 20));
    view.give_outline_the_keys(true);
    view.move_in_outline(4);
    assert!(view.toggle_file(18));
    view.move_in_outline(1);
    insta::assert_snapshot!(picture(&view, (100, 20)));
}

#[test]
fn a_diff_in_a_pager_of_80_columns_has_the_text_alone() {
    insta::assert_snapshot!(picture(&view(80), (80, 14)));
}

/// A small generator, so that a run is told by its seed.
struct Dice(u64);

impl Dice {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % below as u64).unwrap()
    }
}

/// Folds, colours that land and new layouts in any order: the rows are always
/// the page's less those below a folded file's header, every row names its line
/// and none is lost or doubled.
#[test]
fn a_folded_page_is_the_page_less_what_is_folded() {
    let model = some_files();
    let files = model.files.len();
    let pages = [
        page_of(&model, DiffLayout::Unified, 0, 5),
        page_of(&model, DiffLayout::SideBySide, 60, 5),
        page_of(&model, DiffLayout::SideBySide, 150, 5),
    ];
    // `Entries` are one view's, whatever its layout.
    let entries = Arc::clone(&pages[0].entries);
    let mut folds_seen = 0;
    for seed in 1..=60u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut view = PagerView::new_plain("a diff", Vec::new());
        view.last_viewport_h.set(10);
        let mut folded = BTreeSet::new();
        let mut layout = 0;
        let show = |view: &mut PagerView, layout: usize| {
            let page = &pages[layout];
            let laid = Laid {
                entries: Arc::clone(&entries),
                map: page.map.clone(),
                marker: Style::default(),
            };
            let _ = view.show_rows(Some(laid), page.rows.clone().into(), false);
            page.rows.clone()
        };
        let mut whole = show(&mut view, layout);
        for step in 0..40 {
            let bounds = |file: usize| {
                let start = |file| pages[layout].map.row(entries.entry_of(file));
                start(file)..start(file + 1)
            };
            match dice.next(7) {
                0 | 1 => {
                    view.scroll = dice.next(view.lines.len());
                    view.clamp_scroll_auto();
                    // Its top row is what is read, not where it last went.
                    view.now_reading(None);
                    let line = view.line_on_top();
                    let read = (0..files).find(|file| bounds(*file).contains(&line));
                    if view.toggle_file(10)
                        && let Some(read) = read
                    {
                        if !folded.remove(&read) {
                            folded.insert(read);
                        }
                        let row = view.row_showing(bounds(read).start);
                        assert!(view.scroll <= row, "its header is in view");
                    } else if read.is_none() {
                        // The commit's message: whichever that was, it is known
                        // by its row.
                        folded = (0..files)
                            .filter(|file| {
                                let row = view.row_showing(bounds(*file).start);
                                view.lines[row].to_string().contains('\u{25b8}')
                            })
                            .collect();
                    }
                }
                2 => {
                    let fold = dice.next(2) == 0;
                    view.fold_all_files(fold);
                    folded = if fold {
                        (0..files).collect()
                    } else {
                        BTreeSet::new()
                    };
                }
                3 => {
                    // A piece of a file in its colours: other text here, to be told.
                    let file = dice.next(files);
                    let body = bounds(file).start + 1..bounds(file).end;
                    if body.len() > 1 {
                        let from = body.start + dice.next(body.len() - 1);
                        let to = from + 1 + dice.next(body.end - from - 1);
                        let rows: Vec<Line<'static>> = (from..to)
                            .map(|i| Line::from(format!("coloured {i} {seed} {step}")))
                            .collect();
                        for (i, row) in rows.iter().enumerate() {
                            whole[from + i] = row.clone();
                        }
                        view.put_diff_rows(from, rows);
                    }
                }
                4 => {
                    layout = dice.next(pages.len());
                    whole = show(&mut view, layout);
                }
                stop => {
                    let stop = if stop == 5 { Stop::File } else { Stop::Hunk };
                    view.go_in_diff(stop, dice.next(3) > 0);
                }
            }
            let bounds = |file: usize| {
                let start = |file| pages[layout].map.row(entries.entry_of(file));
                start(file)..start(file + 1)
            };
            let hidden = |line: &usize| {
                let mut below = folded.iter().map(|file| bounds(*file));
                below.any(|lines| lines.contains(line) && *line != lines.start)
            };
            let kept: Vec<usize> = (0..whole.len()).filter(|line| !hidden(line)).collect();
            let why = format!("seed {seed}, step {step}, {folded:?} folded");
            assert_eq!(view.lines.len(), kept.len(), "{why}");
            for (row, line) in kept.iter().enumerate() {
                let (shown, is) = (view.lines[row].to_string(), whole[*line].to_string());
                let header = folded.iter().any(|file| bounds(*file).start == *line);
                assert!(
                    shown == is || (header && shown.starts_with(&is)),
                    "{why}: {shown}"
                );
                assert_eq!(header, shown.contains('\u{25b8}'), "{why}");
                assert_eq!(view.unfolded_index(row), *line, "{why}");
                assert_eq!(view.row_showing(*line), row, "{why}");
            }
            for line in (0..whole.len()).filter(hidden) {
                let row = view.row_showing(line);
                assert!(view.lines[row].to_string().contains('\u{25b8}'), "{why}");
            }
            let copied = view.source_text();
            let page: Vec<String> = whole.iter().map(plain_text).collect();
            assert_eq!(copied, page.join("\n"), "{why}: a copy has it all");
            assert!(view.scroll <= view.scroll_max(10), "{why}");
            folds_seen += usize::from(!folded.is_empty());
        }
    }
    assert!(folds_seen > 500, "{folds_seen} steps with a fold");
}

/// A diff of many files: a page a scan would be slow on.
fn large() -> PagerView {
    let kind = || DiffKind::Text((0..4).map(|h| hunk(1 + h * 50, 10)).collect());
    let one = |i| file(&format!("src/file_{i}.rs"), FileStatus::Modified, kind());
    let model = DiffModel {
        files: (0..2_000).map(one).collect(),
        truncated: false,
    };
    let mut view = view(120);
    view.diff = None;
    page_of(&model, DiffLayout::SideBySide, 80, 9).show(&mut view, false);
    view
}

/// A jump looks a place up, wherever it starts and whatever is folded.
#[test]
fn a_jump_looks_at_a_few_entries() {
    let mut view = large();
    picture(&view, (120, 40));
    for folded in [false, true] {
        view.fold_all_files(folded);
        assert!(view.toggle_file(38));
        let lines = view.lines.len();
        for from in [12, lines / 2, lines - 200] {
            for stop in [Stop::File, Stop::Hunk] {
                for forward in [true, false] {
                    view.scroll = from;
                    let looked = looked_at::during(|| {
                        view.go_in_diff(stop, forward);
                    });
                    assert!(
                        (1..=200).contains(&looked),
                        "{looked} for {stop:?} at {from}"
                    );
                }
            }
        }
    }
}

/// The list is laid out once for a width. A frame that only scrolls looks at
/// the rows it draws, and what a new layout of the diff brings has the same.
#[test]
fn a_frame_that_only_scrolls_lays_out_no_list() {
    let mut view = large();
    let first = looked_at::during(|| {
        picture(&view, (120, 40));
    });
    assert!(first > 10_000, "premise: {first} for the list");
    view.scroll_by(3, 38);
    let next = looked_at::during(|| {
        picture(&view, (120, 40));
    });
    assert!((1..=300).contains(&next), "{next} for a frame");
}
