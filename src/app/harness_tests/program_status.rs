//! A program reports its own status (OSC 7501, #927), end to end through a real
//! pane: a shell tab running a script that says it is blocked shows the red
//! square and pings with what it waits on, a reported error shows the `✕` and
//! pings, and the user's Enter acknowledges both. The tabs run in stand-in jars. Nothing in these tabs is an
//! agent spyc knows, so before #927 they had no dot at all.

use super::jar_start::short_dir;
use super::*;
use crate::app::effect::{PaneInput, PaneTarget};
use crate::pane::AgentActivity;
use crate::pane::jar::test_dir::TestDir;
use std::time::{Duration, Instant};

/// A shell tab running `report`, a `printf` format, then sleeping, its jar in
/// `jars`.
fn reporting_tab(jars: &TestDir, dir: &std::path::Path, report: &str) -> App {
    let script = dir.join("report.sh");
    std::fs::write(
        &script,
        format!("printf '{report}'\nexec tail -f /dev/null\n"),
    )
    .unwrap();
    let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
    assert!(app.open_landed_tab_in(&format!("sh {}", script.display()), dir));
    app
}

fn tab_info(app: &App) -> &crate::pane::TabInfo {
    &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0].info
}

fn activity(app: &App) -> AgentActivity {
    tab_info(app).activity
}

fn pane(app: &mut App) -> &mut crate::pane::Pane {
    &mut app
        .runtime
        .project_mut()
        .pane_tabs
        .as_mut()
        .unwrap()
        .tabs_mut()[0]
        .pane
}

/// Drain and settle until the tab shows `want`, returning every desktop ping's
/// summary on the way.
/// The clock, read in this one place for every look these tests hand the code
/// under test; no test here decides anything by it.
fn now() -> Instant {
    Instant::now()
}

fn settle_until(app: &mut App, want: AgentActivity) -> Vec<String> {
    let mut patience = crate::patience::Patience::new(format!("the tab to show {want:?}"));
    let mut pings = Vec::new();
    loop {
        app.drain_pane_output();
        let (_, effects) = app.settle_agent_activity(now(), &mut RunCtx::for_test());
        pings.extend(effects.iter().filter_map(|fx| match fx {
            Effect::Notify {
                system: Some((summary, _)),
                ..
            } => Some(summary.clone()),
            Effect::Notify {
                osc9: Some(line), ..
            } => line.split(" — ").next().map(String::from),
            _ => None,
        }));
        if activity(app) == want {
            return pings;
        }
        patience.tick(|| format!("never {want:?}: {:?}", activity(app)));
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn enter(app: &mut App) {
    app.execute_pane_input(
        PaneTarget::Active,
        PaneInput::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        None,
        None,
    );
}

#[test]
fn a_shell_tab_shows_a_blocked_report_and_pings_until_answered() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = reporting_tab(
            &tmp,
            &dir,
            r"\033]7501;state=blocked:kind=permission:app=deploy\033\\",
        );
        let pings = settle_until(&mut app, AgentActivity::Blocked);
        assert_eq!(pings, ["sh needs you: permission"]);

        enter(&mut app);
        let pings = settle_until(&mut app, AgentActivity::Unknown);
        assert!(pings.is_empty(), "{pings:?}");
    });
}

#[test]
fn a_shell_tab_shows_a_reported_error_and_pings() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = reporting_tab(&tmp, &dir, r"\033]7501;state=error:app=build\033\\");
        let pings = settle_until(&mut app, AgentActivity::Error);
        assert_eq!(pings, ["sh failed"]);

        enter(&mut app);
        settle_until(&mut app, AgentActivity::Unknown);
    });
}

/// A report that lands while a frame is being drawn is still taken: the
/// frame's drain of every tab (`prepare_panes`) must not use up the loop's
/// look at that output, or the tab keeps its old state until the program
/// prints again. The script reports, prints a marker and goes quiet; only the
/// frame's drain runs until the marker is on screen, then the loop's once.
/// The parser worker shows output before it publishes it, so the marker on
/// screen doesn't say a drain can see it yet: the pane's output is held in
/// that window while the marker is looked for, then let go, and the loop's
/// drain runs once the frame's drain has seen the output (#1987).
#[test]
fn a_report_seen_first_by_the_frames_drain_still_lands() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = reporting_tab(
            &tmp,
            &dir,
            r"\033]7501;state=blocked:kind=permission:app=deploy\033\\reported",
        );
        pane(&mut app).hold_output();
        let mut waiting = crate::patience::Patience::new("the marker on screen");
        loop {
            app.runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .unwrap()
                .drain_all();
            let screen = app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0]
                .pane
                .with_screen(crate::pane::engine::TerminalScreen::contents);
            if screen.contains("reported") {
                break;
            }
            waiting.tick(|| format!("the screen: {screen:?}"));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !pane(&mut app).output_dirty,
            "a drain saw output while it was held"
        );
        pane(&mut app).release_output();
        let mut waiting = crate::patience::Patience::new("the frame's drain to see the output");
        while !pane(&mut app).output_dirty {
            waiting.tick(String::new);
            std::thread::sleep(Duration::from_millis(20));
            app.runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .unwrap()
                .drain_all();
        }
        app.drain_pane_output();
        app.settle_agent_activity(now(), &mut RunCtx::for_test());
        assert_eq!(
            activity(&app),
            AgentActivity::Blocked,
            "the report the frame's drain saw first was never taken"
        );
    });
}

/// A job a shell ran reports `working` and is stopped with `^C`: the shell
/// is back in front, which ends what the job reported as a new prompt would,
/// so the tab doesn't go on showing it working, and animating, for good.
#[test]
fn a_job_that_ends_takes_its_working_report_with_it() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let job = dir.join("job.sh");
        std::fs::write(
            &job,
            "printf '\\033]7501;state=working:app=job\\033\\\\'\necho job-started\nexec cat\n",
        )
        .unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in("sh", &dir));
        let front = |app: &App| {
            let pane = &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0].pane;
            (pane.process_id(), pane.foreground_pgrp())
        };
        // The looks' clock runs ahead of the real one, 2 s a pass, so each pass
        // finds a look scheduled since the last one due.
        let clock = std::cell::Cell::new(now());
        let settle = |app: &mut App| {
            app.drain_pane_output();
            clock.set(clock.get().max(now()) + Duration::from_secs(2));
            app.settle_shell_agents(clock.get(), &mut RunCtx::for_test());
            app.settle_agent_activity(now(), &mut RunCtx::for_test());
        };
        let wait = |app: &mut App, what: &str, done: &dyn Fn(&App) -> bool| {
            let mut waiting = crate::patience::Patience::new(what);
            while !done(app) {
                waiting.tick(String::new);
                std::thread::sleep(Duration::from_millis(20));
                settle(app);
            }
        };
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .tabs_mut()[0]
            .pane
            .send_bytes(format!("sh {}\n", job.display()).as_bytes())
            .unwrap();
        wait(&mut app, "working, a look having seen the job", &|app| {
            let (shell, fg) = front(app);
            activity(app) == AgentActivity::Working
                && shell.is_some()
                && fg != shell
                && tab_info(app).fg_job
        });
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .tabs_mut()[0]
            .pane
            .send_bytes(b"\x03")
            .unwrap();
        wait(&mut app, "the shell back in front", &|app| {
            let (shell, fg) = front(app);
            shell.is_some() && fg == shell
        });
        // The shell's prompt after the ^C is output, which asks for a look; the
        // report is judged once a look has seen the shell back in front.
        wait(&mut app, "a look seeing the shell back", &|app| {
            !tab_info(app).fg_job
        });
        assert_ne!(activity(&app), AgentActivity::Working);
    });
}

/// The quick `^C` of #1729 in `app`'s shell tab, open in `dir`: a job that
/// reports `working` and is stopped before any look has seen it in front
/// still takes its report with it. A look waits for output to settle, so a
/// quick `^C` can beat the first one; here no look runs until the shell is
/// back in front, and then the first one judges the report.
fn a_job_stopped_before_any_look(app: &mut App, dir: &std::path::Path) {
    let job = dir.join("job.sh");
    std::fs::write(
        &job,
        "printf '\\033]7501;state=working:app=job\\033\\\\'\necho job-started\nexec cat\n",
    )
    .unwrap();
    let front = |app: &App| {
        let pane = &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0].pane;
        (pane.process_id(), pane.foreground_pgrp())
    };
    let send = |app: &mut App, bytes: &[u8]| {
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .tabs_mut()[0]
            .pane
            .send_bytes(bytes)
            .unwrap();
    };
    // Output, and the reports in it, but no look at the tab's foreground.
    let drain = |app: &mut App| {
        app.drain_pane_output();
        app.settle_agent_activity(now(), &mut RunCtx::for_test());
    };
    let wait = |app: &mut App, what: &str, done: &dyn Fn(&App) -> bool| {
        let mut waiting = crate::patience::Patience::new(what);
        while !done(app) {
            waiting.tick(String::new);
            std::thread::sleep(Duration::from_millis(20));
            drain(app);
        }
    };
    send(app, format!("sh {}\n", job.display()).as_bytes());
    wait(app, "working with the job in front", &|app| {
        let (shell, fg) = front(app);
        activity(app) == AgentActivity::Working && shell.is_some() && fg != shell
    });
    send(app, b"\x03");
    wait(app, "the shell back in front", &|app| {
        let (shell, fg) = front(app);
        shell.is_some() && fg == shell
    });
    assert!(
        tab_info(app).fg_checked_at.is_none(),
        "a look ran before the shell was back"
    );
    // The looks' clock runs ahead of the real one, so the look the output
    // asked for is due at the first pass.
    let mut clock = now();
    let mut waiting = crate::patience::Patience::new("a look with the shell back");
    while tab_info(app).fg_checked_at.is_none() {
        waiting.tick(String::new);
        app.drain_pane_output();
        clock = clock.max(now()) + Duration::from_secs(2);
        app.settle_shell_agents(clock, &mut RunCtx::for_test());
        std::thread::sleep(Duration::from_millis(20));
    }
    app.settle_agent_activity(now(), &mut RunCtx::for_test());
    assert_ne!(
        activity(app),
        AgentActivity::Working,
        "the job's report outlived it"
    );
}

/// #1729, without a jar: [`a_job_stopped_before_any_look`].
#[test]
fn a_job_stopped_before_any_look_takes_its_working_report_with_it() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app(dir.clone());
        assert!(app.open_pane_tab_in("sh", &dir));
        a_job_stopped_before_any_look(&mut app, &dir);
    });
}

/// #1729 in a jar, as a user's tabs run: the foreground a look and a report
/// see is the one the jar last reported, not the PTY's own.
#[test]
fn a_jarred_job_stopped_before_any_look_takes_its_working_report_with_it() {
    use super::jar_start::{built_jar, end, jar_app, land};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in("sh", dir.path()));
        land(&mut app);
        assert!(
            app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0]
                .pane
                .jarred(),
            "the tab runs in a jar"
        );
        a_job_stopped_before_any_look(&mut app, dir.path());
        end(&mut app);
    });
}

/// The shell tab of `dir`, its jar in `jars`, a send of `bytes` to it, and a pass that drains
/// its output and runs the looks due by a clock that runs ahead of the real
/// one, so the look the output asked for is due at once.
struct ShellTab {
    app: App,
    clock: Instant,
}

impl ShellTab {
    fn open(jars: &TestDir, dir: &std::path::Path) -> Self {
        let mut app = App::test_app_in_jars(dir.to_path_buf(), jars);
        assert!(app.open_landed_tab_in("sh", dir));
        Self { app, clock: now() }
    }

    fn send(&mut self, bytes: &[u8]) {
        self.app
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .tabs_mut()[0]
            .pane
            .send_bytes(bytes)
            .unwrap();
    }

    fn pass(&mut self) {
        self.app.drain_pane_output();
        self.clock = self.clock.max(now()) + Duration::from_secs(2);
        self.app
            .settle_shell_agents(self.clock, &mut RunCtx::for_test());
        self.app
            .settle_agent_activity(now(), &mut RunCtx::for_test());
    }

    fn pass_until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let mut waiting = crate::patience::Patience::new(what);
        while !done(&self.app) {
            waiting.tick(|| format!("{:?}", activity(&self.app)));
            std::thread::sleep(Duration::from_millis(20));
            self.pass();
        }
    }
}

/// Ends the job whose pid the file names when the test ends, however it
/// does: a tab's close ends its shell, and a job behind it has a process
/// group of its own (#2557).
struct EndsJob(std::path::PathBuf);

impl Drop for EndsJob {
    fn drop(&mut self) {
        let pid = std::fs::read_to_string(&self.0).unwrap_or_default();
        if let Some(pid) = pid
            .trim()
            .parse()
            .ok()
            .and_then(rustix::process::Pid::from_raw)
        {
            crate::test_jars::signal_program(pid, rustix::process::Signal::KILL);
        }
    }
}

/// #1729's other side: a job running behind the shell keeps its `working`
/// report, though it lands with the shell in front, and no look ever finds
/// the job there.
#[test]
fn a_background_jobs_report_stays_while_it_runs() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let job = dir.join("job.sh");
        std::fs::write(
            &job,
            "echo $$ > job.pid\nprintf '\\033]7501;state=working:app=job\\033\\\\'\nexec tail -f /dev/null\n",
        )
        .unwrap();
        let _ends = EndsJob(dir.join("job.pid"));
        let mut tab = ShellTab::open(&tmp, &dir);
        tab.send(format!("sh {} &\n", job.display()).as_bytes());
        // A pass's look runs after its drain, so a pass that shows the report
        // has judged it.
        tab.pass_until("the report, judged by a look", |app| {
            activity(app) == AgentActivity::Working && tab_info(app).fg_checked_at.is_some()
        });
    });
}
