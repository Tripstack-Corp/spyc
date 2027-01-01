//! A tab on another host that runs a line of several commands, as spyc quits: what
//! the line runs is asked to end (#2843) by a quit that asks each host's jars side
//! by side (#2805). The line is `/bin/sh -c`'s there, one group with what it runs,
//! unless it turns job control on itself.

use spyc_jar::proto::JarSignal::{Kill, Stop, Terminate};

use super::shells::pid_in;
use super::*;
use crate::pane::pty_host::take_asked;
use crate::test_programs::cleans_up_when_asked;

/// First in a line: job control as in a tab here, whose shell ignores a `SIGTERM`. This
/// one catches it, which `a` doesn't inherit. Uncaught, macOS ends even a stopped one.
pub(super) const JOB_CONTROL: &str = "set -m; trap : TERM; ";

/// A line `a; b` on the host. `a` notes in `asked` that it was asked to end, and
/// `b` that it ran.
pub(super) struct Line {
    pub(super) shell: i32,
    a: i32,
    pub(super) asked: PathBuf,
    b: PathBuf,
}

impl Line {
    /// In a tab of `app` on `scene`'s host, `first` before it in its line, given
    /// `grace` for each wait of its end.
    pub(super) fn start(scene: &Scene, app: &mut App, first: &str, grace: Duration) -> Self {
        let [shell, a, asked, b] =
            ["shell", "a", "asked", "b"].map(|name| scene.dir.path().join(name));
        // Another line's, of a tab before.
        let _ = [&shell, &a, &asked].map(std::fs::remove_file);
        let clean = format!("echo yes > {}", asked.display());
        let start = format!("echo $$ > {}", a.display());
        let cleans = cleans_up_when_asked("TERM", &clean, &start, scene.dir.path());
        let command = format!(
            "{first}echo $$ > {}; sh -c '{cleans}'; echo yes > {}",
            shell.display(),
            b.display()
        );
        let effects = app.dispatch_command(&format!("tab @{} {command}", scene.name));
        assert!(effects.is_empty(), "{effects:?}");
        land(app);
        lands_jarred(app);
        tabs(app).active_mut().host.end_grace = Some(grace);
        let (shell, a) = (pid_in(app, &shell), pid_in(app, &a));
        assert_ne!(shell, a, "premise: the shell waits for what it runs");
        Self { shell, a, asked, b }
    }

    /// Both have ended, and the shell never came to `b`.
    pub(super) fn ended(&self) {
        eventually("both to end", || !alive(self.shell) && !alive(self.a));
        assert!(!self.b.exists(), "the shell went on to `b`");
    }
}

/// A line in one group is told once, and ends by that. With job control its shell is
/// stopped first, and what it runs is asked.
#[test]
fn a_quit_asks_what_a_line_on_another_host_runs_to_end() {
    let Some(scene) = Scene::new("rt-line-quit") else {
        return;
    };
    scene.run(|scene| {
        for (first, sent) in [
            ("", &[Terminate][..]),
            (JOB_CONTROL, &[Stop, Terminate, Kill][..]),
        ] {
            let mut app = scene.app();
            let line = Line::start(scene, &mut app, first, Duration::from_secs(5));
            app.runtime.handover_state.far_wait = Some(Duration::from_secs(60));
            take_asked();
            app.run_teardown();
            assert_eq!(take_asked(), sent, "{first:?}");
            line.ended();
            // Its shell's end is the terminal's too, which leaves `a` no sure moment.
            assert!(
                first.is_empty() || line.asked.exists(),
                "`a` was only killed"
            );
        }
    });
}

/// `^c` as a quit waits for a line it stopped and told to end: the shell, which
/// only a kill ends now, isn't left stopped there for good.
#[test]
fn a_ctrl_c_leaves_no_lines_shell_stopped_on_another_host() {
    let Some(scene) = Scene::new("rt-line-left") else {
        return;
    };
    scene.run(|scene| {
        let mut app = scene.app();
        let line = Line::start(scene, &mut app, JOB_CONTROL, Duration::from_secs(600));
        app.runtime.handover_state.far_wait = Some(Duration::from_secs(600));
        let interrupts = Arc::clone(&app.runtime.handover_state.interrupts);
        let asked = line.asked.clone();
        let ctrl_c = std::thread::spawn(move || {
            eventually("`a` to be asked", || asked.exists());
            interrupts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        take_asked();
        app.run_teardown();
        ctrl_c.join().expect("the ^c");
        let sent = take_asked();
        drop(app);
        assert_eq!(sent, [Stop, Terminate, Kill], "what its jar was sent");
        line.ended();
    });
}
