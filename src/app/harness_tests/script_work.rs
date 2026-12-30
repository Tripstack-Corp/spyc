//! A Lua script under way as spyc's process goes: it runs in that process, so it ends
//! half done (#2791). Every way out asks or refuses, as it does while a copy runs
//! (`file_work.rs`).

use std::path::Path;

use super::*;
use crate::app::{Message, Wake};
use crate::mcp_cmd::{McpCommand, McpResponse, ReleaseAnswer};

const SAID: &str = "the Lua script slow is still running and would be cut short";

/// Runs until there is a file `GO`, and then writes `DONE`.
const SLOW: &str = "local go
repeat go = io.open(spyc.context().cwd .. '/GO') until go
local done = io.open(spyc.context().cwd .. '/DONE', 'w')
done:write('all of it')
done:close()
";

/// An app whose script `slow` runs, for as long as `check` likes: what it is handed
/// lets the script end, and sees that it did all it does.
fn while_a_script_runs(check: impl FnOnce(&mut App, &dyn Fn(&mut App))) {
    let tmp = tempfile::tempdir().unwrap();
    let (state, config) = (tmp.path().join("state"), tmp.path().join("config"));
    std::fs::create_dir_all(config.join("lua")).unwrap();
    std::fs::write(config.join("lua/slow.lua"), SLOW).unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap().join("here");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("installed"), "").unwrap();
    crate::state::with_state_root(&state, || {
        crate::state::with_config_root(&config, || {
            let mut app = App::test_app(dir.clone());
            app.state.session_name = Some("ANISE".into());
            app.runtime.started_from = crate::app::detach::BinaryStamp::of(&dir.join("installed"));
            app.agree_to_installed();
            let (tx, _rx) = std::sync::mpsc::channel();
            app.runtime.pane_wake_tx = Some(tx.clone());
            app.runtime.lua = Some(crate::lua::LuaWorker::spawn(move || {
                let _ = tx.send(Message::Wake(Wake::Lua));
            }));
            app.apply_lua_binding("slow");
            runs(&app);
            check(&mut app, &|app| ends(app, &dir));
        });
    });
}

fn runs(app: &App) {
    crate::patience::until("it runs", std::time::Duration::from_millis(1), || {
        app.runtime
            .lua
            .as_ref()
            .is_some_and(crate::lua::LuaWorker::is_busy)
    });
}

fn ends(app: &mut App, dir: &Path) {
    std::fs::write(dir.join("GO"), "").unwrap();
    crate::patience::until("it ends", std::time::Duration::from_millis(1), || {
        app.handle_lua_done().0
    });
    let done = std::fs::read_to_string(dir.join("DONE"));
    assert_eq!(done.unwrap(), "all of it", "{:?}", app.flash_text());
}

/// The question on screen, which goes.
fn asked(app: &mut App) -> String {
    match std::mem::replace(&mut app.state.mode, Mode::Normal) {
        Mode::Prompting(p) => p.prefix,
        Mode::Normal => String::new(),
    }
}

type WayOut = fn(&mut App);

#[test]
fn each_way_out_asks_while_a_script_runs() {
    while_a_script_runs(|app, ends| {
        let ways: [(&str, WayOut); 3] = [
            ("detach", App::detach),
            ("upgrade", App::upgrade),
            ("quit", App::quit_command),
        ];
        let mut questions = Vec::new();
        for (verb, way) in ways {
            way(app);
            questions.push((verb, asked(app)));
        }
        app.request_quit();
        let flash = app.flash_text().unwrap_or_default().to_string();
        let went = app.state.should_quit || app.runtime.handover_state.asked;
        ends(app);
        assert!(!went, "it was cut short unasked: {questions:?}");
        for (verb, question) in questions {
            assert!(question.contains(SAID), "{verb}: {question:?}");
            assert!(
                question.contains(&format!("{verb} anyway?")),
                "{verb}: {question:?}"
            );
        }
        assert!(flash.contains(SAID), "{flash:?}");
    });
}

#[test]
fn no_way_out_asks_once_the_script_has_ended() {
    while_a_script_runs(|app, ends| {
        ends(app);
        app.quit_command();
        assert_eq!(asked(app), "");
        assert!(app.state.should_quit);
    });
    while_a_script_runs(|app, ends| {
        ends(app);
        app.detach();
        assert_eq!(asked(app), "");
        assert!(app.runtime.handover_state.asked);
    });
}

/// Another terminal's `spyc attach`, with and without an upgrade, and another spyc's
/// `:attach`: no one need be there to answer.
#[test]
fn another_spyc_is_refused_while_a_script_runs() {
    while_a_script_runs(|app, ends| {
        app.state.session_id = Some(7);
        let upgrade = app.accept_upgrade(1);
        let (_say, answer) = ReleaseAnswer::new(None);
        let release = app.release_session(answer);
        let (ask, _outcome) = crate::mcp::DetachAsk::of(7, 1);
        let taken = app.execute_mcp_command(McpCommand::Detach { ask });
        ends(app);
        for told in [upgrade, release, taken] {
            assert!(
                matches!(&told, McpResponse::Error { message } if message.contains(SAID)),
                "{told:?}"
            );
        }
    });
}

/// In spyc's own jar a detach only frees the terminal, and the script goes on.
#[test]
fn a_detach_in_spycs_own_jar_asks_nothing_of_a_script() {
    while_a_script_runs(|app, ends| {
        let at = app.state.cur().listing.dir.join("ANISE.sock");
        app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named("ANISE", at));
        app.detach();
        assert_eq!(asked(app), "");
        assert!(app.runtime.detach_pending);
        ends(app);
    });
}

/// One the user has stopped is no reason to ask: it is on its way out.
#[test]
fn a_script_the_user_stopped_isnt_asked_about() {
    while_a_script_runs(|app, _ends| {
        if let Some(lua) = &app.runtime.lua {
            lua.request_abort();
        }
        app.runtime.lua_inflight = None;
        app.quit_command();
        assert_eq!(asked(app), "");
        assert!(app.state.should_quit);
    });
}

/// Writes `STARTED`, then waits for the file `GO`, some twenty seconds at the most, and
/// writes `ENDED`.
const WAITS: &str = ": > STARTED; i=0; while [ ! -e GO ] && [ $i -lt 400 ]; do sleep 0.05; \
                     i=$((i+1)); done; : > ENDED";

/// The files [`WAITS`] writes and reads are in `dir`, which the command goes to first.
fn waits_in(dir: &Path) -> String {
    format!("cd '{}'; {WAITS}", dir.display())
}

/// Quit by keys while the script `slow`, of the text `script` makes of a command, waits
/// for that command. The question there was, and whether the command had ended once spyc
/// had let its script go. The command has ended as this returns.
fn quits_beside_a_command(script: impl FnOnce(&str) -> String) -> (String, bool) {
    let tmp = tempfile::tempdir().unwrap();
    let (state, config) = (tmp.path().join("state"), tmp.path().join("config"));
    let dir = std::fs::canonicalize(tmp.path()).unwrap().join("here");
    std::fs::create_dir(&dir).unwrap();
    std::fs::create_dir_all(config.join("lua")).unwrap();
    std::fs::write(config.join("lua/slow.lua"), script(&waits_in(&dir))).unwrap();
    let there = |name: &str| dir.join(name).exists();
    let look = std::time::Duration::from_millis(1);
    let (question, ended) = crate::state::with_state_root(&state, || {
        crate::state::with_config_root(&config, || {
            let mut app = App::test_app(dir.clone());
            let (tx, _rx) = std::sync::mpsc::channel();
            app.runtime.pane_wake_tx = Some(tx);
            app.apply_lua_binding("slow");
            crate::patience::until("the command runs", look, || there("STARTED"));
            app.quit_command();
            let question = match &app.state.mode {
                Mode::Prompting(p) => p.prefix.clone(),
                Mode::Normal => String::new(),
            };
            app.handle_key(key('y')).unwrap();
            assert!(app.state.should_quit, "{question:?}");
            drop(app);
            (question, there("ENDED"))
        })
    });
    std::fs::write(dir.join("GO"), "").unwrap();
    crate::patience::until("the command ends", look, || there("ENDED"));
    (question, ended)
}

/// Lua can't be stopped inside a call that blocks (#2808): spyc goes, the command runs on,
/// and the question has said that it may.
#[test]
fn a_quit_leaves_a_command_a_script_waits_for() {
    let (question, ended) =
        quits_beside_a_command(|command| format!("os.execute([[{command}]])\n"));
    assert!(!ended, "the quit waited for the command");
    assert!(question.contains(SAID), "{question:?}");
    let started = "what it started may run on: `cd ";
    assert!(question.contains(started), "{question:?}");
}

/// The same of one whose output the script reads.
#[test]
fn a_quit_leaves_a_command_a_script_reads_from() {
    let (question, ended) =
        quits_beside_a_command(|command| format!("io.popen([[{command}]]):read('a')\n"));
    assert!(!ended, "the quit waited for the command");
    let started = "what it started may run on: `cd ";
    assert!(question.contains(started), "{question:?}");
}

/// A script that was stopped is still in a call that blocks: the question says what it
/// waits for, though it isn't cut short by the quit.
#[test]
fn a_stopped_scripts_command_is_asked_about() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    std::fs::write(
        dir.join("slow.lua"),
        format!("os.execute([[{}]])\n", waits_in(&dir)),
    )
    .unwrap();
    let mut app = App::test_app(dir.clone());
    let worker = crate::lua::LuaWorker::spawn(|| {});
    let job = crate::lua::LuaJob::RunFile {
        name: "slow".into(),
        lua_dir: dir.clone(),
        snapshot: app.snapshot_context(),
    };
    worker.submit(job).unwrap();
    let look = std::time::Duration::from_millis(1);
    crate::patience::until("the command runs", look, || dir.join("STARTED").exists());
    worker.request_abort();
    app.runtime.lua = Some(worker);
    app.quit_command();
    let question = asked(&mut app);
    std::fs::write(dir.join("GO"), "").unwrap();
    crate::patience::until("the command ends", look, || dir.join("ENDED").exists());
    assert!(
        question.contains("a Lua script that was stopped"),
        "{question:?}"
    );
    assert!(question.contains("may run on: `cd "), "{question:?}");
}
