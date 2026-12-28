//! The guard across a handover: the next spyc knows the vim mode of a Claude
//! that ran on, and that its turn runs, before Claude says either again. It is
//! for vim users alone, so with `/vim` off nothing is saved and no `Esc` is
//! held back. A program started again, and one taken back after a crash, have
//! only what their own reports say.

use super::super::jar_start::{built_jar, end, jar_app, land, script, short_dir, tabs};
use super::*;
use crate::handover_fault::Point;
use crate::pane::jar::place::HOLD;
use crate::state::sessions::{Manifest, load_manifests, parse_manifest, sessions_dir};
use std::path::Path;

/// How a session or a tab goes to the next spyc.
#[derive(Clone, Copy, Debug)]
enum Road {
    /// `^d`, `:upgrade`, and the session `:attach project` asks for: each
    /// saves what it lets go with `save_released`.
    Released,
    /// `:detach project`.
    Project,
    /// `:detach tab`, then `:attach tab`.
    Tab,
}

const ROADS: [Road; 3] = [Road::Released, Road::Project, Road::Tab];

/// spyc with the keyboard in a jarred tab of a stand-in Claude, whose turn a
/// hook opened.
fn at_work(dir: &Path) -> App {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let program = script(&bin, "claude", "exec cat\n");
    let mut app = jar_app(dir, built_jar(), HOLD);
    assert!(app.open_pane_tab_in(&program.display().to_string(), dir));
    land(&mut app);
    app.set_pane_focus(true);
    hook(&mut app, "working", "UserPromptSubmit");
    app
}

/// The session `road` saves, as its file has it.
fn saved_by(app: &mut App, road: Road) -> Value {
    let manifest = match road {
        Road::Released => {
            let _ = app.save_released(Point::DetachSaved).expect("saved");
            load_manifests().remove(0)
        }
        Road::Project => app.moved_manifest(app.state.active, "MOVED"),
        Road::Tab => {
            let (id, owner) = (active(app).id.clone(), active(app).claim_owner.clone());
            app.moved_tab_manifest(&id, &owner, "MOVED")
                .expect("the tab is saved")
        }
    };
    serde_json::to_value(&manifest).unwrap()
}

fn read(file: &Value) -> Manifest {
    parse_manifest(file.clone()).expect("the session loads")
}

fn the_tab(file: &mut Value) -> &mut serde_json::Map<String, Value> {
    file["projects"][0]["tabs"][0].as_object_mut().unwrap()
}

/// The next spyc, with the tab `file` saves, which `app` let go. Its program
/// ran on, unless the file names none.
fn next(app: App, dir: &Path, road: Road, file: &Value) -> App {
    let mut next = taking(app, dir, road, file);
    land(&mut next);
    let ran_on = file["projects"][0]["tabs"][0].get("jar_socket").is_some();
    assert_eq!(tabs(&mut next).active().adopted(), ran_on, "premise");
    next
}

/// [`next`], its tab not landed yet.
fn taking(mut app: App, dir: &Path, road: Road, file: &Value) -> App {
    if let Some(gone) = app.runtime.project_mut().pane_tabs.take() {
        gone.active().host.sever_jar();
    }
    drop(app);
    let mut next = jar_app(dir, built_jar(), HOLD);
    let manifest = read(file);
    // A restore goes by the file on disk where it isn't the one it was given.
    let sessions = sessions_dir().unwrap();
    std::fs::create_dir_all(&sessions).unwrap();
    let on_disk = sessions.join(format!("{}.json", manifest.id));
    std::fs::write(on_disk, file.to_string()).unwrap();
    match road {
        Road::Tab => next.take_tabs("MOVED", &manifest),
        Road::Released | Road::Project => {
            next.restore_session(&manifest);
        }
    }
    next.set_pane_focus(true);
    next
}

fn handed_over(mut app: App, dir: &Path, road: Road) -> App {
    let file = saved_by(&mut app, road);
    next(app, dir, road, &file)
}

/// Run `test` in a directory for its jars and its sessions.
fn in_a_dir(test: impl FnOnce(&Path)) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || test(dir.path()));
}

/// By every road, each mode is known before Claude says it again: a bare
/// `Esc` outside INSERT mode is held back, with the flash.
#[test]
fn esc_is_held_back_right_after_each_handover() {
    for (road, mode) in [
        (Road::Released, "NORMAL"),
        (Road::Released, "VISUAL LINE"),
        (Road::Project, "NORMAL"),
        (Road::Tab, "VISUAL"),
    ] {
        in_a_dir(|dir| {
            let mut app = at_work(dir);
            statusline(&mut app, &vim(mode));
            let mut app = handed_over(app, dir, road);
            assert_eq!(press(&mut app, esc()), None, "{road:?} {mode}");
            assert_eq!(
                app.flash_text(),
                Some(blocked_flash(mode, "^a Esc").as_str())
            );
            end(&mut app);
        });
    }
}

/// In INSERT mode the first `Esc` leaves it and the second is held back, the
/// handover before the first or between them, or two handovers before any
/// status line.
#[test]
fn a_prompt_in_insert_mode_goes_on_through_handovers() {
    for (before, handovers) in [(0, 1), (1, 1), (0, 2), (1, 2)] {
        in_a_dir(|dir| {
            let mut app = at_work(dir);
            statusline(&mut app, &vim("INSERT"));
            for _ in 0..before {
                assert!(press(&mut app, esc()).is_some(), "premise");
            }
            for _ in 0..handovers {
                app = handed_over(app, dir, Road::Released);
            }
            for _ in before..1 {
                assert!(press(&mut app, esc()).is_some(), "it leaves INSERT");
            }
            assert_eq!(press(&mut app, esc()), None, "{before} {handovers}");
            end(&mut app);
        });
    }
}

/// A tool silent for longer than a `working` report lasts: the turn is known
/// to run whether the report ran out before the handover or after it, until
/// its end.
#[test]
fn an_open_turn_outlasts_its_report_through_a_handover() {
    for before in [true, false] {
        in_a_dir(|dir| {
            let mut app = at_work(dir);
            statusline(&mut app, &vim("NORMAL"));
            if before {
                settle(&mut app, Duration::from_mins(6));
                assert!(active(&app).reported.is_none(), "premise: it ran out");
            }
            let mut app = handed_over(app, dir, Road::Released);
            settle(&mut app, Duration::from_mins(12));
            assert_eq!(active(&app).activity, AgentActivity::Idle, "premise");
            assert_eq!(press(&mut app, esc()), None, "ran out first: {before}");
            hook(&mut app, "done", "Stop");
            assert!(press(&mut app, esc()).is_some(), "the turn has ended");
            end(&mut app);
        });
    }
}

/// A turn that ended, or that the user stopped, is over in the next spyc too.
#[test]
fn a_turn_that_is_over_holds_no_esc_after_a_handover() {
    for stopped in [true, false] {
        in_a_dir(|dir| {
            let mut app = at_work(dir);
            statusline(&mut app, &vim("NORMAL"));
            if stopped {
                assert!(press(&mut app, shift_esc()).is_some());
            } else {
                hook(&mut app, "done", "Stop");
            }
            let mut app = handed_over(app, dir, Road::Released);
            settle(&mut app, Duration::from_mins(12));
            assert!(press(&mut app, esc()).is_some(), "stopped: {stopped}");
            end(&mut app);
        });
    }
}

/// A turn whose end the next spyc hears of while it still takes the tab back
/// is over, whatever was saved.
#[test]
fn a_turn_that_ends_as_its_tab_is_taken_back_is_over() {
    in_a_dir(|dir| {
        let mut app = at_work(dir);
        statusline(&mut app, &vim("NORMAL"));
        settle(&mut app, Duration::from_mins(6));
        let file = saved_by(&mut app, Road::Released);
        let mut app = taking(app, dir, Road::Released, &file);
        hook(&mut app, "done", "Stop");
        assert!(active(&app).last_reported.is_some(), "premise: it is heard");
        land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "premise");
        settle(&mut app, Duration::from_mins(12));
        assert!(press(&mut app, esc()).is_some());
        end(&mut app);
    });
}

/// The first status line after a handover decides, whatever was saved. One
/// with `/vim` off ends the guard.
#[test]
fn the_first_status_line_after_a_handover_wins() {
    for (saved, input, passes) in [
        ("NORMAL", no_vim(), true),
        ("NORMAL", vim("INSERT"), true),
        ("NORMAL", vim("REPLACE"), true),
        ("INSERT", vim("NORMAL"), false),
    ] {
        in_a_dir(|dir| {
            let mut app = at_work(dir);
            statusline(&mut app, &vim(saved));
            let mut app = handed_over(app, dir, Road::Released);
            statusline(&mut app, &input);
            let sent = press(&mut app, esc()).is_some();
            assert_eq!(sent, passes, "{saved}, then {input}");
            end(&mut app);
        });
    }
}

/// With `/vim` off, by every road: the file says nothing of a prompt, and no
/// `Esc` is held back before the handover or after it.
#[test]
fn with_vim_off_no_esc_is_held_back_on_any_road() {
    for road in ROADS {
        for turned_off in [true, false] {
            in_a_dir(|dir| {
                let mut app = at_work(dir);
                if turned_off {
                    statusline(&mut app, &vim("NORMAL"));
                    assert_eq!(press(&mut app, esc()), None, "premise: vim is on");
                }
                statusline(&mut app, &no_vim());
                let mut file = saved_by(&mut app, road);
                assert!(!the_tab(&mut file).contains_key("vim"), "{road:?}");
                assert!(press(&mut app, esc()).is_some(), "{road:?}: before");
                let mut app = next(app, dir, road, &file);
                assert!(press(&mut app, esc()).is_some(), "{road:?}: after");
                hook(&mut app, "working", "PreToolUse");
                assert!(press(&mut app, esc()).is_some(), "{road:?}: at work");
                hook(&mut app, "working", "PreToolUse");
                statusline(&mut app, &no_vim());
                assert!(press(&mut app, esc()).is_some(), "{road:?}: said again");
                end(&mut app);
            });
        }
    }
}

/// `[pane] claude_esc_guard = false` holds no `Esc` back after a handover, and
/// a reload of the config turns the guard off and on again there.
#[test]
fn claude_esc_guard_false_lets_esc_through_after_a_handover_and_a_reload() {
    in_a_dir(|dir| {
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        crate::config::with_home_root(&home, || {
            let guard = |app: &mut App, on: bool| {
                let rc = format!("[pane]\nclaude_esc_guard = {on}\n");
                std::fs::write(home.join(".spycrc.toml"), rc).unwrap();
                app.reload_config();
                assert_eq!(
                    app.state.active_project().config.pane.claude_esc_guard,
                    on,
                    "premise: the file is read"
                );
            };
            let mut app = at_work(dir);
            statusline(&mut app, &vim("NORMAL"));
            guard(&mut app, false);
            let file = saved_by(&mut app, Road::Released);
            assert!(press(&mut app, esc()).is_some(), "before");
            let mut app = next(app, dir, Road::Released, &file);
            guard(&mut app, false);
            assert!(press(&mut app, esc()).is_some(), "after a handover");
            hook(&mut app, "working", "PreToolUse");
            guard(&mut app, true);
            assert_eq!(press(&mut app, esc()), None, "on again");
            guard(&mut app, false);
            assert!(press(&mut app, esc()).is_some(), "after a reload");
            end(&mut app);
        });
    });
}

/// A Claude started again starts in a mode of its own: what the handover saved
/// of the one before counts for nothing.
#[test]
fn a_claude_started_again_has_no_saved_mode() {
    in_a_dir(|dir| {
        let mut app = at_work(dir);
        statusline(&mut app, &vim("NORMAL"));
        let mut file = saved_by(&mut app, Road::Released);
        let tab = the_tab(&mut file);
        for of_its_program in ["jar_socket", "jar_process", "jar_program", "program_state"] {
            tab.remove(of_its_program);
        }
        end(&mut app);
        let mut app = next(app, dir, Road::Released, &file);
        hook(&mut app, "working", "PreToolUse");
        assert!(press(&mut app, esc()).is_some());
        end(&mut app);
    });
}

/// The autosave a crash leaves says nothing of the prompt, since it may be
/// hours old. A file that says it but names a spyc that has gone is as old:
/// Claude's own next reports decide.
#[test]
fn after_a_crash_the_mode_is_not_known() {
    for says_it in [false, true] {
        in_a_dir(|dir| {
            let mut app = at_work(dir);
            statusline(&mut app, &vim("NORMAL"));
            let mut file = if says_it {
                saved_by(&mut app, Road::Released)
            } else {
                serde_json::to_value(app.build_manifest()).unwrap()
            };
            assert!(says_it || !the_tab(&mut file).contains_key("vim"));
            let mut crashed = read(&file);
            left_by_a_gone_spyc(&mut crashed);
            let file = serde_json::to_value(&crashed).unwrap();
            let mut app = next(app, dir, Road::Released, &file);
            hook(&mut app, "working", "PreToolUse");
            assert!(press(&mut app, esc()).is_some(), "says it: {says_it}");
            hook(&mut app, "working", "PreToolUse");
            statusline(&mut app, &vim("NORMAL"));
            assert_eq!(press(&mut app, esc()), None, "its own report");
            end(&mut app);
        });
    }
}

/// `:attach` saves this spyc's own session with its tabs' last reports, and
/// spyc runs on: that file says nothing of a prompt either.
#[test]
fn a_session_its_spyc_keeps_saves_no_mode() {
    in_a_dir(|dir| {
        let mut app = at_work(dir);
        statusline(&mut app, &vim("NORMAL"));
        let mut own = app.build_manifest();
        app.carry_live(&mut own);
        let mut file = serde_json::to_value(&own).unwrap();
        assert!(the_tab(&mut file).contains_key("live"), "premise");
        assert!(!the_tab(&mut file).contains_key("vim"));
        end(&mut app);
    });
}

/// A mode a later spyc knows and this one doesn't, and a field of another
/// shape, are not known: the session loads and `Esc` goes through.
#[test]
fn a_saved_mode_this_spyc_cant_read_holds_no_esc() {
    for saved in [
        json!({"mode": "REPLACE", "turn_open": true}),
        json!({"mode": 7, "turn_open": "yes"}),
        json!({}),
        json!("NORMAL"),
        json!(null),
    ] {
        in_a_dir(|dir| {
            let mut app = at_work(dir);
            statusline(&mut app, &vim("NORMAL"));
            let mut file = saved_by(&mut app, Road::Released);
            the_tab(&mut file).insert("vim".into(), saved.clone());
            let mut app = next(app, dir, Road::Released, &file);
            assert!(press(&mut app, esc()).is_some(), "{saved}");
            end(&mut app);
        });
    }
}
