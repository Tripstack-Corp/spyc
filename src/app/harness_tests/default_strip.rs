//! The agent strip of a user who never asked for one, as an upgrade gives it to
//! them: where it shows, what it says and that it costs an agent no size.

use super::jar_start::{built_jar, eventually, jar_app, land, short_dir, shows, tabs};
use super::pane_sizes::{SPLIT, frame, shown, told};
use super::shell_agents::wiring_env;
use super::*;
use crate::agent::tail::Availability;
use crate::app::state::agent_hud::Update;
use crate::config::AgentHudMode;
use crate::state::sessions::{AgentKind, SavedTab};
use crate::test_programs::{notes_each_size_in, sh_c};
use ratatui::layout::Rect;
use std::path::Path;

const SESSION: &str = "11111111-1111-4111-8111-111111111111";

/// An app as a first start of this spyc has it, no `agent_hud` in any file,
/// Claude Code wired and the pane at its usual share of a 120 by 40 window.
fn with_defaults(test: impl FnOnce(&mut App, &Path)) {
    let tmp = short_dir();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&dir.join("state"), || {
        crate::wiring::with_env(wiring_env(&dir), || {
            let mut app = App::test_app_in_jars(dir.clone(), &tmp);
            as_at_first(&mut app);
            app.dispatch_command("hooks on claude");
            app.apply_wiring_outcomes();
            // Where there is no `claude` to run it says so, as an error, which
            // stays until a key.
            app.state.flash = None;
            test(&mut app, &dir);
        });
    });
}

fn as_at_first(app: &mut App) {
    app.view.term_size = (120, 40);
    let project = app.state.active_project_mut();
    assert_eq!(project.config.pane.agent_hud, None, "no file names it");
    project.pane.pane_height_pct = 70;
}

/// The strip's rows as the frame has them, its rule first.
fn strip(app: &App) -> Option<Rect> {
    let (cols, rows) = app.view.term_size;
    app.frame_layout(Rect::new(0, 0, cols, rows)).agent_hud
}

fn says(app: &App) -> Vec<String> {
    let strip = strip(app).expect("a strip is drawn");
    let lines = app.agent_hud_lines(strip);
    lines.iter().map(ToString::to_string).collect()
}

fn settle(app: &mut App) {
    let now = tabs(app).active_info().spawn_at;
    app.settle_agent_hud(now, &mut RunCtx::for_test());
}

/// Take the look at the active tab that is due, at once.
fn look(app: &mut App) {
    if let Some(due) = tabs(app).active_info().fg_check_due {
        app.settle_shell_agents(due, &mut RunCtx::for_test());
    }
    std::thread::sleep(std::time::Duration::from_millis(20));
}

fn open_claude(app: &mut App, dir: &Path) {
    assert!(app.open_pane_tab_as("cat", dir, Some(AgentKind::Claude)));
    land(app);
}

fn report(app: &mut App, session: &str) {
    tabs(app).active_info_mut().live_session_id = Some(session.to_owned());
}

/// What the collector says of the bound session.
fn collected(app: &mut App, availability: Availability) {
    let hud = &mut app.state.active_project_mut().pane.agent_hud;
    let binding = hud.binding.clone().expect("the strip reads a session");
    let mut update = Update::unavailable(binding, availability);
    if let (Availability::Available, Update::Claude(update)) = (availability, &mut update) {
        update.snapshot.subagent_calls = 7;
    }
    assert!(hud.accept(update, (0, 0), jiff::Timestamp::now()));
}

/// From its start, through its first message and a `/clear`, an agent keeps
/// the size it started at, and so it does as tabs are switched and at `^a R`.
#[test]
fn an_agent_hears_no_size_as_its_session_starts_and_fills_the_strip() {
    with_defaults(|app, dir| {
        app.state.active_project_mut().pane.agent_hud.claude_home = Some(dir.to_owned());
        open_claude(app, dir);
        assert!(app.open_landed_tab_in("cat", dir), "a tab with no strip");
        tabs(app).switch_to(0);
        frame(app);
        assert_eq!(strip(app).map(|s| s.height), Some(5), "full from the start");
        let check = |app: &mut App, when: &str| {
            settle(app);
            frame(app);
            assert_eq!(told(app, 0), [], "{when}");
            assert_eq!(strip(app).map(|s| s.height), Some(5), "{when}");
        };
        check(app, "as it started");
        let id = tabs(app).active_info().id.clone();
        app.restart_claude_tab(&id);
        land(app);
        check(app, "restarted for its hooks (`:hooks on!`)");
        report(app, SESSION);
        check(app, "its session reported");
        collected(app, Availability::Missing);
        check(app, "no transcript yet");
        collected(app, Availability::Available);
        check(app, "its first figures");
        report(app, "22222222-2222-4222-8222-222222222222");
        check(app, "/clear");
        for _ in 0..3 {
            tabs(app).switch_to(1);
            frame(app);
            assert_eq!(told(app, 1), [], "the other tab");
            tabs(app).switch_to(0);
            check(app, "tabs switched");
        }
        app.restart_active_tab_now();
        land(app);
        check(app, "^a R");
    });
}

/// Until it has something to show, each row of a strip nobody asked for says
/// what it will hold. The user who asked for one knows, and reads `--`.
#[test]
fn a_new_agents_strip_says_what_its_rows_will_hold() {
    with_defaults(|app, dir| {
        app.state.active_project_mut().pane.agent_hud.claude_home = Some(dir.to_owned());
        open_claude(app, dir);
        settle(app);
        let introduced = |rows: &[String]| {
            assert!(rows[1].contains("tokens in use"), "{rows:?}");
            assert!(rows[2].contains("calls made"), "{rows:?}");
            assert!(
                rows[3].contains("subagents and background work"),
                "{rows:?}"
            );
            assert!(rows[3].contains("hooks unverified"), "{rows:?}");
            assert!(rows[1..3].iter().all(|r| !r.contains("--")), "{rows:?}");
        };
        introduced(&says(app));
        report(app, SESSION);
        settle(app);
        collected(app, Availability::Missing);
        introduced(&says(app));
        // Each status report has the transcript looked up again.
        let id = tabs(app).active_info().id.clone();
        app.state.agent_hud_status_reported(&id);
        settle(app);
        introduced(&says(app));
        collected(app, Availability::Available);
        let rows = says(app);
        assert!(rows[3].starts_with("│ agents      7"), "{rows:?}");
        assert!(!rows[1].contains("tokens in use"), "{rows:?}");

        app.cmd_agent_hud("full");
        report(app, "22222222-2222-4222-8222-222222222222");
        settle(app);
        assert!(says(app)[1].ends_with("awaiting metrics"));
    });
}

/// With no hooks and no conversation the strip would stay empty, so it isn't
/// there. A conversation found brings it once.
#[test]
fn an_agent_with_nothing_to_report_has_no_strip_until_it_has() {
    let tmp = short_dir();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&dir.join("state"), || {
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        as_at_first(&mut app);
        open_claude(&mut app, &dir);
        frame(&mut app);
        assert_eq!(strip(&app), None);
        assert_eq!(told(&mut app, 0), []);
        report(&mut app, SESSION);
        for _ in 0..3 {
            frame(&mut app);
        }
        assert_eq!(strip(&app).map(|s| s.height), Some(5));
        assert_eq!(told(&mut app, 0), [shown(&app)], "one size, with the strip");
        app.state.active_project_mut().pane.agent_hud.choice = Some(AgentHudMode::Full);
        tabs(&mut app).active_info_mut().live_session_id = None;
        assert!(strip(&app).is_some(), "asked for, it shows all the same");
    });
}

/// A shell and an agent whose files spyc doesn't read have none.
#[test]
fn a_shell_and_zot_have_no_strip() {
    with_defaults(|app, dir| {
        for hint in [None, Some(AgentKind::Zot)] {
            assert!(app.open_pane_tab_as("cat", dir, hint));
            land(app);
            tabs(app).active_info_mut().status_hooks_at_spawn = true;
            assert_eq!(strip(app), None, "{hint:?}");
        }
    });
}

/// The rows the agent keeps and the strip's, in windows of 24, 30 and 40 rows,
/// the list above it or zoomed away, in one column and beside a second. An
/// agent never has fewer than 14 rows for a strip nobody asked for.
#[test]
fn what_the_default_strip_takes_in_each_window() {
    with_defaults(|app, dir| {
        open_claude(app, dir);
        // (columns, rows, zoomed, split) => (the agent's rows, the strip's)
        for ((cols, rows, zoomed, split), want) in [
            ((80, 24, false, false), (16, 0)),
            ((80, 24, true, false), (17, 5)),
            ((80, 30, false, false), (15, 5)),
            ((80, 30, true, false), (23, 5)),
            ((80, 40, false, false), (22, 5)),
            ((80, 40, true, false), (33, 5)),
            // Half of 80 columns is too narrow for it.
            ((80, 24, false, true), (16, 0)),
            ((80, 40, false, true), (27, 0)),
            ((120, 24, false, true), (16, 0)),
            ((120, 30, false, true), (15, 5)),
            ((120, 40, false, true), (22, 5)),
        ] {
            app.view.term_size = (cols, rows);
            let project = app.state.active_project_mut();
            project.vsplit = split.then_some(SPLIT);
            project.pane.zoom = if zoomed {
                state::ZoomTarget::BottomPane
            } else {
                state::ZoomTarget::None
            };
            let taken = strip(app).map_or(0, |s| s.height);
            assert_eq!(
                (shown(app).0, taken),
                want,
                "{cols} by {rows}, zoomed {zoomed}, split {split}"
            );
        }
    });
}

/// The rule says how to be rid of the strip until the user names a mode, opens
/// its menu or has had enough of hints.
#[test]
fn the_rule_says_how_to_turn_it_off_until_that_is_known() {
    let hint = ":agent hud off hides this";
    type Learns = fn(&mut App);
    let teaches: [(&str, Learns); 4] = [
        ("a mode named", |app| {
            app.dispatch_command("agent hud full");
        }),
        ("its menu", |app| {
            app.open_agent_hud_menu();
            app.clear_chord_hint();
        }),
        ("hints off", |app| app.state.hints_off = true),
        ("a file", |app| {
            let config = &mut app.state.active_project_mut().config;
            config.pane.agent_hud = Some(AgentHudMode::Full);
        }),
    ];
    for (what, learn) in teaches {
        with_defaults(|app, dir| {
            open_claude(app, dir);
            let rule = |app: &mut App| {
                let y = strip(app).unwrap().y;
                let mut terminal =
                    ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
                terminal.draw(|f| app.render(f)).unwrap();
                let buf = terminal.backend().buffer().clone();
                (0..120).map(|x| buf[(x, y)].symbol()).collect::<String>()
            };
            assert!(rule(app).ends_with(&format!("─ {hint} ─")), "{what}");
            learn(app);
            assert_eq!(rule(app), "─".repeat(120), "{what}");
        });
    }
}

/// `:agent hud off` hides it and says what does so for good.
#[test]
fn off_hides_it_and_names_the_line_that_keeps_it_off() {
    with_defaults(|app, dir| {
        open_claude(app, dir);
        assert!(strip(app).is_some());
        app.dispatch_command("agent hud off");
        assert_eq!(strip(app), None);
        let said = app.flash_text().unwrap_or_default();
        assert!(said.contains("agent_hud = \"off\""), "{said}");
        assert_eq!(
            app.build_manifest().projects[0].agent_hud,
            Some(AgentHudMode::Off),
            "-r brings the choice back"
        );
    });
}

/// An image over the whole window, as `Enter` on a picture, `^a g` and a
/// diagram show one.
fn show_image(app: &mut App) {
    let protocol = crate::app::image_ops::raster_to_protocol(
        image::DynamicImage::new_rgba8(1, 1),
        &ratatui_image::picker::Picker::halfblocks(),
        1,
        1,
    )
    .unwrap();
    app.view.image_view = Some(crate::app::ImageView {
        protocol,
        encoded: Vec::new().into(),
        ext: "png",
        dims: (1, 1),
        origin: crate::app::image_ops::ImageOrigin::Pending { seq: 0 },
        dark: false,
        flash: None,
    });
}

/// An image shown over the window, a second one opened from it, and both gone
/// are nothing to the agent below. A window resized meanwhile is one size.
#[test]
fn an_image_over_the_window_tells_the_agent_no_size() {
    for mode in [
        None,
        Some(AgentHudMode::Off),
        Some(AgentHudMode::Compact),
        Some(AgentHudMode::Full),
    ] {
        with_defaults(|app, dir| {
            app.state.active_project_mut().pane.agent_hud.choice = mode;
            open_claude(app, dir);
            frame(app);
            assert_eq!(told(app, 0), [], "premise");
            let rows = strip(app).map(|s| s.height);
            for _ in 0..2 {
                show_image(app);
                frame(app);
                assert_eq!(told(app, 0), [], "{mode:?}, shown");
                assert_eq!(strip(app).map(|s| s.height), rows, "{mode:?}");
            }
            app.handle_resize(110, 44);
            frame(app);
            let now = shown(app);
            assert_eq!(told(app, 0), [now], "{mode:?}, resized under it");
            app.view.image_view = None;
            frame(app);
            assert_eq!(told(app, 0), [], "{mode:?}, closed");
        });
    }
}

/// Each open project's label and the mode `:agent hud` chose there.
fn chosen(app: &App) -> Vec<(String, Option<AgentHudMode>)> {
    let projects = app.state.open_projects();
    projects
        .map(|p| (p.label(), p.pane.agent_hud.choice))
        .collect()
}

fn made(dir: &Path, name: &str) -> std::path::PathBuf {
    let at = dir.join(name);
    std::fs::create_dir_all(&at).unwrap();
    at
}

/// A mode named holds in every project of the run: those open, one opened
/// after, one reopened and one another spyc hands over, whatever they saved.
#[test]
fn a_mode_named_holds_in_every_project_open_and_opened_after() {
    use crate::app::state::folder::{NewProject, ProjectFound};
    for (mode, other) in [
        (AgentHudMode::Off, AgentHudMode::Full),
        (AgentHudMode::Compact, AgentHudMode::Off),
        (AgentHudMode::Full, AgentHudMode::Compact),
    ] {
        with_defaults(|app, dir| {
            let first = app.state.active;
            app.open_project_now(&made(dir, "open"));
            let mut saved = app.build_manifest().projects[1].clone();
            saved.agent_hud = Some(other);
            app.make_active(first);
            app.dispatch_command(&format!("agent hud {}", mode.as_str()));
            let said = app.flash_text().unwrap_or_default().to_owned();
            assert!(said.contains("every project"), "{said}");

            app.open_project_now(&made(dir, "new"));
            open_claude(app, dir);
            assert_eq!(app.active_strip(), crate::ui::agent_hud::Strip::Asked(mode));
            let at = made(dir, "reopened");
            (saved.home, saved.start_dir) = (Some(at.clone()), at.clone());
            let places = crate::config::ConfigPlaces::here();
            app.open_found(ProjectFound {
                open: None,
                closed: Vec::new(),
                new: NewProject::read(&at, &at, &places),
                saved: Some(Box::new(saved.clone())),
                places: crate::app::session_restore::places::Places::default(),
            });
            let at = made(dir, "handed");
            (saved.home, saved.start_dir) = (Some(at.clone()), at);
            let held = crate::state::sessions::Held::by_running(&[]);
            assert!(app.restore_handed_over(&saved, &held).is_some());

            let all = chosen(app);
            assert_eq!(all.len(), 5, "{all:?}");
            assert!(all.iter().all(|(_, m)| *m == Some(mode)), "{all:?}");
            app.dispatch_command(&format!("agent hud {}", other.as_str()));
            let all = chosen(app);
            assert!(all.iter().all(|(_, m)| *m == Some(other)), "{all:?}");
        });
    }
}

/// A restored session has in each project what it saved there. Where they all
/// saved one mode, it was said of all, and holds for one opened after too:
/// `:upgrade` in place restores the session it was said in.
#[test]
fn a_restored_session_keeps_what_each_project_saved() {
    let off = Some(AgentHudMode::Off);
    for (second, later) in [(off, off), (None, None), (Some(AgentHudMode::Full), None)] {
        with_defaults(|app, dir| {
            app.open_project_now(&made(dir, "open"));
            app.dispatch_command("agent hud off");
            let mut saved = app.build_manifest();
            let modes: Vec<_> = saved.projects.iter().map(|p| p.agent_hud).collect();
            assert_eq!(modes, [off, off], "each project saves its own");
            saved.projects[1].agent_hud = second;
            let mut fresh = App::test_app(dir.to_owned());
            fresh.restore_session(&saved);
            fresh.open_project_now(&made(dir, "later"));
            let modes: Vec<_> = chosen(&fresh).into_iter().map(|(_, m)| m).collect();
            assert_eq!(modes, [off, second, later]);
        });
    }
}

/// The user's own file edited is the newer word, for the projects opened after
/// as for those open. An edit of anything else, or of one project's file,
/// leaves the others what was said.
#[test]
fn only_an_edit_of_agent_hud_replaces_what_was_said() {
    with_defaults(|app, dir| {
        let (home, config) = (made(dir, "home"), made(dir, "config"));
        made(&config, "projects");
        let x = made(dir, "x");
        let rc = home.join(".spycrc.toml");
        let xs = |mode: &str| {
            let text = format!("home = {x:?}\n[pane]\nagent_hud = \"{mode}\"\n");
            std::fs::write(config.join("projects/x.toml"), text).unwrap();
        };
        let modes = |app: &App| -> Vec<_> {
            let projects = app.state.open_projects();
            projects
                .map(|p| p.pane.agent_hud.mode(p.config.pane.agent_hud))
                .collect()
        };
        let (off, compact, full) = (
            Some(AgentHudMode::Off),
            Some(AgentHudMode::Compact),
            Some(AgentHudMode::Full),
        );
        crate::config::with_home_root(&home, || {
            crate::state::with_config_root(&config, || {
                xs("compact");
                app.open_project_now(&x);
                app.dispatch_command("agent hud off");
                std::fs::write(&rc, "[pager]\ntab_width = 2\n").unwrap();
                app.reload_config();
                assert_eq!(modes(app), [off, off], "another setting edited");
                xs("full");
                app.reload_config();
                assert_eq!(modes(app), [off, full], "x's own file edited");
                app.open_project_now(&made(dir, "after"));
                assert_eq!(modes(app), [off, full, off]);
                std::fs::write(&rc, "[pane]\nagent_hud = \"compact\"\n").unwrap();
                app.reload_config();
                app.open_project_now(&made(dir, "last"));
                assert_eq!(modes(app), [compact, full, compact, compact]);
            });
        });
    });
}

/// What `agent_hud` the user's own files name counts with a mistake in them, at launch as
/// for a project opened later: beside another wrong setting, and from one file when the
/// other can't be loaded. A repo's says nothing.
#[test]
fn a_file_with_a_mistake_still_turns_the_strip_off() {
    use crate::app::state::folder::NewProject;
    let (off, compact) = (Some(AgentHudMode::Off), Some(AgentHudMode::Compact));
    let bad = "[pager]\ntab_width = \"wide\"\n";
    for (users, own, want, fails) in [
        (
            format!("[pane]\nagent_hud = \"off\"\n{bad}"),
            None,
            off,
            false,
        ),
        (
            "[pane]\nagent_hud = \"off\"\n".into(),
            Some(bad),
            off,
            false,
        ),
        (
            "[pane]\nagent_hud = \"off\"\n".into(),
            Some("[pane]\nagent_hud = \"compact\"\njars = 3\n"),
            compact,
            false,
        ),
        (
            "[pane]\nagent_hud = \"off\"\n".into(),
            Some("[pane]\nagent_hud = 3\n"),
            off,
            true,
        ),
        ("[pane]\nagent_hud = false\n".into(), None, None, true),
        (
            "[pane]\nagent_hud = \"off\"\nnot toml".into(),
            None,
            None,
            true,
        ),
    ] {
        with_defaults(|_, dir| {
            let (home, config) = (made(dir, "home"), made(dir, "config"));
            let own_files = made(&config, "projects");
            let repo = made(dir, "repo");
            std::fs::write(home.join(".spycrc.toml"), &users).unwrap();
            std::fs::write(repo.join(".spycrc.toml"), "[pane]\nagent_hud = \"full\"\n").unwrap();
            if let Some(own) = own {
                let text = format!("home = {repo:?}\n{own}");
                std::fs::write(own_files.join("repo.toml"), text).unwrap();
            }
            crate::config::with_home_root(&home, || {
                crate::state::with_config_root(&config, || {
                    let (launched, note) = crate::app::bootstrap::launch_config(&repo);
                    let note = note.unwrap_or_default();
                    assert_eq!(note.contains("config error"), fails, "premise: {note}");
                    assert_eq!(launched.pane.agent_hud, want, "{users} {own:?}");
                    let places = crate::config::ConfigPlaces::here();
                    let new = NewProject::read(&repo, &repo, &places);
                    let wrong = new.problem.or_else(|| new.config.problems(false));
                    assert!(wrong.is_some(), "premise");
                    assert_eq!(new.config.pane.agent_hud, want, "{users} {own:?}");
                });
            });
        });
    }
}

/// Wherever the strip shows unasked, its rule has room for the hint.
#[test]
fn the_hint_fits_the_narrowest_strip() {
    with_defaults(|app, dir| {
        open_claude(app, dir);
        let mut narrowest = 0;
        for cols in (40..=60).rev() {
            app.view.term_size = (cols, 40);
            let Some(strip) = strip(app) else { break };
            let hint = app.agent_hud_hint().expect("the hint");
            let rule = crate::ui::agent_hud::rule(strip.width, Some(hint), &app.view.theme);
            assert!(rule.to_string().contains(hint), "{cols}: {rule}");
            narrowest = cols;
        }
        assert_eq!(narrowest, 50);
    });
}

/// A saved tab, taken back from `socket` when one is given.
fn saved(dir: &Path, command: &str, id: &str, socket: Option<&Path>) -> SavedTab {
    serde_json::from_value(serde_json::json!({
        "command": command, "label": "claude", "cwd": dir, "pane_id": id,
        "agent_kind": "claude", "agent_hint": "claude", "agent_session_id": SESSION,
        "jar_socket": socket,
    }))
    .unwrap()
}

/// `-r` starts a saved agent at the size it is drawn at, wired or not.
#[test]
fn a_restored_agent_starts_at_the_size_above_its_strip() {
    let tmp = short_dir();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&dir.join("state"), || {
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        as_at_first(&mut app);
        let tab = saved(&dir, "cat", "pane-1", None);
        let slot = super::super::pane_tabs::TabSlot::Append;
        assert!(app.spawn_pane_tab("cat", &dir, slot, None, Some(&tab), tab.agent_hint));
        land(&mut app);
        frame(&mut app);
        assert_eq!(strip(&app).map(|s| s.height), Some(5));
        assert_eq!(told(&mut app, 0), []);
    });
}

/// `:upgrade` and `-r` after a crash take a running agent back: its program
/// reads no size, since it has the one it had.
#[test]
fn an_agent_taken_back_from_its_jar_reads_no_new_size() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        crate::wiring::with_env(wiring_env(dir.path()), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            as_at_first(&mut app);
            app.dispatch_command("hooks on claude");
            app.apply_wiring_outcomes();
            let log = dir.path().join("sizes");
            let program = sh_c(&notes_each_size_in(&log));
            assert!(app.open_pane_tab_as(&program, dir.path(), Some(AgentKind::Claude)));
            land(&mut app);
            frame(&mut app);
            shows(&mut app, "ready");
            assert!(strip(&app).is_some(), "premise");
            let read = || std::fs::read_to_string(&log).unwrap_or_default();
            let had = (read(), shown(&app));

            taken_back(&mut app, |id, socket| {
                saved(dir.path(), &program, id, Some(socket))
            });
            frame(&mut app);
            assert_eq!(shown(&app), had.1);
            // A size it is told now is read after any told before it.
            app.handle_resize(100, 36);
            frame(&mut app);
            let (rows, cols) = shown(&app);
            eventually("the program to read the resize", || {
                read().len() > had.0.len()
            });
            assert_eq!(read(), format!("{}{rows} {cols}\n", had.0));
            super::jar_start::end(&mut app);
        });
    });
}

/// The active tab's connection lost, as a spyc that has gone loses it, and the
/// tab restored from what `record` saves of its id and jar.
pub(super) fn taken_back(app: &mut App, record: impl FnOnce(&str, &Path) -> SavedTab) {
    let socket = tabs(app).active().jar_socket().unwrap().to_path_buf();
    let id = tabs(app).active_info().id.clone();
    let first = app.runtime.project_mut().pane_tabs.take().unwrap();
    first.active().host.sever_jar();
    drop(first);
    let tab = record(&id, &socket);
    let slot = super::super::pane_tabs::TabSlot::Append;
    let (command, cwd) = (tab.command.clone(), tab.cwd.clone());
    assert!(app.spawn_pane_tab(&command, &cwd, slot, None, Some(&tab), tab.agent_hint));
    land(app);
    assert!(tabs(app).active().adopted(), "premise: taken back");
}

/// Look at the shell tab, as its output has the loop do, until it runs Claude.
fn until_claude_runs(app: &mut App) {
    let what = "the shell's agent to be seen";
    let mut patience = crate::patience::Patience::new(what);
    while tabs(app).active_info().agent().kind() != AgentKind::Claude {
        app.drain_pane_output();
        frame(app);
        look(app);
        patience.tick(|| what.to_owned());
    }
    frame(app);
}

/// A shell's record names no agent. The one typed into it has the size above
/// its strip and is told no other as it is taken back and found again.
#[test]
fn an_agent_typed_into_a_shell_reads_no_new_size_when_taken_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        crate::wiring::with_env(wiring_env(dir.path()), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            as_at_first(&mut app);
            app.dispatch_command("hooks on claude");
            app.apply_wiring_outcomes();
            assert!(app.open_pane_tab_in("sh", dir.path()));
            land(&mut app);
            frame(&mut app);
            assert_eq!(strip(&app), None, "premise: a shell has none");
            let log = dir.path().join("sizes");
            let claude = super::shell_agents::fake_agents(dir.path()).join("claude");
            let line = format!("{} -c '{}'\r", claude.display(), notes_each_size_in(&log));
            let pane = tabs(&mut app).active_mut();
            pane.send_bytes(line.as_bytes()).unwrap();
            until_claude_runs(&mut app);
            assert!(strip(&app).is_some(), "premise: its strip shows");
            let (rows, cols) = shown(&app);
            let read = || std::fs::read_to_string(&log).unwrap_or_default();
            let had = format!("{rows} {cols}\n");
            eventually("the agent to read its strip's size", || read() == had);

            taken_back(&mut app, |id, socket| {
                serde_json::from_value(serde_json::json!({
                    "command": "sh", "label": "sh", "cwd": dir.path(), "pane_id": id,
                    "jar_socket": socket,
                }))
                .unwrap()
            });
            for _ in 0..3 {
                frame(&mut app);
            }
            assert_eq!(told(&mut app, 0), [], "before it is looked at");
            until_claude_runs(&mut app);
            assert_eq!(shown(&app), (rows, cols));
            app.handle_resize(100, 36);
            frame(&mut app);
            let (rows, cols) = shown(&app);
            eventually("the agent to read the resize", || read().len() > had.len());
            assert_eq!(read(), format!("{had}{rows} {cols}\n"));
            super::jar_start::end(&mut app);
        });
    });
}

/// A shell taken back with no agent is as big as the pane once looked at.
#[test]
fn a_shell_taken_back_with_an_agents_size_grows_once_none_is_seen() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        as_at_first(&mut app);
        assert!(app.open_pane_tab_in("sh", dir.path()));
        land(&mut app);
        frame(&mut app);
        let whole = shown(&app);
        let (rows, cols) = app.tab_start_size(AgentKind::Claude, true);
        assert!(rows < whole.0, "premise");
        // Its agent ended as this spyc went, before a look said so.
        let shell = tabs(&mut app).active_mut();
        shell.resize(rows, cols).unwrap();
        shell.send_bytes(b"stty size\r").unwrap();
        shows(&mut app, &format!("{rows} {cols}"));
        taken_back(&mut app, |id, socket| {
            serde_json::from_value(serde_json::json!({
                "command": "sh", "label": "sh", "cwd": dir.path(), "pane_id": id,
                "jar_socket": socket,
            }))
            .unwrap()
        });
        let mut patience = crate::patience::Patience::new("the shell to be looked at");
        while tabs(&mut app).active_info().size_kept {
            look(&mut app);
            patience.tick(|| "no look".to_owned());
        }
        frame(&mut app);
        assert_eq!(told(&mut app, 0), [whole]);
        super::jar_start::end(&mut app);
    });
}
