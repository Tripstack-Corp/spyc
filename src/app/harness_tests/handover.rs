//! `^d`'s handover, whose session jar fails to start (D2 of the 3.0
//! review): spyc stays with its tabs, each still linked to its jar, none let
//! go before the start has landed.

use super::jar_start::{
    WAIT, built_jar, jar_app, live_tab, script, short_dir, shows, tabs, type_into,
};
use super::*;

/// The session's jar fails to start: the tab still carries what's typed to
/// its program and back, its link never cut, so nothing let it go to be
/// taken back.
#[test]
fn a_handover_whose_jar_fails_to_start_leaves_each_tab_linked() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        live_tab(&mut app, dir.path());
        app.state.session_name = Some("ANISE".into());
        let failing = script(dir.path(), "failing-jar", "exit 1\n");
        app.runtime
            .jar_place
            .as_mut()
            .expect("jar_app gives the app a place")
            .binary = failing;
        app.prepare_handover();
        assert!(
            app.runtime.handover_starts.wait(WAIT + WAIT),
            "the session jar's start never landed"
        );
        app.apply_handover_starts();
        assert!(!app.state.should_quit, "spyc left its loop");
        assert!(!app.runtime.released, "the session was let go");
        assert!(!tabs(&mut app).active().adopted(), "the tab was taken back");
        type_into(&mut app, b"still-linked\r");
        shows(&mut app, "still-linked");
    });
}

/// #1395: what a Lua script asks for, landing while `^d`'s session jar
/// starts, is dropped, as keys are: the spyc there restores the session as
/// saved, so a filter set, a directory changed or a tab opened then would be
/// lost, and a tab let go at the handover missing from the session.
#[test]
#[ignore = "red until #1395 and fix/handover-lua-1395"]
fn a_lua_request_landing_while_the_sessions_jar_starts_is_dropped() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app(dir.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        app.runtime.pane_wake_tx = Some(tx.clone());
        app.runtime.lua = Some(crate::lua::LuaWorker::spawn(move || {
            let _ = tx.send(Message::Wake(Wake::Lua));
        }));
        let config = dir.join("config");
        std::fs::create_dir_all(config.join("lua")).unwrap();
        std::fs::create_dir(dir.join("sub")).unwrap();
        // A filter, which `execute_mcp_command` refuses meanwhile, and a `:`
        // command and a `:cd`, which nothing did.
        std::fs::write(
            config.join("lua").join("narrow.lua"),
            "spyc.filter('*.txt'); spyc.cmd('limit *.md'); spyc.cmd('cd sub')",
        )
        .unwrap();
        crate::state::with_config_root(&config, || app.apply_lua_binding("narrow"));
        // `^d`'s handover under way: its session jar starting.
        app.runtime.handover_starting = true;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let effects = loop {
            let (landed, effects) = app.handle_lua_done();
            if landed {
                break effects;
            }
            assert!(
                std::time::Instant::now() < until,
                "the script never finished"
            );
            let _ = rx.recv_timeout(std::time::Duration::from_millis(50));
        };
        assert!(effects.is_empty(), "the script's request ran: {effects:?}");
        assert_eq!(
            app.state.cur().temp_filter,
            None,
            "a Lua request changed the session while its jar started"
        );
    });
}
