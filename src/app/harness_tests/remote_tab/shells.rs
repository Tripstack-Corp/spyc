//! A shell in a tab on another host ends by its jar as one here does (#2650):
//! hung up on when it is itself in front, and otherwise ended with what is.

use super::*;

/// The pid a program on the host wrote to `file`, once it has.
fn pid_in(app: &mut App, file: &Path) -> i32 {
    let mut read = None;
    eventually("a pid from the host", || {
        app.drain_pane_output();
        read = std::fs::read_to_string(file)
            .ok()
            .filter(|s| s.ends_with('\n'))
            .and_then(|s| s.trim().parse().ok());
        read.is_some()
    });
    read.expect("just read")
}

/// A tab on the host at a bash prompt that ran `line`, closed with `grace` to
/// end once asked: the pid `line` noted in `PIDFILE`, and the shell's history.
fn closed_after(scene: &Scene, line: &str, grace: Option<Duration>) -> (i32, String) {
    let (pid, history) = ["pid", "history"].map(|f| scene.dir.path().join(f)).into();
    let mut app = scene.app();
    let command = format!(
        "tab @{} HISTFILE={} bash --noprofile --norc",
        scene.name,
        history.display()
    );
    let effects = app.dispatch_command(&command);
    assert!(effects.is_empty(), "{effects:?}");
    land(&mut app);
    lands_jarred(&mut app);
    tabs(&mut app).active_mut().host.end_grace = grace;
    let line = line.replace("PIDFILE", &pid.display().to_string());
    type_into(&mut app, format!("{line}\r").as_bytes());
    let pid = pid_in(&mut app, &pid);
    app.close_active_tab_now();
    app.see_closes_out("test");
    eventually("what the shell ran to end", || !alive(pid));
    (pid, std::fs::read_to_string(history).unwrap_or_default())
}

#[test]
fn a_closed_shell_on_another_host_keeps_its_history_and_ends_its_jobs() {
    let Some(scene) = Scene::new("rt-shells") else {
        return;
    };
    scene.run(|scene| {
        let line = "tail -f /dev/null & echo $! > PIDFILE";
        let (_, history) = closed_after(scene, line, Some(Duration::from_secs(20)));
        assert!(history.contains("tail -f"), "lost the line: {history:?}");
    });
}

#[test]
fn what_ignores_a_hangup_in_front_of_a_shell_on_another_host_ends_with_its_tab() {
    let Some(scene) = Scene::new("rt-shells-front") else {
        return;
    };
    scene.run(|scene| {
        let line = "sh -c 'trap \"\" HUP; echo $$ > PIDFILE; exec tail -f /dev/null'";
        closed_after(scene, line, None);
    });
}
