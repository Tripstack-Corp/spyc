//! G8h (#1448): a tab taken back from its jar knows which process group turned
//! the kitty keyboard flags on from the jar (`kitty_owner` in its
//! description), not from the group in front when spyc first looks, so keys
//! go to the program by those flags only while that group is in front.

use super::jar_start::{built_jar, end, jar_app, land, short_dir, shows, tabs, type_into};
use super::*;

/// End the tab's connection as its jar does a lapsed lease, and wait until
/// spyc sees it.
fn lapse(app: &mut App) {
    tabs(app).active().host.sever_jar();
    super::jar_start::eventually("the tab's lease lapsed", || {
        app.drain_pane_output();
        tabs(app).active().lease_lapsed()
    });
}

/// The group the tab's jar says turned the kitty keyboard flags on, once
/// its description names one: the jar has read the program's push.
fn jars_kitty_owner(app: &mut App) -> String {
    let socket = tabs(app)
        .active()
        .jar_socket()
        .expect("a jarred tab")
        .to_path_buf();
    let mut owner = None;
    super::jar_start::eventually("the jar to name the kitty flags' owner", || {
        owner = crate::pane::jar::place::describe(&socket)
            .ok()
            .and_then(|fields| {
                fields
                    .into_iter()
                    .find(|(k, _)| k == spyc_jar::state::KITTY_OWNER)
            })
            .map(|(_, v)| v);
        owner.is_some()
    });
    owner.expect("the jar names an owner")
}

/// A job turns the kitty keyboard flags on and ends without turning them off,
/// as a crash would, and its shell is back in front. Taken back from its jar,
/// the tab sends the shell keys the legacy way: Shift+Enter reaches it as a
/// plain Enter, never as `CSI 13;2u`, which a shell can't read. (Not a job
/// stopped with `^Z`: a shell that isn't interactive never goes on past a
/// job that stops, so the job ends here, its group gone, the same mismatch.)
#[test]
fn a_tab_taken_back_sends_its_shell_legacy_keys_whoever_left_the_flags_on() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let script = dir.path().join("kitty-job.sh");
        std::fs::write(
            &script,
            "set -m\nsh -c 'printf \"\\033[>1u\"; echo PUSHED; read line; exit 0'\necho BACK\nexec cat -v\n",
        )
        .unwrap();
        assert!(app.open_pane_tab_in(&format!("sh {}", script.display()), dir.path()));
        land(&mut app);
        shows(&mut app, "PUSHED");
        type_into(&mut app, b"\n");
        shows(&mut app, "BACK");
        let owner = jars_kitty_owner(&mut app);

        lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "its jar was taken back");
        // The pane lands before its replay is parsed (#1746): the flags are in
        // force once the shell's line after the job is drawn again.
        shows(&mut app, "BACK");
        assert_eq!(
            jars_kitty_owner(&mut app),
            owner,
            "the jar kept the flags' owner across the take-back"
        );
        assert_ne!(
            tabs(&mut app).active().kitty_keyboard_flags(),
            0,
            "the flags the job left on came back with the pane"
        );

        let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
        tabs(&mut app).active_mut().send_key(shift_enter).unwrap();
        type_into(&mut app, b"marker\r");
        shows(&mut app, "marker");
        let screen = tabs(&mut app)
            .active()
            .with_screen(crate::pane::engine::TerminalScreen::contents);
        assert!(
            !screen.contains("13;2u"),
            "the shell was sent a kitty-encoded key: {screen:?}"
        );
        end(&mut app);
    });
}
