//! #2866: the first `^d` in the file list detaches nothing and says what a
//! second one does. `:detach` and `Space d` go at once, and with something to
//! lose the question comes on the first `^d`.

use super::clicks::{drawn, listing};
use super::detach_waits::{ESC, asked, ctrl, end_all, flash, notice, open, settle};
use super::jar_start::{built_jar, jar_app, land, short_dir, tabs};
use super::*;
use crate::keymap::BoundAction;
use crate::pane::jar::place::HOLD;
use crossterm::event::{Event, KeyEventKind, MouseButton, MouseEvent, MouseEventKind};

const AGAIN: &str = "^d again to detach";

/// A named plain spyc with nothing to lose, on a full-size terminal.
fn plain(test: impl FnOnce(&mut App, &std::path::Path)) {
    listing(|app, work| {
        app.state.session_name = Some("ANISE".into());
        test(app, work);
    });
}

fn own_jar(app: &mut App, work: &std::path::Path) {
    app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
        "ANISE",
        work.with_file_name("ANISE.sock"),
    ));
}

/// Whether a detach was asked of the loop, in either kind of spyc.
fn detaches(app: &App) -> bool {
    asked(app) || app.runtime.detach_pending
}

/// A key, taken as the terminal's are.
fn types(app: &mut App, key: KeyEvent) {
    app.handle_input(Event::Key(key)).unwrap();
}

/// The one ask, and nothing of a detach.
fn only_asked(app: &App, when: &str) {
    assert!(!detaches(app), "{when}: it detached");
    assert!(
        flash(app).starts_with(AGAIN),
        "{when}: it said {:?}",
        flash(app)
    );
}

fn bind(app: &mut App, key: &str, action: BoundAction) {
    let chord = crate::config::dsl::parse_key(key).expect("a key");
    let binding = crate::keymap::user::UserBinding { chord, action };
    app.state.active_project_mut().user_keymap.push(binding);
}

#[test]
fn one_ctrl_d_says_what_it_does_and_a_second_detaches() {
    for own in [false, true] {
        plain(|app, work| {
            if own {
                own_jar(app, work);
            }
            types(app, ctrl('d'));
            only_asked(app, "the first");
            types(app, ctrl('d'));
            assert!(detaches(app), "own jar {own}: {:?}", flash(app));
        });
    }
}

/// Anything the user does between the two is something else they want.
#[test]
fn anything_else_done_disarms_it() {
    let click = Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 5,
        row: 3,
        modifiers: KeyModifiers::NONE,
    });
    let does = [
        ("j", Event::Key(key('j'))),
        ("Esc", Event::Key(ESC)),
        ("a paste", Event::Paste("text".into())),
        ("a click", click),
    ];
    for (what, event) in does {
        plain(|app, _| {
            types(app, ctrl('d'));
            app.handle_input(event).unwrap();
            types(app, ctrl('d'));
            only_asked(app, what);
        });
    }
}

/// The first `^d`'s own release isn't something else, nor is the mouse moving.
#[test]
fn a_mouse_that_moves_leaves_it_armed() {
    plain(|app, _| {
        types(app, ctrl('d'));
        only_asked(app, "the first");
        app.handle_input(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Moved,
            column: 5,
            row: 3,
            modifiers: KeyModifiers::NONE,
        }))
        .unwrap();
        types(app, ctrl('d'));
        assert!(detaches(app), "{:?}", flash(app));
    });
}

/// A key held down counts as `Q`'s does: its repeats are presses.
#[test]
fn a_held_ctrl_d_counts_as_a_held_q_does() {
    let held = |code: KeyEvent| {
        let mut repeat = code;
        repeat.kind = KeyEventKind::Repeat;
        [code, repeat]
    };
    plain(|app, _| {
        for key in held(ctrl('d')) {
            assert!(!detaches(app), "the first press detached");
            types(app, key);
        }
        for key in held(key('Q')) {
            assert!(!app.state.should_quit, "the first press quit");
            types(app, key);
        }
        assert_eq!(detaches(app), app.state.should_quit);
    });
}

/// `:detach` and `Space d` are never a slip.
#[test]
fn a_typed_detach_and_the_leaders_go_at_once() {
    plain(|app, _| {
        app.dispatch_command("detach");
        assert!(detaches(app), ":detach: {:?}", flash(app));
    });
    for chord in [
        vec![key(' '), key('d')],
        vec![ctrl('a'), key(' '), key('d')],
        vec![key(' '), ctrl('d')],
    ] {
        plain(|app, _| {
            for k in &chord {
                types(app, *k);
            }
            assert!(detaches(app), "{chord:?}: {:?}", flash(app));
        });
    }
}

/// A chord that `^d` ends without being its last key is `^d` alone.
#[test]
fn a_ctrl_d_that_breaks_a_chord_off_asks() {
    plain(|app, _| {
        types(app, key('g'));
        types(app, ctrl('d'));
        only_asked(app, "g ^d");
    });
}

/// One key the user bound to detach is as easy to hit as `^d`.
#[test]
fn a_key_bound_to_detach_asks_as_ctrl_d_does() {
    let f8 = KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE);
    for bound in [
        BoundAction::Plain(Action::Detach),
        BoundAction::Command("detach".into()),
    ] {
        plain(|app, _| {
            bind(app, "<F8>", bound.clone());
            types(app, f8);
            assert!(!detaches(app), "{bound:?} detached");
            let said = flash(app);
            assert!(said.starts_with("press again to detach"), "{said:?}");
            types(app, f8);
            assert!(detaches(app), "{bound:?}: {:?}", flash(app));
        });
    }
}

/// Each project's tabs whose program runs are counted, and no other.
#[test]
fn it_counts_the_tabs_that_run_on() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), HOLD);
        app.view.term_size = (100, 30);
        app.state.session_name = Some("ANISE".into());
        let mut said = Vec::new();
        let mut asks = |app: &mut App| {
            types(app, ctrl('d'));
            said.push((flash(app), detaches(app)));
            types(app, ESC);
        };
        asks(&mut app);
        for _ in 0..2 {
            assert!(app.open_pane_tab_in("cat", dir.path()));
            land(&mut app);
            super::detach_waits::focus_pane(&mut app, false);
            asks(&mut app);
        }
        // Its program has ended: nothing of it runs on.
        end_all(&mut app);
        for entry in tabs(&mut app).tabs_mut() {
            super::jar_start::eventually("the tab reads as ended", || entry.pane.is_closed());
        }
        asks(&mut app);
        let went = ", and spyc attach brings";
        let none = format!("{AGAIN}: spyc runs on{went} it back");
        assert_eq!(
            said,
            [
                (none.clone(), false),
                (
                    format!("{AGAIN}: your tab keeps running{went} it back"),
                    false
                ),
                (
                    format!("{AGAIN}: your 2 tabs keep running{went} them back"),
                    false
                ),
                (none, false),
            ]
        );
    });
}

/// On a narrow terminal what to press is what stays.
#[test]
fn a_narrow_terminal_still_says_what_to_press() {
    plain(|app, _| {
        app.view.term_size = (24, 12);
        types(app, ctrl('d'));
        let buf = drawn(app);
        let rows = (0..buf.area.height).map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        });
        let rows: Vec<String> = rows.collect();
        assert!(rows.iter().any(|row| row.contains(AGAIN)), "{rows:?}");
    });
}

/// Below the size a frame fits, its one line says it.
#[test]
fn a_terminal_too_small_for_a_frame_says_it() {
    plain(|app, _| {
        app.handle_resize(40, 2);
        types(app, ctrl('d'));
        assert!(!detaches(app), "it detached");
        let line = |app: &mut App| {
            let buf = drawn(app);
            let line: String = (0..40).map(|x| buf[(x, 0)].symbol()).collect();
            line.trim_end().to_owned()
        };
        assert_eq!(line(app), AGAIN);
        types(app, key('j'));
        assert_eq!(line(app), "spyc: window too small", "disarmed");
        types(app, ctrl('d'));
        types(app, ctrl('d'));
        assert!(detaches(app), "the second");
    });
}

/// An error no frame has shown stays for one, and the `^d` that met it armed
/// nothing.
#[test]
fn an_error_not_shown_yet_is_shown_first() {
    const LOST: &str = "sh lost 3 KB typed into it";
    plain(|app, _| {
        app.state.flash_error(LOST);
        types(app, ctrl('d'));
        assert_eq!((flash(app).as_str(), detaches(app)), (LOST, false));
        types(app, ctrl('d'));
        only_asked(app, "once it was shown");
        types(app, ctrl('d'));
        assert!(detaches(app));
    });
}

/// While a detach waits, `^d` is what it was: nothing more to press.
#[test]
fn a_ctrl_d_during_a_wait_isnt_asked_about() {
    super::detach_waits::with_a_starting_tab(|app, dir| {
        super::detach_waits::focus_pane(app, false);
        types(app, ctrl('d'));
        only_asked(app, "the first");
        types(app, ctrl('d'));
        let waits = notice(app);
        types(app, ctrl('d'));
        let still = (notice(app), flash(app), asked(app));
        open(dir, "a");
        land(app);
        settle(app);
        super::jar_start::end(app);
        assert!(waits.starts_with("detach (Esc stops)"), "{waits:?}");
        assert_eq!(still, (waits, String::new(), false));
        assert!(asked(app), "it didn't go on: {:?}", flash(app));
    });
}

/// A detach that stayed for a user at work says `^d` goes now, and it does.
#[test]
fn the_ctrl_d_a_stayed_detach_names_goes_at_once() {
    super::detach_waits::with_a_starting_tab(|app, dir| {
        super::detach_waits::focus_pane(app, false);
        app.detach();
        assert!(!app.input_held_for_handover(Some(&key('j'))));
        open(dir, "a");
        land(app);
        settle(app);
        let said = flash(app);
        let stayed = !asked(app);
        types(app, ctrl('d'));
        super::jar_start::end(app);
        assert!(stayed && said.contains("(^d to go now)"), "{said:?}");
        assert!(asked(app), "asked again: {:?}", flash(app));
    });
}

/// Input held for a starting tab is delivered by the end of the wait, which
/// then has nothing to ask: so the first `^d` says what it does.
#[test]
fn a_loss_the_wait_may_undo_is_no_reason_to_go_at_once() {
    super::detach_waits::with_a_starting_tab(|app, dir| {
        super::jar_start::type_into(app, b"l");
        let held = tabs(app).active().holds_input();
        super::detach_waits::focus_pane(app, false);
        types(app, ctrl('d'));
        let met = (notice(app), detaches(app), flash(app));
        open(dir, "a");
        land(app);
        super::jar_start::end(app);
        assert!(held, "premise: the key waits for the tab");
        assert_eq!((met.0.as_str(), met.1), ("", false), "one ^d began it");
        assert!(met.2.starts_with(AGAIN), "{:?}", met.2);
    });
}

/// A detach that stayed names `^d`, behind an error no frame has shown: what
/// the user reads says nothing of `^d`, so one doesn't detach.
#[test]
fn a_ctrl_d_named_behind_an_error_asks() {
    const LOST: &str = "sh lost 3 KB typed into it";
    super::detach_waits::with_a_starting_tab(|app, dir| {
        super::detach_waits::focus_pane(app, false);
        app.detach();
        assert!(!app.input_held_for_handover(Some(&key('j'))));
        open(dir, "a");
        land(app);
        app.state.flash_error(LOST);
        settle(app);
        let said = flash(app);
        app.state.note_flash_drawn();
        types(app, ctrl('d'));
        super::jar_start::end(app);
        assert_eq!(said, LOST, "premise");
        only_asked(app, "after the error");
    });
}

/// What disarms the ask takes its message along: it would say that a `^d`
/// detaches where one only asks.
#[test]
fn a_disarmed_ask_leaves_no_message() {
    plain(|app, _| {
        types(app, ctrl('d'));
        only_asked(app, "the first");
        app.handle_input(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 5,
            row: 3,
            modifiers: KeyModifiers::NONE,
        }))
        .unwrap();
        assert_eq!(flash(app), "");
    });
}

/// The `Esc` that refuses another spyc's request is a key like any other.
#[test]
fn an_esc_that_refuses_a_request_disarms_it() {
    super::detach_waits::with_a_release_asked(|app, _, _| {
        super::detach_waits::focus_pane(app, false);
        types(app, ctrl('d'));
        only_asked(app, "the first");
        assert!(app.gives_up_start_wait(&ESC), "premise: a request waits");
        types(app, ctrl('d'));
        let met = (notice(app), flash(app));
        super::jar_start::end(app);
        assert_eq!(met.0, "", "it began to detach");
        assert!(met.1.starts_with(AGAIN), "{:?}", met.1);
    });
}
