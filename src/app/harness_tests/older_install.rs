//! H4 (#1439): a spyc installed after this one started is newer only when its
//! version is. `:upgrade` to an older install asks first, its answer `n`
//! by default, and `spyc attach` learns the session's version to say which
//! it is.

use super::*;
use crate::app::detach::BinaryStamp;
use crate::mcp_cmd::{McpCommand, McpResponse};

/// A stand-in for a spyc installed at `dir/spyc`, saying it is `version`.
fn installed(dir: &std::path::Path, version: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("spyc");
    // It reads this build's sessions (H6): only its version is older.
    let reads = crate::state::sessions::READS
        .map(|v| v.to_string())
        .join(" ");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\ncase \"$1\" in\n  --session-versions) echo '{reads}' ;;\n  *) echo 'spyc {version} (0000000)' ;;\nesac\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// An app that started from another file than the one installed now.
fn app_started_before(dir: &std::path::Path) -> App {
    let then = dir.join("then");
    std::fs::write(&then, "the spyc this one started from").unwrap();
    let mut app = App::test_app(dir.to_path_buf());
    app.runtime.started_from = BinaryStamp::of(&then);
    app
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

/// The prompt up, if any.
fn asking(app: &App) -> Option<&str> {
    match &app.state.mode {
        Mode::Prompting(p) => Some(p.prefix.as_str()),
        Mode::Normal => None,
    }
}

/// `:upgrade` with an older spyc installed goes nowhere before it asks, and
/// asks saying the install is older, `n` by default.
#[test]
fn an_upgrade_to_an_older_install_asks_first() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let old = installed(tmp.path(), "0.0.1");
        crate::paths::with_installed_spyc(&old, || {
            let mut app = app_started_before(tmp.path());
            let (mut terminal, fg) = (terminal(), foreground());
            let mut ctx = RunCtx::for_test();
            crate::app::detach::cmd_upgrade(&mut app, "");
            app.settle_detach(&mut terminal);
            let said = app.flash_text().unwrap_or_default().to_owned();
            assert!(
                !said.contains("detach"),
                "the upgrade went ahead to an older spyc without asking: {said}"
            );
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while asking(&app).is_none() && std::time::Instant::now() < until {
                app.drain_landed_work(&mut ctx, &mut terminal, &fg);
                app.settle_detach(&mut terminal);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let question = asking(&app).unwrap_or_default().to_owned();
            assert!(
                question.contains("older")
                    && question.contains("0.0.1")
                    && question.contains("[y/N]"),
                "{question:?}, flashed {:?}",
                app.flash_text()
            );
            let _ = app.handle_key(key('n'));
            app.settle_detach(&mut terminal);
            assert!(asking(&app).is_none(), "the prompt stayed up");
            assert!(
                !app.flash_text().unwrap_or_default().contains("detach"),
                "a no went ahead: {:?}",
                app.flash_text()
            );
        });
    });
}

/// `spyc/behind` names the session's version, so `spyc attach`, which is
/// the spyc installed, can tell an older install from a newer one.
#[test]
fn spyc_behind_names_the_sessions_version() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let answer = app.execute_mcp_command(McpCommand::Behind);
        let McpResponse::Ok { message } = &answer else {
            panic!("{answer:?}");
        };
        let said: serde_json::Value = serde_json::from_str(message).unwrap();
        assert_eq!(
            said["version"].as_str(),
            Some(env!("CARGO_PKG_VERSION")),
            "{said}"
        );
    });
}

/// An installed spyc slow to say its version (a first run on a loaded Mac)
/// is neither older nor of no version: that `:upgrade` is refused saying it
/// was late, nothing is kept of it, and the next `:upgrade` asks it again.
#[test]
fn a_late_version_is_asked_again_never_taken_for_an_older_one() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let d = tmp.path().display().to_string();
        // It reads this build's sessions (H6): only its version is late.
        let reads = crate::state::sessions::READS
            .map(|v| v.to_string())
            .join(" ");
        let path = tmp.path().join("spyc");
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(
                &path,
                format!(
                    "#!/bin/sh\nif [ \"$1\" = --session-versions ]; then echo '{reads}'; exit; fi\necho x >> '{d}/asked'\nif [ \"$(wc -l < '{d}/asked')\" -le 1 ]; then exec sleep 45; fi\necho 'spyc 999.0.0 (0000000)'\n"
                ),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let asked = || {
            std::fs::read_to_string(tmp.path().join("asked"))
                .unwrap_or_default()
                .lines()
                .count()
        };
        crate::paths::with_installed_spyc(&path, || {
            let mut app = app_started_before(tmp.path());
            let (mut terminal, fg) = (terminal(), foreground());
            let mut ctx = RunCtx::for_test();
            let mut settle =
                |app: &mut App, bound: std::time::Duration, done: &dyn Fn(&App) -> bool| {
                    let until = std::time::Instant::now() + bound;
                    while !done(app) && std::time::Instant::now() < until {
                        app.settle_detach(&mut terminal);
                        app.drain_landed_work(&mut ctx, &mut terminal, &fg);
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                };
            let said = |app: &App| app.flash_text().unwrap_or_default().to_owned();
            crate::app::detach::cmd_upgrade(&mut app, "");
            settle(&mut app, std::time::Duration::from_secs(70), &|app| {
                asking(app).is_some() || !said(app).is_empty()
            });
            assert!(
                asking(&app).is_none() && said(&app).contains("in time"),
                "a late answer was taken for one: {:?}, flashed {:?}",
                asking(&app),
                said(&app)
            );
            assert_eq!(asked(), 1, "premise: asked once");
            crate::app::detach::cmd_upgrade(&mut app, "");
            settle(&mut app, std::time::Duration::from_secs(20), &|app| {
                said(app).contains("detach")
            });
            assert_eq!(
                asked(),
                2,
                "the next `:upgrade` never asked again: {}",
                said(&app)
            );
            assert!(said(&app).contains("detach"), "{}", said(&app));
        });
    });
}

/// A late answer serves only the `:upgrade` waiting when it lands. One
/// that stops before it asks (here no newer spyc is installed by then)
/// leaves nothing behind for a later `:upgrade`, which asks again.
#[test]
fn a_late_answer_whose_upgrade_stopped_is_not_kept_for_the_next() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let d = tmp.path().display().to_string();
        // It reads this build's sessions (H6): only its version is late.
        let reads = crate::state::sessions::READS
            .map(|v| v.to_string())
            .join(" ");
        let path = tmp.path().join("spyc");
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(
                &path,
                format!(
                    "#!/bin/sh\nif [ \"$1\" = --session-versions ]; then echo '{reads}'; exit; fi\necho x >> '{d}/asked'\nif [ \"$(wc -l < '{d}/asked')\" -le 1 ]; then exec sleep 45; fi\necho 'spyc 999.0.0 (0000000)'\n"
                ),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let asked = || {
            std::fs::read_to_string(tmp.path().join("asked"))
                .unwrap_or_default()
                .lines()
                .count()
        };
        crate::paths::with_installed_spyc(&path, || {
            let mut app = app_started_before(tmp.path());
            let started_from = app.runtime.started_from.clone();
            let (mut terminal, fg) = (terminal(), foreground());
            let mut ctx = RunCtx::for_test();
            let mut settle =
                |app: &mut App, bound: std::time::Duration, done: &dyn Fn(&App) -> bool| {
                    let until = std::time::Instant::now() + bound;
                    while !done(app) && std::time::Instant::now() < until {
                        app.settle_detach(&mut terminal);
                        app.drain_landed_work(&mut ctx, &mut terminal, &fg);
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                };
            let said = |app: &App| app.flash_text().unwrap_or_default().to_owned();
            crate::app::detach::cmd_upgrade(&mut app, "");
            settle(&mut app, std::time::Duration::from_millis(200), &|_| false);
            // Before the answer lands, this spyc is the one installed: the
            // waiting `:upgrade` stops at "no newer spyc".
            app.runtime.started_from = BinaryStamp::of(&path);
            settle(&mut app, std::time::Duration::from_secs(70), &|app| {
                said(app).contains("no newer spyc")
            });
            assert!(
                said(&app).contains("no newer spyc"),
                "premise: {}",
                said(&app)
            );
            assert_eq!(asked(), 1, "premise: asked once");
            app.runtime.started_from = started_from;
            crate::app::detach::cmd_upgrade(&mut app, "");
            settle(&mut app, std::time::Duration::from_secs(20), &|app| {
                said(app).contains("detach") || said(app).contains("in time")
            });
            assert_eq!(
                asked(),
                2,
                "a later `:upgrade` took the stopped one's late answer, never asking: {}",
                said(&app)
            );
        });
    });
}
