//! A diff's files and hunks: the keys that go to them and fold them, and the
//! outline that lists them, as the drawn frame shows it.

use super::clicks::{click, drawn};
use super::outline_panel::{press, settle};
use super::*;
use crate::app::git_view_session::{DiffScope, GitViewKind};
use crate::git::test_support::run_git;
use crate::ui::pager::panel::Spot;
use crossterm::event::{MouseButton, MouseEventKind};
use std::path::Path;

mod check;

const LONG: &str = "deep/down/where/no/one/looks/for/a_file_that_has_a_long_name.txt";

/// Lines of `name`, those in `changed` as version `v` has them.
fn lines(name: &str, count: usize, changed: &[usize], v: usize) -> String {
    let line = |i| {
        if changed.contains(&i) {
            format!("{name} {i} in version {v}\n")
        } else {
            format!("{name} {i}\n")
        }
    };
    (1..=count).map(line).collect()
}

/// Two commits and what isn't committed. The second commit renames `was.txt`,
/// and the diff of the work tree changes `alpha.txt` in three places, removes
/// `gone.txt`, changes a picture and a file with a long name, and adds one.
fn repo(root: &Path) {
    let write = |name: &str, text: &[u8]| {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let commit = |what: &str| {
        run_git(root, &["add", "-A"]);
        run_git(root, &["commit", "-q", "-m", what]);
    };
    let alpha = |v| lines("alpha", 200, &[20, 100, 101, 180], v);
    run_git(root, &["init", "-q", "--initial-branch=main"]);
    write("alpha.txt", alpha(0).as_bytes());
    write("gone.txt", lines("gone", 12, &[], 0).as_bytes());
    write("photo.bin", &[0, 1, 2, 0]);
    write("was.txt", lines("moved", 30, &[4], 0).as_bytes());
    write(LONG, lines("long", 60, &[30], 0).as_bytes());
    commit("one");
    std::fs::remove_file(root.join("was.txt")).unwrap();
    write("now.txt", lines("moved", 30, &[4], 1).as_bytes());
    write("zeta.txt", lines("zeta", 60, &[], 0).as_bytes());
    commit("two");
    write("alpha.txt", alpha(1).as_bytes());
    std::fs::remove_file(root.join("gone.txt")).unwrap();
    write("photo.bin", &[0, 1, 2, 3]);
    write(LONG, lines("long", 60, &[30], 1).as_bytes());
    write("zeta.txt", lines("zeta", 60, &[2, 58], 1).as_bytes());
}

/// An app `size` large with the mouse on, over [`repo`].
fn with_repo(size: (u16, u16), test: impl FnOnce(&mut App, &Path)) {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&root).unwrap();
        repo(&root);
        let mut app = App::test_app(root.clone());
        app.view.term_size = size;
        crate::set_mouse_capture_for_test(true);
        test(&mut app, &root);
        crate::set_mouse_capture_for_test(false);
    });
}

fn open(app: &mut App, kind: GitViewKind) {
    app.open_git_view(kind, "a view".into());
    app.land_git_view().expect("the view opens");
    app.recompute_focus();
    settle(app);
}

fn diff_of(root: &Path, paths: &[&str]) -> GitViewKind {
    GitViewKind::Diff {
        repo_root: root.to_path_buf(),
        paths: paths.iter().map(ToString::to_string).collect(),
        scope: DiffScope::HeadToWorktree,
    }
}

/// The whole diff, open in a window of `size`.
fn with_diff(size: (u16, u16), test: impl FnOnce(&mut App)) {
    with_repo(size, |app, root| {
        open(app, diff_of(root, &[]));
        test(app);
    });
}

const WIDE: (u16, u16) = (160, 24);
/// Too narrow for the outline, not for a file's name.
const NARROW: (u16, u16) = (90, 24);

fn pager(app: &App) -> &PagerView {
    app.view.project().pager.as_ref().expect("a pager is open")
}

/// The pager's rows as drawn: the text, and the outline's part where it shows.
fn rows(app: &mut App) -> Vec<(String, String)> {
    let buf = drawn(app);
    let view = pager(app);
    let area = view.last_content_area.get();
    let cells = |columns: &mut dyn Iterator<Item = u16>, y| -> String {
        let row: String = columns.map(|x| buf[(x, y)].symbol()).collect();
        row.trim_end().to_string()
    };
    let of_the_list = |x: &u16, y| matches!(view.outline_spot(*x, y), Some(Spot::Entry(_)));
    let row = |y| {
        let mut beside = (area.right()..buf.area.width).filter(|x| of_the_list(x, y));
        (
            cells(&mut (area.left()..area.right()), y),
            cells(&mut beside, y),
        )
    };
    area.rows().map(|row| row.y).map(row).collect()
}

fn text(app: &mut App) -> Vec<String> {
    rows(app).into_iter().map(|(text, _)| text).collect()
}

/// The outline's rows, its columns of blanks made one.
fn outline(app: &mut App) -> Vec<String> {
    let entries = rows(app).into_iter().map(|(_, entry)| entry);
    let words = |entry: String| entry.split_whitespace().collect::<Vec<_>>().join(" ");
    entries.map(words).filter(|e| !e.is_empty()).collect()
}

/// The view's lines, whatever wraps.
fn lines_of(app: &App) -> Vec<String> {
    let lines = pager(app).lines.iter();
    lines.map(ToString::to_string).collect()
}

fn top(app: &mut App) -> String {
    text(app).swap_remove(0)
}

/// The rows of the outline that are marked, and whether as its cursor.
fn marked(app: &mut App) -> Vec<(String, bool)> {
    let entries = rows(app).into_iter().map(|(_, entry)| entry);
    let buf = drawn(app);
    let theme = app.view.theme.clone();
    let area = pager(app).last_content_area.get();
    let mut found = Vec::new();
    for (y, entry) in (area.y..).zip(entries) {
        // The column of the edge is the text's right.
        let bg = buf[(area.right() + 2, y)].bg;
        if !entry.is_empty() && (bg == theme.cursor_bg || bg == theme.cursor_bg_dim) {
            let words: Vec<&str> = entry.split_whitespace().collect();
            found.push((words.join(" "), bg == theme.cursor_bg));
        }
    }
    found
}

fn marks(app: &mut App) -> Vec<String> {
    marked(app).into_iter().map(|(entry, _)| entry).collect()
}

/// Where the outline's row `nth` is.
fn entry(app: &mut App, nth: u16) -> (u16, u16) {
    drawn(app);
    let area = pager(app).last_content_area.get();
    (area.right() + 6, area.y + nth)
}

const FILES: [&str; 5] = [
    "modified   alpha.txt",
    "modified   deep/down/where/no/one/looks/for/a_file_that_has_a_long_name.txt",
    "deleted    gone.txt",
    "modified   photo.bin",
    "modified   zeta.txt",
];

/// `]]` and `[[` step through the files whatever each is, with the outline and
/// without it, and in both layouts.
#[test]
fn the_heading_keys_go_from_file_to_file() {
    for size in [WIDE, NARROW] {
        for layout in ["", "|"] {
            with_diff(size, |app| {
                press(app, layout);
                assert_eq!(top(app), FILES[0]);
                for file in &FILES[1..3] {
                    press(app, "]]");
                    assert_eq!(top(app), *file, "{size:?} {layout:?}");
                }
                press(app, "[[");
                assert_eq!(top(app), FILES[1]);
                press(app, "jjj[[");
                assert_eq!(top(app), FILES[1], "first the start of the file read");
                press(app, "[[");
                assert_eq!(top(app), FILES[0]);
                press(app, "[[");
                assert_eq!(pager(app).flash.as_deref(), Some("first file"));
                press(app, "]]]]]]]]]]");
                assert_eq!(pager(app).flash.as_deref(), Some("last file"));
            });
        }
    }
}

/// `]c` and `[c` step through the hunks, from one file into the next.
#[test]
fn a_pair_of_keys_goes_from_hunk_to_hunk() {
    for (size, layout) in [(WIDE, ""), (WIDE, "|"), (NARROW, "")] {
        with_diff(size, |app| {
            press(app, layout);
            let hunks = [
                "@@ -17,7 +17,7 @@",
                "@@ -97,8 +97,8 @@",
                "@@ -177,7 +177,7 @@",
                "@@ -27,7 +27,7 @@",
                "@@ -1,12 +0,0 @@",
            ];
            for hunk in hunks {
                press(app, "]c");
                assert_eq!(top(app), hunk, "{size:?} {layout:?}");
            }
            press(app, "[c[c");
            assert_eq!(top(app), hunks[2]);
            press(app, "jj[c");
            assert_eq!(top(app), hunks[2], "first the start of the hunk read");
            press(app, "g[c");
            assert_eq!(pager(app).flash.as_deref(), Some("first hunk"));
            press(app, "]c]c]c]c]c]c]c]c");
            assert_eq!(pager(app).flash.as_deref(), Some("last hunk"));
        });
    }
}

/// `za` folds the file read to its header, which says what is in it, and
/// opens it again. `zM` and `zR` do all.
#[test]
fn a_file_folds_to_its_header_and_its_counts() {
    for (size, layout) in [(WIDE, ""), (WIDE, "|"), (NARROW, "|")] {
        with_diff(size, |app| {
            press(app, layout);
            let whole = pager(app).lines.clone();
            press(app, "]c]cjjza");
            let folded = top(app);
            assert!(
                folded.starts_with("modified   alpha.txt  +4 -4  ▸ "),
                "{folded}"
            );
            assert!(text(app)[1].starts_with(FILES[1]), "{:?}", text(app));
            press(app, "]]");
            assert!(top(app).starts_with(FILES[1]));
            press(app, "[[za");
            assert_eq!(pager(app).lines, whole, "it is as it was");
            press(app, "zM");
            let all = lines_of(app);
            assert_eq!(all.len(), FILES.len(), "{all:?}");
            for (row, file) in all.iter().zip(FILES) {
                assert!(row.starts_with(file) && row.contains('▸'), "{all:?}");
            }
            assert!(all[2].contains("gone.txt  +0 -12"), "{all:?}");
            assert_eq!(all[3], "modified   photo.bin  ▸ 1 line");
            press(app, "zR");
            assert_eq!(pager(app).lines, whole);
        });
    }
}

/// A fold holds in another layout and in another width, and the colours that
/// land while a file is folded are there when it opens.
#[test]
fn a_fold_holds_while_the_view_is_laid_out_anew() {
    with_repo(WIDE, |app, root| {
        open(app, diff_of(root, &[]));
        let whole = pager(app).lines.clone();
        press(app, "q");
        app.open_git_view(diff_of(root, &[]), "a view".into());
        app.land_git_view().expect("the view opens");
        app.recompute_focus();
        for c in "zM".chars() {
            app.handle_key(key(c)).unwrap();
        }
        settle(app);
        // How many rows a file has is the layout's.
        let headers = |app: &App| -> Vec<String> {
            let headers = lines_of(app).into_iter();
            let part = |row: String| row.split_once('▸').map(|(header, _)| header.to_string());
            headers
                .map(|row| part(row).expect("it is folded"))
                .collect()
        };
        let folded = headers(app);
        assert_eq!(folded.len(), FILES.len(), "premise");
        for keys in ["|", "O", "|", "O"] {
            press(app, keys);
            assert_eq!(headers(app), folded, "after {keys:?}");
        }
        press(app, "zR");
        assert_eq!(pager(app).lines, whole);
    });
}

/// `|` and a new width leave the reader at the hunk they read.
#[test]
fn another_layout_keeps_the_hunk_that_is_read() {
    with_diff(WIDE, |app| {
        press(app, "]c]c]c]c");
        let hunk = top(app);
        assert_eq!(hunk, "@@ -27,7 +27,7 @@", "premise");
        for keys in ["|", "|", "O", "O", ">>", "f", "f"] {
            press(app, keys);
            assert_eq!(top(app), hunk, "after {keys:?}");
        }
        app.handle_resize(90, 24);
        settle(app);
        assert_eq!(top(app), hunk, "in a narrower window");
    });
}

/// So does going there and back, from any row of a hunk.
#[test]
fn a_row_of_a_hunk_is_there_after_two_other_layouts() {
    with_diff(WIDE, |app| {
        for down in 1..8 {
            press(app, "g]c]c");
            press(app, &"j".repeat(down));
            press(app, "||");
            let once = top(app);
            press(app, "||||||");
            assert_eq!(top(app), once, "from {down} rows down");
        }
    });
}

/// A diff from the history is as it was when it was closed, since nothing lays
/// it out anew: with the outline it had, and none of its text under one.
#[test]
fn a_diff_from_the_history_keeps_the_room_it_was_laid_out_for() {
    with_repo(WIDE, |app, root| {
        for (before, shows) in [("", true), ("O", false)] {
            open(app, diff_of(root, &[]));
            press(app, before);
            assert_eq!(pager(app).outline_shows(), shows, "premise");
            open(app, diff_of(root, &["alpha.txt"]));
            press(app, "O[b");
            assert!(pager(app).title.contains("a view"), "premise");
            drawn(app);
            assert_eq!(pager(app).outline_shows(), shows);
            press(app, "O");
            drawn(app);
            assert_eq!(pager(app).outline_shows(), shows);
            assert!(pager(app).flash.is_some(), "it says why");
            let widest = pager(app).lines.iter().map(ratatui::text::Line::width);
            assert!(widest.max().unwrap() <= pager(app).last_body_w.get().into());
            press(app, "q");
            app.view.outline_by_hand = crate::app::pager_handler::OutlineByHand::default();
        }
    });
}

/// The outline lists each file with its status and counts, and its hunks under
/// it. The file read is marked, and so is the hunk.
#[test]
fn a_diff_opens_with_its_files_and_hunks_beside_it() {
    with_diff(WIDE, |app| {
        let shown = outline(app);
        assert_eq!(
            shown[..4],
            ["M alpha.txt +4 -4", "17 +1 -1", "97 +2 -2", "177 +1 -1"]
        );
        assert!(
            shown[4].starts_with("M deep/") && shown[4].contains("..."),
            "{shown:?}"
        );
        assert!(shown[4].contains("name.txt +1 -1"), "{shown:?}");
        assert_eq!(
            shown[5..],
            [
                "27 +1 -1",
                "D gone.txt +0 -12",
                "1 +0 -12",
                "M photo.bin binary",
                "M zeta.txt +2 -2",
                "1 +1 -1",
                "55 +1 -1"
            ]
        );
        assert_eq!(marks(app), ["M alpha.txt +4 -4"]);
        press(app, "]c]cj");
        assert_eq!(marks(app), ["M alpha.txt +4 -4", "97 +2 -2"]);
        press(app, "/gone 5\n");
        assert_eq!(marks(app), ["D gone.txt +0 -12", "1 +0 -12"], "a search");
    });
}

/// At the end of the page the mark is on the last file, which can't get to the
/// top row, and the keys go on from there.
#[test]
fn the_end_of_the_diff_marks_the_last_file() {
    with_diff(WIDE, |app| {
        press(app, "G");
        assert!(!top(app).contains("zeta"), "premise");
        assert_eq!(marks(app), ["M zeta.txt +2 -2", "55 +1 -1"]);
        press(app, "[[");
        assert_eq!(marks(app), ["M zeta.txt +2 -2"]);
        press(app, "[[");
        assert_eq!(marks(app), ["M photo.bin binary"]);
        press(app, "G");
        assert_eq!(marks(app), ["M zeta.txt +2 -2", "55 +1 -1"]);
        press(app, "G[c");
        assert_eq!(marks(app), ["M zeta.txt +2 -2", "1 +1 -1"]);
    });
}

/// A click and `Enter` go to a file and to a hunk, also to one in a folded
/// file, which opens.
#[test]
fn a_click_and_enter_go_to_a_file_and_to_a_hunk() {
    with_diff(WIDE, |app| {
        let at = entry(app, 2);
        click(app, at);
        settle(app);
        assert_eq!(top(app), "@@ -97,8 +97,8 @@");
        let at = entry(app, 4);
        click(app, at);
        settle(app);
        assert_eq!(top(app), FILES[1]);
        press(app, "g\tjj");
        assert_eq!(top(app), "@@ -97,8 +97,8 @@", "the text follows");
        assert_eq!(marked(app).last(), Some(&("97 +2 -2".to_string(), true)));
        press(app, "\n");
        assert_eq!(marked(app).last(), Some(&("97 +2 -2".to_string(), false)));
        press(app, "zM");
        assert_eq!(outline(app).len(), 12, "a folded file keeps its hunks");
        press(app, "\tj");
        assert!(top(app).contains('▸'), "{}", top(app));
        press(app, "\n");
        assert_eq!(top(app), "@@ -17,7 +17,7 @@", "it opens");
        let at = entry(app, 5);
        click(app, at);
        settle(app);
        let shown = text(app);
        assert!(
            shown.iter().any(|row| row == "@@ -27,7 +27,7 @@"),
            "{shown:?}"
        );
        assert_eq!(marks(app).last().map(String::as_str), Some("27 +1 -1"));
    });
}

/// Beside the outline a side-by-side diff is laid out for the room it has, and
/// where the outline goes it has all of it.
#[test]
fn side_by_side_fits_the_room_beside_the_outline() {
    with_diff(WIDE, |app| {
        let widest = |app: &App| {
            let widths = pager(app).lines.iter().map(ratatui::text::Line::width);
            widths.max().unwrap()
        };
        let room = |app: &App| usize::from(pager(app).last_body_w.get());
        let split = |app: &App| pager(app).lines.iter().any(|l| l.to_string().contains('│'));
        let beside = room(app);
        for keys in ["", "<", "O", "O", ">>", "f", "f"] {
            press(app, keys);
            assert!(split(app), "premise: side by side after {keys:?}");
            let (widest, room) = (widest(app), room(app));
            assert!(
                (room - 1..=room).contains(&widest),
                "{widest} in {room} after {keys:?}"
            );
        }
        press(app, "O");
        assert!(room(app) > beside + 30, "all the room without it");
        // From the edge, where the text has the border's room to be wider.
        press(app, "O");
        let (x, y) = entry(app, 1);
        let columns = pager(app).last_content_area.get().right();
        let edge = (columns, y);
        assert!(edge.0 < x, "premise");
        let before = room(app);
        super::clicks::mouse(app, MouseEventKind::Down(MouseButton::Left), edge);
        super::clicks::mouse(
            app,
            MouseEventKind::Drag(MouseButton::Left),
            (edge.0 - 12, y),
        );
        super::clicks::mouse(app, MouseEventKind::Up(MouseButton::Left), (edge.0 - 12, y));
        settle(app);
        assert_eq!(room(app), before - 12);
        assert!(widest(app) <= room(app), "after a drag");
    });
}

/// The outline goes before side by side does: at each width with one, the diff
/// has two columns.
#[test]
fn the_outline_gives_way_before_side_by_side() {
    with_diff((130, 24), |app| {
        let (mut with, mut without) = (0, 0);
        for width in (60..=130).rev().step_by(5) {
            app.handle_resize(width, 24);
            settle(app);
            let split = pager(app).lines.iter().any(|l| l.to_string().contains('│'));
            assert!(split, "two columns at {width}");
            if pager(app).outline_shows() {
                assert_eq!(without, 0, "it comes back at {width}");
                with += 1;
            } else {
                without += 1;
            }
        }
        assert!(with > 0 && without > 0, "{with} {without}");
    });
}

/// One file with one hunk has no outline, and its keys work.
#[test]
fn a_diff_of_one_hunk_shows_no_outline() {
    with_repo(WIDE, |app, root| {
        open(app, diff_of(root, &[LONG]));
        assert!(!pager(app).outline_shows());
        press(app, "O");
        let flash = pager(app).flash.clone().unwrap_or_default();
        assert!(flash.contains("nothing to jump between"), "{flash}");
        press(app, "za");
        assert!(top(app).contains("+1 -1  ▸"), "{}", top(app));
        press(app, "za");
        assert_eq!(top(app), FILES[1]);
        press(app, "q");
        open(app, diff_of(root, &["alpha.txt"]));
        assert_eq!(outline(app).len(), 4, "a file with three has one");
        press(app, "q");
        open(app, diff_of(root, &["photo.bin"]));
        assert!(!pager(app).outline_shows(), "a picture has none");
    });
}

/// A commit has all of it below its message, which belongs to no file.
#[test]
fn a_commit_lists_its_files_too() {
    with_repo(WIDE, |app, root| {
        let kind = GitViewKind::Show {
            repo_root: root.to_path_buf(),
            rev: "HEAD".into(),
        };
        open(app, kind);
        let shown = outline(app);
        assert_eq!(
            shown,
            [
                "R now.txt +1 -1",
                "1 +1 -1",
                "A zeta.txt +60 -0",
                "1 +60 -0"
            ]
        );
        assert!(top(app).starts_with("commit "), "premise");
        assert_eq!(marks(app), Vec::<String>::new());
        press(app, "za");
        assert!(top(app).starts_with("commit "), "the message stays");
        let folded = text(app).into_iter().find(|row| row.contains('▸'));
        assert!(
            folded
                .unwrap()
                .starts_with("renamed    was.txt → now.txt (")
        );
        press(app, "za");
        assert!(!text(app).iter().any(|row| row.contains('▸')));
        press(app, "]]");
        assert!(top(app).starts_with("renamed    was.txt → now.txt ("));
        assert_eq!(marks(app), ["R now.txt +1 -1"]);
        press(app, "]c]c");
        assert_eq!(marks(app), ["A zeta.txt +60 -0", "1 +60 -0"]);
    });
}

/// `y` copies the whole diff, folded or not, and `Y` what shows.
#[test]
fn a_copy_has_what_is_folded() {
    let copied = |effects: Vec<Effect>| {
        let text = effects.into_iter().find_map(|effect| match effect {
            Effect::CopyToPagerClipboard { text, .. } => Some(text),
            _ => None,
        });
        text.expect("a copy")
    };
    with_diff(WIDE, |app| {
        let whole = copied(press(app, "y"));
        press(app, "]]zazaza");
        assert_eq!(copied(press(app, "y")), whole);
        let shown = copied(press(app, "Y"));
        assert!(shown.contains('▸') && !shown.contains("long 30"));
        assert!(whole.contains("long 30"), "premise");
    });
}

/// A search while a file is folded finds what shows, and has its other hits
/// again once that opens.
#[test]
fn a_search_goes_by_what_is_folded() {
    with_diff(WIDE, |app| {
        press(app, "/gone 5\n");
        assert_eq!(marks(app)[0], "D gone.txt +0 -12");
        press(app, "za");
        press(app, "n");
        assert!(top(app).contains('▸'));
        press(app, "zR");
        press(app, "gn");
        assert!(text(app).iter().any(|row| row.contains("gone 5")));
    });
}

/// Another agent's view of a blame has none of it.
#[test]
fn a_blame_has_no_files_to_go_to() {
    with_repo(WIDE, |app, root| {
        let kind = GitViewKind::Blame {
            repo_root: root.to_path_buf(),
            path: "alpha.txt".into(),
        };
        open(app, kind);
        for keys in ["]]", "]c", "za", "O"] {
            press(app, keys);
            assert!(pager(app).flash.is_some(), "{keys} says why not");
        }
        assert!(!pager(app).outline_shows());
    });
}
