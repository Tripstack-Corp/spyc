//! H6 (#1449): a handover gives the session to the spyc installed now, which
//! may be one that can't read it. `^d`, `:upgrade` and `:detach project` ask
//! the installed spyc which sessions it reads (`spyc --session-versions`)
//! before anything is saved or let go, `spyc/release` is asked with the
//! versions the asking spyc reads, and a spyc that meets a session it can't
//! read says so where it would have offered its jars.

use super::jar_start::{
    built_jar, eventually, jar_app, jar_says, live_tab, script, short_dir, tabs,
};
use super::*;
use crate::app::detach::BinaryStamp;
use std::path::Path;
use std::time::Duration;

/// Run the loop's settling and landing until `done`, waiting for `what`
/// through `crate::patience`: the flash then.
fn settle_for(app: &mut App, what: &str, done: impl Fn(&App, &str) -> bool) -> String {
    let (mut terminal, fg) = (terminal(), foreground());
    let mut ctx = RunCtx::for_test();
    let mut patience = crate::patience::Patience::new(what);
    loop {
        app.settle_detach(&mut terminal);
        app.drain_landed_work(&mut ctx, &mut terminal, &fg);
        let flash = app.flash_text().unwrap_or_default().to_owned();
        if done(app, &flash) {
            return flash;
        }
        patience.tick(|| format!("flashed {flash:?}"));
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// How many times the stand-in in `dir` was asked which sessions it reads.
fn asked(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("asked"))
        .unwrap_or_default()
        .lines()
        .count()
}

/// xproj in view and yproj beside it, in `dir`, whose session jars never
/// start: a test sees what was asked and refused, and nothing runs.
fn two_projects(dir: &Path) -> (App, state::ProjectId, state::ProjectId) {
    let failing = script(dir, "failing-jar", "exit 1\n");
    let (x_home, y_home) = (dir.join("xproj"), dir.join("yproj"));
    std::fs::create_dir_all(&x_home).unwrap();
    std::fs::create_dir_all(&y_home).unwrap();
    let mut app = jar_app(&x_home, failing, crate::pane::jar::place::HOLD);
    let x = app.state.active;
    app.ready_test_project(x, &x_home);
    let y = app.add_test_project(&y_home);
    app.make_active(x);
    (app, x, y)
}

/// A stand-in for a spyc installed at `dir/spyc`, newer than this one, that
/// reads sessions of versions 1 and 2 only.
fn installed_reading_1_and_2(dir: &Path) -> std::path::PathBuf {
    script(
        dir,
        "spyc",
        "case \"$1\" in\n  --version) echo 'spyc 999.0.0 (0000000)' ;;\n  --session-versions) echo '1 2' ;;\nesac\n",
    )
}

fn terminal() -> crate::Tui {
    ratatui::Terminal::with_options(
        ratatui::backend::CrosstermBackend::new(std::io::stdout()),
        ratatui::TerminalOptions {
            viewport: ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, 100, 32)),
        },
    )
    .unwrap()
}

fn foreground() -> crate::app::ForegroundExec {
    crate::app::ForegroundExec {
        park: std::sync::Arc::default(),
        acked: std::sync::Arc::default(),
        reader_done: std::sync::Arc::default(),
        reader: std::thread::current(),
    }
}

/// Run the loop's settling and landing until `done` holds of the flash,
/// through `crate::patience`: the flash then.
fn settled_until(app: &mut App, done: impl Fn(&str) -> bool) -> String {
    let (mut terminal, fg) = (terminal(), foreground());
    let mut ctx = RunCtx::for_test();
    let mut patience = crate::patience::Patience::new("the refusal's flash");
    loop {
        app.settle_detach(&mut terminal);
        app.drain_landed_work(&mut ctx, &mut terminal, &fg);
        let flash = app.flash_text().unwrap_or_default().to_owned();
        if done(&flash) {
            return flash;
        }
        patience.tick(|| format!("flashed {flash:?}"));
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The one refusal every way in says: what the installed spyc reads, and
/// what to do.
fn names_the_versions(flash: &str) -> bool {
    flash.contains("version 1, 2") && flash.contains("install")
}

/// `:upgrade` to an installed spyc that can't read the session is refused
/// before the session is saved for it, saying what it reads.
#[test]
fn an_upgrade_into_a_spyc_that_cant_read_the_session_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let installed = installed_reading_1_and_2(tmp.path());
        crate::paths::with_installed_spyc(&installed, || {
            let then = tmp.path().join("then");
            std::fs::write(&then, "the spyc this one started from").unwrap();
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.runtime.started_from = BinaryStamp::of(&then);
            crate::app::detach::cmd_upgrade(&mut app, "");
            let flash = settled_until(&mut app, |f| f.contains("detach") || names_the_versions(f));
            assert!(
                names_the_versions(&flash),
                "the upgrade went on toward a spyc that can't read the session: {flash}"
            );
        });
    });
}

/// `^d` with an installed spyc that can't read the session is refused
/// before anything is saved or let go.
#[test]
fn a_detach_into_a_spyc_that_cant_read_the_session_is_refused() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let installed = installed_reading_1_and_2(dir.path());
        // Were the session's jar started, it would fail at once: no jar runs.
        let failing = script(dir.path(), "failing-jar", "exit 1\n");
        crate::paths::with_installed_spyc(&installed, || {
            let mut app = jar_app(dir.path(), failing, crate::pane::jar::place::HOLD);
            app.state.session_name = Some("ANISE".into());
            app.detach();
            let flash = settled_until(&mut app, |f| f.contains("can't detach"));
            assert!(!app.runtime.released, "the session was let go");
            assert!(
                names_the_versions(&flash),
                "^d went on toward a spyc that can't read the session: {flash}"
            );
        });
    });
}

/// `:detach project` into a session whose spyc, the one installed, can't
/// read it is refused while the project is still here.
#[test]
fn a_project_detached_into_a_spyc_that_cant_read_it_stays() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let installed = installed_reading_1_and_2(dir.path());
        let failing = script(dir.path(), "failing-jar", "exit 1\n");
        let (x_home, y_home) = (dir.path().join("xproj"), dir.path().join("yproj"));
        std::fs::create_dir_all(&x_home).unwrap();
        std::fs::create_dir_all(&y_home).unwrap();
        crate::paths::with_installed_spyc(&installed, || {
            let mut app = jar_app(&x_home, failing, crate::pane::jar::place::HOLD);
            let x = app.state.active;
            app.ready_test_project(x, &x_home);
            app.add_test_project(&y_home);
            app.make_active(x);
            app.detach_project("");
            let flash = settled_until(&mut app, |f| {
                f.contains("didn't start") || names_the_versions(f)
            });
            assert!(
                app.state.has_project(x),
                "the project was let go toward a spyc that can't read it: {flash}"
            );
            assert!(names_the_versions(&flash), "{flash}");
        });
    });
}

/// A spyc's tab left by a crash: its jar and program run on, the jar told
/// what it holds.
fn left_by_a_crash(dir: &Path) {
    let mut first = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    live_tab(&mut first, dir);
    let socket = tabs(&mut first)
        .active()
        .jar_socket()
        .unwrap()
        .to_path_buf();
    let home = first.state.active_project().anchor().display().to_string();
    first.settle_jar_info();
    eventually("the jar knows its tab", || {
        jar_says(&socket, "project_home").as_deref() == Some(home.as_str())
    });
    let crashed = first.runtime.project_mut().pane_tabs.take().unwrap();
    crashed.active().host.sever_jar();
    std::mem::forget(crashed);
    std::mem::forget(first);
}

/// Jars no spyc owns, offered back beside a saved session this spyc can't
/// read: the offer names that session, which a newer spyc restores, before
/// anyone discards what it holds.
#[test]
fn the_jar_offer_names_a_session_this_spyc_cant_read() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        left_by_a_crash(dir.path());
        let sessions = dir.path().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let later = serde_json::json!({"version": 99, "id": 42, "name": "ANISE", "epoch_secs": 1});
        std::fs::write(sessions.join("42.json"), later.to_string()).unwrap();
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.settle_orphan_jars(), "the look starts");
        let mut patience = crate::patience::Patience::new("the look to land");
        while !app.runtime.orphan_results.wait(Duration::from_millis(50)) {
            patience.tick(|| "no look has landed".to_string());
        }
        app.apply_orphan_jars();
        let Mode::Prompting(offer) = &app.state.mode else {
            panic!("no offer: {:?}", app.flash_text());
        };
        assert!(
            offer.prefix.contains("ANISE") && offer.prefix.contains("can't read"),
            "{}",
            offer.prefix
        );
        if let Some(tabs) = app.runtime.project_mut().pane_tabs.as_mut() {
            tabs.active_mut()
                .shutdown_reporting(Duration::from_millis(500), || {});
        }
    });
}

/// Refuter V, B1: an installed spyc that didn't say in time which sessions
/// it reads (a first run on a loaded Mac) is refused that once, saying so,
/// and asked again on the next try: the bound never becomes a standing
/// refusal.
#[test]
fn a_late_answer_is_asked_again_on_the_next_try() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let d = dir.path().display().to_string();
        let reads = crate::state::sessions::READS
            .map(|v| v.to_string())
            .join(" ");
        let this = crate::build_order::this_version();
        let installed = script(
            dir.path(),
            "spyc",
            &format!(
                "case \"$1\" in\n  --version) echo 'spyc {this} (0000000)' ;;\n  --session-versions) echo x >> '{d}/asked'; if [ \"$(wc -l < '{d}/asked')\" -le 1 ]; then exec sleep 45; fi; echo '{reads}' ;;\nesac\n"
            ),
        );
        crate::paths::with_installed_spyc(&installed, || {
            let (mut app, _, _) = two_projects(dir.path());
            app.detach_project("");
            let first = settle_for(&mut app, "the detach to settle", |_, f| {
                f.contains("which sessions it reads")
            });
            assert!(
                first.contains("which sessions it reads") && first.contains("again"),
                "premise: a late answer is refused, saying to try again: {first}"
            );
            assert_eq!(asked(dir.path()), 1, "premise: asked once");
            // Cleared, so what the next try flashes is its own.
            app.state.flash = None;
            app.detach_project("");
            let second = settle_for(&mut app, "the next try", |_, f| {
                f.contains("didn't start")
                    || f.contains("runs on")
                    || f.contains("which sessions it reads")
            });
            assert_eq!(
                asked(dir.path()),
                2,
                "told to try again, the next try never asked: {second}"
            );
        });
    });
}

/// A stand-in installed spyc in `dir/bin` (`dir/spyc` is a jar place's),
/// this version and reading this build's sessions, that takes 2 s to say
/// which.
fn installed_slow_to_say(dir: &Path) -> std::path::PathBuf {
    let dir = &dir.join("bin");
    std::fs::create_dir_all(dir).unwrap();
    let reads = crate::state::sessions::READS
        .map(|v| v.to_string())
        .join(" ");
    let this = crate::build_order::this_version();
    script(
        dir,
        "spyc",
        &format!(
            "case \"$1\" in\n  --version) echo 'spyc {this} (0000000)' ;;\n  --session-versions) sleep 2; echo '{reads}' ;;\nesac\n"
        ),
    )
}

/// Refuter V, B3: `:detach project` with no name means the project in
/// view when it is asked. While the installed spyc is asked, the status bar
/// shows spyc is working, and when it answers the project asked about
/// moves, though the user has stepped to another meanwhile.
#[test]
fn a_deferred_detach_project_moves_the_project_asked_about() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let installed = installed_slow_to_say(dir.path());
        crate::paths::with_installed_spyc(&installed, || {
            let (mut app, x, y) = two_projects(dir.path());
            app.detach_project("");
            assert!(
                app.state.has_project(x) && app.state.has_project(y),
                "premise: still asking"
            );
            let shown = app.runtime.cooking.any();
            // Noted this pass, stamped into the log on the loop's next.
            let pending = app.state.events.take_pending();
            let noted = pending.iter().any(|e| {
                e.text
                    .contains("detach project xproj: asking the installed spyc")
            });
            app.state.events.keep(pending);
            app.make_active(y);
            let flash = settle_for(&mut app, "the detach to settle", |app, _| {
                !app.state.has_project(x) || !app.state.has_project(y)
            });
            assert!(
                app.state.has_project(y),
                "asked to detach xproj, the answer detached yproj: {flash}"
            );
            assert!(!app.state.has_project(x), "xproj never detached: {flash}");
            assert!(
                shown,
                "nothing on screen said the detach waited on the installed spyc"
            );
            assert!(
                noted,
                "`:events` never named what waits on the installed spyc"
            );
        });
    });
}

/// Refuter V, B3: `:detach tab` means the tab in view when it is asked;
/// the user stepping to another tab meanwhile doesn't change which moves.
#[test]
fn a_deferred_detach_tab_moves_the_tab_asked_about() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let installed = installed_slow_to_say(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        live_tab(&mut app, dir.path());
        // Each tab's program notes its pid in the same file: cleared between.
        std::fs::remove_file(dir.path().join("pid")).unwrap();
        live_tab(&mut app, dir.path());
        crate::paths::with_installed_spyc(&installed, || {
            let ids: Vec<String> = tabs(&mut app)
                .tabs()
                .iter()
                .map(|e| e.info.id.clone())
                .collect();
            assert_eq!(
                tabs(&mut app).active_info().id,
                ids[1],
                "premise: the second in view"
            );
            app.detach_tab("");
            tabs(&mut app).switch_to(0);
            let flash = settle_for(&mut app, "the detach to settle", |app, _| {
                app.runtime
                    .project()
                    .pane_tabs
                    .as_ref()
                    .is_some_and(|t| t.len() < 2)
            });
            let left: Vec<String> = tabs(&mut app)
                .tabs()
                .iter()
                .map(|e| e.info.id.clone())
                .collect();
            for entry in tabs(&mut app).tabs_mut() {
                entry
                    .pane
                    .shutdown_reporting(Duration::from_millis(500), || {});
            }
            assert_eq!(
                left,
                [ids[0].clone()],
                "asked to detach the second tab, the answer moved another: {flash}"
            );
        });
    });
}

/// A stand-in installed spyc in `dir/bin`, this version, whose first
/// `--session-versions` outlasts the bound and whose later ones say it
/// reads this build's sessions; each is counted in `dir/asked`.
fn installed_late_once(dir: &Path) -> std::path::PathBuf {
    let d = dir.display().to_string();
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let reads = crate::state::sessions::READS
        .map(|v| v.to_string())
        .join(" ");
    let this = crate::build_order::this_version();
    script(
        &bin,
        "spyc",
        &format!(
            "case \"$1\" in\n  --version) echo 'spyc {this} (0000000)' ;;\n  --session-versions) echo x >> '{d}/asked'; if [ \"$(wc -l < '{d}/asked')\" -le 1 ]; then exec sleep 45; fi; echo '{reads}' ;;\nesac\n"
        ),
    )
}

/// Refuter V round 2's probe: a late answer whose detach stopped before
/// asking (its project closed) is never read later by another detach.
#[test]
fn a_late_answer_left_by_a_closed_project_is_not_reused() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let installed = installed_late_once(dir.path());
        let z_home = dir.path().join("zproj");
        std::fs::create_dir_all(&z_home).unwrap();
        crate::paths::with_installed_spyc(&installed, || {
            let (mut app, x, y) = two_projects(dir.path());
            app.add_test_project(&z_home);
            app.make_active(x);
            app.detach_project("");
            app.make_active(y);
            app.close_project_now(x);
            assert!(!app.state.has_project(x), "premise: xproj closed");
            let _ = settle_for(&mut app, "the late answer to land", |app, _| {
                !app.installed_asking()
            });
            assert_eq!(asked(dir.path()), 1, "premise: asked once");
            app.detach_project("");
            let flash = settle_for(&mut app, "the detach to settle", |_, f| {
                f.contains("didn't start") || f.contains("runs on") || f.contains("within")
            });
            assert!(
                !flash.contains("within"),
                "a later detach took the closed project's late answer: {flash}"
            );
            assert_eq!(
                asked(dir.path()),
                2,
                "the later detach never asked: {flash}"
            );
        });
    });
}

/// A late answer goes to every action waiting when it lands, and to no
/// other: two detaches waiting are both refused by it, saying so, and the
/// installed spyc is run once for both.
#[test]
fn a_late_answer_refuses_every_action_waiting_and_asks_once() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let installed = installed_late_once(dir.path());
        let z_home = dir.path().join("zproj");
        std::fs::create_dir_all(&z_home).unwrap();
        crate::paths::with_installed_spyc(&installed, || {
            let (mut app, x, y) = two_projects(dir.path());
            app.add_test_project(&z_home);
            app.make_active(x);
            app.detach_project("");
            app.detach_project("yproj");
            assert!(app.state.has_project(y), "premise: still asking");
            let _ = settle_for(&mut app, "the late answer to land", |app, _| {
                !app.installed_asking()
            });
            assert_eq!(
                asked(dir.path()),
                1,
                "one late answer, and the installed spyc was run again for the second detach"
            );
            assert!(app.state.has_project(x) && app.state.has_project(y));
        });
    });
}

/// `^d` waiting on a late answer is refused by it, saying so, and asks
/// no more until the user tries again.
#[test]
fn a_detach_waiting_on_a_late_answer_is_refused_by_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let installed = installed_late_once(dir.path());
        crate::paths::with_installed_spyc(&installed, || {
            let (mut app, _, _) = two_projects(dir.path());
            app.state.session_name = Some("ANISE".into());
            app.detach();
            let flash = settle_for(&mut app, "^d's answer", |app, f| {
                f.contains("which sessions it reads")
                    || (!app.installed_asking() && asked(dir.path()) >= 2)
            });
            let _ = settle_for(&mut app, "no ask still running", |app, _| {
                !app.installed_asking()
            });
            assert!(
                flash.contains("within") && flash.contains("^d again"),
                "^d's late answer was never said: {flash}"
            );
            assert_eq!(asked(dir.path()), 1, "^d asked again by itself: {flash}");
            assert!(!app.runtime.released, "the session was let go");
        });
    });
}

/// Refuter V round 3: ^d and then `:detach project` both wait on the installed spyc.
/// When it answers, the handover saves the session (xproj in it) and starts
/// its jar; a typed `:detach project` is refused from then on, so the
/// deferred one must be too, or two saved sessions each hold xproj's jars.
#[test]
#[ignore = "red until refute V R3-B1 (#1449), fix/handover-reads-1449"]
fn a_deferred_detach_project_after_a_deferred_handover_is_refused() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let reads = crate::state::sessions::READS
            .map(|v| v.to_string())
            .join(" ");
        let this = crate::build_order::this_version();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let installed = script(
            &bin,
            "spyc",
            &format!(
                "case \"$1\" in\n  --version) echo 'spyc {this} (0000000)' ;;\n  --session-versions) sleep 2; echo '{reads}' ;;\nesac\n"
            ),
        );
        let failing = script(dir.path(), "failing-jar", "exit 1\n");
        let homes: Vec<_> = ["xproj", "yproj", "zproj"]
            .iter()
            .map(|n| dir.path().join(n))
            .collect();
        for h in &homes {
            std::fs::create_dir_all(h).unwrap();
        }
        crate::paths::with_installed_spyc(&installed, || {
            let mut app = jar_app(&homes[0], failing, crate::pane::jar::place::HOLD);
            let x = app.state.active;
            app.ready_test_project(x, &homes[0]);
            app.add_test_project(&homes[1]);
            app.add_test_project(&homes[2]);
            app.make_active(x);
            app.state.session_name = Some("ANISE".into());
            app.prepare_handover();
            assert!(
                !app.runtime.handover_starting,
                "premise: ^d waits on the installed spyc"
            );
            app.detach_project("");
            assert!(app.state.has_project(x), "premise: the detach waits too");
            let flash = settle_for(
                &mut app,
                "the deferred detach to run or be refused",
                |app, f| !app.state.has_project(x) || f.contains("detach: the session"),
            );
            let sessions = crate::state::sessions::load_manifests_in(&dir.path().join("sessions"));
            // By session name: the test's place makes ^d's jar fail to start,
            // and a ^d that stays saves its session again under its name.
            let mut holding: Vec<String> = sessions
                .iter()
                .filter(|m| m.projects.iter().any(|p| p.anchor().ends_with("xproj")))
                .map(|m| m.name.clone())
                .collect();
            holding.sort();
            holding.dedup();
            assert!(
                holding.len() <= 1,
                "two saved sessions hold xproj, each restoring its jars: {holding:?}; flash: {flash}"
            );
            assert!(
                app.state.has_project(x),
                "xproj moved during the handover: {flash}"
            );
        });
    });
}

/// A tab detach that runs once a handover has started is refused as a typed
/// `:detach` is, whatever asked for it.
#[test]
#[ignore = "red until refute V R3-B1 (#1449), fix/handover-reads-1449"]
fn a_tab_detach_during_a_handover_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.runtime.handover_starting = true;
        app.detach_tab_pane("a-tab");
        let flash = app.flash_text().unwrap_or_default().to_owned();
        assert!(
            flash.contains("jar is starting"),
            "a tab detach went on while the session's jar starts: {flash}"
        );
    });
}
