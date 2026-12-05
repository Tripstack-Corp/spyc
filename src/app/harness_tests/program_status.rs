//! A program reports its own status (OSC 7501, #927), end to end through a real
//! pane: a shell tab running a script that says it is blocked shows the red
//! square and pings with what it waits on, a reported error shows the `✕` and
//! pings, and the user's Enter acknowledges both. Nothing in these tabs is an
//! agent spyc knows, so before #927 they had no dot at all.

use super::*;
use crate::app::effect::{PaneInput, PaneTarget};
use crate::pane::AgentActivity;
use std::time::{Duration, Instant};

/// A shell tab running `report`, a `printf` format, then sleeping.
fn reporting_tab(dir: &std::path::Path, report: &str) -> App {
    let script = dir.join("report.sh");
    std::fs::write(
        &script,
        format!("printf '{report}'\nexec tail -f /dev/null\n"),
    )
    .unwrap();
    let mut app = App::test_app(dir.to_path_buf());
    assert!(app.open_pane_tab_in(&format!("sh {}", script.display()), dir));
    app
}

fn tab_info(app: &App) -> &crate::pane::TabInfo {
    &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0].info
}

fn activity(app: &App) -> AgentActivity {
    tab_info(app).activity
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
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = reporting_tab(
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
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = reporting_tab(&dir, r"\033]7501;state=error:app=build\033\\");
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
#[test]
fn a_report_seen_first_by_the_frames_drain_still_lands() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = reporting_tab(
            &dir,
            r"\033]7501;state=blocked:kind=permission:app=deploy\033\\reported",
        );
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
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let job = dir.join("job.sh");
        std::fs::write(
            &job,
            "printf '\\033]7501;state=working:app=job\\033\\\\'\necho job-started\nexec cat\n",
        )
        .unwrap();
        let mut app = App::test_app(dir.clone());
        assert!(app.open_pane_tab_in("sh", &dir));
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
