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
