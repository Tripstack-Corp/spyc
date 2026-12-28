//! A git view shows plain at once and its colours land part by part from a
//! worker: the loop lays out no row, and a part that lands moves nothing.

use super::*;
use crate::app::git_view_session::{DiffScope, GitViewKind};
use crate::git::test_support::run_git;
use crate::ui::diff_render::ROWS_LAID;

use ratatui::style::Color;
use std::path::Path;

const LINES: usize = 900;

fn source(version: usize) -> String {
    (0..LINES)
        .map(|i| match i % 5 {
            0 => format!("/// Reads part {i}.\n"),
            1 => format!("pub fn part_{i}(limit_{version}: usize) -> usize {{\n"),
            2 => {
                "    let words = \"one, two and three words that make a line wrap in its half\";\n"
                    .to_owned()
            }
            3 => format!("    words.len() * {}\n", i * (version + 1)),
            _ => "}\n".to_owned(),
        })
        .collect()
}

/// A repository of two files, committed and then changed.
fn repo(root: &Path) {
    run_git(root, &["init", "-q", "--initial-branch=main"]);
    for version in [0, 1] {
        for name in ["one.rs", "two.rs"] {
            std::fs::write(root.join(name), source(version)).unwrap();
        }
        if version == 0 {
            run_git(root, &["add", "."]);
            run_git(root, &["commit", "-q", "-m", "one"]);
        }
    }
}

fn diff(root: &Path) -> GitViewKind {
    GitViewKind::Diff {
        repo_root: root.to_path_buf(),
        paths: Vec::new(),
        scope: DiffScope::HeadToWorktree,
    }
}

fn blame(root: &Path) -> GitViewKind {
    GitViewKind::Blame {
        repo_root: root.to_path_buf(),
        path: "one.rs".into(),
    }
}

fn with_repo(test: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&root).unwrap();
        repo(&root);
        let mut app = App::test_app(root.clone());
        test(&mut app, &root);
    });
}

fn pager(app: &App) -> &PagerView {
    app.view.project().pager.as_ref().expect("a pager is open")
}

/// What the loop takes in once.
fn step(app: &mut App) -> bool {
    app.drain_pending_git_view() | app.drain_pager_stream()
}

fn wait_until(what: &str, is: impl FnMut() -> bool) {
    crate::patience::until(what, std::time::Duration::from_millis(1), is);
}

/// Open `kind` and take in its first rows, and nothing that lands after them.
fn open(app: &mut App, kind: GitViewKind) {
    app.open_git_view(kind, "a view".into());
    wait_until("the view to land", || app.drain_pending_git_view());
    assert!(app.runtime.project().pager_stream.is_some());
}

/// Take in what lands until nothing more comes.
fn finish(app: &mut App) {
    wait_until("the colours to land", || {
        let cooking = app.runtime.cooking.any();
        !step(app) && !cooking
    });
    // One pass takes in no more than so many rows.
    for _ in 0..20 {
        step(app);
    }
}

fn text(app: &App) -> Vec<String> {
    let line = |l: &ratatui::text::Line<'_>| l.spans.iter().map(|s| s.content.as_ref()).collect();
    pager(app).lines.iter().map(line).collect()
}

/// The colours a row's text is drawn in.
fn colours(app: &App) -> Vec<Vec<Option<Color>>> {
    let line = |l: &ratatui::text::Line<'_>| l.spans.iter().map(|s| s.style.fg).collect();
    pager(app).lines.iter().map(line).collect()
}

#[test]
fn the_loop_lays_out_no_row_of_a_git_view() {
    with_repo(|app, root| {
        for kind in [diff(root), blame(root)] {
            ROWS_LAID.with(|n| n.set(0));
            open(app, kind);
            finish(app);
            assert!(pager(app).lines.len() >= LINES, "premise: a long view");
            for c in ['|', 'f', '|'] {
                app.handle_key(key(c)).unwrap();
                finish(app);
            }
            app.handle_resize(70, 20);
            finish(app);
            assert_eq!(ROWS_LAID.with(std::cell::Cell::get), 0);
        }
    });
}

/// Draw a frame, then tell how many side-by-side rows there are, each found to
/// fill the body the frame drew them in: a wider row wraps, a narrower one
/// leaves its right half short.
fn rows_that_fill_the_body(app: &mut App, at: &str) -> usize {
    super::pane_sizes::frame(app);
    let body = usize::from(pager(app).last_body_w.get());
    let both = (body - 3) / 2 * 2 + 3;
    let rows = text(app);
    let split = rows.iter().filter(|row| row.contains('\u{2502}'));
    let widths: Vec<usize> = split.map(|row| crate::ui::display_width(row)).collect();
    let off = widths.iter().position(|w| *w != both);
    assert_eq!(off, None, "{at}: a body of {body}, rows of {widths:?}");
    widths.len()
}

/// A diff is laid out for the window as it is: opened, resized, opened again
/// after the resize, in a split, over a pane, over the whole window, and once a
/// window of no size at the start has one.
#[test]
fn a_diffs_rows_fill_the_window_there_is() {
    with_repo(|app, root| {
        let laid = |app: &mut App, at: &str| {
            finish(app);
            let rows = rows_that_fill_the_body(app, at);
            assert!(rows > LINES, "{at}: {rows} rows side by side");
        };
        app.view.term_size = (0, 0);
        open(app, diff(root));
        finish(app);
        app.handle_resize(120, 30);
        laid(app, "a window that had no size");
        app.handle_resize(171, 40);
        laid(app, "resized");
        app.handle_key(key('q')).unwrap();
        open(app, diff(root));
        laid(app, "opened after a resize");
        app.handle_key(key('f')).unwrap();
        laid(app, "over the whole window");
        app.handle_resize(133, 40);
        laid(app, "over the whole window, resized");
        app.handle_key(key('q')).unwrap();
        app.state.active_project_mut().vsplit = Some(super::pane_sizes::SPLIT);
        open(app, diff(root));
        laid(app, "in a split");
        app.handle_resize(150, 40);
        laid(app, "in a split, resized");
        // Too narrow for two halves: unified, and side by side again after.
        app.handle_resize(50, 40);
        finish(app);
        assert_eq!(rows_that_fill_the_body(app, "narrow"), 0);
        app.handle_resize(120, 30);
        laid(app, "wide again");
    });
}

/// The same over a pane with a program in it.
#[test]
fn a_diffs_rows_fill_the_window_over_a_pane() {
    let tmp = super::jar_start::short_dir();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&dir.join("state"), || {
        let root = dir.join("repo");
        std::fs::create_dir(&root).unwrap();
        repo(&root);
        let mut app = App::test_app_in_jars(root.clone(), &tmp);
        app.view.term_size = (120, 40);
        assert!(app.open_landed_tab_in("cat", &root), "the tab opens");
        open(&mut app, diff(&root));
        finish(&mut app);
        assert!(rows_that_fill_the_body(&mut app, "over a pane") > LINES);
        app.handle_resize(161, 40);
        finish(&mut app);
        assert!(rows_that_fill_the_body(&mut app, "over a pane, resized") > LINES);
    });
}

#[test]
fn a_git_view_is_plain_at_first_and_its_colours_move_no_row() {
    with_repo(|app, root| {
        for kind in [diff(root), blame(root)] {
            open(app, kind);
            let (plain, first) = (text(app), colours(app));
            assert!(
                first.iter().all(|row| row.len() <= 9),
                "no row is coloured by its syntax yet"
            );
            finish(app);
            assert_eq!(text(app), plain);
            let done = colours(app);
            let coloured = done.iter().zip(&first).filter(|(a, b)| a != b).count();
            assert!(coloured > LINES / 2, "{coloured} rows are coloured");
        }
    });
}

/// The place, a selection and a search stand while the colours land.
#[test]
fn a_part_that_lands_moves_no_place_selection_or_search() {
    with_repo(|app, root| {
        open(app, diff(root));
        let first = colours(app);
        for c in "/three".chars() {
            app.handle_key(key(c)).unwrap();
        }
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        app.handle_key(enter).unwrap();
        for c in "nnnVVjjj".chars() {
            app.handle_key(key(c)).unwrap();
        }
        let place = |app: &App| {
            let view = pager(app);
            let selection = view.visual.as_ref().map(|v| (v.anchor, v.cursor));
            (view.scroll, selection, view.current_match_line())
        };
        let before = (place(app), text(app));
        assert!(before.0.1.is_some(), "premise: a selection");
        finish(app);
        assert_eq!((place(app), text(app)), before);
        assert_ne!(colours(app), first, "the colours landed meanwhile");
    });
}

/// A view whose colours are all in is laid out anew with them: `|` shows no
/// plain rows on the way.
#[test]
fn a_new_layout_of_a_coloured_view_has_its_colours_at_once() {
    with_repo(|app, root| {
        open(app, diff(root));
        finish(app);
        let split = colours(app);
        for unified in [true, false] {
            let before = colours(app);
            app.handle_key(key('|')).unwrap();
            wait_until("the new layout to land", || {
                step(app);
                colours(app) != before
            });
            let at_once = colours(app);
            finish(app);
            assert_eq!(colours(app), at_once);
            assert_eq!(at_once == split, !unified);
        }
    });
}

/// The rows a selection marks.
fn marked(app: &App) -> Vec<String> {
    let v = pager(app).visual.expect("a selection");
    let (from, to) = (v.anchor.min(v.cursor), v.anchor.max(v.cursor));
    text(app).drain(from..=to).collect()
}

/// `|` and at once `VVj`: the rows on the screen are the old layout's, and the
/// selection keeps to them until it is done with. Then the new layout shows.
#[test]
fn a_selection_begun_before_a_new_layout_keeps_its_lines() {
    with_repo(|app, root| {
        open(app, diff(root));
        finish(app);
        for c in "GkkkkkkkkkkkkV".chars() {
            app.handle_key(key(c)).unwrap();
        }
        let esc = || KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        app.handle_key(esc()).unwrap();
        for keys in ["|V", "|VVj"] {
            let old = text(app);
            for c in keys.chars() {
                app.handle_key(key(c)).unwrap();
            }
            finish(app);
            assert_eq!(text(app), old, "{keys}: the rows wait");
            if keys.ends_with('j') {
                let before = marked(app);
                assert_eq!(before.len(), 2);
                assert!(!before[0].trim().is_empty(), "{before:?}");
                let effects = app.handle_key(key('y')).unwrap();
                let copied = effects.iter().find_map(|e| match e {
                    Effect::CopyToPagerClipboard { text, .. } => Some(text.clone()),
                    _ => None,
                });
                let copied = copied.expect("a copy");
                assert!(copied.ends_with(&before.join("\n")), "{copied:?}");
            } else {
                app.handle_key(esc()).unwrap();
            }
            finish(app);
            assert_ne!(text(app), old, "{keys}: the new layout is in");
            assert!(pager(app).visual.is_none());
        }
    });
}

/// A drag holds the rows it is on as `V` does. One that is over was copied when
/// it ended: it is let go for a new layout, and marks nothing else there.
#[test]
fn a_drag_keeps_its_lines_and_then_gives_way_to_a_new_layout() {
    use crate::app::mouse::MouseDragTarget;
    use crate::app::pager_handler::PagerSlot;
    with_repo(|app, root| {
        open(app, diff(root));
        finish(app);
        let old = text(app);
        app.handle_key(key('|')).unwrap();
        let view = app.view.project_mut().pager.as_mut().unwrap();
        view.begin_char_selection(4, 0);
        view.extend_char_selection(6, 9);
        app.view.mouse_selection = Some(MouseDragTarget::Pager(PagerSlot::Modal));
        finish(app);
        assert_eq!(text(app), old, "the button is down");
        assert!(pager(app).visual.is_some());
        app.view.mouse_selection = None;
        finish(app);
        assert_ne!(text(app), old);
        assert!(pager(app).visual.is_none(), "it marks no other text");
    });
}
