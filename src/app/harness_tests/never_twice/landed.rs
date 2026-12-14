//! What refuter round 4b's second round found (#1792): a start whose own
//! jar may run a program other than the one it replaced must not name the
//! replaced one. A restart whose new jar started its program and then
//! refused spyc's hello, or died before welcoming it, and a restore of a
//! save taken mid-restart left `[detached]` at the restart's own jar, start
//! no copy beside the program that jar started, on `^a R` or on a restore.

use super::*;
use crate::app::pane_tabs::TabSlot;

/// Notes the copies started in `dir`, and those of them running, whenever
/// more run at once than `most` holds.
fn note_running(dir: &Path, most: &mut (Vec<i32>, Vec<i32>)) {
    let all = starts(dir);
    let now: Vec<i32> = all.iter().copied().filter(|p| runs(*p)).collect();
    if now.len() > most.1.len() {
        *most = (all, now);
    }
}

/// Waits for the start just asked for to start a copy past the `before`
/// started already, or to say why it started nothing, then watches a
/// moment more: the copies started, and the most that ran at once.
fn watched(app: &mut App, dir: &Path, before: usize) -> (Vec<i32>, Vec<i32>) {
    let mut most = (Vec::new(), Vec::new());
    eventually("the start to start or say why it didn't", || {
        note_running(dir, &mut most);
        app.apply_pane_starts();
        starts(dir).len() > before
            || format!("{}{}", held_text(app), app.flash_text().unwrap_or_default())
                .replace('\n', "")
                .contains("nothing was started")
    });
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(100));
        app.apply_pane_starts();
        note_running(dir, &mut most);
    }
    most
}

/// How a restart's new jar fails spyc once it has started its program.
#[derive(Clone, Copy, Debug)]
enum Fails {
    /// It refuses spyc's hello.
    Refuses,
    /// It dies before welcoming spyc.
    Dies,
}

/// A tab whose program (P0) is known; ^a R and y end P0 in its jar, its end
/// seen, and the restart's new jar starts the program (A), which ignores
/// the hangup, then fails spyc as `fails` says before welcoming it. With A
/// running, ^a R again (`restore` false), or a save, a crash and a restore
/// (`restore` true), must start no copy beside A.
fn restart_whose_new_jar_fails(fails: Fails, restore: bool) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let began = dir.path().join("began");
        let failing = crate::app::harness_tests::jar_start::script(
            dir.path(),
            "failing-jar",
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
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _) = marked_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        app.runtime.jar_place.as_mut().unwrap().binary = failing;
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        app.handle_key(key('y')).unwrap();
        let id = tabs(&mut app).active_info().id.clone();
        let socket = app.runtime.jar_place.as_ref().unwrap().socket(&id);
        eventually("the new jar and its program to begin", || {
            !jars().is_empty() && starts(dir.path()).len() >= 2
        });
        let _jars = Ends(jars());
        let a = starts(dir.path())[1];
        let _a = Ends(vec![a]);
        let listening = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let (mut conn, _) = listening.accept().unwrap();
        let hello = spyc_jar::proto::read_msg(&mut conn);
        assert!(
            matches!(hello, Ok(Some(spyc_jar::proto::Msg::Hello { .. }))),
            "premise: a hello"
        );
        match fails {
            Fails::Refuses => spyc_jar::proto::write_msg(
                &mut conn,
                &spyc_jar::proto::Msg::Refused {
                    reason: spyc_jar::proto::reason::INVALID,
                    why: "refused".into(),
                },
            )
            .unwrap(),
            Fails::Dies => {
                let pid = rustix::process::Pid::from_raw(jars()[0]).unwrap();
                rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
            }
        }
        land(&mut app);
        drop(conn);
        drop(listening);
        let _ = std::fs::remove_file(&socket);
        eventually("the new jar to end", || {
            u32::try_from(jars()[0]).is_ok_and(|p| crate::pane::jar::process_of(p).is_none())
        });
        assert!(!runs(first), "premise: P0 ended");
        assert!(alive(a), "premise: the restart's program outlived its jar");
        app.drain_pane_output();
        let label = tabs(&mut app)
            .active_info()
            .label
            .as_given(crate::pane::tabs::AsGiven::ForTest)
            .to_owned();
        let earlier = tabs(&mut app).active().earlier();
        let mut saved_as = String::new();
        if restore {
            let saved = {
                let tabs = tabs(&mut app);
                let i = tabs.active_index();
                let mut claims = std::collections::HashMap::default();
                crate::app::session::claimed_saved_tab(&tabs.tabs()[i], &mut claims, None)
            };
            saved_as = format!(
                "; saved {:?} naming {:?}",
                saved.program_state, saved.jar_program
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
            app.state.flash = None;
            app.restart_active_tab();
            if restart_asked(&app) {
                app.handle_key(key('y')).unwrap();
            }
        }
        let (started, running) = watched(&mut app, dir.path(), 2);
        let _started = Ends(starts(dir.path()));
        let _later_jars = Ends(jars());
        assert!(
            running.len() <= 1,
            "two copies at once: started {started:?}, running {running:?}; the tab read \
             {label:?} and looked for {earlier:?}{saved_as}"
        );
    });
}

/// The restart's new jar refuses spyc's hello; then ^a R.
#[test]
fn a_restart_after_a_restarts_jar_refused_its_hello_starts_no_copy_beside_it() {
    restart_whose_new_jar_fails(Fails::Refuses, false);
}

/// The restart's new jar dies before it welcomes spyc; then ^a R.
#[test]
fn a_restart_after_a_restarts_jar_died_unwelcomed_starts_no_copy_beside_it() {
    restart_whose_new_jar_fails(Fails::Dies, false);
}

/// The restart's new jar refuses spyc's hello; then a save, a crash and a
/// restore.
#[test]
fn a_restore_after_a_restarts_jar_refused_its_hello_starts_no_copy_beside_it() {
    restart_whose_new_jar_fails(Fails::Refuses, true);
}

/// A save taken mid-restart, the restart then landing, and a crash. The
/// restore takes the restart's own jar back first, but this spyc no longer
/// has that jar's token, so the tab is left `[detached]` at it. Once that
/// jar dies, the restart's program (A, which ignores the hangup) runs on,
/// and ^a R must start no copy beside it.
#[test]
fn a_restore_of_a_mid_restart_save_left_detached_starts_no_copy_beside_its_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _, _) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        app.handle_key(key('y')).unwrap();
        assert!(tabs(&mut app).active().starting(), "premise: mid-restart");
        let mid = {
            let tabs = tabs(&mut app);
            let i = tabs.active_index();
            let mut claims = std::collections::HashMap::default();
            crate::app::session::claimed_saved_tab(&tabs.tabs()[i], &mut claims, None)
        };
        eventually("the restart to land", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1 && !tabs(&mut app).active().starting()
        });
        let a = starts(dir.path())[1];
        let _a = Ends(vec![a]);
        assert!(!runs(first), "premise: P0 ended");
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let jar = rustix::process::Pid::from_raw(jar).unwrap();
        crash_away(&mut app, &socket);
        std::fs::remove_file(token_of(&app, &socket)).expect("premise: the token was there");
        assert!(app.spawn_pane_tab(
            &mid.command,
            dir.path(),
            TabSlot::Append,
            None,
            Some(&mid),
            None,
        ));
        eventually("the restore to settle", || {
            app.apply_pane_starts();
            app.drain_pane_output();
            starts(dir.path()).len() > 2 || !tabs(&mut app).active().starting()
        });
        assert_eq!(
            starts(dir.path()).len(),
            2,
            "premise: the restore started nothing"
        );
        assert!(
            tabs(&mut app).active().detached(),
            "premise: [detached] at the restart's own jar"
        );
        panics_away(&socket, jar);
        eventually("the jar to have gone", || {
            crate::pane::jar::held(Some(&socket), None).is_none()
        });
        assert!(alive(a), "premise: A outlived its jar");
        app.state.flash = None;
        let earlier = tabs(&mut app).active().earlier();
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        let (started, running) = watched(&mut app, dir.path(), 2);
        let _all = Ends(starts(dir.path()));
        assert!(
            running.len() <= 1,
            "two copies at once: started {started:?}, running {running:?}; the save named \
             {:?} ({:?}) and the restart looked for {earlier:?}",
            mid.jar_program,
            mid.program_state
        );
    });
}
