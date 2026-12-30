//! A tab on another host in a copy of a session: the program there is the
//! original's.

use super::*;
use crate::pane::jar::start_mark::AskedMarks;
use crate::state::sessions::Judged;
use std::collections::HashSet;

/// #2834: a jar on another host is sent fewer snapshots once its tab knows that
/// its log keeps enough: at once for one it started, and soon after for one it
/// took back, which may be an older spyc's.
#[test]
fn a_remote_tab_knows_what_its_jars_log_keeps() {
    let Some(scene) = Scene::new("rt-log") else {
        return;
    };
    scene.run(|scene| {
        let keeps = |app: &mut App| {
            let sink = tabs(app).active().host.snapshot_sink();
            sink.expect("a tab in a jar").log_keeps()
        };
        let mut app = scene.app();
        scene.tab(&mut app);
        assert_eq!(keeps(&mut app), 6 << 20, "a jar just started");
        let (manifest, _) = saved(&mut app);
        crate::remote::ssh::hosts().end(scene.name);
        tabs(&mut app).active().host.sever_jar();
        std::mem::forget(app);

        let mut app = scene.app();
        app.restore_session(&manifest);
        land(&mut app);
        eventually("the jar taken back to say what its log keeps", || {
            keeps(&mut app) == 6 << 20
        });
        app.close_active_tab_now();
        app.see_closes_out("test");
    });
}

/// The copy starts nothing by itself and its save names no jar there, so a
/// later restore of that takes nothing back. `^a R` starts another on that
/// host, with no look on this machine for the original's, which its own
/// restore takes back.
#[test]
fn a_copy_leaves_the_originals_program_on_its_host() {
    let Some(scene) = Scene::new("rt-copy") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let first = scene.tab(&mut app);
        let (original, _) = saved(&mut app);
        crate::remote::ssh::hosts().end(scene.name);
        tabs(&mut app).active().host.sever_jar();
        std::mem::forget(app);

        let mut app = scene.app();
        let runs = Judged::running(&original);
        app.restore_session_judged(&original, &runs, &HashSet::new(), AskedMarks::default());
        for own_record in [false, true] {
            assert!(shown(&mut app).contains("it is in a copy"), "{own_record}");
            let (copy, tab) = saved(&mut app);
            let there = tab.remote.expect("saved as a tab on its host");
            assert_eq!((&*there.host, &*there.socket), ("rt-copy", ""));
            assert_eq!(scene.start(1), first);
            app = scene.app();
            app.restore_session(&copy);
        }
        restart(&mut app);
        lands_jarred(&mut app);
        let second = scene.start(2);
        app.close_active_tab_now();
        app.see_closes_out("test");
        assert!(!alive(second), "premise: the copy's own has ended");
        assert!(alive(first), "the copy ended the original's program");

        let mut app = scene.app();
        app.restore_session(&original);
        lands_jarred(&mut app);
        assert_eq!(scene.start(2), second, "started beside the original's");
        assert!(alive(first));
        app.close_active_tab_now();
        app.see_closes_out("test");
        assert!(!alive(first), "it wasn't taken back");
    });
}
