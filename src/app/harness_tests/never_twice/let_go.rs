//! A session picked while another spyc, which no saved session says owns a
//! jar of it, is letting that jar go (#2226): one that took it a moment ago
//! and hasn't saved yet, or that a giver's death left holding it.

use super::*;
use crate::state::sessions::elsewhere;

/// Whether the pick's tab has its jar, or was left detached.
fn settled(app: &mut App) -> bool {
    app.apply_pane_starts();
    app.state.session_pick.is_none()
        && (app.runtime.project_mut().pane_tabs.as_ref())
            .is_some_and(|tabs| !tabs.active().starting())
}

/// The jar let go a moment after the pick is taken back by it: its tab is
/// live, on the program it ran, started once.
#[test]
fn a_pick_takes_back_a_jar_another_spyc_lets_go_a_moment_later() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let saved = saved_tab(&mut app, dir.path(), &socket);
        let token = token_of(&app, &socket);
        crash_away(&mut app, &socket);
        elsewhere::save_here(1, "LET_GO_LATER", dir.path(), vec![saved]);
        let mut other = OtherSpyc::owning(&socket, &token);
        let all = crate::state::sessions::load_manifests();
        let judged = app.judge_sessions(&all);
        assert_eq!(judged, [None], "premise: the jar is asked");
        app.open_session_picker("sessions", all, judged);
        let _ = app.pick_session(0);
        // What the jar says while the other owns it, asked before the pick and
        // after it: a pick made on that leaves its tab for the other.
        for _ in 0..30 {
            app.wait_for_judged_sessions(Duration::from_millis(100));
            let _ = app.apply_sessions_judged();
            if app.state.session_pick.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if app.state.session_pick.is_none() {
            eventually("the pick's tab settled", || settled(&mut app));
        }
        other.let_go();
        eventually("the pick made and its tab settled", || {
            app.wait_for_judged_sessions(Duration::from_millis(50));
            let _ = app.apply_sessions_judged();
            settled(&mut app)
        });
        assert!(
            !tabs(&mut app).active().detached(),
            "the tab was left detached: {}",
            held_text(&mut app)
        );
        assert_eq!(starts(dir.path()), vec![first], "started once");
        end(&mut app);
    });
}
