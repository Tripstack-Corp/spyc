//! Folds, layouts, widths and the history of a diff in orders a user might
//! press them in, and diffs of odd files.

use super::*;
use crate::app::PagerReturn;
use crate::app::file_ops::PagerDest;
use std::time::Duration;

/// Whatever `y` copies: every row, folded or not.
fn whole_text(app: &mut App) -> String {
    let view = app.view.project_mut().pager.as_mut().unwrap();
    view.source_yank_text(false)
}

fn drag(app: &mut App, from: (u16, u16), to: (u16, u16)) {
    super::super::clicks::mouse(app, MouseEventKind::Down(MouseButton::Left), from);
    super::super::clicks::mouse(app, MouseEventKind::Drag(MouseButton::Left), to);
    super::super::clicks::mouse(app, MouseEventKind::Up(MouseButton::Left), to);
    settle(app);
}

/// The editor gets every row of a diff, and closing it comes back to the row
/// that was read, though files above it are folded.
#[test]
fn the_editor_comes_back_to_the_row_read_below_a_fold() {
    crate::shell::with_editor("true", || {
        with_diff(WIDE, |app| {
            press(app, "za]]");
            assert_eq!(top(app), FILES[1], "premise");
            press(app, "v");
            let back = app.view.project_mut().pending_pager_return.take();
            let Some(PagerReturn::TempFile { path, scroll, .. }) = back else {
                panic!("the editor has a file to go back from");
            };
            let text = std::fs::read_to_string(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            assert_eq!(text.lines().nth(scroll).map(str::trim_end), Some(FILES[1]));
        });
    });
}

/// The edge of the outline of a diff from the history doesn't move: a drag of
/// it says so, as `<` does, and sets no width for the pagers after it.
#[test]
fn a_drag_of_a_kept_diffs_edge_changes_nothing() {
    with_repo(WIDE, |app, root| {
        open(app, diff_of(root, &[]));
        open(app, diff_of(root, &["alpha.txt"]));
        press(app, "[b");
        assert!(pager(app).outline_shows(), "premise");
        let (_, y) = entry(app, 1);
        let edge = pager(app).last_content_area.get().right();
        drag(app, (edge, y), (edge - 12, y));
        assert_eq!(pager(app).last_content_area.get().right(), edge);
        assert_eq!(app.view.outline_by_hand.width, None, "nothing was set");
        let flash = pager(app).flash.clone().unwrap_or_default();
        assert!(flash.contains("from the history"), "{flash:?}");
    });
}

struct Dice(u64);

impl Dice {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % below as u64).unwrap()
    }
}

/// What holds of the view at any moment, whatever has landed.
fn assert_whole(app: &mut App, how: &str) {
    let text = whole_text(app);
    assert!(!text.contains('▸'), "{how}: a copy has a fold's mark");
    let mut rows = text.lines();
    for file in FILES {
        assert!(rows.any(|row| row.trim_end() == file), "{how}: no {file}");
    }
    let view = pager(app);
    assert!(view.scroll < view.lines.len(), "{how}: past the end");
}

/// Keys, resizes and steps through the history in random orders, most of them
/// while a layout or its colours still land: no row is lost, twice or in
/// another file, and once all is open the view is a fresh one's.
#[test]
fn random_folds_and_layouts_lose_no_row() {
    with_repo(WIDE, |app, root| {
        let keys = [
            "|",
            "|",
            "f",
            "O",
            "<",
            ">",
            "za",
            "za",
            "zM",
            "zR",
            "]]",
            "[[",
            "]c",
            "[c",
            "j",
            "k",
            "G",
            "g",
            "\tjj\n",
            "\tG\n",
            "/zeta 5\n",
            "n",
            "[b]b",
            "y",
        ];
        for seed in 1..=60u64 {
            let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            app.view.outline_by_hand = crate::app::pager_handler::OutlineByHand::default();
            app.handle_resize(WIDE.0, WIDE.1);
            app.open_git_view(diff_of(root, &[]), "a view".into());
            app.land_git_view().expect("the view opens");
            app.recompute_focus();
            let mut done = String::new();
            let mut kept = false;
            // Half of them fold before the first colours land, and half of those
            // stop soon, as a new layout has every colour from the start.
            if seed % 2 == 0 {
                done.push_str("zM");
                for c in done.chars() {
                    app.handle_key(key(c)).unwrap();
                }
            }
            let steps = if seed % 4 == 0 { 3 } else { 30 };
            for _ in 0..dice.next(steps) {
                let pick = dice.next(keys.len() + 3);
                if let Some(keys) = keys.get(pick) {
                    done.push_str(keys);
                    kept |= keys.contains("[b") && app.view.project().pager_history.back_len() > 0;
                    for c in keys.chars() {
                        let code = match c {
                            '\n' => KeyCode::Enter,
                            '\t' => KeyCode::Tab,
                            c => KeyCode::Char(c),
                        };
                        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
                            .unwrap();
                        app.recompute_focus();
                    }
                } else {
                    let width = [100, 130, 160, 220][dice.next(4)];
                    done = format!("{done}({width})");
                    app.handle_resize(width, 24);
                }
                drawn(app);
                app.settle_outlines();
                std::thread::sleep(Duration::from_micros(dice.next(1200) as u64));
                app.drain_pager_stream();
                assert_whole(app, &format!("seed {seed}, {done}"));
            }
            settle(app);
            press(app, "zR");
            assert_whole(app, &format!("seed {seed}, {done}, at the end"));
            if !kept {
                assert!(!pager(app).diff_has_other_room(), "seed {seed}, {done}");
                // Laid out twice more, it is as it was.
                let rows = pager(app).lines.clone();
                press(app, "||");
                assert!(pager(app).lines == rows, "seed {seed}, {done}: the rows");
                let split = rows.iter().any(|l| l.to_string().contains('│'));
                let full = pager(app).full_width;
                press(app, "q");
                open(app, diff_of(root, &[]));
                press(app, if full { "f" } else { "" });
                press(app, if split { "" } else { "|" });
                assert!(pager(app).lines == rows, "seed {seed}, {done}: a fresh one");
            }
            press(app, "q");
        }
    });
}

/// What a fold hides moves no other row out from under a search, a selection
/// or a copy.
#[test]
fn a_search_and_a_selection_name_the_rows_that_show() {
    for size in [WIDE, NARROW] {
        with_diff(size, |app| {
            press(app, "za]]za");
            press(app, "/version 1\n");
            let hit = |app: &App| {
                let view = pager(app);
                view.lines[view.current_hit_line().unwrap()].to_string()
            };
            assert!(hit(app).contains("zeta 2 in version 1"), "{}", hit(app));
            press(app, "n");
            assert!(hit(app).contains("zeta 58 in version 1"), "{}", hit(app));
            press(app, "g]]]]");
            let row = top(app);
            let copied = |effects: Vec<Effect>| {
                let text = effects.into_iter().find_map(|effect| match effect {
                    Effect::CopyToPagerClipboard { text, .. } => Some(text),
                    _ => None,
                });
                text.expect("a copy")
            };
            let text = copied(press(app, "VVjy"));
            assert_eq!(row, FILES[2]);
            let named = text.contains("gone.txt") && text.contains("@@ -1,12 +0,0 @@");
            assert!(named, "{size:?}: {text:?}");
            press(app, "g");
            let area = pager(app).last_content_area.get();
            let click = super::super::clicks::mouse;
            let from = (area.x, area.y + 2);
            click(app, MouseEventKind::Down(MouseButton::Left), from);
            let to = (area.x + 20, area.y + 2);
            click(app, MouseEventKind::Drag(MouseButton::Left), to);
            let effects = click(app, MouseEventKind::Up(MouseButton::Left), to);
            let text = copied(effects);
            assert!(text.contains("gone.txt"), "{size:?}: {text:?}");
        });
    }
}

/// From 60 to 220 columns, ten rows high: the text and the outline stay inside
/// the borders, and the diff is laid out for the room it has.
#[test]
fn every_width_keeps_inside_its_borders() {
    with_diff((60, 10), |app| {
        for keys in ["", "|", "f", "|"] {
            press(app, keys);
            let mut shown = 0;
            for width in 60..=220 {
                app.handle_resize(width, 10);
                settle(app);
                let buf = drawn(app);
                let view = pager(app);
                let how = format!("{keys:?} at {width}");
                assert!(!view.diff_has_other_room(), "{how}");
                shown += usize::from(view.outline_shows());
                let area = view.last_content_area.get();
                let end = area.right()
                    + if view.outline_shows() {
                        view.diff_beside
                    } else {
                        0
                    };
                assert!(end <= width, "{how}");
                // Every row has the same thing right of the pager's inside.
                if end < width {
                    let edge = |y| buf[(end, y)].symbol().to_string();
                    let first = edge(area.y);
                    assert!(area.rows().all(|r| edge(r.y) == first), "{how}: {first:?}");
                }
                let split = view.lines.iter().any(|l| l.to_string().contains('│'));
                // A file's header is as long as its name, and is cut off.
                let rows = view
                    .lines
                    .iter()
                    .filter(|l| !FILES.contains(&&*l.to_string()));
                let widest = rows.map(ratatui::text::Line::width).max();
                assert!(
                    !split || widest.unwrap() <= usize::from(view.last_body_w.get()),
                    "{how}: {widest:?} in {}",
                    view.last_body_w.get()
                );
            }
            assert!(shown > 50 && shown < 161, "{keys:?}: {shown}");
        }
    });
}

const ODD: [&str; 6] = [
    "a \"quoted\" name.txt",
    "b\ttab.txt",
    "c 日本語のとても長い名前.txt",
    "d\x1b[31mred.txt",
    "e\u{202e}txt.right_to_left",
    "empty.txt",
];

/// Files with odd names, no hunk, or `\r\n`, below a message that looks like a
/// diff: each file is gone to once, listed once, and draws no control byte.
#[test]
fn odd_files_and_messages_are_gone_to_once() {
    for size in [WIDE, NARROW, (130, 10)] {
        with_repo(size, |app, root| {
            run_git(root, &["add", "-A"]);
            run_git(root, &["commit", "-q", "-m", "three"]);
            std::fs::write(root.join("crlf.txt"), "a\nb\nc\n").unwrap();
            run_git(root, &["add", "-A"]);
            run_git(root, &["commit", "-q", "-m", "four"]);
            for name in &ODD[..5] {
                std::fs::write(root.join(name), "one\r\n@@ -1 +1 @@\n").unwrap();
            }
            std::fs::write(root.join("empty.txt"), "").unwrap();
            std::fs::write(root.join("crlf.txt"), "a\r\nb\r\nc\r\n").unwrap();
            run_git(root, &["add", "-A"]);
            let message = "five\n\ndiff --git a/x b/x\n@@ -1 +1 @@\nmodified   alpha.txt\n-a\n+b";
            run_git(root, &["commit", "-q", "-m", message]);
            let kind = GitViewKind::Show {
                repo_root: root.to_path_buf(),
                rev: "HEAD".into(),
            };
            open(app, kind);
            let headers: Vec<String> = {
                let rows = lines_of(app).into_iter();
                let status =
                    |row: &String| row.starts_with("added ") || row.starts_with("modified ");
                rows.filter(status).collect()
            };
            // The message has one such line, further in or not.
            let files = headers.iter().filter(|h| !h.contains("alpha.txt")).count();
            assert_eq!(files, ODD.len() + 1, "{headers:?}");
            let mut seen = Vec::new();
            for _ in 0..20 {
                press(app, "]]");
                if pager(app).flash.as_deref() == Some("last file") {
                    break;
                }
                let buf = drawn(app);
                let cells = buf.content().iter().map(ratatui::buffer::Cell::symbol);
                assert!(!cells.into_iter().any(|s| s.contains(char::is_control)));
                seen.push(marks(app));
            }
            assert_eq!(seen.len(), files, "{seen:?}");
            press(app, "zM");
            let folded = lines_of(app).iter().filter(|r| r.contains('▸')).count();
            assert_eq!(folded, files);
            press(app, "gza");
            press(app, "zR");
            assert_eq!(lines_of(app).iter().filter(|r| r.contains('▸')).count(), 0);
        });
    }
}

/// The keys of a diff do nothing to a page that isn't one.
#[test]
fn the_hunk_keys_do_nothing_elsewhere() {
    with_repo(WIDE, |app, root| {
        let text = "a,b,c\n".repeat(80);
        for name in ["t.csv", "t.txt", "t.md"] {
            let path = root.join(name);
            std::fs::write(&path, &text).unwrap();
            let dest = PagerDest::Overlay { scroll: None };
            assert!(app.plan_pager_open(&path, None, dest).is_none());
            app.recompute_focus();
            settle(app);
            press(app, "jjj");
            let before = drawn(app);
            for keys in ["]c", "[c"] {
                press(app, keys);
                let flash = pager(app).flash.clone().unwrap_or_default();
                assert!(flash.contains("no hunks"), "{name}: {flash:?}");
                app.view.project_mut().pager.as_mut().unwrap().flash = None;
                assert_eq!(drawn(app), before, "{name} after {keys}");
            }
            press(app, "q");
        }
    });
}
