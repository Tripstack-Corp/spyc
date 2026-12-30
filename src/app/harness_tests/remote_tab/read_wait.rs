//! `^d` waits in the loop for input still on its way to another host, and the
//! link drops meanwhile: what never went is asked about, not left behind.

use super::stall::{keeping, lines_in, turn};
use super::*;
use crate::app::run::RunCtx;

fn question(app: &App) -> Option<String> {
    match &app.state.mode {
        Mode::Prompting(p) => Some(p.prefix.clone()),
        Mode::Normal => None,
    }
}

#[test]
fn a_link_lost_in_the_wait_has_the_detach_ask_again() {
    let Some(mut scene) = Scene::new("rt-read-wait") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        app.state.session_name = Some("ANISE".into());
        let (pid, typed) = keeping(scene, &mut app);
        let link = scene.ssh.stall_link();
        // An Enter goes alone, so what follows waits behind it.
        type_into(&mut app, b"\r");
        eventually("the first to be on its way", || {
            tabs(&mut app).active().host.input_writing()
        });
        type_into(&mut app, b"two\r");
        app.leave(true);
        assert!(question(&app).is_some(), "premise: it asks");
        app.handle_leave_confirm_key(key('y'));
        assert!(app.settle_asked_handover());
        let looks = |app: &mut App| {
            let mut ctx = RunCtx::for_test();
            app.settle_read_wait(ctx.last_refresh, &mut ctx)
        };
        looks(&mut app);
        let row = app.start_wait_notice().unwrap_or_default();
        assert!(row.contains("waiting for") && row.contains('@'), "{row:?}");
        scene.unreachable();
        drop(link);
        eventually("the detach to ask again", || {
            turn(&mut app);
            looks(&mut app);
            assert!(!app.runtime.handover_state.asked, "it went without asking");
            question(&app).is_some()
        });
        let asks = question(&app).unwrap_or_default();
        assert!(asks.contains("hasn't read all its input"), "{asks:?}");
        app.handle_leave_confirm_key(key('n'));
        scene.note_way(None, &[]);
        eventually("the program to have what waited", || {
            turn(&mut app);
            lines_in(&typed).last().is_some_and(|l| l == "two")
        });
        assert_eq!(scene.start(1), pid, "another copy was started");
        scene.close(&mut app);
    });
}
