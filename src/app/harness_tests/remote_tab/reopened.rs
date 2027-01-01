//! A project closed as its host answers nothing, and opened again: the end the
//! close began stops, and the tab has the program it had.

use super::super::projects_open;
use super::*;

/// The closed project, from `Space j`.
fn reopen(app: &mut App) {
    app.clear_pager();
    app.set_pane_focus(false);
    projects_open::leader(app, 'j');
    let row = |app: &App| {
        let pager = app.view.project().pager.as_ref()?;
        let row = (pager.lines.iter().map(ToString::to_string)).find(|r| r.contains("closed"))?;
        row.split_once('[')?.1.chars().next()
    };
    app.land_closed_rows(|app| row(app).is_some());
    let digit = row(app).expect("the closed project's row");
    let fx = app.handle_key(key(digit)).unwrap();
    super::super::jar_signals::run(app, fx);
    let fx = app.land_open_folders();
    super::super::jar_signals::run(app, fx);
}

/// The close's end waits for the host as the project opens again. It is over at
/// once, says nothing of a tab that is open, and ends nothing once the host
/// answers: the tab takes back the program it had.
#[test]
fn a_project_reopened_as_its_host_is_silent_keeps_its_program_there() {
    let Some(scene) = Scene::new("rt-reopen") else {
        return;
    };
    scene.run(|scene| {
        let at = |name: &str| scene.dir.path().join(name);
        let (silent, asked) = (at("silent"), at("asked"));
        let path = at("silenced-ssh");
        let ssh = scene.ssh.client().program;
        let body = crate::test_programs::ssh_silent_while(&silent, &asked, &ssh);
        crate::fork_lock::write_program(&path, body).expect("write the ssh");
        scene.note_way(Some(path), &[]);
        let mut app = scene.app_as_noted();
        let pid = scene.tab(&mut app);
        let (manifest, _) = saved(&mut app);
        tabs(&mut app).active().host.sever_jar();
        std::mem::forget(app);

        crate::fork_lock::write_file(&silent, b"").expect("silence the host");
        let mut app = scene.app_as_noted();
        app.restore_session(&manifest);
        let one = app.state.active;
        let two = at("two");
        std::fs::create_dir_all(&two).unwrap();
        app.add_test_project(&two);
        app.switch_project(one);
        eventually("the tab to ask the host", || asked.exists());
        app.close_project();
        if matches!(app.state.mode, Mode::Prompting(_)) {
            app.handle_key(key('y')).unwrap();
        }
        assert!(
            !app.closes().going().is_empty(),
            "premise: it is being ended"
        );
        reopen(&mut app);
        assert_eq!(host_of(&mut app).as_deref(), Some("rt-reopen"));
        eventually("the end to stop, its host silent", || {
            app.closes().going().is_empty()
        });
        std::fs::remove_file(&silent).unwrap();
        lands_jarred(&mut app);
        type_into(&mut app, b"back\r");
        shows(&mut app, "back");
        assert!(alive(pid), "the close ended the reopened tab's program");
        assert_eq!(scene.starts().len(), 1);
        let unseen = app.closes().wait();
        assert!(unseen.is_empty(), "{unseen:?}");
        scene.close(&mut app);
    });
}

/// #2769: the close has seen the program end and let its jar's token go, and the host still
/// says that the jar runs, which is on its way out. The tab asks it again until it says that
/// the jar has gone, and then starts.
#[test]
fn a_project_reopened_as_its_tabs_jar_goes_starts_the_tab_again() {
    let Some(scene) = Scene::new("rt-reopen-going") else {
        return;
    };
    scene.run(|scene| {
        let at = |name: &str| scene.dir.path().join(name);
        let (going, said) = (at("going"), at("said-runs"));
        let path = at("still-there-ssh");
        let body = format!(
            "#!/bin/sh\ncase \"$*\" in *' probe '*)\n if test -e '{going}'; then\n  \
             echo runs; echo >> '{said}'; exit 0\n fi;;\nesac\nexec '{ssh}' \"$@\"\n",
            going = going.display(),
            said = said.display(),
            ssh = scene.ssh.client().program.display(),
        );
        crate::fork_lock::write_program(&path, body).expect("write the ssh");
        scene.note_way(Some(path), &[]);
        let mut app = scene.app_as_noted();
        let first = scene.tab(&mut app);
        let one = app.state.active;
        let two = at("two");
        std::fs::create_dir_all(&two).unwrap();
        app.add_test_project(&two);
        app.switch_project(one);
        crate::fork_lock::write_file(&going, b"").expect("the jar lingers");
        app.close_project();
        if matches!(app.state.mode, Mode::Prompting(_)) {
            app.handle_key(key('y')).unwrap();
        }
        assert!(app.closes().wait().is_empty(), "premise: it is seen to end");
        assert!(!alive(first), "premise: the close ended the program");

        reopen(&mut app);
        eventually("the host to say that the jar runs", || said.exists());
        for _ in 0..20 {
            app.apply_pane_starts();
            std::thread::sleep(Duration::from_millis(20));
        }
        let shows = shown(&mut app);
        assert!(tabs(&mut app).active().starting(), "it gave up: {shows}");
        std::fs::remove_file(&going).unwrap();
        lands_jarred(&mut app);
        scene.start(2);
        scene.close(&mut app);
        assert_eq!(scene.starts().len(), 2);
    });
}
