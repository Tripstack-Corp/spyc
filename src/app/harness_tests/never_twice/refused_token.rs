//! A restore whose start is refused beside a jar that still runs keeps that
//! jar's token (#2512), so once the jar can be reached again `^a R` can end
//! its program there and start it again.

use super::*;

/// #2512: `spyc -r` of a save that names neither the jar's process nor its
/// program, the jar's socket and lock file gone for a moment as a logout's
/// cleanup leaves them. Nothing starts, and the jar's token stays. Once the jar
/// has put its files back, `^a R` asks, and `y` ends the program in its jar,
/// then starts it again: it doesn't take the tab back.
#[test]
fn a_restore_refused_beside_a_running_jar_keeps_its_token_for_ctrl_a_r() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let checking = checking_every(dir.path(), 50);
        let mut app = jar_app(dir.path(), checking, crate::pane::jar::place::HOLD);
        let scene = relogin(&mut app, dir.path(), true);
        let token = std::fs::read(token_of(&app, &scene.socket)).expect("premise: its token");
        let mut saved = saved_session();
        let mut edited = 0;
        for tab in saved.projects.iter_mut().flat_map(|p| &mut p.tabs) {
            tab.jar_process = None;
            tab.jar_program = None;
            edited += 1;
        }
        assert_eq!(edited, 1, "premise: one tab is saved");
        // The restore reads the session's file again as it claims it.
        crate::state::sessions::save_session(&saved).unwrap();
        app.restore_session(&saved);
        eventually("the restored tab to be refused, or start a copy", || {
            app.apply_pane_starts();
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            let tab = tabs(&mut app).active();
            starts(dir.path()).len() > 1 || (!tab.starting() && tab.is_closed())
        });
        let shown = all_shown(&mut app);
        assert_eq!(starts(dir.path()), vec![scene.first], "{shown}");
        assert_eq!(
            std::fs::read(token_of(&app, &scene.socket)).ok(),
            Some(token),
            "the refused start took the running jar's token: {shown}"
        );
        rustix::process::kill_process(scene.jar_pid(), rustix::process::Signal::CONT).unwrap();
        eventually("the jar to put its files back", || {
            jar_says(&scene.socket, "pid") == Some(scene.jar.to_string())
        });
        app.state.flash = None;
        app.restart_active_tab();
        assert!(
            restart_asked(&app),
            "^a R asks first; it says {:?}",
            app.flash_text()
        );
        assert!(
            alive(scene.first),
            "its program was ended before the answer"
        );
        app.handle_key(key('y')).unwrap();
        eventually("its program started again", || {
            app.apply_pane_starts();
            app.drain_pane_output();
            starts(dir.path()).len() == 2
        });
        assert!(!alive(scene.first), "its program ran twice");
        end(&mut app);
    });
}
