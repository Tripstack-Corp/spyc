//! A shell in a tab on another host ends by its jar as one here does (#2650):
//! hung up on when it is itself in front, and otherwise ended with what is.

use spyc_jar::proto::JarSignal;

use super::*;
use crate::pane::pty_host::take_asked;

/// The pid a program on the host wrote to `file`, once it has.
pub(super) fn pid_in(app: &mut App, file: &Path) -> i32 {
    let mut patience = crate::patience::Patience::new("a pid from the host");
    loop {
        app.drain_pane_output();
        let read = std::fs::read_to_string(file).ok();
        let pid = read.filter(|s| s.ends_with('\n'));
        if let Some(pid) = pid.and_then(|s| s.trim().parse().ok()) {
            return pid;
        }
        patience.tick(|| {
            let held = tabs(app).active().held_bytes();
            format!("{held} bytes held here, and the tab shows {:?}", shown(app))
        });
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Open a tab on `scene`'s host at a bash prompt that ran a line, `name` its files':
/// the shell's pid there, and where it saves its history.
pub(super) fn shell_there(scene: &Scene, app: &mut App, name: &str) -> (i32, PathBuf) {
    let [pid, history] = ["pid", "history"].map(|f| scene.dir.path().join(format!("{name}-{f}")));
    let histfile = history.display();
    app.dispatch_command(&format!(
        "tab @{} HISTFILE={histfile} bash --noprofile --norc",
        scene.name
    ));
    land(app);
    lands_jarred(app);
    type_into(app, format!("echo $$ > {}\r", pid.display()).as_bytes());
    (pid_in(app, &pid), history)
}

/// A tab on the host at a bash prompt that ran `line`, closed with `grace` to
/// end once asked: the pid `line` noted in `PIDFILE`, and the shell's history.
fn closed_after(scene: &Scene, line: &str, grace: Option<Duration>) -> (i32, String) {
    closed_once(scene, line, grace, |_| {})
}

/// [`closed_after`], `first` done just before the close. The `grace` is for an end over a
/// second connection too.
fn closed_once(
    scene: &Scene,
    line: &str,
    grace: Option<Duration>,
    first: impl FnOnce(&mut App),
) -> (i32, String) {
    if let Some(grace) = grace {
        let mut graces = (crate::pane::jar::remote::GRACES.lock()).expect("no test fails here");
        graces.push((scene.name.to_string(), grace));
    }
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
    first(&mut app);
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

/// The tab's own connection is lost as it closes: its shell is ended over another, in the
/// same way.
#[test]
fn a_shell_closed_as_its_link_is_lost_keeps_its_history_and_ends_its_jobs() {
    let Some(scene) = Scene::new("rt-shells-lost") else {
        return;
    };
    scene.run(|scene| {
        let line = "tail -f /dev/null & echo $! > PIDFILE";
        let grace = Some(Duration::from_secs(20));
        let (_, history) = closed_once(scene, line, grace, |app| {
            tabs(app).active().host.sever_jar();
        });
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

/// A quit ends them too, no hangup sent that the one in front would outlive.
#[test]
fn a_quit_ends_what_ignores_a_hangup_in_front_of_a_shell_on_another_host() {
    let Some(scene) = Scene::new("rt-quit-front") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let (shell, _) = shell_there(scene, &mut app, "shell");
        let file = scene.dir.path().join("front");
        let line = format!(
            "sh -c 'trap \"\" HUP; echo $$ > {}; exec tail -f /dev/null'\r",
            file.display()
        );
        type_into(&mut app, line.as_bytes());
        let front = pid_in(&mut app, &file);
        take_asked();
        app.run_teardown();
        let asked = take_asked();
        assert_eq!(asked.first(), Some(&JarSignal::Terminate));
        assert!(!asked.contains(&JarSignal::Hangup), "{asked:?}");
        eventually("both to end", || !alive(shell) && !alive(front));
    });
}
