//! The lists where their borders are off, once a window has changed with no frame
//! between and after time in another project; and what their keys are no part of.

use super::*;

fn worktrees_of(app: &mut App, rows: usize, on: usize) {
    let paths: Vec<String> = (0..rows).map(|n| format!("/src/web.trees/n{n}n")).collect();
    let trees: Vec<(&str, &str, u64)> = (60..)
        .zip(&paths)
        .map(|(m, p)| (p.as_str(), "b", m))
        .collect();
    app.open_dated_worktrees(&paths[on], &trees, true);
}

/// Each row of the frame, no border and nothing after its text.
fn frame_rows(buf: &Buffer) -> Vec<String> {
    let row = |y| -> String {
        let cells = (buf.area.left()..buf.area.right()).map(|x| buf[(x, y)].symbol());
        cells.collect()
    };
    let bare = |row: String| {
        let row = row.trim_matches([' ', '\u{2502}']);
        row.to_owned()
    };
    (buf.area.top()..buf.area.bottom())
        .map(row)
        .map(bare)
        .collect()
}

/// With no borders a press is on the line drawn there, and one on the keys or
/// their rule is on none.
#[test]
fn a_press_is_on_its_row_with_no_borders() {
    let _lock = crate::mouse_test_lock();
    crate::set_mouse_capture_for_test(true);
    let mut checked = 0;
    for list in LISTS {
        for size in [(100, 24), (60, 24), (100, 11), (44, 9), (100, 8)] {
            opened(&list, size, |t| {
                let app = &mut t.app;
                pager(app).toggle_full_width();
                let what = format!("{} at {size:?}", list.name);
                let rows = frame_rows(&drawn(app));
                let texts: Vec<String> = pager(app)
                    .lines
                    .iter()
                    .map(|l| l.to_string().trim().to_owned())
                    .collect();
                let rule = rows
                    .iter()
                    .position(|row| !row.is_empty() && row.chars().all(|c| c == '\u{2500}'));
                for y in 0..=rule.unwrap_or(0) {
                    if rule.is_none() {
                        break;
                    }
                    press_at(app, (3, u16::try_from(y).unwrap()));
                    assert!(pager(app).visual.is_none(), "{what}: the keys' row {y}");
                }
                for (y, row) in rows.iter().enumerate().skip(rule.map_or(0, |y| y + 1)) {
                    let mut of = (0..texts.len()).filter(|i| !row.is_empty() && texts[*i] == *row);
                    let (Some(line), None) = (of.next(), of.next()) else {
                        continue;
                    };
                    let at = (4, u16::try_from(y).unwrap());
                    press_at(app, at);
                    let on = pager(app).visual.map(|v| v.anchor);
                    mouse(app, MouseEventKind::Up(MouseButton::Left), at);
                    assert_eq!(on, Some(line), "{what}: {row:?}");
                    checked += 1;
                }
            });
        }
    }
    crate::set_mouse_capture_for_test(false);
    assert!(checked > 100, "premise: {checked} rows");
}

fn highlight_is_drawn(app: &mut App, what: &str) {
    let rows = frame_rows(&drawn(app));
    let on = pager(app).picker_cursor.expect("a highlight");
    // The number the row starts with, in the narrowest window too.
    let number = format!("[{}] ", on + 1);
    let shown = rows.iter().any(|row| row.contains(&number));
    assert!(shown, "{what}: {number:?} in\n{rows:#?}");
}

/// A list left open in a project the user went from is as they left it in the
/// window they come back in.
#[test]
fn a_list_kept_with_its_project_fits_the_window_on_the_way_back() {
    with_hosts(&[], |t| {
        let (here, other) = (t.app.state.active, t.ids.clone());
        let other = other
            .into_iter()
            .find(|id| *id != here)
            .expect("two projects");
        for (on, (w, h)) in [
            (12, (100, 12)),
            (17, (60, 14)),
            (40, (44, 20)),
            (9, (100, 8)),
        ] {
            t.app.handle_resize(100, 24);
            t.app.clear_pager();
            worktrees_of(&mut t.app, 60, on);
            highlight_is_drawn(&mut t.app, "before");
            t.app.switch_project(other);
            drawn(&mut t.app);
            t.app.handle_resize(w, h);
            drawn(&mut t.app);
            t.app.switch_project(here);
            highlight_is_drawn(&mut t.app, &format!("row {on}, back at {w} by {h}"));
            press(t, KeyCode::Char('j'));
            highlight_is_drawn(&mut t.app, &format!("row {on}, then j at {w} by {h}"));
        }
    });
}

/// Several sizes with no frame between them, as a dragged corner sends.
#[test]
fn the_highlight_is_in_view_after_sizes_with_no_frame_between() {
    with_hosts(&[], |t| {
        for on in [0, 9, 17, 33, 59] {
            t.app.handle_resize(160, 40);
            t.app.clear_pager();
            worktrees_of(&mut t.app, 60, on);
            drawn(&mut t.app);
            for (w, h) in [(60, 11), (100, 30), (44, 13), (100, 8), (160, 15), (34, 16)] {
                t.app.handle_resize(w, h);
            }
            highlight_is_drawn(&mut t.app, &format!("row {on}"));
        }
    });
}

/// The keys are in no line of any list, so no search finds them and no copy of
/// one, its rows' or the whole one, has them.
#[test]
fn no_list_has_its_keys_among_its_lines() {
    let mut copies = 0;
    for list in LISTS {
        opened(&list, (100, 24), |t| {
            let app = &mut t.app;
            draw(app);
            let keys = pager(app).list_keys.expect("its keys").shown();
            let of_keys = |text: &str| {
                let said = keys.iter().map(|key| format!("{} {}", key.key, key.words));
                said.filter(|key| text.contains(key.as_str()))
                    .collect::<Vec<_>>()
            };
            let lines: Vec<String> = pager(app).lines.iter().map(ToString::to_string).collect();
            assert_eq!(of_keys(&lines.join("\n")), [""; 0], "{}", list.name);
            for key in ['y', 'Y'] {
                for effect in app.handle_key(key_of(key)).unwrap() {
                    if let Effect::CopyToPagerClipboard { text, .. } = effect {
                        assert_eq!(of_keys(&text), [""; 0], "{} {key}", list.name);
                        copies += 1;
                    }
                }
            }
        });
    }
    assert!(copies > 12, "premise: {copies} copies");
}
