//! #1792: a second restart while a restart's start is in flight, its program
//! started and its pane not yet landed, starts nothing beside it; and a tab
//! whose new jar refused spyc's hello, the program it started running on,
//! starts nothing unchecked on `^a R` or on a restore.

use super::*;
use crate::app::pane_tabs::TabSlot;

/// The pids of `all` that run.
fn live(all: &[i32]) -> Vec<i32> {
    all.iter().copied().filter(|p| runs(*p)).collect()
}

/// `^a R` twice: each restart's jar has its own socket, so no lock keeps the
/// second out.
#[test]
fn a_second_restart_while_a_jarred_restart_starts_starts_no_copy_beside_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _) = marked_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        app.handle_key(key('y')).unwrap();
        eventually("the first restart's program to start", || {
            starts(dir.path()).len() >= 2
        });
        let _a = Ends(starts(dir.path()));
        assert!(
            tabs(&mut app).active().starting(),
            "premise: not landed yet"
        );
        let earlier = tabs(&mut app).active().earlier();
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        let mut seen = 0;
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(100));
            seen = seen.max(live(&starts(dir.path())).len());
        }
        let all = starts(dir.path());
        let _all = Ends(all.clone());
        app.apply_pane_starts();
        assert!(
            seen <= 1,
            "two copies at once: started {all:?}; the second looked for {earlier:?}"
        );
    });
}

/// A new tab's jar starts its program and spyc's hello to it is refused (a
/// `Refusal`), so spyc ends the jar; the program, which ignores the hangup,
/// runs on. Then ^a R (restore false), or a save, a crash and spyc -r
/// (restore true), must not start a second copy unchecked.
fn after_a_refused_hello(restore: bool) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let began = dir.path().join("began");
        let jar = crate::app::harness_tests::jar_start::script(
            dir.path(),
            "refusing-jar",
            &format!(
                "echo $$ >> '{began}'\n{program} &\nexec tail -f /dev/null\n",
                began = began.display(),
                program = hup_ignoring(dir.path()),
            ),
        );
        let jars = || -> Vec<i32> {
            std::fs::read_to_string(&began)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .collect()
        };
        let mut app = jar_app(dir.path(), jar, Duration::from_secs(3));
        assert!(app.open_pane_tab_in("sh -c 'exec cat'", dir.path()));
        let id = tabs(&mut app).active_info().id.clone();
        let socket = app.runtime.jar_place.as_ref().unwrap().socket(&id);
        eventually("the jar and its program began", || {
            !jars().is_empty() && !starts(dir.path()).is_empty()
        });
        let _jars = Ends(jars());
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        let listening = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let (mut conn, _) = listening.accept().unwrap();
        let hello = spyc_jar::proto::read_msg(&mut conn);
        assert!(
            matches!(hello, Ok(Some(spyc_jar::proto::Msg::Hello { .. }))),
            "premise: a hello"
        );
        spyc_jar::proto::write_msg(
            &mut conn,
            &spyc_jar::proto::Msg::Refused {
                reason: spyc_jar::proto::reason::INVALID,
                why: "refused".into(),
            },
        )
        .unwrap();
        land(&mut app);
        drop(conn);
        drop(listening);
        let _ = std::fs::remove_file(&socket);
        eventually("spyc ended its jar", || {
            u32::try_from(jars()[0]).is_ok_and(|p| crate::pane::jar::process_of(p).is_none())
        });
        assert!(alive(first), "premise: the program outlived its jar");
        app.drain_pane_output();
        let label = tabs(&mut app)
            .active_info()
            .label
            .as_given(crate::pane::tabs::AsGiven::ForTest)
            .to_owned();
        let earlier = tabs(&mut app).active().earlier();
        let before = held_text(&mut app).replace('\n', "");
        let mut state = String::new();
        if restore {
            let saved = {
                let tabs = tabs(&mut app);
                let i = tabs.active_index();
                let mut claims = std::collections::HashMap::default();
                crate::app::session::claimed_saved_tab(&tabs.tabs()[i], &mut claims, None)
            };
            state = format!(
                "saved program_state {:?} socket {:?} program {:?}",
                saved.program_state, saved.jar_socket, saved.jar_program
            );
            // A crash: the tab goes with spyc.
            std::mem::forget(app.runtime.project_mut().pane_tabs.take());
            assert!(app.spawn_pane_tab(
                &saved.command,
                dir.path(),
                TabSlot::Append,
                None,
                Some(&saved),
                None,
            ));
        } else {
            app.restart_active_tab();
            if restart_asked(&app) {
                app.handle_key(key('y')).unwrap();
            }
        }
        eventually("the start to start or say why it didn't", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1
                || format!(
                    "{}{}",
                    held_text(&mut app),
                    app.flash_text().unwrap_or_default()
                )
                .replace('\n', "")
                .contains("nothing was started")
        });
        let shown = format!(
            "{} | flash: {}",
            held_text(&mut app).replace('\n', ""),
            app.flash_text().unwrap_or_default()
        );
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        let _later_jars = Ends(jars());
        assert_eq!(
            all,
            vec![first],
            "a second copy started beside the first, which runs; the tab read {label:?} \
             ({before}) and looked for {earlier:?}; {state}: {shown}"
        );
    });
}

/// `^a R` on the tab.
#[test]
fn a_restart_after_a_jar_that_refused_its_hello_starts_no_second_copy() {
    after_a_refused_hello(false);
}

/// A save, a crash and a restore.
#[test]
fn a_restore_after_a_jar_that_refused_its_hello_starts_no_second_copy() {
    after_a_refused_hello(true);
}
