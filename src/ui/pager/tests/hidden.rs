//! Hidden characters as the pager draws them (#2487): marked on the screen,
//! and themselves in a copy, a search and the scroll's arithmetic.

use super::*;
use ratatui::layout::Rect;
use ratatui::{Terminal, backend::TestBackend};

/// The rows of `view` drawn `w` by `h`, their ends trimmed.
fn rows(view: &PagerView, w: u16, h: u16) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    let theme = Theme::default();
    terminal
        .draw(|f| super::super::render(f, Rect::new(0, 0, w, h), view, &theme))
        .unwrap();
    let buf = terminal.backend().buffer().clone();
    (0..h)
        .map(|y| {
            let mut row = String::new();
            let mut x = 0;
            while x < w {
                let symbol = buf.cell((x, y)).unwrap().symbol();
                row.push_str(symbol);
                x += u16::try_from(crate::ui::display_width(symbol).max(1)).unwrap();
            }
            row.trim_end().to_owned()
        })
        .collect()
}

fn bare(lines: &[&str]) -> PagerView {
    let lines: Vec<String> = lines.iter().map(|s| (*s).to_owned()).collect();
    let mut view = PagerView::new_plain("f.rs", lines);
    view.full_width = true;
    view.show_line_numbers = false;
    view
}

const TROJAN: &str = "if admin\u{202E} } // done\u{2066}";

#[test]
fn hidden_characters_are_marked_and_a_family_is_not() {
    let family = "family 👨\u{200D}👩\u{200D}👧 end";
    let view = bare(&[TROJAN, "ad\u{200B}min", "one\rtwo\u{1b}[0m", family]);
    let drawn = rows(&view, 60, 6);
    assert_eq!(drawn[0], "if admin<U+202E> } // done<U+2066>");
    assert_eq!(drawn[1], "ad<U+200B>min");
    assert_eq!(drawn[2], "one^Mtwo^[[0m");
    assert_eq!(drawn[3], family);
}

/// A file with Windows line breaks isn't full of marks; `w` shows them.
#[test]
fn a_windows_line_break_is_marked_only_with_w() {
    let mut view = bare(&["one\r", "two\r"]);
    assert_eq!(rows(&view, 30, 3)[..2], ["one", "two"]);
    view.show_whitespace = true;
    assert_eq!(rows(&view, 30, 3)[..2], ["one^M$", "two^M$"]);
}

/// The title marks the file's name as the lines are marked, so a name can't
/// turn the title round.
#[test]
fn the_title_marks_the_files_name() {
    let mut view = PagerView::new_plain("exe.\u{202E}txt.rs", vec!["x".to_owned()]);
    let top = rows(&view, 60, 6).join("\n");
    assert!(top.contains("exe.<U+202E>txt.rs"), "{top}");
    view.flash = Some("yanked".to_owned());
    let top = rows(&view, 60, 6).join("\n");
    assert!(top.contains("exe.<U+202E>txt.rs"), "{top}");
}

/// Every copy gives the text as it is, marks left out.
#[test]
fn a_copy_gives_the_characters_and_not_the_marks() {
    let family = "👨\u{200D}👩\u{200D}👧 a\rb";
    let mut view = bare(&[TROJAN, family]);
    rows(&view, 60, 6);
    assert_eq!(view.save_content(), format!("{TROJAN}\n{family}\n"));
    view.enter_visual();
    view.visual_move(1, 4);
    let (text, ..) = view.visual_yank_text(false).expect("a selection");
    assert_eq!(text, format!("{TROJAN}\n{family}"));
}

/// A drag that ends on a mark takes its character, and one past it the text
/// drawn there: the pointer's column counts the mark's columns.
#[test]
fn a_drag_over_a_mark_takes_what_is_under_it() {
    let view = bare(&["ab\u{202E}cd", "日本x"]);
    rows(&view, 40, 4);
    let at = |col, row| view.hit_test(col, row);
    assert_eq!(at(1, 0), Some((0, 1)));
    for col in 2..10 {
        assert_eq!(at(col, 0), Some((0, 2)), "col {col}");
    }
    assert_eq!(at(10, 0), Some((0, 3)));
    assert_eq!(at(11, 0), Some((0, 4)));
    assert_eq!(at(4, 1), Some((1, 2)), "past two wide characters");
}

/// The rows a marked line wraps to are the rows the scroll counts, so its
/// last line is reached and the pointer finds the row it is on.
#[test]
fn a_marked_line_wraps_as_the_scroll_counts_it() {
    let line = "\u{200B}".repeat(5) + "end";
    let mut view = bare(&[&line, "last"]);
    let drawn = rows(&view, 10, 6);
    // Five marks of 8 columns and `end`: 43 columns in rows of 10.
    assert_eq!(drawn[0], "<U+200B><U");
    assert_eq!(drawn[4], "end");
    assert_eq!(drawn[5], "last");
    assert_eq!(visual_rows(&view.lines[0], 10, 4), 5);
    assert_eq!(view.hit_test(1, 4), Some((0, 6)), "the n of `end`");
    assert_eq!(view.hit_test(0, 5), Some((1, 0)));
    rows(&view, 10, 3);
    view.scroll_to_bottom(3);
    assert!(rows(&view, 10, 3).contains(&"last".to_owned()));
}

/// A mark keeps the colour a selection or a hit gives its row.
#[test]
fn a_mark_is_inside_the_selection_that_covers_it() {
    let mut view = bare(&["a\u{202E}b"]);
    view.enter_visual();
    let mut terminal = Terminal::new(TestBackend::new(20, 2)).unwrap();
    let theme = Theme::default();
    terminal
        .draw(|f| super::super::render(f, Rect::new(0, 0, 20, 2), &view, &theme))
        .unwrap();
    let buf = terminal.backend().buffer();
    assert_eq!(buf.cell((3, 0)).unwrap().symbol(), "+");
    assert_eq!(buf.cell((3, 0)).unwrap().bg, theme.cursor_bg);
    assert!(
        buf.cell((3, 0))
            .unwrap()
            .modifier
            .contains(ratatui::style::Modifier::REVERSED),
        "told from a file that spells a mark out"
    );
}

/// Side by side, a mark is counted in its cell, so the columns stay in line.
/// A Windows line break is shown there only where the two sides differ in it.
#[test]
fn a_side_by_side_diff_stays_in_line_with_marks_in_it() {
    use crate::git::model::{
        DiffKind, DiffLine, DiffModel, FileDiff, FileStatus, Hunk, LineOrigin,
    };
    let line = |origin, text: &str| DiffLine {
        origin,
        text: text.to_owned(),
        no_newline: false,
    };
    let model = |name: &str| DiffModel {
        files: vec![FileDiff {
            old_path: Some(name.into()),
            new_path: Some(name.into()),
            status: FileStatus::Modified,
            lang_hint: String::new(),
            kind: DiffKind::Text(vec![Hunk {
                old_start: 1,
                old_lines: 4,
                new_start: 1,
                new_lines: 4,
                lines: vec![
                    line(LineOrigin::Context, "same\r"),
                    line(LineOrigin::Context, "\u{2066}iso\u{2069}"),
                    line(LineOrigin::Remove, "ends\r"),
                    line(
                        LineOrigin::Remove,
                        "ad\u{200B}min and a line that wraps in its cell",
                    ),
                    line(LineOrigin::Add, "ends"),
                    line(LineOrigin::Add, "\tadmin"),
                ],
            }]),
        }],
        truncated: false,
    };
    let theme = Theme::default();
    for name in ["f.unknown", "f.rs"] {
        let layout = crate::ui::diff_render::DiffLayout::SideBySide;
        let lines = crate::ui::diff_render::render_diff(&model(name), &theme, layout, 60);
        let mut view = bare(&[]);
        view.lines = lines.into();
        let drawn = rows(&view, 60, 12);
        let split: Vec<&String> = drawn.iter().filter(|r| r.contains('│')).collect();
        assert!(split.len() >= 5, "{drawn:#?}");
        for row in &split {
            let left = row.split('│').next().unwrap_or_default();
            assert_eq!(left.chars().count(), 29, "{name}: {drawn:#?}");
        }
        let all = drawn.join("\n");
        assert_eq!(all.matches("<U+2066>iso<U+2069>").count(), 2, "{all}");
        assert!(all.contains("ad<U+200B>min"), "{all}");
        assert!(
            split[0].contains("same ") && !split[0].contains("^M"),
            "{all}"
        );
        assert_eq!(all.matches("^M").count(), 1, "{all}");
        assert!(all.contains("-ends^M"), "{all}");
        let copy = view.save_content();
        assert!(
            copy.contains("ad\u{200B}min") && !copy.contains("<U+"),
            "{copy}"
        );
    }
}

/// A wide character that doesn't fit beside a mark starts the next row, as
/// the scroll counts it, and isn't lost at the edge.
#[test]
fn a_wide_character_after_a_mark_starts_the_next_row() {
    let view = bare(&["a\u{200B}日本"]);
    assert_eq!(rows(&view, 10, 3)[..2], ["a<U+200B>", "日本"]);
    assert_eq!(visual_rows(&view.lines[0], 10, 4), 2);
}

/// A drag that ends on an emoji of several characters copies all of it, and
/// one that ends on a letter leaves out the hidden character after it.
#[test]
fn a_drag_that_ends_on_an_emoji_copies_all_of_it() {
    let heart = "❤\u{FE0F}";
    let family = "👨\u{200D}👩\u{200D}👧";
    let mut view = bare(&[&format!("a{heart}b"), &format!("a{family}b"), "xa\u{200D}b"]);
    rows(&view, 40, 4);
    for (row, want) in [(0, format!("a{heart}")), (1, format!("a{family}"))] {
        let (line, col) = view.hit_test(1, row).expect("on the emoji");
        view.begin_char_selection(line, 0);
        view.extend_char_selection(line, col);
        let (text, ..) = view.visual_yank_text(false).expect("a selection");
        assert_eq!(text, want);
    }
    view.begin_char_selection(2, 0);
    view.extend_char_selection(2, 1);
    let (text, ..) = view.visual_yank_text(false).expect("a selection");
    assert_eq!(text, "xa");
}

/// A flash can name a file, and is marked as the title is, in the title and
/// in the bottom row of a pager with no title.
#[test]
fn a_flash_marks_the_name_in_it() {
    let mut view = bare(&["x"]);
    view.flash = Some("opened a\u{202E}b".to_owned());
    view.full_width = false;
    for mount in [Mount::Overlay, Mount::LowerPane] {
        view.mount = mount;
        let drawn = rows(&view, 60, 6).join("\n");
        assert!(drawn.contains("opened a<U+202E>b"), "{mount:?}: {drawn}");
    }
}

/// In a narrow pager the name of a file that isn't UTF-8 gives way to a flash
/// as it is drawn, its marks counted, so all of it shows.
#[test]
fn a_flash_with_a_mark_in_it_has_its_room_beside_the_title() {
    let name = format!("a-rather-long-name.txt{NOT_UTF8}");
    let mut view = PagerView::new_plain(name, vec!["x".to_owned()]);
    view.not_utf8 = true;
    view.flash = Some("a\u{202E}b saved".to_owned());
    let top = rows(&view, 60, 8).join("\n");
    assert!(top.contains("a<U+202E>b saved"), "{top}");
    assert!(top.contains("not UTF-8"), "{top}");
}

/// Each help names the markers `w` draws, and no other.
#[test]
fn the_helps_name_the_whitespace_markers_drawn() {
    let mut view = bare(&["a\tb  ", "one\r"]);
    view.show_whitespace = true;
    let drawn = rows(&view, 30, 3).concat();
    let theme = Theme::default();
    for help in [
        crate::ui::pager::build_pager_help(&theme),
        crate::ui::pager::build_scrollback_help(&theme),
    ] {
        let lines: Vec<String> = help.lines.iter().map(ToString::to_string).collect();
        let row = lines.iter().find(|l| l.contains("whitespace markers"));
        let row = row.expect("a row on the markers");
        assert!(row.contains("(·, ^M, $, → tab)"), "{row}");
    }
    for marker in ["·", "^M", "$", "→"] {
        assert!(drawn.contains(marker), "{marker} isn't drawn: {drawn}");
    }
}
