//! What spyc says may be unread of a remote tab's input (#2182): only what its
//! jar hasn't answered for. Whether its program has read the rest, nothing here
//! can tell, so nothing is said of it.

use super::*;

/// A tab whose program echoes, typed into twice, and its jar given it all.
fn typed_into(scene: &Scene, app: &mut App) {
    scene.tab(app);
    for line in ["first", "second"] {
        type_into(app, format!("{line}\r").as_bytes());
        shows(app, line);
    }
    eventually("the jar to have what was typed", || {
        !tabs(app).active().host.input_writing()
    });
}

/// Keys the jar has had since long ago hold up nothing: neither `^d` asks for
/// them nor is the tab or its project kept from moving.
#[test]
fn keys_given_to_the_jar_hold_up_no_move() {
    let Some(scene) = Scene::new("rt-read") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        typed_into(scene, &mut app);
        assert_eq!(app.unread_input(), None, "^d asks");
        assert_eq!(app.tab_to_move(""), Some(0), "{:?}", app.flash_text());
        let all = crate::app::detach::unread_tab(tabs(&mut app).tabs());
        assert_eq!(all, None, ":detach project is refused");
        let mut said = Vec::new();
        app.wait_for_reads(&mut said);
        assert_eq!(String::from_utf8_lossy(&said), "");
        scene.close(&mut app);
    });
}

/// A key not yet given to the jar, the link standing still, is asked about.
#[test]
fn a_key_still_on_its_way_to_the_jar_is_asked_about() {
    let Some(mut scene) = Scene::new("rt-unsent") else {
        return;
    };
    scene.keepalive = 60;
    scene.run(|scene| {
        let mut app = scene.app();
        typed_into(scene, &mut app);
        let link = scene.ssh.stall_link();
        type_into(&mut app, b"x");
        eventually("the key to be on its way", || {
            tabs(&mut app).active().host.input_writing()
        });
        assert!(app.unread_input().is_some(), "^d doesn't ask");
        assert_eq!(app.tab_to_move(""), None);
        drop(link);
        shows(&mut app, "x");
        eventually("the key to be had", || app.unread_input().is_none());
        scene.close(&mut app);
    });
}

/// What is typed as the host starts the tab goes to its program there once
/// it runs, whole and once, ahead of what is typed after.
#[test]
fn keys_typed_as_a_remote_tab_starts_reach_its_program() {
    let Some(scene) = Scene::new("rt-typed-early") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let read = scene.dir.path().join("read");
        let program = format!(
            "echo \"$$ $HOME $PWD\" >> {}; exec cat > {}",
            scene.noted().display(),
            read.display()
        );
        let effects = app.dispatch_command(&format!("tab @{} {program}", scene.name));
        assert!(effects.is_empty(), "{effects:?}");
        assert!(tabs(&mut app).active().starting(), "premise: it starts");
        type_into(&mut app, b"early-");
        land(&mut app);
        type_into(&mut app, b"late\r");
        eventually("the program to read the line", || {
            app.apply_pane_starts();
            app.drain_pane_output();
            std::fs::read_to_string(&read).is_ok_and(|read| read.ends_with('\n'))
        });
        assert_eq!(std::fs::read_to_string(&read).unwrap(), "early-late\n");
        scene.close(&mut app);
    });
}
