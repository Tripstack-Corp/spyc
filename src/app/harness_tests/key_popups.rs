//! The popups of `^a`, `^w` and `Space`: their rows under headings, side by
//! side where the window has the room, without the rows that can do nothing
//! as things stand. By the keys pressed and the frame drawn.

use super::jar_paste::{Slow, paste};
use super::many_agents::{Many, with_projects};
use super::project_tabs::agent_tab_in;
use super::*;
use crate::app::mouse::chord_hit::entry_at;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use std::time::Duration;

mod frames;
mod reaches;

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

/// Press `keys` and let the popup of what they armed come.
fn open(app: &mut App, keys: &[KeyEvent]) {
    app.clear_chord_hint();
    app.state.resolver = crate::keymap::Resolver::new();
    for key in keys {
        app.handle_key(*key).unwrap();
    }
    let due = app.view.chord_hint_due.expect("a popup is due");
    app.settle_chord_hint(due, &mut RunCtx::for_test());
    assert!(app.view.chord_hint.is_some(), "premise: the popup is up");
}

/// The keys of the open popup's rows.
fn keys(app: &App) -> Vec<&str> {
    let hint = app.view.chord_hint.as_ref().expect("the popup is up");
    hint.rows.iter().map(|(keys, _)| keys.as_str()).collect()
}

fn keys_after(app: &mut App, pressed: KeyEvent) -> Vec<String> {
    open(app, &[pressed]);
    keys(app).into_iter().map(str::to_owned).collect()
}

/// A frame of `w` by `h`, and the popup's box in it.
fn frame(app: &mut App, w: u16, h: u16) -> (Buffer, Rect) {
    app.view.term_size = (w, h);
    let backend = ratatui::backend::TestBackend::new(w, h);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let area = Rect::new(0, 0, w, h);
    let layout = app.chord_hint_drawn(&app.frame_layout(area), area);
    let rect = layout.expect("a box").rect;
    (terminal.backend().buffer().clone(), rect)
}

fn lines(buf: &Buffer, at: Rect) -> Vec<String> {
    let line = |y| {
        (at.left()..at.right())
            .map(|x| buf[(x, y)].symbol())
            .collect()
    };
    (at.top()..at.bottom()).map(line).collect()
}

fn popup(app: &mut App, w: u16, h: u16) -> Vec<String> {
    let (buf, rect) = frame(app, w, h);
    lines(&buf, rect)
}

/// A project with a tab of each of `commands`, the last one active.
fn with_tabs(commands: &[&str], test: impl FnOnce(&mut Many)) {
    with_projects(&["alpha"], 0, |t| {
        let (id, home) = (t.ids[0], t.home(0));
        for command in commands {
            agent_tab_in(&mut t.app, id, &home, command);
        }
        test(t);
    });
}

fn split(app: &mut App) {
    app.state.active_project_mut().vsplit = Some(crate::app::vsplit::opening_vsplit(
        crate::config::VsplitMode::FullHeight,
    ));
}

/// Both prefixes' rows, and `Space`'s, each under its heading.
#[test]
fn the_rows_are_under_headings() {
    with_tabs(&["claude", "claude"], |t| {
        for prefix in ['a', 'w'] {
            open(&mut t.app, &[ctrl(prefix)]);
            let drawn = popup(&mut t.app, 100, 30).join("\n");
            for heading in ["Go", "Layout", "Read the pane", "Tabs", "Send to the pane"] {
                assert!(drawn.contains(heading), "no {heading:?} in:\n{drawn}");
            }
            assert!(drawn.contains(" n ]  next "), "short labels:\n{drawn}");
        }
        open(&mut t.app, &[key(' ')]);
        let drawn = popup(&mut t.app, 100, 30).join("\n");
        for heading in ["Projects", "This project", "Agents and hosts", "spyc"] {
            assert!(drawn.contains(heading), "no {heading:?} in:\n{drawn}");
        }
    });
}

/// With no tab, nothing that is about one: what is left opens one, or needs none.
#[test]
fn with_no_tab_only_what_needs_none_is_there() {
    with_tabs(&[], |t| {
        let keys = keys_after(&mut t.app, ctrl('a'));
        assert_eq!(keys, ["!", "Space", "|", "d", "c", "C"]);
    });
}

/// The rows for more than one tab, for agy, for a split and for the inventory
/// come with what they are about.
#[test]
fn a_row_is_there_when_its_key_can_do_something() {
    let absent = |keys: &[String], those: &[&str]| {
        for one in those {
            assert!(!keys.iter().any(|k| k == one), "{one:?} is in {keys:?}");
        }
    };
    let present = |keys: &[String], those: &[&str]| {
        for one in those {
            assert!(keys.iter().any(|k| k == one), "no {one:?} in {keys:?}");
        }
    };
    let several = ["n ]", "p [", "1-9"];
    let split_only = ["f", "a h", "b l"];
    let held = [">", "Del"];
    with_tabs(&["bash"], |t| {
        let keys = keys_after(&mut t.app, ctrl('a'));
        present(
            &keys,
            &["j", "k", "x", "r", "R", ".", "v", "s", "P", "Esc", "↓"],
        );
        absent(&keys, &several);
        absent(&keys, &split_only);
        absent(&keys, &held);
        absent(&keys, &["t", "i"]);
        let hint = t.app.view.chord_hint.as_ref().unwrap();
        let copy = ("F".to_string(), "open a copy".to_string());
        assert!(hint.rows.contains(&copy), "{:?}", hint.rows);

        split(&mut t.app);
        present(&keys_after(&mut t.app, ctrl('a')), &split_only);

        let file = t.home(0).join("notes.txt");
        std::fs::write(&file, "x").unwrap();
        t.app.state.inventory.yank(&file).unwrap();
        present(&keys_after(&mut t.app, ctrl('a')), &["i"]);
    });
    with_tabs(&["bash", "agy"], |t| {
        let keys = keys_after(&mut t.app, ctrl('a'));
        present(&keys, &["t"]);
        absent(&keys, &["F"]);
        present(&keys, &several);
    });
    with_tabs(&["claude"], |t| {
        let keys = keys_after(&mut t.app, ctrl('a'));
        present(&keys, &["F"]);
        absent(&keys, &["t"]);
    });
}

/// On another host spyc reads no file for the pane, so only the row for the path is there.
#[test]
fn a_column_on_a_host_has_a_path_to_send_and_no_contents() {
    with_tabs(&["claude"], |t| {
        let there = std::path::Path::new("/srv");
        let dir = crate::remote::far_path::held("buildbox", there).unwrap();
        t.app.state.cur_mut().listing.dir = dir;
        let keys = keys_after(&mut t.app, ctrl('a'));
        assert!(!keys.iter().any(|k| k == "P"), "{keys:?}");
        for sent in ["s", "Esc"] {
            assert!(keys.iter().any(|k| k == sent), "{keys:?}");
        }
    });
}

#[test]
fn the_held_lines_rows_come_with_held_lines() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("bash", "ready");
        let before = keys_after(&mut app, ctrl('a'));
        app.clear_chord_hint();
        app.state.resolver = crate::keymap::Resolver::new();
        paste(&mut app, "one\ntwo\n");
        let held = keys_after(&mut app, ctrl('a'));
        for entry in super::jar_start::tabs(&mut app).tabs_mut() {
            entry
                .pane
                .shutdown_reporting(Duration::from_millis(500), || {});
        }
        for one in [">", "Del"] {
            assert!(!before.iter().any(|k| k == one), "{before:?}");
            assert!(held.iter().any(|k| k == one), "{held:?}");
        }
    });
}

/// The rows that go to another project come with another project.
#[test]
fn the_leaders_rows_for_other_projects_come_with_one() {
    with_projects(&["alpha"], 0, |t| {
        let alone = keys_after(&mut t.app, key(' '));
        for one in ["]", "[", "Space", "1-9", "x"] {
            assert!(!alone.iter().any(|k| k == one), "{one:?} in {alone:?}");
        }
        assert!(alone.iter().any(|k| k == "n"), "{alone:?}");
    });
    with_projects(&["alpha", "bravo"], 0, |t| {
        let two = keys_after(&mut t.app, key(' '));
        for one in ["]", "[", "Space", "1-9", "x"] {
            assert!(two.iter().any(|k| k == one), "no {one:?} in {two:?}");
        }
    });
}

/// On every screen each row is drawn, or the box says how many aren't; and a
/// click on a cell of a row is that row's, one on a heading nobody's.
#[test]
fn no_row_is_cut_off_unsaid_and_a_click_hits_what_is_drawn() {
    with_tabs(&["claude", "agy"], |t| {
        split(&mut t.app);
        for pressed in [ctrl('a'), key(' ')] {
            open(&mut t.app, &[pressed]);
            let rows = t.app.view.chord_hint.as_ref().unwrap().rows.clone();
            let (mut whole, mut short) = (0, 0);
            for (w, h) in (24..170)
                .step_by(7)
                .flat_map(|w| (8..50).map(move |h| (w, h)))
            {
                let (buf, rect) = frame(&mut t.app, w, h);
                let drawn = lines(&buf, rect);
                let area = Rect::new(0, 0, w, h);
                let layout = t.app.chord_hint_drawn(&t.app.frame_layout(area), area);
                let layout = layout.unwrap();
                let mut seen = std::collections::BTreeSet::new();
                for y in rect.top() + 1..rect.bottom() - 1 {
                    let hits: Vec<Option<usize>> = (rect.left()..rect.right())
                        .map(|x| entry_at(&layout, x, y))
                        .collect();
                    for (entry, (keys, label)) in rows.iter().enumerate() {
                        let cells = (rect.left()..rect.right()).zip(&hits);
                        let text: String = cells
                            .filter(|(_, hit)| **hit == Some(entry))
                            .map(|(x, _)| buf[(x, y)].symbol())
                            .collect();
                        let first = label.split(' ').next().unwrap();
                        if text.trim_start().starts_with(&format!("{keys}  {first}")) {
                            seen.insert(entry);
                        }
                    }
                }
                let missing = rows.len() - seen.len();
                let said = drawn.last().unwrap();
                if missing == 0 {
                    assert!(!said.contains("not shown"), "{w}x{h}: {drawn:#?}");
                    whole += 1;
                } else {
                    let count = format!(" {missing} key");
                    assert!(said.contains(&count), "{w}x{h}, {missing}: {drawn:#?}");
                    short += 1;
                }
            }
            assert!(whole > 200 && short > 10, "premise: {whole}, {short}");
        }
    });
}
