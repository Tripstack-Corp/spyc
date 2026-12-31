//! That a row is there where its key does something and gone where it can't, in
//! the states a tab, a split or a place brings; and that a click on a row does
//! what the row says, in odd windows and after a resize.

use super::*;
use crate::app::Mode;
use crate::app::harness_tests::clicks::{click, drawn};
use crate::app::prompt::PromptKind;
use crate::pane::jar::remote::FarTab;

/// What the popup says `^a F` does, if it has the row.
fn fork_row(app: &mut App) -> Option<String> {
    open(app, &[ctrl('a')]);
    let rows = &app.view.chord_hint.as_ref().unwrap().rows;
    let row = rows.iter().find(|(keys, _)| keys == "F");
    row.map(|(_, label)| label.clone())
}

/// `^a F` on a tab on another host opens another of the same command there,
/// whatever agent it runs, unless that would send a prompt again.
#[test]
fn a_tab_on_a_host_is_copied() {
    for (command, sent, says) in [
        ("claude", "claude", Some("open a copy")),
        ("agy", "agy", Some("open a copy")),
        ("bash", "bash", Some("open a copy")),
        ("claude", "claude 'mend the parser'", None),
    ] {
        with_tabs(&[command], |t| {
            t.edit(0, 0, |info| {
                info.command = sent.into();
                info.far = Some(FarTab::new("tab", "studio", None));
            });
            assert_eq!(fork_row(&mut t.app).as_deref(), says, "{sent}");
        });
    }
}

/// With a second list in the right column `^a |` only says so.
#[test]
fn a_second_list_leaves_no_split_to_open() {
    with_tabs(&["bash"], |t| {
        assert!(keys_after(&mut t.app, ctrl('a')).contains(&"|".to_owned()));
        t.app.open_second_commander();
        let keys = keys_after(&mut t.app, ctrl('a'));
        assert!(!keys.contains(&"|".to_owned()), "{keys:?}");
        for one in ["f", "a h", "b l"] {
            assert!(keys.iter().any(|k| k == one), "no {one:?} in {keys:?}");
        }
    });
}

/// The split's keys set one whose file is still being read.
#[test]
fn a_split_on_its_way_has_its_rows() {
    with_tabs(&["bash"], |t| {
        let file = t.home(0).join("notes.txt");
        std::fs::write(&file, "x").unwrap();
        let shape = crate::app::vsplit::opening_vsplit(crate::config::VsplitMode::FullHeight);
        t.app.ask_for_preview(&file, Some(shape));
        assert!(t.app.coming_split().is_some(), "premise: it is on its way");
        let keys = keys_after(&mut t.app, ctrl('a'));
        for one in ["f", "a h", "b l"] {
            assert!(keys.iter().any(|k| k == one), "no {one:?} in {keys:?}");
        }
    });
}

/// Every key after `Space w` is refused on another host, so that isn't there.
#[test]
fn a_column_on_a_host_has_no_worktrees() {
    with_tabs(&[], |t| {
        assert!(keys_after(&mut t.app, key(' ')).contains(&"w".to_owned()));
        let there = std::path::Path::new("/srv");
        let dir = crate::remote::far_path::held("buildbox", there).unwrap();
        t.app.state.cur_mut().listing.dir = dir;
        let keys = keys_after(&mut t.app, key(' '));
        for one in ["w", "m", "P"] {
            assert!(!keys.iter().any(|k| k == one), "{one:?} is in {keys:?}");
        }
        assert!(keys.contains(&"h".to_owned()), "{keys:?}");
    });
}

/// Where `text` is drawn, if it is.
fn at(app: &mut App, text: &str) -> Option<(u16, u16)> {
    let buf = drawn(app);
    let rows = lines(&buf, buf.area);
    let (y, row) = rows
        .iter()
        .enumerate()
        .find(|(_, row)| row.contains(text))?;
    let before = row[..row.find(text).unwrap()].chars().count();
    Some((u16::try_from(before).unwrap(), u16::try_from(y).unwrap()))
}

fn asks(app: &App, kind: fn(&PromptKind) -> bool) -> bool {
    matches!(&app.state.mode, Mode::Prompting(p) if kind(&p.kind))
}

type Did = fn(&App) -> bool;

/// A press on a row as drawn does the row's action, in odd windows, and in one
/// that became another size with the popup open.
#[test]
fn a_click_does_what_the_row_under_it_says() {
    let rows: [(char, &str, Did); 9] = [
        ('a', " c  new", |a| {
            asks(a, |k| {
                matches!(k, PromptKind::PaneNewTabCmd { ask_cwd: false })
            })
        }),
        ('a', " C  new", |a| {
            asks(a, |k| {
                matches!(k, PromptKind::PaneNewTabCmd { ask_cwd: true })
            })
        }),
        ('a', " r  rename", |a| {
            asks(a, |k| matches!(k, PromptKind::PaneRenameTab))
        }),
        ('a', " \\  show", |a| {
            a.state.active_project().pane.pane_hidden
        }),
        ('a', " z  zoom", |a| {
            a.state.active_project().pane.zoom != state::ZoomTarget::None
        }),
        (' ', " ?  every", |a| a.help_is_open()),
        (' ', " a  about", |a| a.about_is_open()),
        (' ', " h  remote", |a| title(a) == Some("remote hosts")),
        (' ', " j  list", |a| title(a) == Some("projects")),
    ];
    let _lock = crate::mouse_test_lock();
    crate::set_mouse_capture_for_test(true);
    let mut done = std::collections::BTreeMap::new();
    for (prefix, row, did) in rows {
        for first in [(100, 30), (61, 23), (163, 51)] {
            for (w, h) in [first, (100, 30), (61, 23), (47, 31), (34, 17), (28, 11)] {
                with_tabs(&["bash", "bash"], |t| {
                    let app = &mut t.app;
                    app.handle_resize(first.0, first.1);
                    let pressed = if prefix == ' ' {
                        key(' ')
                    } else {
                        ctrl(prefix)
                    };
                    app.state.active_project_mut().focus = state::Focus::FileList;
                    open(app, &[pressed]);
                    drawn(app);
                    app.handle_resize(w, h);
                    assert!(!did(app), "premise: {row:?}");
                    let Some((x, y)) = at(app, row) else {
                        return;
                    };
                    click(app, (x + 1, y));
                    assert!(did(app), "{row:?} at {w}x{h}, from {first:?}");
                    *done.entry(row).or_insert(0) += 1;
                });
            }
        }
    }
    crate::set_mouse_capture_for_test(false);
    assert!(done.len() == 9 && done.values().all(|n| *n > 8), "{done:?}");
}

fn title(app: &App) -> Option<&str> {
    let pager = app.view.project().pager.as_ref()?;
    Some(pager.title.as_str())
}

/// A press on a heading does nothing, and the popup stays.
#[test]
fn a_click_on_a_heading_does_nothing() {
    let _lock = crate::mouse_test_lock();
    crate::set_mouse_capture_for_test(true);
    with_tabs(&["bash", "bash"], |t| {
        let app = &mut t.app;
        for (w, h) in [(100, 30), (60, 24), (160, 50)] {
            app.handle_resize(w, h);
            app.state.active_project_mut().focus = state::Focus::FileList;
            for heading in [" Layout ", " Read the pane ", " Send to the pane "] {
                open(app, &[ctrl('a')]);
                let Some((x, y)) = at(app, heading) else {
                    continue;
                };
                let effects = click(app, (x + 2, y));
                assert!(effects.is_empty(), "{heading:?}: {effects:?}");
                assert!(app.view.chord_hint.is_some(), "{heading:?} at {w}x{h}");
            }
        }
    });
    crate::set_mouse_capture_for_test(false);
}
