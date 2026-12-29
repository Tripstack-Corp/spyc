//! A codex pane runs outside codex's shared background server, so its hooks
//! and MCP servers inherit this pane's env.

use super::jar_start::short_dir;
use super::*;

/// Codex's shared server spawns every session's hooks and MCP servers with the
/// environment of whichever codex started it. So a pane's `SPYC_MCP_SOCK` and
/// `SPYC_PANE_ID` only reach them when the pane's codex runs on its own; the
/// tab still shows the command the user typed.
#[test]
fn a_codex_pane_runs_without_the_shared_daemon() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let cmd = format!("{} resume abc", fake_agent(&dir, "codex").display());
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);

        assert!(app.open_landed_tab_in(&cmd, &dir));

        assert_eq!(agent_argv(&dir, "codex"), ["--no-daemon", "resume", "abc"]);
        let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
        assert_eq!(
            tabs.tabs()[0].info.command,
            cmd,
            "the tab keeps what was typed"
        );
    });
}

/// A crashed agent tab respawns the same way.
#[test]
fn a_respawned_codex_tab_runs_without_the_shared_daemon() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let cmd = fake_agent(&dir, "codex").display().to_string();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in("cat", &dir));
        // As `:hooks on!` does: the program it replaces ends first (#1792).
        app.runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .unwrap()
            .tabs_mut()[0]
            .pane
            .end_for_restart();

        assert!(app.spawn_agent_into_tab(0, &cmd, &dir, None));
        app.land_started_pane();

        assert_eq!(agent_argv(&dir, "codex"), ["--no-daemon"]);
    });
}

/// `[pane] codex_daemon = true` leaves the command alone, and so does one that
/// already says `--no-daemon`.
#[test]
fn the_daemon_flag_is_added_only_when_wanted_and_missing() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let exe = fake_agent(&dir, "codex").display().to_string();

        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.state.active_project_mut().config.pane.codex_daemon = true;
        assert!(app.open_landed_tab_in(&exe, &dir));
        assert!(
            agent_argv(&dir, "codex").is_empty(),
            "shared daemon allowed: no flag"
        );

        std::fs::remove_file(dir.join("codex.argv")).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in(&format!("{exe} --no-daemon"), &dir));
        assert_eq!(
            agent_argv(&dir, "codex"),
            ["--no-daemon"],
            "not added twice"
        );
    });
}

/// A tab command opening with assignments is still its agent's tab: detected,
/// labelled and decorated by the program after them.
#[test]
fn an_env_prefixed_agent_tab_is_that_agents() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let exe = fake_agent(&dir, "codex").display().to_string();
        let cmd = format!("SPYC_PREFIX_TEST=1 {exe} resume abc");
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);

        assert!(app.open_landed_tab_in(&cmd, &dir));

        assert_eq!(agent_argv(&dir, "codex"), ["--no-daemon", "resume", "abc"]);
        let info = &app.runtime.project().pane_tabs.as_ref().unwrap().tabs()[0].info;
        assert_eq!(
            info.launched_agent().kind(),
            crate::state::sessions::AgentKind::Codex
        );
        assert_eq!(
            info.label.as_given(crate::pane::tabs::AsGiven::ForTest),
            exe,
            "labelled by its program"
        );
    });
}

/// #1868: a tab's label is data, the program its command names, however
/// long, and other code compares it; only the drawn tab cleans and cuts it,
/// keeping its end. The path is made deep here, so it outruns the cut on
/// every platform, not only where the temp dir is long.
#[test]
fn a_long_program_path_is_the_tabs_label_and_cut_only_where_drawn() {
    /// The most columns a drawn name takes (`spyc_jar::clean::NAME_AT_MOST`).
    const DRAWN_AT_MOST: usize = 60;
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut deep = std::fs::canonicalize(tmp.path()).unwrap();
        for depth in 0..6 {
            deep.push(format!("a-directory-at-depth-{depth}"));
        }
        let exe = fake_agent(&deep, "codex").display().to_string();
        assert!(exe.chars().count() > DRAWN_AT_MOST, "premise: {exe}");
        let mut app = App::test_app_in_jars(deep.clone(), &tmp);
        assert!(app.open_landed_tab_in(&exe, &deep));
        let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
        assert_eq!(
            tabs.tabs()[0]
                .info
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest),
            exe,
            "the label is its program, uncut"
        );
        let drawn = crate::app::mouse::tab_hit::tab_layout(tabs, false, 400, |_| false)[0]
            .label_text
            .trim()
            .to_owned();
        assert!(drawn.ends_with("/bin/codex"), "{drawn}");
        assert!(
            unicode_width::UnicodeWidthStr::width(drawn.as_str()) <= DRAWN_AT_MOST,
            "{drawn}"
        );
    });
}
