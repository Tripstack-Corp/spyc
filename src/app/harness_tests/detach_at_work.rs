//! A `^d` that waited for a tab still starting (#2414) goes on by itself only
//! for a user who did nothing meanwhile. A key, a paste or a click read since
//! says they are back at work: spyc stays, says which tab has started and how
//! to detach now, and nothing they typed is dropped. An open editor is never
//! ended by a handover, waited for or not.

use super::detach_waits::{
    ESC, asked, ctrl, end_all, flash, focus_pane, gate, jars_by, notice, open, settle,
    settle_at_end, with_a_release_asked, with_a_starting_tab,
};
use super::jar_start::{built_jar, end, eventually, jar_app, land, short_dir, tabs};
use super::*;
use crate::mcp_cmd::{McpCommand, McpResponse, ReleaseAnswer};
use crate::pane::jar::place::HOLD;
use crossterm::event::{Event, KeyEventKind};
use std::path::Path;
use std::sync::atomic::Ordering;

/// Something the user does, taken by the loop: a key, or a paste or a click.
fn does(app: &mut App, key: Option<KeyEvent>) {
    assert!(
        !app.input_held_for_handover(key.as_ref()),
        "{key:?} was dropped"
    );
}

/// The starting tab lands and the wait settles.
fn lands(app: &mut App, dir: &Path) {
    open(dir, "a");
    land(app);
    settle(app);
}

/// spyc stayed, saying which tab has started and how to detach now.
fn stayed(app: &App, what: &str) {
    assert!(!asked(app), "{what}: it went on by itself");
    assert_eq!(notice(app), "", "{what}: the wait isn't over");
    let said = flash(app);
    assert!(
        said.starts_with("detach: you're at work, so spyc stays (^d to go now): the tab ")
            && said.ends_with(" has started"),
        "{what}: {said:?}"
    );
}

/// A key, a paste or a click during the wait: spyc stays, and a `^d` then
/// goes at once.
#[test]
fn what_the_user_does_during_the_wait_keeps_spyc() {
    let does_it = [
        ("a key", Some(super::key('j'))),
        ("a paste or a click", None),
        ("a ^d typed to the pane's program", Some(ctrl('d'))),
    ];
    for (what, key) in does_it {
        for in_pane in [false, true] {
            if !in_pane && what.starts_with("a ^d") {
                continue;
            }
            with_a_starting_tab(|app, dir| {
                focus_pane(app, in_pane);
                app.detach();
                does(app, key);
                assert_ne!(notice(app), "", "{what} ended the wait");
                lands(app, dir);
                stayed(app, what);
                app.detach();
                let went = asked(app);
                end(app);
                assert!(went, "{what}: ^d doesn't detach: {:?}", flash(app));
            });
        }
    }
}

/// A key let go of says nothing: the `^d`'s own comes after it.
#[test]
fn a_key_release_during_the_wait_is_no_work() {
    with_a_starting_tab(|app, dir| {
        app.detach();
        let mut release = ctrl('d');
        release.kind = KeyEventKind::Release;
        does(app, Some(release));
        lands(app, dir);
        let went = asked(app);
        end(app);
        assert!(went, "it stayed: {:?}", flash(app));
    });
}

/// `^d` again after some work asks for it anew: it goes on by itself.
#[test]
fn a_detach_asked_again_after_some_work_goes_on() {
    with_a_starting_tab(|app, dir| {
        app.detach();
        does(app, Some(super::key('j')));
        focus_pane(app, false);
        does(app, Some(ctrl('d')));
        app.detach();
        lands(app, dir);
        let went = asked(app);
        end(app);
        assert!(went, "it stayed: {:?}", flash(app));
    });
}

/// A key read in the pass where the tab lands, not yet taken, counts too.
#[test]
fn a_key_read_as_the_tab_lands_counts() {
    with_a_starting_tab(|app, dir| {
        app.detach();
        app.runtime.inputs_read.fetch_add(1, Ordering::SeqCst);
        lands(app, dir);
        assert!(!asked(app), "it went over a key not yet taken");
        app.runtime.inputs_handled += 1;
        does(app, Some(super::key('j')));
        settle(app);
        stayed(app, "a key read as the tab landed");
        end(app);
    });
}

/// A window's change read then is no work.
#[test]
fn a_resize_read_as_the_tab_lands_is_no_work() {
    with_a_starting_tab(|app, dir| {
        app.detach();
        app.runtime.inputs_read.fetch_add(1, Ordering::SeqCst);
        lands(app, dir);
        app.runtime.inputs_handled += 1;
        settle(app);
        let went = asked(app);
        end(app);
        assert!(went, "it stayed: {:?}", flash(app));
    });
}

/// A key taken after the wait's end, before the loop looks at the `^d` it
/// asked for: spyc stays, and the key is the user's.
#[test]
fn a_key_taken_just_after_the_waits_end_calls_it_off() {
    with_a_starting_tab(|app, dir| {
        app.detach();
        lands(app, dir);
        assert!(asked(app), "premise: it goes on");
        does(app, Some(super::key('j')));
        assert!(!app.settle_asked_handover(), "it handed over");
        assert!(!app.runtime.handover_state.held());
        settle(app);
        stayed(app, "a key just after the wait's end");
        end(app);
    });
}

/// One not yet taken then is taken first.
#[test]
fn a_key_read_just_after_the_waits_end_is_taken_first() {
    with_a_starting_tab(|app, dir| {
        app.detach();
        lands(app, dir);
        assert!(asked(app), "premise: it goes on");
        app.runtime.inputs_read.fetch_add(1, Ordering::SeqCst);
        assert!(!app.settle_asked_handover(), "it handed over");
        assert!(!app.runtime.handover_state.held());
        end(app);
    });
}

/// Work in another project, its tab in view, counts as any other.
#[test]
fn work_in_another_project_counts() {
    with_a_starting_tab(|app, dir| {
        let x = app.state.active;
        app.detach();
        let home = dir.join("yproj");
        std::fs::create_dir_all(&home).unwrap();
        let y = app.add_test_project(&home);
        app.make_active(y);
        does(app, Some(super::key('j')));
        lands(app, dir);
        let (went, said) = (asked(app), flash(app));
        app.make_active(x);
        end(app);
        assert!(!went, "it went on by itself");
        assert!(
            said.contains("has started") && said.contains("^d"),
            "{said:?}"
        );
    });
}

/// What a program hasn't read is asked about as the wait ends: a key typed
/// ahead of that question answers nothing.
#[test]
fn a_question_at_the_waits_end_is_answered_once_drawn() {
    with_a_starting_tab(|app, dir| {
        lands(app, dir);
        super::jar_unread::unreading_tab(app, dir);
        let binary = gate(dir, "b", &built_jar());
        jars_by(app, binary);
        assert!(app.open_pane_tab_in("cat", dir));
        app.detach();
        assert_ne!(notice(app), "", "premise: it waits: {:?}", flash(app));
        open(dir, "b");
        land(app);
        settle(app);
        let asks = |app: &App| matches!(&app.state.mode, Mode::Prompting(p) if p.prefix.contains("detach anyway?"));
        let asked_first = asks(app);
        let y = |app: &mut App| {
            app.runtime.inputs_handled += 1;
            app.handle_input(Event::Key(super::key('y'))).unwrap();
        };
        y(app);
        let still = (asks(app), asked(app));
        app.note_frame_drawn(app.runtime.inputs_handled);
        y(app);
        let went = asked(app);
        end_all(app);
        assert!(asked_first, "premise: it asks: {:?}", flash(app));
        assert_eq!(still, (true, false), "a key typed ahead answered it");
        assert!(went, "a y doesn't answer it");
    });
}

/// Typing at a prompt, in the list, as the tab lands: nothing is said over
/// the prompt, and spyc stays once it closes.
#[test]
fn a_prompt_typed_at_during_the_wait_keeps_spyc() {
    with_a_starting_tab(|app, dir| {
        app.detach();
        app.state.mode = Mode::Prompting(Prompt::shell(PromptKind::Command, ":"));
        does(app, Some(super::key('q')));
        lands(app, dir);
        assert!(!asked(app));
        app.state.mode = Mode::Normal;
        settle(app);
        stayed(app, "a prompt typed at");
        end(app);
    });
}

/// What runs `cat` as `V`'s editor does, in column `b`'s slot if `right`.
pub(super) fn an_editor(app: &mut App, dir: &Path, right: bool) {
    let wake = app.make_pane_wake();
    let context = app.view.project().context_path.clone();
    let editor = crate::pane::Pane::spawn("cat", 24, 80, dir, &context, wake).unwrap();
    let project = app.runtime.project_mut();
    if right {
        project.top_overlay_right = Some(editor);
    } else {
        project.top_overlay = Some(editor);
    }
}

pub(super) fn no_editor(app: &mut App) {
    let project = app.runtime.project_mut();
    let editors = [project.top_overlay.take(), project.top_overlay_right.take()];
    for mut editor in editors.into_iter().flatten() {
        editor.shutdown_reporting(std::time::Duration::from_millis(500), || {});
    }
}

/// An editor open in either column, in this project or another, refuses a
/// `^d` at once, a tab still starting or none, and says to close it first.
#[test]
fn an_open_editor_refuses_a_detach_at_once() {
    for right in [false, true] {
        for elsewhere in [false, true] {
            for starting in [false, true] {
                with_a_starting_tab(|app, dir| {
                    if !starting {
                        lands(app, dir);
                    }
                    an_editor(app, dir, right);
                    let x = app.state.active;
                    if elsewhere {
                        let home = dir.join("yproj");
                        std::fs::create_dir_all(&home).unwrap();
                        let y = app.add_test_project(&home);
                        app.make_active(y);
                    }
                    app.detach();
                    let _ = app.settle_asked_handover();
                    let (went, row, said) =
                        (app.runtime.handover_state.held(), notice(app), flash(app));
                    app.make_active(x);
                    no_editor(app);
                    if starting {
                        lands(app, dir);
                    }
                    end(app);
                    let when = format!("right {right}, elsewhere {elsewhere}, starting {starting}");
                    assert!(!went, "{when}: the editor would end");
                    assert_eq!(row, "", "{when}: it waits");
                    assert!(
                        said.starts_with("can't detach: close ") && said.contains(" first"),
                        "{when}: {said:?}"
                    );
                });
            }
        }
    }
}

/// An editor opened during the wait and still open, or closed again, as the
/// tab lands: spyc stays either way, and the editor runs on.
#[test]
fn an_editor_opened_during_the_wait_runs_on() {
    for closed_again in [false, true] {
        with_a_starting_tab(|app, dir| {
            app.detach();
            does(app, Some(super::key('V')));
            an_editor(app, dir, false);
            if closed_again {
                no_editor(app);
            }
            lands(app, dir);
            stayed(app, "an editor opened");
            app.detach();
            let went = asked(app);
            no_editor(app);
            end(app);
            assert_eq!(went, closed_again, "{:?}", flash(app));
        });
    }
}

/// Another spyc's request over an open editor is refused at once, tab
/// starting or not.
#[test]
fn another_spycs_request_over_an_editor_is_refused_at_once() {
    with_a_starting_tab(|app, dir| {
        app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
            "ANISE",
            dir.join("ANISE.sock"),
        ));
        an_editor(app, dir, false);
        let (tx, rx) = std::sync::mpsc::channel();
        let answer = ReleaseAnswer::written();
        app.serve_mcp(McpCommand::Release { answer }, tx);
        let answer = rx.try_recv();
        no_editor(app);
        lands(app, dir);
        end(app);
        assert!(
            matches!(&answer, Ok(McpResponse::Error { message }) if message.contains("close ")),
            "{answer:?}"
        );
        assert!(!app.runtime.released);
    });
}

/// An `:upgrade` in place over an open editor is refused at once.
#[test]
fn an_upgrade_in_place_over_an_editor_is_refused() {
    with_a_starting_tab(|app, dir| {
        lands(app, dir);
        app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
            "ANISE",
            dir.join("ANISE.sock"),
        ));
        let older = dir.join("older");
        std::fs::write(&older, "").unwrap();
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(&older);
        an_editor(app, dir, false);
        app.upgrade();
        let (went, said) = (app.state.should_quit, flash(app));
        no_editor(app);
        end(app);
        assert!(!went, "the editor would end");
        assert!(said.starts_with("can't upgrade: close "), "{said:?}");
    });
}

/// A quit over an open editor, with nothing else running, asks: its words
/// would go with it.
#[test]
fn a_quit_over_an_open_editor_asks() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = App::test_app(dir.path().to_path_buf());
        an_editor(&mut app, dir.path(), false);
        app.request_quit();
        let warned = flash(&app);
        let _ = app.dispatch_command("q");
        let (quit, asks) = (
            app.state.should_quit,
            matches!(&app.state.mode, Mode::Prompting(p) if p.prefix.contains("quit anyway?")),
        );
        no_editor(&mut app);
        assert!(!quit && asks, "it quit without a question");
        assert!(warned.contains("open"), "{warned:?}");
    });
}

/// What the user types here refuses another spyc's request that waits, which
/// gets the session when it asks again.
#[test]
fn what_is_typed_while_a_request_waits_refuses_it() {
    with_a_release_asked(|app, dir, rx| {
        focus_pane(app, true);
        does(app, Some(super::key('j')));
        lands(app, dir);
        let answer = rx.try_recv();
        end(app);
        assert!(
            matches!(&answer, Ok(McpResponse::Error { message }) if message.contains("ask again")),
            "{answer:?}"
        );
        assert!(!app.runtime.released, "it was let go");
    });
}

/// A key not yet taken as the tab lands holds that request until it is.
#[test]
fn a_key_not_yet_taken_holds_a_request_that_waits() {
    with_a_release_asked(|app, dir, rx| {
        app.runtime.inputs_read.fetch_add(1, Ordering::SeqCst);
        lands(app, dir);
        assert!(rx.try_recv().is_err(), "answered over a key not yet taken");
        app.runtime.inputs_handled += 1;
        settle(app);
        let answer = rx.try_recv();
        end(app);
        assert!(matches!(answer, Ok(McpResponse::Ok { .. })), "{answer:?}");
    });
}

/// A tab closed while it starts, its start not yet ended: a `^d`, asked
/// before or after, waits for that start, says so, and `Esc` and `^c` stop it.
#[test]
fn a_closed_tabs_start_is_waited_for_and_the_wait_stops() {
    for before in [false, true] {
        for key in [ESC, ctrl('c')] {
            let dir = short_dir();
            crate::state::with_state_root(dir.path(), || {
                let mut app = jar_app(dir.path(), built_jar(), HOLD);
                let app = &mut app;
                app.state.session_name = Some("ANISE".into());
                assert!(app.open_pane_tab_in("cat", dir.path()));
                land(app);
                jars_by(app, gate(dir.path(), "a", &built_jar()));
                assert!(app.open_pane_tab_in("cat", dir.path()));
                focus_pane(app, false);
                if before {
                    app.detach();
                }
                app.close_active_tab_now();
                if !before {
                    app.detach();
                }
                settle(app);
                let (went, row) = (asked(app), notice(app));
                let stopped = app.input_held_for_handover(Some(&key));
                let said = flash(app);
                app.end_closed_starts("detach");
                settle(app);
                let went_later = asked(app);
                end(app);
                assert!(!went, "it left with a closed tab's start going");
                assert!(row.contains("closed tab"), "{row:?}");
                assert!(stopped, "{key:?} didn't stop it");
                assert!(said.contains("spyc stays"), "{said:?}");
                assert!(!went_later, "it went after {key:?}");
            });
        }
    }
}

/// Another spyc's request waits for it too, and is refused at its end.
#[test]
fn a_request_isnt_granted_with_a_closed_tabs_start_going() {
    with_a_release_asked(|app, _, rx| {
        app.close_active_tab_now();
        settle(app);
        assert!(
            !app.runtime.released,
            "let go with a closed tab's start going"
        );
        settle_at_end(app);
        let answer = rx.try_recv();
        app.end_closed_starts("detach");
        assert!(
            matches!(&answer, Ok(McpResponse::Error { message }) if message.contains("closed tab")),
            "{answer:?}"
        );
        assert!(!app.runtime.released);
    });
}

/// What asks for a handover from elsewhere and can't wait, as `spyc attach`'s
/// `:upgrade` can't, is told no over a start under way, a closed tab's too,
/// and over an editor.
#[test]
fn what_cant_wait_is_told_why_there_can_be_no_handover_now() {
    with_a_starting_tab(|app, dir| {
        let starting = app.cant_go_now();
        app.close_active_tab_now();
        let closed = app.cant_go_now();
        eventually("the closed tab's start to give up", || {
            app.apply_pane_starts();
            app.cant_go_now().is_none()
        });
        an_editor(app, dir, false);
        let editor = app.cant_go_now();
        no_editor(app);
        for (why, want) in [
            (starting, "still starting"),
            (closed, "a closed tab's start hasn't ended"),
            (editor, "close the editor first"),
        ] {
            let why = why.unwrap_or_default();
            assert!(why.contains(want), "{want:?}: {why:?}");
        }
    });
}

/// After 60 s the message says what helps: closing the tab, then `:detach`, which asks
/// for no second press.
#[test]
fn the_waits_end_says_what_helps() {
    with_a_starting_tab(|app, dir| {
        app.detach();
        settle_at_end(app);
        let said = flash(app);
        lands(app, dir);
        end_all(app);
        assert!(
            said.ends_with("spyc stays: close it, then :detach"),
            "{said:?}"
        );
    });
}

/// The same, a tab in view closed as it says: `^d` then goes.
#[test]
fn closing_the_stuck_tab_then_detaching_goes() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), HOLD);
        let app = &mut app;
        app.state.session_name = Some("ANISE".into());
        assert!(app.open_pane_tab_in("cat", dir.path()));
        land(app);
        jars_by(app, gate(dir.path(), "never", &built_jar()));
        assert!(app.open_pane_tab_in("cat", dir.path()));
        app.detach();
        settle_at_end(app);
        app.close_active_tab_now();
        app.detach();
        eventually(
            "the closed tab's start to give up, and the ^d to go",
            || {
                app.apply_pane_starts();
                settle(app);
                asked(app)
            },
        );
        assert_eq!(tabs(app).len(), 1);
        end(app);
    });
}
