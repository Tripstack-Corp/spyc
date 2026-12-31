//! The popups as drawn, in the windows and the situations that change them.

use super::*;
use crate::app::ChordHint;
use crate::keymap::{Fork, KeyFacts};
use ratatui::style::Modifier;
use std::fmt::Write as _;

const WINDOWS: [(u16, u16); 3] = [(60, 24), (100, 30), (160, 50)];

/// Two Claude tabs in the only project, and nothing else open.
const TABS: KeyFacts = KeyFacts {
    tab: true,
    several_tabs: true,
    agy: false,
    fork: Fork::Conversation,
    held: false,
    inventory: false,
    split: false,
    previews: true,
    several_projects: false,
    home: true,
};

/// The popup of `pressed` under `facts`, in each of `windows`.
fn drawn(app: &mut App, pressed: KeyEvent, facts: KeyFacts, windows: &[(u16, u16)]) -> String {
    open(app, &[pressed]);
    let title = app.view.chord_hint.take().unwrap().title;
    let groups = app.state.resolver.popup(&facts);
    app.view.chord_hint = ChordHint::of_chord(title, "", groups);
    let mut out = String::new();
    for (w, h) in windows {
        writeln!(out, "{w}x{h}").unwrap();
        for line in popup(app, *w, *h) {
            writeln!(out, "{line}").unwrap();
        }
    }
    out
}

/// An app with no tab, so nothing but the popup takes a row of the frame.
fn with_app(test: impl FnOnce(&mut App)) {
    with_tabs(&[], |t| test(&mut t.app));
}

#[test]
fn ctrl_a_in_each_situation() {
    with_app(|app| {
        for (name, facts) in [
            ("two_tabs", TABS),
            (
                "agy",
                KeyFacts {
                    agy: true,
                    fork: Fork::Nothing,
                    ..TABS
                },
            ),
            ("held_lines", KeyFacts { held: true, ..TABS }),
            (
                "a_split",
                KeyFacts {
                    split: true,
                    ..TABS
                },
            ),
            ("everything", KeyFacts::ALL),
        ] {
            let frames = drawn(app, ctrl('a'), facts, &WINDOWS);
            insta::assert_snapshot!(format!("ctrl_a_{name}"), frames);
        }
    });
}

#[test]
fn ctrl_a_with_one_shell_or_none() {
    with_app(|app| {
        let one = KeyFacts {
            several_tabs: false,
            fork: Fork::Copy,
            ..TABS
        };
        insta::assert_snapshot!("ctrl_a_one_shell", drawn(app, ctrl('a'), one, &WINDOWS));
        let none = KeyFacts {
            tab: false,
            fork: Fork::Nothing,
            ..one
        };
        insta::assert_snapshot!("ctrl_a_no_tab", drawn(app, ctrl('a'), none, &WINDOWS));
    });
}

#[test]
fn ctrl_w_is_ctrl_as_twin() {
    with_app(|app| {
        insta::assert_snapshot!("ctrl_w", drawn(app, ctrl('w'), TABS, &WINDOWS));
    });
}

#[test]
fn the_leader_with_one_project_and_with_several() {
    with_app(|app| {
        insta::assert_snapshot!("space_one_project", drawn(app, key(' '), TABS, &WINDOWS));
        let all = KeyFacts::ALL;
        insta::assert_snapshot!(
            "space_several_projects",
            drawn(app, key(' '), all, &WINDOWS)
        );
    });
}

/// What gives way as the window shrinks: the blank lines, the labels' width,
/// the headings, and then rows, which are counted.
#[test]
fn ctrl_a_with_everything_in_small_windows() {
    let small = [(80, 24), (60, 18), (100, 14), (40, 24), (30, 12)];
    with_app(|app| {
        let frames = drawn(app, ctrl('a'), KeyFacts::ALL, &small);
        insta::assert_snapshot!("ctrl_a_small_windows", frames);
    });
}

/// A heading, a key and a label can be told apart in colour and with none.
#[test]
fn a_heading_stands_out_with_no_colour_too() {
    with_app(|app| {
        let mut out = String::new();
        for mono in [false, true] {
            app.view.theme.mono = mono;
            let words = drawn(app, ctrl('a'), TABS, &[(100, 30)]);
            let (buf, rect) = frame(app, 100, 30);
            let theme = &app.view.theme;
            let how = |x: u16, y: u16| {
                let cell = &buf[(x, y)];
                match cell.modifier {
                    _ if cell.symbol() == " " => ' ',
                    m if mono && m.contains(Modifier::BOLD | Modifier::UNDERLINED) => 'H',
                    m if mono && m.contains(Modifier::BOLD) => 'k',
                    _ if mono => '.',
                    _ if cell.fg == theme.status_user => 'H',
                    _ if cell.fg == theme.pick => 'k',
                    _ if cell.fg == theme.status_path => '.',
                    _ => '?',
                }
            };
            let name = if mono {
                "no colour: H bold and underlined, k bold, . plain"
            } else {
                "in colour: H the colour of the headings of `?`, k of its keys, . of its text"
            };
            writeln!(out, "{words}{name}").unwrap();
            for y in rect.top() + 1..rect.bottom() - 1 {
                let marks = (rect.left() + 1..rect.right() - 1).map(|x| how(x, y));
                writeln!(out, " {}", marks.collect::<String>().trim_end()).unwrap();
            }
        }
        app.view.theme.mono = false;
        assert!(
            !out.contains("  ?"),
            "a cell in no style of the three:\n{out}"
        );
        insta::assert_snapshot!("ctrl_a_styles", out);
    });
}
