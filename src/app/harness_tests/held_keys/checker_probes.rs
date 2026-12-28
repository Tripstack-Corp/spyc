//! A checker's single questions of what a starting tab holds. Each says what
//! somebody would expect, so one that fails is a finding, not a mistake.

use super::super::clicks::{drawn_at, mouse};
use super::super::jar_start::{lapse, shows};
use super::*;
use crate::pane::tabs::PendingResumeSend;
use crossterm::event::MouseEventKind;
use std::time::Duration;

/// The wheel over a starting codex types nothing into it: nobody pressed `^t`.
#[test]
fn the_wheel_over_a_starting_codex_types_nothing() {
    let _lock = crate::mouse_test_lock();
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        app.view.term_size = (100, 30);
        crate::set_mouse_capture_for_test(true);
        go(dir.path(), "codex");
        let body = asks_once_let_and_copies_to(
            &dir.path().join("codex.go"),
            "\\033[?2004h",
            &dir.path().join("codex-read"),
        );
        let program = script(dir.path(), "codex", &body).display().to_string();
        assert!(app.open_pane_tab_in(&program, dir.path()));
        shows(&mut app, "Starting this tab's jar");
        let mut ctx = RunCtx::for_test();
        app.handle_restore_resumes(ctx.last_context_write, &mut ctx);
        let at = drawn_at(&mut app, "Starting this tab");
        for _ in 0..12 {
            for effect in mouse(&mut app, MouseEventKind::ScrollUp, at) {
                if let crate::app::Effect::SendToPane { target, input, .. } = effect {
                    app.execute_pane_input(target, input, None, None);
                }
            }
        }
        let held = tabs(&mut app).active().held_bytes();
        crate::set_mouse_capture_for_test(false);
        open_gate(dir.path());
        all_land(&mut app);
        types(&mut app, ".");
        let read = read_to(&mut app, dir.path(), "codex-read", b".");
        end(&mut app);
        assert_eq!((held, read.as_str()), (0, "."));
    });
}

/// Lines pasted into a starting tab stay marked though its jar ends the lease
/// before the program has asked for marks.
#[test]
fn lines_pasted_early_stay_marked_through_a_lapse() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        let program = reader(dir.path(), "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        paste(&mut app, "one\ntwo");
        types(&mut app, ".");
        open_gate(dir.path());
        all_land(&mut app);
        is_raw(dir.path(), "a");
        assert!(tabs(&mut app).active().holds_input(), "premise: it waits");
        lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "premise: it is taken back");
        all_land(&mut app);
        // Long enough for what no longer waits to go.
        for _ in 0..50 {
            pass(&mut app);
            std::thread::sleep(Duration::from_millis(20));
        }
        go(dir.path(), "a");
        let read = read_to(&mut app, dir.path(), "a", b".");
        end(&mut app);
        assert_eq!(read, "\x1b[200~one\ntwo\x1b[201~.");
    });
}

/// What was typed early goes after the `/resume`, the lease ended before that
/// was typed or not.
#[test]
fn a_resume_goes_first_through_a_lapse() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        go(dir.path(), "a");
        let program = reader(dir.path(), "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        let mut at = RunCtx::for_test().last_context_write;
        tabs(&mut app).tabs_mut()[0].info.pending_resume_send = Some(PendingResumeSend::Text {
            sid: "sid".into(),
            after: at,
        });
        types(&mut app, "typed.");
        open_gate(dir.path());
        all_land(&mut app);
        is_raw(dir.path(), "a");
        lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "premise: it is taken back");
        all_land(&mut app);
        let got = dir.path().join("a");
        eventually("the program to read all it was typed", || {
            at += Duration::from_secs(5);
            app.send_pending_resumes(at);
            pass(&mut app);
            let read = std::fs::read_to_string(&got).unwrap_or_default();
            read.contains('.') && read.contains("sid\r")
        });
        let read = std::fs::read_to_string(&got).unwrap();
        end(&mut app);
        assert_eq!(read, "/resume sid\rtyped.");
    });
}
