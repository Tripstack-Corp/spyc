use super::jar_start::short_dir;
use super::*;
use crate::app::tasks::TaskStatus;

// ── pane/pty workflow smoke tests ──
// These spawn a real `cat` pane (the established pattern — cat blocks on
// stdin, keeping the pty alive for the test) and drive the App-level pane
// handlers. A handful of smoke tests; the pure decision logic
// (decide_scroll_source, PaneTabs index math) is unit-tested in src/pane.

/// `new_tab_cwd = worktree_root`: a bare pane tab spawns at the focused
/// column's worktree root — `gw`'s target — not wherever the file list has
/// been browsed to, and moves focus into the pane.
#[test]
fn open_pane_tab_worktree_root_anchors_there_and_focuses_pane() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let root = tmp.path().join("repo");
        let browsed = tmp.path().join("repo/src/app");
        std::fs::create_dir_all(&browsed).unwrap();
        // Browsing has moved the list deep into the tree, but the pane must
        // anchor to the worktree root (wherever `gw` would jump).
        let mut app = App::test_app_in_jars(browsed.clone(), &tmp);
        app.state.active_project_mut().config.pane.new_tab_cwd =
            crate::config::NewTabCwd::WorktreeRoot;
        app.state
            .active_project_mut()
            .left
            .git_cache
            .current_repo_root = Some(root.clone());
        assert!(app.runtime.project().pane_tabs.is_none());
        app.open_landed_tab("cat");
        let tabs = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .expect("a tab was opened");
        assert_eq!(tabs.active_info().cwd, root, "anchors at the worktree root");
        assert_ne!(tabs.active_info().cwd, browsed, "not the browsed dir");
        assert_eq!(
            app.state.active_project().focus,
            state::Focus::Pane,
            "opening a pane focuses it"
        );
    });
}

/// By default (`new_tab_cwd = project_home`) a bare pane tab anchors at
/// PROJECT_HOME — not the focused worktree root, and not wherever the list
/// has been browsed to.
#[test]
fn open_pane_tab_defaults_to_project_home() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let home = tmp.path().join("proj");
        let browsed = tmp.path().join("proj/sub");
        std::fs::create_dir_all(&browsed).unwrap();
        let mut app = App::test_app_in_jars(browsed.clone(), &tmp);
        app.state.active_project_mut().config.pane.new_tab_cwd =
            crate::config::PaneConfig::default().new_tab_cwd;
        app.state.active_project_mut().home = Some(home.clone());
        // A worktree root is set too — ProjectHome must win over it.
        app.state
            .active_project_mut()
            .left
            .git_cache
            .current_repo_root = Some(browsed.clone());
        app.open_landed_tab("cat");
        let tabs = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .expect("a tab was opened");
        assert_eq!(tabs.active_info().cwd, home, "anchors at PROJECT_HOME");
        assert_ne!(tabs.active_info().cwd, browsed, "not the browsed dir");
    });
}

/// `new_tab_cwd = browse_dir` restores the "open here" behaviour: the pane
/// spawns in the focused column's current listing dir, ignoring PROJECT_HOME.
#[test]
fn open_pane_tab_browse_dir_uses_listing_dir() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let home = tmp.path().join("proj");
        let browsed = tmp.path().join("proj/sub");
        std::fs::create_dir_all(&browsed).unwrap();
        let mut app = App::test_app_in_jars(browsed.clone(), &tmp);
        app.state.active_project_mut().home = Some(home);
        app.state.active_project_mut().config.pane.new_tab_cwd =
            crate::config::NewTabCwd::BrowseDir;
        app.open_landed_tab("cat");
        let tabs = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .expect("a tab was opened");
        assert_eq!(tabs.active_info().cwd, browsed, "opens in the browsed dir");
    });
}

/// A project with no home starts its tabs in its start dir, not wherever the
/// list has been browsed to since.
#[test]
fn open_pane_tab_falls_back_to_the_start_dir_without_project_home() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        let browsed = dir.join("sub");
        std::fs::create_dir_all(&browsed).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.state.active_project_mut().config.pane.new_tab_cwd =
            crate::config::PaneConfig::default().new_tab_cwd;
        assert!(app.state.active_project().home.is_none());
        assert_eq!(app.state.active_project().start_dir, dir);
        app.state.cur_mut().listing.dir = browsed;
        app.open_landed_tab("cat");
        let tabs = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .expect("a tab was opened");
        assert_eq!(tabs.active_info().cwd, dir);
    });
}

/// `^a z` zooms the *active* region: with the list focused it zooms the
/// list (`TopList`), with the pane focused it zooms the pane (`BottomPane`).
/// Focus is left unchanged across the toggle (it already names the zoomed
/// region — this is the fix for the old "zoom always grabbed the bottom
/// pane" bug), and `pane_height_pct` is preserved across the round-trip.
#[test]
fn zoom_targets_the_active_region() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat");
        let pct_before = app.state.active_project().pane.pane_height_pct;

        // List focused → zoom the list; focus stays on the list.
        app.state.active_project_mut().focus = state::Focus::FileList;
        app.toggle_pane_zoom();
        assert_eq!(
            app.state.active_project().pane.zoom,
            state::ZoomTarget::TopList,
            "list focused → zoom the list"
        );
        assert_eq!(
            app.state.active_project().focus,
            state::Focus::FileList,
            "list-zoom leaves focus on the list"
        );
        app.toggle_pane_zoom();
        assert_eq!(
            app.state.active_project().pane.zoom,
            state::ZoomTarget::None,
            "second toggle clears the zoom"
        );

        // Pane focused → zoom the pane; focus stays on the pane.
        app.state.active_project_mut().focus = state::Focus::Pane;
        app.toggle_pane_zoom();
        assert_eq!(
            app.state.active_project().pane.zoom,
            state::ZoomTarget::BottomPane,
            "pane focused → zoom the pane"
        );
        assert_eq!(
            app.state.active_project().focus,
            state::Focus::Pane,
            "pane-zoom leaves focus on the pane"
        );
        app.toggle_pane_zoom();
        assert_eq!(
            app.state.active_project().pane.zoom,
            state::ZoomTarget::None
        );

        assert_eq!(
            app.state.active_project().pane.pane_height_pct,
            pct_before,
            "zoom must not disturb pane_height_pct"
        );
    });
}

/// While zoomed, `^a j` / `^a k` (`set_pane_focus`) are inert — you can't
/// focus the collapsed/off-screen region; only `^a z` exits the zoom.
#[test]
fn focus_switch_is_inert_while_zoomed() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat");

        // Zoom the pane (pane focused → BottomPane).
        app.state.active_project_mut().focus = state::Focus::Pane;
        app.toggle_pane_zoom();
        assert_eq!(
            app.state.active_project().pane.zoom,
            state::ZoomTarget::BottomPane
        );

        // `^a k` would normally move focus to the list — inert while zoomed.
        app.set_pane_focus(false);
        assert_eq!(
            app.state.active_project().focus,
            state::Focus::Pane,
            "focus must not move while zoomed"
        );

        // Un-zoom, then the same call moves focus as usual.
        app.toggle_pane_zoom();
        app.set_pane_focus(false);
        assert_eq!(
            app.state.active_project().focus,
            state::Focus::FileList,
            "focus moves again once un-zoomed"
        );
    });
}

/// Creating a pane while the list is zoomed reveals the split — otherwise the
/// new pane would be created off-screen behind a fullscreen list.
#[test]
fn new_pane_reveals_a_list_zoomed_session() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat");
        // List focused → zoom the list (pane collapses to its tab bar).
        app.state.active_project_mut().focus = state::Focus::FileList;
        app.toggle_pane_zoom();
        assert_eq!(
            app.state.active_project().pane.zoom,
            state::ZoomTarget::TopList
        );

        // Creating another pane clears the list-zoom so the pane is visible.
        app.open_landed_tab("cat");
        assert_eq!(
            app.state.active_project().pane.zoom,
            state::ZoomTarget::None,
            "a new pane reveals the split"
        );
    });
}

/// `^a <n>` from a fullscreen list (`TopList` zoom) fullscreens the chosen
/// pane (switch + flip to `BottomPane` zoom), navigating between fullscreen
/// views via the bottom tab bar.
#[test]
fn pane_index_fullscreens_from_list_zoom() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat");
        app.open_landed_tab("cat"); // two tabs
        app.state.active_project_mut().focus = state::Focus::FileList;
        app.toggle_pane_zoom();
        assert_eq!(
            app.state.active_project().pane.zoom,
            state::ZoomTarget::TopList
        );

        app.apply(&Action::PaneTabByIndex(1)).unwrap();
        assert_eq!(
            app.state.active_project().pane.zoom,
            state::ZoomTarget::BottomPane,
            "^a <n> fullscreens the chosen pane from a zoomed list"
        );
        assert_eq!(app.state.active_project().focus, state::Focus::Pane);
    });
}

/// Regression (fix:): opening `^a v` on a *plain* pane with empty
/// scrollback must (a) flash the accurate hint — not the old
/// "this app keeps its own history", false for a fresh shell, and not
/// the "scroll: on" flash that used to clobber it — and (b) stay live
/// rather than trap the user in an empty, un-scrollable pager.
#[test]
fn empty_scrollback_flashes_hint_and_stays_live() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat"); // fresh cat: no output → empty scrollback
        app.open_pane_scroll_pager();
        // The snapshot is deferred by `SCROLL_SETTLE` so the wait happens on the
        // event loop rather than in a sleep; `settle_pane_scroll` is what calls
        // this when the window elapses.
        assert!(
            app.runtime.pane_scroll_settle.is_some(),
            "opening arms the settle rather than snapshotting inline"
        );
        app.mount_terminal_scrollback();
        assert_eq!(
            app.flash_text(),
            Some("no terminal scrollback captured"),
            "empty scrollback should flash the accurate hint"
        );
        assert!(
            app.view.project().scroll_pager.is_none(),
            "empty scrollback must not enter scroll mode (no dead-end pager)"
        );
    });
}

/// An inline agent pane with nothing captured shows its **transcript** — the
/// config gate is bypassed for the same reason the alt screen bypasses it: there
/// is nothing else to show. Previously this flashed a hint naming
/// `[pane] claude_transcript_scrollback` and displayed nothing, which left the
/// user's history sitting on disk behind a config key and a relaunch.
///
/// The tab's command detects as `claude` (→ a transcript spec, default-off) while
/// actually running `cat`, so it spawns in a test.
#[test]
fn empty_scrollback_agent_pane_opens_its_transcript() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        let wake = app.make_pane_wake();
        let pane =
            crate::pane::Pane::spawn("cat", 24, 80, &dir, &app.view.project().context_path, wake)
                .expect("spawn cat");
        let entry =
            crate::pane::tabs::TabEntry::new(pane, crate::pane::tabs::TabInfo::new("claude", dir));
        app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(entry));
        app.open_pane_scroll_pager();
        let view = app
            .view
            .project()
            .scroll_pager
            .as_ref()
            .expect("an inline agent with no capture mounts its transcript view");
        assert!(
            view.title.contains("(transcript)"),
            "the mounted view should be the transcript, not terminal capture: {:?}",
            view.title
        );
        assert!(
            app.runtime.pane_scroll_settle.is_none(),
            "and no terminal snapshot should be armed — there is nothing to snapshot"
        );
    });
}

/// A claude-labelled pane (running `cat`, so it spawns in a test) holding real
/// captured scrollback: the echoed lines overflow the grid, so rows genuinely
/// leave the screen and land in the emulator's scrollback.
pub(super) fn agent_pane_with_capture(app: &mut App, dir: &std::path::Path) {
    let wake = app.make_pane_wake();
    let pane = crate::pane::Pane::spawn("cat", 24, 80, dir, &app.view.project().context_path, wake)
        .expect("spawn cat");
    let entry = crate::pane::tabs::TabEntry::new(
        pane,
        crate::pane::tabs::TabInfo::new("claude", dir.to_path_buf()),
    );
    app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(entry));
    let tabs = app
        .runtime
        .project_mut()
        .pane_tabs
        .as_mut()
        .expect("a pane tab");
    let mut feed = String::new();
    for i in 0..80 {
        use std::fmt::Write as _;
        let _ = writeln!(feed, "captured line {i}");
    }
    tabs.active_mut()
        .send_bytes(feed.as_bytes())
        .expect("write to the pty");
    let mut patience = crate::patience::Patience::new("the pane to capture some scrollback");
    loop {
        tabs.active_mut().drain_output();
        if tabs
            .active_mut()
            .with_screen_mut(crate::ui::scrollback::scrollback_len)
            > 0
        {
            return;
        }
        patience.tick(|| format!("it shows {:?}", tabs.active().visible_lines()));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// **`T` flips a scrollback between the terminal capture and the agent's
/// transcript, both ways.** Inline claude is why: both sources are real there, so
/// spyc's automatic pick can only ever be right about one of them, and the user
/// gets the other without editing config and relaunching.
#[test]
fn capital_t_flips_the_scrollback_source_both_ways() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        agent_pane_with_capture(&mut app, &dir);

        // With a capture present and the config gate off, `^a v` snapshots the terminal
        // — the deferred settle is what the loop drives, so drive it here.
        app.open_pane_scroll_pager();
        app.mount_terminal_scrollback();
        let title = |a: &App| {
            a.view
                .project()
                .scroll_pager
                .as_ref()
                .map_or_default(|v| v.title.clone())
        };
        assert!(
            title(&app).contains("(history)"),
            "expected terminal capture first: {:?}",
            title(&app)
        );

        app.flip_scrollback_source();
        assert_eq!(app.flash_text(), Some("scrollback: agent transcript"));
        assert!(
            title(&app).contains("(transcript)"),
            "T should have swapped in the transcript: {:?}",
            title(&app)
        );

        app.flip_scrollback_source();
        // Flash asserted BEFORE the mount, which flashes its own "scroll: on".
        assert_eq!(app.flash_text(), Some("scrollback: terminal capture"));
        app.mount_terminal_scrollback();
        assert!(
            title(&app).contains("(history)"),
            "and T again should come back to the capture: {:?}",
            title(&app)
        );
    });
}

/// Whether the scrollback in view shows line numbers; `None` with none open.
pub(super) fn scrollback_numbered(app: &App) -> Option<bool> {
    app.view
        .project()
        .scroll_pager
        .as_ref()
        .map(|v| v.show_line_numbers)
}

/// **`[pager] scrollback_line_numbers` decides whether `^a v` opens with line
/// numbers.** Default off; `true` opens the scrollback with the gutter. `l`
/// still hides them in the open view, and the next `^a v` opens at the
/// config's default again.
#[test]
fn scrollback_line_numbers_follow_the_pager_config() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        agent_pane_with_capture(&mut app, &dir);

        app.open_pane_scroll_pager();
        app.mount_terminal_scrollback();
        assert_eq!(scrollback_numbered(&app), Some(false), "off by default");

        app.view.project_mut().scroll_pager = None;
        app.state
            .active_project_mut()
            .config
            .pager
            .scrollback_line_numbers = true;
        app.open_pane_scroll_pager();
        app.mount_terminal_scrollback();
        assert_eq!(
            scrollback_numbered(&app),
            Some(true),
            "on when the config says so"
        );

        app.handle_key(key('l')).unwrap();
        assert_eq!(scrollback_numbered(&app), Some(false), "`l` hides them");

        app.view.project_mut().scroll_pager = None;
        app.open_pane_scroll_pager();
        app.mount_terminal_scrollback();
        assert_eq!(
            scrollback_numbered(&app),
            Some(true),
            "a fresh `^a v` opens at the config's default, not the last toggle"
        );
    });
}

/// An agent's **transcript** scrollback, which streams in rather than being
/// snapshotted, follows `[pager] scrollback_line_numbers` too.
#[test]
fn a_streamed_transcript_scrollback_follows_the_pager_config() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        app.state
            .active_project_mut()
            .config
            .pager
            .scrollback_line_numbers = true;
        let wake = app.make_pane_wake();
        let pane =
            crate::pane::Pane::spawn("cat", 24, 80, &dir, &app.view.project().context_path, wake)
                .expect("spawn cat");
        let entry =
            crate::pane::tabs::TabEntry::new(pane, crate::pane::tabs::TabInfo::new("claude", dir));
        app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(entry));

        app.open_pane_scroll_pager();
        let view = app
            .view
            .project()
            .scroll_pager
            .as_ref()
            .expect("an agent with no capture mounts its transcript");
        assert!(view.streaming, "the transcript is the streamed mount");
        assert!(view.show_line_numbers, "and it opens with line numbers");
    });
}

/// `T` on a pane with only one source says which one is missing. Doing nothing
/// silently is what sent a user hunting through the config in the first place.
#[test]
fn capital_t_on_a_plain_pane_names_the_missing_source() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat"); // plain child — no transcript spec
        app.flip_scrollback_source();
        assert_eq!(app.flash_text(), Some("no agent transcript for this pane"));
    });
}

/// `t` in a transcript scrollback flips whether the agent's tool-call lines
/// render (and persists the choice). The tab detects as `claude` (a transcript
/// agent) while running `cat` so it spawns in a test.
#[test]
fn t_toggles_transcript_tool_calls_on_an_agent_pane() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        let wake = app.make_pane_wake();
        let pane =
            crate::pane::Pane::spawn("cat", 24, 80, &dir, &app.view.project().context_path, wake)
                .expect("spawn cat");
        let entry =
            crate::pane::tabs::TabEntry::new(pane, crate::pane::tabs::TabInfo::new("claude", dir));
        app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(entry));
        assert!(app.view.transcript_show_tool_calls, "shown by default");
        app.toggle_scrollback_tool_calls();
        assert!(!app.view.transcript_show_tool_calls, "t hides tool calls");
        assert_eq!(app.flash_text(), Some("tool calls: hidden"));
        app.toggle_scrollback_tool_calls();
        assert!(app.view.transcript_show_tool_calls, "t shows them again");
        assert_eq!(app.flash_text(), Some("tool calls: shown"));
    });
}

/// `t` on a plain (non-agent) pane is a no-op with a hint — there are no tool
/// calls in terminal scrollback to toggle.
#[test]
fn toggle_tool_calls_on_a_plain_pane_is_a_hinted_noop() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat"); // plain shell — no transcript spec
        let before = app.view.transcript_show_tool_calls;
        app.toggle_scrollback_tool_calls();
        assert_eq!(
            app.view.transcript_show_tool_calls, before,
            "flag untouched on a non-agent pane"
        );
        assert_eq!(
            app.flash_text(),
            Some("tool calls: only in an agent transcript view")
        );
    });
}

/// `^a n` / `^a p` cycle tabs on *every* chord, including back-to-back with
/// no loop iteration between — a routing-level guard for the "rapid `^a-n`
/// eats the command" class. Exercises the full `handle_key` path with the
/// pane focused; a regression that routed the chord's second key to the pane
/// child instead of completing the chord would fail here. (The reported
/// real-world flake is in live event delivery, which a unit test can't
/// reproduce; this at least locks the synchronous routing.)
#[test]
fn rapid_pane_next_prev_chords_each_switch_tabs() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat");
        app.open_landed_tab("cat");
        app.open_landed_tab("cat"); // 3 tabs; pane focused
        // Ctrl held through the second key — the real fast-typing case
        // (`^a ^n` / `^a ^p`), which used to be eaten by the generic Ctrl
        // block. End-to-end guard through the full handle_key path.
        let ctrl_a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
        let n = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL);
        let p = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL);
        let idx = |app: &App| {
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .unwrap()
                .active_index()
        };

        let mut prev = idx(&app);
        for i in 1..=4 {
            app.handle_key(ctrl_a).unwrap();
            app.handle_key(n).unwrap();
            assert_eq!(idx(&app), (prev + 1) % 3, "^a n #{i} must advance one tab");
            prev = idx(&app);
        }
        for i in 1..=4 {
            app.handle_key(ctrl_a).unwrap();
            app.handle_key(p).unwrap();
            assert_eq!(
                idx(&app),
                (prev + 2) % 3,
                "^a p #{i} must step back one tab"
            );
            prev = idx(&app);
        }
    });
}

// ── background-task workflow smoke tests ──
// `BackgroundTask` owns a live PtyHost (can't be built without forking), so
// these drive the real `! `-capture path with `cat` (blocks on stdin, stays
// Running). The pure helpers (id alloc, glyph, counts) are unit-tested in
// src/app/tasks.rs.

/// `!./%` runs the script under the cursor: the capture runs in the column's
/// directory and `%` names the script relative to it. An absolute `%` made
/// it `.//abs/path/run.sh`, which exits 127.
#[cfg(unix)]
#[test]
fn a_captured_dot_slash_percent_runs_the_selected_script() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let dir = root.join("w");
        std::fs::create_dir(&dir).unwrap();
        let marker = root.join("ran");
        let script = dir.join("run.sh");
        crate::fork_lock::write_file(
            &script,
            format!(
                "#!/bin/sh\ntouch {}\n",
                crate::shell::shell_quote(&marker.to_string_lossy())
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.state.active_project_mut().left.listing = crate::fs::Listing::read(&dir).unwrap();
        app.state.rebuild_rows();
        app.run_captured_shell("./%", "./%");

        let mut patience = crate::patience::Patience::new(
            "the wait in a_captured_dot_slash_percent_runs_the_selected_script",
        );
        while !marker.exists() {
            patience.tick(|| "./% never ran the script".to_string());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        app.land_unlanded_capture();
    });
}

/// `^Z` from a streaming capture backgrounds it (keeps a task entry, closes
/// the pager); `:fg` re-attaches it as the live capture and removes it from
/// the list.
#[test]
fn capture_backgrounds_with_ctrl_z_then_foregrounds_with_fg() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.start_landed_capture("cat", "cat", "cat"); // real running capture
        assert!(app.runtime.pending_capture.is_some(), "capture is live");
        assert!(
            app.view.project().pager.is_some(),
            "streaming pager is open"
        );

        app.background_capture(); // ^Z
        assert!(
            app.runtime.pending_capture.is_none(),
            "no live capture after ^Z"
        );
        assert!(
            app.view.project().pager.is_none(),
            "pager closed on background"
        );
        assert_eq!(
            app.runtime.background_tasks.tasks.len(),
            1,
            "the task entry is kept"
        );
        assert!(matches!(
            app.runtime.background_tasks.tasks[0].status,
            TaskStatus::Running
        ));
        assert_eq!(
            app.flash_text(),
            Some("task #1 backgrounded — :fg to resume")
        );

        app.foreground_task(None); // :fg
        assert!(
            app.runtime.pending_capture.is_some(),
            ":fg re-attaches the capture"
        );
        assert!(
            app.runtime.background_tasks.tasks.is_empty(),
            ":fg removes it from the task list"
        );
        assert!(
            app.view.project().pager.is_some(),
            ":fg reopens the streaming pager"
        );
    });
}

/// `^C` in a live capture sends a real SIGINT to the child's process group
/// (not the 0x03 byte, which a raw-mode reader ignores) and leaves the capture
/// running — it finalizes on its own EOF once interrupted.
#[cfg(unix)]
#[test]
fn capture_ctrl_c_signals_the_group_not_the_byte() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.start_landed_capture("cat", "cat", "cat");
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let fx = app.handle_key(ctrl_c).unwrap();
        assert_eq!(
            fx.capture_signals(),
            [spyc_jar::proto::JarSignal::Interrupt],
            "^C must send the capture one SIGINT, got {fx:?}"
        );
        assert!(
            fx.typed_input().is_none(),
            "^C must send the command no byte, got {fx:?}"
        );
        assert!(
            app.runtime.pending_capture.is_some(),
            "^C interrupts but does not tear the capture down"
        );
    });
}

/// A non-control key still forwards to the child as bytes, so the user can
/// answer a prompt (a password, a `y`/`n`) — only the control keys are
/// spyc-managed.
#[test]
fn capture_plain_key_forwards_bytes() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.start_landed_capture("cat", "cat", "cat");
        let y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::empty());
        let fx = app.handle_key(y).unwrap();
        assert!(
            matches!(fx.as_slice(), [Effect::SendToCapture { bytes }] if bytes == b"y"),
            "a plain key forwards its bytes, got {fx:?}"
        );
    });
}

/// `^\` hard-kills: the pager stays (marked interrupted) but the live capture
/// is dropped.
#[test]
fn capture_ctrl_backslash_tears_down() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.start_landed_capture("cat", "cat", "cat");
        let ctrl_bs = KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::CONTROL);
        app.handle_key(ctrl_bs).unwrap();
        assert!(
            app.runtime.pending_capture.is_none(),
            "^\\ tears down the live capture"
        );
        let view = app
            .view
            .project()
            .pager
            .as_ref()
            .expect("the pager stays open");
        assert_eq!(view.title, "\u{2717} ! cat — interrupted");
        assert!(!view.streaming, "an interrupted capture stops streaming");
        assert!(view.saveable, "what it printed can still be saved");
    });
}

/// `gB` / `:task` views a backgrounded task WITHOUT taking ownership: the
/// task stays in the list, gets marked viewed (clearing its unread divider),
/// and the pager tracks its id.
#[test]
fn open_task_viewer_views_without_taking_ownership() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.start_landed_capture("cat", "cat", "cat");
        app.background_capture();
        // Mark unread so we can prove the view clears it.
        app.runtime.background_tasks.tasks[0].has_unread_output = true;

        app.open_task_viewer(None); // gB / :task
        assert_eq!(
            app.runtime.background_tasks.tasks.len(),
            1,
            "viewing must NOT take ownership"
        );
        let t = &app.runtime.background_tasks.tasks[0];
        assert!(t.viewed_in_task_viewer, "task is marked viewed");
        assert!(!t.has_unread_output, "viewing clears the unread divider");
        let pager = app
            .view
            .project()
            .pager
            .as_ref()
            .expect("task viewer pager opened");
        assert_eq!(pager.task_id, Some(1), "pager tracks the viewed task id");
    });
}

/// `[t` / `]t` cycle the task viewer across tasks with wraparound, viewing
/// each without taking ownership.
#[test]
fn cycle_task_viewer_wraps_across_tasks() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.start_landed_capture("cat", "cat", "cat");
        app.background_capture(); // task #1
        app.start_landed_capture("cat", "cat", "cat");
        app.background_capture(); // task #2
        assert_eq!(app.runtime.background_tasks.tasks.len(), 2);

        let viewed = |app: &App| app.view.project().pager.as_ref().and_then(|v| v.task_id);
        app.open_task_viewer(None); // most-recent → #2
        assert_eq!(viewed(&app), Some(2));
        app.cycle_task_viewer(1); // forward wraps → #1
        assert_eq!(viewed(&app), Some(1));
        app.cycle_task_viewer(1); // → #2
        assert_eq!(viewed(&app), Some(2));
        app.cycle_task_viewer(-1); // back → #1
        assert_eq!(viewed(&app), Some(1));
        // Cycling is view-only — both tasks remain.
        assert_eq!(app.runtime.background_tasks.tasks.len(), 2);
    });
}

// ── quick-select dispatch + path-jump ──
// The scanner is unit-tested in src/pane/quick_select.rs and the kind ×
// intent action matrix in src/app/quick_select.rs; these cover the overlay
// state machine + the path leaf's *not-found* branch. The yank / URL-open /
// git-show leaves are impure (clipboard / OS opener / git), so those are
// covered at the pure-matrix level rather than executed here.

/// A path jump to a nonexistent path flashes and does NOT chdir.
#[test]
fn jump_to_pane_path_missing_flashes_not_found() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let start = tmp.path().join("start");
        std::fs::create_dir(&start).unwrap();
        let mut app = App::test_app(start);
        let before = app.state.active_project().left.listing.dir.clone();
        app.jump_to_pane_path("/no/such/path/xyz123");
        app.land_open_folders();
        assert_eq!(
            app.state.active_project().left.listing.dir,
            before,
            "missing path must not chdir"
        );
        assert!(
            app.flash_text()
                .unwrap_or_default()
                .contains("path not found"),
            "missing path flashes not-found"
        );
    });
}

fn qs_path_overlay(target: &str) -> crate::pane::quick_select::QuickSelect {
    crate::pane::quick_select::QuickSelect {
        matches: vec![crate::pane::quick_select::Match {
            text: target.to_string(),
            kind: crate::pane::quick_select::MatchKind::Path,
            label: "a".to_string(),
            row: 0,
            col: 0,
        }],
        tab: String::new(),
        pending_first: None,
        intent: crate::pane::quick_select::Intent::Copy,
    }
}

/// Esc closes the Quick Select overlay with no dispatch (no chdir).
#[test]
fn quick_select_esc_closes_without_dispatch() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let start = tmp.path().join("start");
        let target = tmp.path().join("target");
        std::fs::create_dir(&start).unwrap();
        std::fs::create_dir(&target).unwrap();
        let mut app = App::test_app(start);
        let before = app.state.active_project().left.listing.dir.clone();
        app.view.quick_select = Some(qs_path_overlay(target.to_str().unwrap()));
        app.handle_key(esc()).unwrap();
        assert!(app.view.quick_select.is_none(), "Esc closes the overlay");
        assert_eq!(
            app.state.active_project().left.listing.dir,
            before,
            "Esc dispatches nothing"
        );
    });
}

/// An uppercase (open-intent) label on a Path match dispatches the *open*
/// (jump), not a yank — proving the lowercase-yank / uppercase-open split
/// end to end through the full key path. Targets a *missing* path so the
/// jump flashes "path not found", which a yank would not.
#[test]
fn quick_select_uppercase_path_label_dispatches_open() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.view.quick_select = Some(qs_path_overlay("/no/such/qs/path/zzz"));
        app.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::empty()))
            .unwrap();
        app.land_open_folders();
        assert!(
            app.view.quick_select.is_none(),
            "label commit closes the overlay"
        );
        assert!(
            app.flash_text()
                .unwrap_or_default()
                .contains("path not found"),
            "uppercase Path label dispatched the open (jump) → not-found flash"
        );
    });
}

/// In the 2-letter-label case, an uppercase first keystroke arms the sticky
/// open-intent bit and narrows (the overlay stays open for the 2nd key).
#[test]
fn quick_select_two_letter_uppercase_first_arms_open_intent() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let mk = |label: &str| crate::pane::quick_select::Match {
            text: "x".to_string(),
            kind: crate::pane::quick_select::MatchKind::Path,
            label: label.to_string(),
            row: 0,
            col: 0,
        };
        app.view.quick_select = Some(crate::pane::quick_select::QuickSelect {
            matches: vec![mk("aa"), mk("ab")],
            tab: String::new(),
            pending_first: None,
            intent: crate::pane::quick_select::Intent::Copy,
        });
        app.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::empty()))
            .unwrap();
        let qs = app
            .view
            .quick_select
            .as_ref()
            .expect("overlay stays open after the first of two keys");
        assert_eq!(qs.pending_first, Some('a'));
        assert_eq!(qs.intent, crate::pane::quick_select::Intent::Open);
    });
}

/// `^a x` on a tab whose child is still running confirms before closing —
/// killing a live agent would lose the session. `n` keeps it, `y` closes it.
/// (An exited tab closes silently, so it never reaches this prompt.)
#[test]
fn closing_a_running_tab_confirms_first() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat"); // cat blocks on stdin → the tab stays live
        app.open_landed_tab("cat"); // two live tabs
        let count = |app: &App| {
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .map_or(0, |t| t.tabs().len())
        };
        assert_eq!(count(&app), 2);

        // Closing the active (running) tab opens a confirm — nothing closes yet.
        app.close_active_tab();
        assert!(
            matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::ClosePane)),
            "closing a running tab opens the ClosePane confirm"
        );
        assert_eq!(count(&app), 2, "nothing closes before confirming");

        // `n` keeps the tab.
        app.handle_key(key('n')).unwrap();
        assert!(matches!(app.state.mode, Mode::Normal));
        assert_eq!(count(&app), 2, "n cancels the close");

        // `y` closes it.
        app.close_active_tab();
        app.handle_key(key('y')).unwrap();
        assert!(matches!(app.state.mode, Mode::Normal));
        assert_eq!(count(&app), 1, "y closes the running tab");
    });
}

/// The tab `^a x` or `^a R` asked about goes before the answer, as one that
/// `:detach tab` takes: `y` is not for the tab in front since.
#[test]
fn an_answer_for_a_tab_that_has_gone_ends_no_other() {
    for asks in [App::close_active_tab, App::restart_active_tab] {
        let tmp = short_dir();
        crate::state::with_state_root(tmp.path(), || {
            let dir = tmp.path().join("work");
            std::fs::create_dir(&dir).unwrap();
            let mut app = App::test_app_in_jars(dir, &tmp);
            app.open_landed_tab("cat");
            app.open_landed_tab("cat");
            asks(&mut app);
            assert!(matches!(app.state.mode, Mode::Prompting(_)), "premise");
            app.drop_active_tab().expect("the tab it asked about");
            let front = |app: &App| {
                let tabs = app.runtime.project().pane_tabs.as_ref();
                tabs.map(|t| (t.active_info().id.clone(), t.len()))
            };
            let before = front(&app);
            assert!(before.is_some(), "premise");
            app.handle_key(key('y')).unwrap();
            assert!(matches!(app.state.mode, Mode::Normal));
            assert_eq!(front(&app), before);
            assert!(
                app.flash_text().unwrap_or_default().contains("nothing"),
                "{:?}",
                app.flash_text()
            );
        });
    }
}

/// `^a R` on a tab whose child is still running confirms before restarting —
/// the restart kills the child, losing the session exactly as `^a x` would, and
/// `R` is one shift away from `r` (rename). `n` keeps it, `y` restarts it.
#[test]
fn restarting_a_running_tab_confirms_first() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat"); // cat blocks on stdin → the tab stays live
        let pane_id = |app: &App| {
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .expect("a tab exists")
                .active_info()
                .id
                .clone()
        };
        let before = pane_id(&app);

        // The running tab opens a confirm — nothing is respawned yet.
        app.restart_active_tab();
        assert!(
            matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::RestartPane)),
            "restarting a running tab opens the RestartPane confirm"
        );
        assert_eq!(pane_id(&app), before, "nothing restarts before confirming");

        // `n` keeps the live child.
        app.handle_key(key('n')).unwrap();
        assert!(matches!(app.state.mode, Mode::Normal));
        assert_eq!(pane_id(&app), before, "n cancels the restart");

        // `y` goes through — a fresh child means a fresh pane id.
        app.restart_active_tab();
        app.handle_key(key('y')).unwrap();
        assert!(matches!(app.state.mode, Mode::Normal));
        assert_ne!(pane_id(&app), before, "y respawns the child");
    });
}

/// Regression (#151): a restart respawns **into the same slot**, so tab numbers
/// don't shift. The old close-then-append path removed the active tab (sliding
/// every later tab's number down one) and pushed the replacement last.
///
/// Also pins what identity survives: command, cwd, and a `^a r` rename carry
/// over; the `SPYC_PANE_ID` does not (it's a new process).
#[test]
fn restarting_a_tab_keeps_its_number() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        for _ in 0..3 {
            app.open_landed_tab("cat");
        }
        let ids = |app: &App| {
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .expect("tabs exist")
                .tabs()
                .iter()
                .map(|t| t.info.id.clone())
                .collect::<Vec<_>>()
        };
        let before = ids(&app);
        assert_eq!(before.len(), 3);

        // Restart the MIDDLE tab (number 2) after renaming it, so a shift left
        // would be visible in both the order and the surviving label.
        let tabs = app
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .expect("tabs exist");
        tabs.switch_to(1);
        tabs.tabs_mut()[1].info.label = "renamed".into();
        app.restart_active_tab_now();

        let after = ids(&app);
        assert_eq!(after.len(), 3, "restart must not change the tab count");
        assert_eq!(
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .expect("tabs exist")
                .active_index(),
            1,
            "the restarted tab keeps its number"
        );
        assert_eq!(after[0], before[0], "tab 1 stays put");
        assert_eq!(after[2], before[2], "tab 3 does NOT shift left");
        assert_ne!(after[1], before[1], "the restarted tab is a new process");

        let info = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .expect("tabs exist")
            .active_info();
        assert_eq!(info.command, "cat", "command survives");
        assert_eq!(info.cwd, dir, "cwd survives");
        assert_eq!(
            info.label.as_given(crate::pane::tabs::AsGiven::ForTest),
            "renamed",
            "a `^a r` rename survives"
        );
    });
}

/// Regression: restarting an exited tab must not carry its `[exited N]`
/// annotation onto the live replacement. The rename-preservation step restored
/// the outgoing label verbatim, and `mark_exited` skips any label already
/// holding a suffix — so the tag stuck for the rest of the session (reported
/// against a restarted `rmatrix` still tagged "exited 0" while animating).
#[test]
fn restarting_an_exited_tab_drops_the_exit_suffix() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat");

        // Exactly what `mark_exited` writes once the reader sees EOF.
        let tabs = app
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .expect("tabs exist");
        tabs.active_info_mut().label = "cat [exited 0]".into();

        app.restart_active_tab_now();

        assert_eq!(
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .expect("tabs exist")
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest),
            "cat",
            "the live replacement is not labelled exited"
        );
    });
}

/// The same requirement one layer up: a rename that itself ends in an exit
/// suffix still restores its base, so the two rules compose.
#[test]
fn restarting_a_renamed_exited_tab_keeps_the_rename() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat");
        let tabs = app
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .expect("tabs exist");
        tabs.active_info_mut().label = "matrix [exited 130]".into();

        app.restart_active_tab_now();

        assert_eq!(
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .expect("tabs exist")
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest),
            "matrix",
            "the rename survives, the annotation does not"
        );
    });
}

/// Regression: `V`'s top-overlay editor pauses Pane-tier actions (new tab,
/// rename, etc. would mutate the pane hidden behind the editor) — but the
/// bottom pane STAYS VISIBLE while `V` is open (only the top file-list area is
/// replaced), so pure focus-switch (`^a j` / `^a k`) must still work: it moves
/// the keyboard, not the pane state. Before the fix a user could arm the `^a`
/// chord (the which-key popup even appeared) but the completing `j`/`k` did
/// nothing — swallowed by the same gate that blocks `^a c`/`^a x`/etc.
#[test]
fn pane_focus_switch_still_works_while_v_editor_is_open() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.open_landed_tab("cat"); // the bottom pane, visible beside V

        // Simulate `V`: a live top-overlay pty + Focus::Overlay. `apply_inner`'s
        // gate only reads `state.focus`, so this is a faithful stand-in.
        let wake = app.make_pane_wake();
        let overlay =
            crate::pane::Pane::spawn("cat", 24, 80, &dir, &app.view.project().context_path, wake)
                .expect("spawn overlay");
        app.runtime.project_mut().top_overlay = Some(overlay);
        app.state.active_project_mut().focus = state::Focus::Overlay;

        // A genuinely mutating Pane-tier action stays paused.
        let count = |app: &App| {
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .map_or(0, |t| t.tabs().len())
        };
        let tabs_before = count(&app);
        app.apply(&Action::PaneNewTab).unwrap();
        assert_eq!(
            count(&app),
            tabs_before,
            "mutating pane actions stay paused while editing"
        );
        assert!(matches!(
            app.state.active_project().focus,
            state::Focus::Overlay
        ));

        // Pure focus-switch is exempt: `^a j` moves the keyboard to the
        // already-visible bottom pane...
        app.apply(&Action::PaneFocusDown).unwrap();
        assert!(
            matches!(app.state.active_project().focus, state::Focus::Pane),
            "^a j must switch to the bottom pane even while the editor is open"
        );

        // ...and `^a k` climbs back to the editor.
        app.apply(&Action::PaneFocusUp).unwrap();
        assert!(
            matches!(app.state.active_project().focus, state::Focus::Overlay),
            "^a k returns to the editor"
        );
    });
}

/// One rendered frame, row by row.
fn screen_rows(app: &mut App, w: u16, h: u16) -> Vec<String> {
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf.cell((x, y)).map_or(" ", |c| c.symbol()))
                .collect()
        })
        .collect()
}

/// A full-screen `V` editor (no split): a live top-overlay pty with the
/// keyboard. `apply_inner`'s gate reads only `state.focus`.
fn open_v_editor(app: &mut App, dir: &std::path::Path) {
    let wake = app.make_pane_wake();
    let overlay =
        crate::pane::Pane::spawn("cat", 24, 80, dir, &app.view.project().context_path, wake)
            .expect("spawn overlay");
    app.runtime.project_mut().top_overlay = Some(overlay);
    app.state.active_project_mut().focus = state::Focus::Overlay;
    assert!(
        app.state.active_project().vsplit.is_none(),
        "the editor is full-screen"
    );
}

/// #33: a full-screen `V` paints over the prompt row, so what spyc puts there
/// must still reach the screen. From the editor, `^a c` is paused with a hint
/// nobody saw; from the pane (`^a j`), `^a c` opened its prompt behind the
/// editor, where it took every key unseen, and `^a x` on a live tab asked
/// `[y/N]` there, so a `y` typed for the agent closed the tab.
#[test]
fn the_prompt_row_shows_over_a_full_screen_v_editor() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.open_landed_tab("cat");
        open_v_editor(&mut app, &dir);
        let screen = |app: &mut App| screen_rows(app, 80, 24).join("\n");

        app.apply(&Action::PaneNewTab).unwrap();
        assert!(
            screen(&mut app).contains("pane commands paused"),
            "the paused hint is drawn"
        );

        app.apply(&Action::PaneFocusDown).unwrap();
        app.apply(&Action::PaneNewTab).unwrap();
        assert!(matches!(app.state.mode, Mode::Prompting(_)));
        assert!(
            screen(&mut app).contains("pane command:"),
            "the new-tab prompt is drawn"
        );

        app.cancel_prompt();
        app.apply(&Action::PaneCloseTab).unwrap();
        assert!(matches!(app.state.mode, Mode::Prompting(_)));
        assert!(
            screen(&mut app).contains("close running tab"),
            "the close confirm is drawn"
        );
    });
}

/// The row it takes is the pane's tab bar, not the editor's text, and only
/// while there is something to show. A click on a flash shown there selects
/// it rather than switching to the tab its label covers.
#[test]
fn the_prompt_row_borrows_the_tab_bar_and_gives_it_back() {
    let _lock = crate::mouse_test_lock();
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.view.term_size = (80, 24);
        app.open_landed_tab("cat");
        app.open_landed_tab("cat");
        open_v_editor(&mut app, &dir);
        let layout = app.frame_layout(ratatui::layout::Rect::new(0, 0, 80, 24));
        let divider = layout.divider.expect("a pane is open");
        // Opening a tab flashes its hint; the test starts from an idle row.
        app.state.flash = None;
        let bar = |app: &mut App| screen_rows(app, 80, 24)[usize::from(divider.y)].clone();
        let is_tab_bar = |row: &str| row.contains("[1]  cat") && row.contains("[2]  cat");
        let tabs = bar(&mut app);
        assert!(
            is_tab_bar(&tabs),
            "idle, the divider is the tab bar: {tabs:?}"
        );
        assert_eq!(app.displaced_prompt_row(&layout), None);

        app.apply(&Action::PaneNewTab).unwrap();
        assert_eq!(app.displaced_prompt_row(&layout), Some(divider));
        let shown = bar(&mut app);
        assert!(shown.starts_with("pane commands paused"), "{shown:?}");
        assert!(
            !shown.contains("cat"),
            "no tab label survives under it: {shown:?}"
        );

        // From the pane, where a tab click would act (the editor's pause
        // would swallow it), a flash shown on the bar is text to select.
        app.apply(&Action::PaneFocusDown).unwrap();
        app.state.flash_info("from the pane");
        assert!(bar(&mut app).starts_with("from the pane"));
        let active = |app: &App| {
            app.runtime
                .project()
                .pane_tabs
                .as_ref()
                .expect("tabs")
                .active_index()
        };
        let before = active(&app);
        crate::set_mouse_capture_for_test(true);
        for column in 0..divider.width {
            for kind in [
                crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
                crossterm::event::MouseEventKind::Up(crossterm::event::MouseButton::Left),
            ] {
                app.handle_mouse(crossterm::event::MouseEvent {
                    kind,
                    column,
                    row: divider.y,
                    modifiers: KeyModifiers::NONE,
                });
            }
            // Per click: a sweep crosses every label, so a switch to one tab
            // and back to this one would cancel out by the end.
            let now = active(&app);
            if now != before {
                crate::set_mouse_capture_for_test(false);
                panic!("a click at column {column} on the flash switched to tab {now}");
            }
        }
        crate::set_mouse_capture_for_test(false);

        app.state.flash = None;
        assert_eq!(app.displaced_prompt_row(&layout), None);
        let back = bar(&mut app);
        assert!(is_tab_bar(&back), "the tab bar comes back: {back:?}");
    });
}

/// While the prompt row has the tab bar's place, the row is no divider to
/// open the tabs' menu from: a right-click on the flash shown there, or past
/// it, opens the leader, as on any other text.
#[test]
fn a_right_click_on_the_borrowed_tab_bar_opens_the_leader() {
    let _lock = crate::mouse_test_lock();
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.view.term_size = (80, 24);
        app.open_landed_tab("cat");
        open_v_editor(&mut app, &dir);
        app.apply(&Action::PaneFocusDown).unwrap();
        app.state.flash_info("from the pane");
        let layout = app.frame_layout(ratatui::layout::Rect::new(0, 0, 80, 24));
        let divider = layout.divider.expect("a pane is open");
        assert_eq!(
            app.displaced_prompt_row(&layout),
            Some(divider),
            "premise: the flash has the tab bar's place"
        );
        crate::set_mouse_capture_for_test(true);
        for column in [divider.x + 2, divider.right() - 2] {
            let row = screen_rows(&mut app, 80, 24)[usize::from(divider.y)].clone();
            assert!(row.starts_with("from the pane"), "premise: {row:?}");
            for kind in [
                crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Right),
                crossterm::event::MouseEventKind::Up(crossterm::event::MouseButton::Right),
            ] {
                app.handle_mouse(crossterm::event::MouseEvent {
                    kind,
                    column,
                    row: divider.y,
                    modifiers: KeyModifiers::NONE,
                });
            }
            let menu = app.menu_is_open();
            let leader = app.state.resolver.pending_display();
            app.state.resolver.cancel();
            app.clear_chord_hint();
            if menu || leader.as_deref() != Some("leader-") {
                crate::set_mouse_capture_for_test(false);
                panic!("column {column}: a menu opened ({menu}), leader {leader:?}");
            }
        }
        crate::set_mouse_capture_for_test(false);
    });
}

/// A `D` pager covers the prompt row the same way, and nothing pauses `^a c`
/// under it.
#[test]
fn the_prompt_row_shows_over_a_full_screen_d_pager() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat");
        let mut pv = crate::ui::pager::PagerView::new_plain("t", vec!["a".to_string()]);
        pv.mount = crate::ui::pager::Mount::TopPane;
        app.install_top_pager(pv);

        app.apply(&Action::PaneFocusDown).unwrap();
        app.apply(&Action::PaneNewTab).unwrap();
        assert!(matches!(app.state.mode, Mode::Prompting(_)));
        assert!(
            screen_rows(&mut app, 80, 24)
                .join("\n")
                .contains("pane command:"),
            "the new-tab prompt is drawn"
        );
    });
}

/// `^a x` from a `D` pager, on a tab that is still running, asks; the answer
/// is the prompt's, not a pager key.
#[test]
fn a_close_asked_from_a_d_pager_takes_its_answer() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat");
        let mut pv = crate::ui::pager::PagerView::new_plain("t", vec!["a".to_string()]);
        pv.mount = crate::ui::pager::Mount::TopPane;
        app.install_top_pager(pv);

        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
            .unwrap();
        app.handle_key(key('x')).unwrap();
        assert!(
            matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::ClosePane)),
            "^a x asked nothing"
        );
        app.handle_key(key('y')).unwrap();
        assert!(
            matches!(app.state.mode, Mode::Normal),
            "the prompt is still up"
        );
        assert!(
            app.runtime.project().pane_tabs.is_none(),
            "y went to the pager: the tab is open"
        );
    });
}

/// A prompt raised from the editor (`^a Space n`, a leader key the editor
/// doesn't pause) takes the keys: what is typed lands in the prompt, and `^C`
/// closes it, rather than either reaching the editor.
#[test]
fn a_prompt_raised_from_the_editor_takes_the_keys() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        open_v_editor(&mut app, &dir);

        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
            .unwrap();
        app.handle_key(key(' ')).unwrap();
        app.handle_key(key('n')).unwrap();
        assert!(
            matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::ProjectOpen)),
            "^a Space n asked nothing: {:?}",
            app.flash_text()
        );
        app.handle_key(key('z')).unwrap();
        assert!(
            matches!(&app.state.mode, Mode::Prompting(p) if p.buffer.ends_with('z')),
            "z went to the editor"
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
            .unwrap();
        assert!(
            matches!(app.state.mode, Mode::Normal),
            "^C went to the editor: the prompt is still up"
        );
    });
}

/// A consent raised while a modal pager is open draws as a pop-up over it, so
/// it takes the keys: a key it doesn't answer to defers it and goes on to the
/// pager, rather than the consent waiting, unanswerable, behind a pager it
/// covers.
#[test]
fn a_consent_over_a_modal_pager_takes_the_keys() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir);
        let pv = crate::ui::pager::PagerView::new_plain("t", vec!["a".to_string()]);
        assert!(matches!(pv.mount, crate::ui::pager::Mount::Overlay));
        app.set_pager(pv);
        app.state.active_project_mut().focus =
            state::Focus::Pager(crate::ui::pager::Mount::Overlay);
        app.state.mode = Mode::Prompting(crate::app::Prompt::simple(
            PromptKind::HookConsent {
                agent: crate::state::sessions::AgentKind::Claude,
            },
            "set up claude? [Y/n] ",
        ));
        app.handle_key(key('x')).unwrap();
        assert!(
            matches!(app.state.mode, Mode::Normal),
            "the pager took the key: the consent is still up"
        );
    });
}

/// Help opened from the editor (`^a Space ?`) is drawn over it, so it has the
/// keyboard: `q` closes it rather than reaching the file, and the editor has
/// the keys back.
#[test]
fn help_opened_from_the_editor_takes_the_keys() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        open_v_editor(&mut app, &dir);

        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
            .unwrap();
        app.handle_key(key(' ')).unwrap();
        app.handle_key(key('?')).unwrap();
        assert!(
            app.view
                .project()
                .pager
                .as_ref()
                .is_some_and(|v| matches!(v.mount, crate::ui::pager::Mount::Overlay)),
            "^a Space ? opened no help: {:?}",
            app.flash_text()
        );
        // The loop top derives the focus again before it reads each key.
        app.snapshot_pane_routing();
        app.handle_key(key('q')).unwrap();
        assert!(
            app.view.project().pager.is_none(),
            "q went to the editor: help is still open"
        );
        app.snapshot_pane_routing();
        assert!(
            app.runtime.project().top_overlay.is_some(),
            "the editor quit"
        );
        assert!(
            matches!(app.state.active_project().focus, state::Focus::Overlay),
            "the editor doesn't have the keys back"
        );
    });
}

/// Help opened over the editor in `a` of a top-only split, then closed with
/// `q`, leaves the editor pinned to `a`: unpinned, it would be drawn into the
/// column focused next, under that column's list, and `a` would go blank.
#[test]
fn closing_help_opened_from_the_editor_keeps_it_in_its_column() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        app.open_second_commander_at(&dir);
        app.state
            .active_project_mut()
            .vsplit
            .as_mut()
            .expect("the split is open")
            .mode = state::VsplitMode::TopOnly;
        app.apply(&Action::VsplitFocusLeft).unwrap();
        let wake = app.make_pane_wake();
        let overlay =
            crate::pane::Pane::spawn("cat", 24, 40, &dir, &app.view.project().context_path, wake)
                .expect("spawn overlay");
        app.runtime.project_mut().top_overlay = Some(overlay);
        app.view.project_mut().overlay_column = Some(state::Side::Left);
        app.state.active_project_mut().focus = state::Focus::Overlay;

        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
            .unwrap();
        app.handle_key(key(' ')).unwrap();
        app.handle_key(key('?')).unwrap();
        app.snapshot_pane_routing();
        app.handle_key(key('q')).unwrap();
        assert!(app.view.project().pager.is_none(), "help is still open");
        assert_eq!(
            app.view.project().overlay_column,
            Some(state::Side::Left),
            "the editor lost its column"
        );
    });
}

/// Whether one rendered frame leaves the terminal's cursor showing.
fn cursor_shows(app: &mut App) -> bool {
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    terminal.backend().cursor_visible()
}

/// Help drawn over a surface whose cursor shows.
fn open_help_over(app: &mut App) {
    assert!(cursor_shows(app), "no cursor shows before help opens");
    app.set_pager(crate::ui::pager::PagerView::new_plain(
        "Help",
        vec!["help".to_string()],
    ));
    app.snapshot_pane_routing();
}

/// The cursor shows where the keys go, so a modal pager hides the cursor of
/// the editor or the pane it is drawn over, in either column.
#[test]
fn a_modal_pager_hides_the_cursor_of_what_it_covers() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();

        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        open_v_editor(&mut app, &dir);
        open_help_over(&mut app);
        assert!(!cursor_shows(&mut app), "the editor's cursor shows");

        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.open_landed_tab("cat");
        assert!(app.state.pane_focused());
        open_help_over(&mut app);
        assert!(!cursor_shows(&mut app), "the pane's cursor shows");

        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        app.open_second_commander_at(&dir);
        assert_eq!(app.focused_side(), state::Side::Right);
        let wake = app.make_pane_wake();
        let overlay =
            crate::pane::Pane::spawn("cat", 24, 40, &dir, &app.view.project().context_path, wake)
                .expect("spawn overlay");
        app.runtime.project_mut().top_overlay_right = Some(overlay);
        app.recompute_focus();
        assert!(matches!(
            app.state.active_project().focus,
            state::Focus::Overlay
        ));
        open_help_over(&mut app);
        assert!(!cursor_shows(&mut app), "b's editor's cursor shows");
    });
}

/// With no pane open there is no tab bar, so the editor's last row carries it.
#[test]
fn with_no_pane_the_prompt_row_takes_the_editors_last_row() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        open_v_editor(&mut app, &dir);
        assert!(app.runtime.project().pane_tabs.is_none());

        app.apply(&Action::PaneNewTab).unwrap();
        let rows = screen_rows(&mut app, 80, 24);
        let last = rows.last().expect("rows");
        assert!(last.starts_with("pane commands paused"), "{last:?}");
    });
}

/// Companion of the above for the vertical split: `^a h` / `^a l` (column
/// focus) are pure focus nav too, so they're also exempt from the V-editor
/// pause — you can switch columns while an editor is open in one of them (the
/// overlay stays pinned to its own column and keeps rendering). Asserted on
/// `focused_side()` (the active split column), which the switch moves; before
/// the fix the action was swallowed and the column never changed.
#[test]
fn vsplit_column_focus_switch_still_works_while_v_editor_is_open() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        // A vsplit with a right commander; focus the LEFT column.
        app.open_second_commander_at(&dir);
        app.apply(&Action::VsplitFocusLeft).unwrap();
        assert_eq!(app.focused_side(), state::Side::Left);

        // Open a `V` editor in the left column (its own top-overlay slot).
        let wake = app.make_pane_wake();
        let overlay =
            crate::pane::Pane::spawn("cat", 24, 80, &dir, &app.view.project().context_path, wake)
                .expect("spawn overlay");
        app.runtime.project_mut().top_overlay = Some(overlay);
        app.state.active_project_mut().focus = state::Focus::Overlay;

        // `^a l` switches to the right column even with the editor open...
        app.apply(&Action::VsplitFocusRight).unwrap();
        assert_eq!(
            app.focused_side(),
            state::Side::Right,
            "^a l must switch columns even while a V editor is open in the left"
        );

        // ...and `^a h` switches back to the left (editor) column.
        app.apply(&Action::VsplitFocusLeft).unwrap();
        assert_eq!(app.focused_side(), state::Side::Left, "^a h switches back");
    });
}

/// Regression (follow-up to the above): with a `V` editor open in the left
/// column, `^a l` to the right, then `?` help — closing that modal `Overlay`
/// pager must NOT unpin the still-open editor's column. `clear_pager` used to
/// null `overlay_column` unconditionally, so the editor lost its left pin and
/// `carve_vsplit` moved it into the right column (blanking the left,
/// artifacting the right). The pin must survive because a `top_overlay` is
/// still live.
#[test]
fn closing_help_over_a_v_editor_keeps_the_editor_column_pinned() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        app.open_second_commander_at(&dir); // vsplit + right commander
        app.apply(&Action::VsplitFocusLeft).unwrap();

        // `V` editor live in the left column, pinned there (as install_overlay_pty
        // would set it).
        let wake = app.make_pane_wake();
        let overlay =
            crate::pane::Pane::spawn("cat", 24, 80, &dir, &app.view.project().context_path, wake)
                .expect("spawn overlay");
        app.runtime.project_mut().top_overlay = Some(overlay);
        app.view.project_mut().overlay_column = Some(state::Side::Left);

        // Switch to the right column, then open `?` help as a modal Overlay pager.
        app.apply(&Action::VsplitFocusRight).unwrap();
        let mut help = crate::ui::pager::PagerView::new_plain("Help", vec!["help".to_string()]);
        help.mount = crate::ui::pager::Mount::Overlay;
        app.view.project_mut().pager = Some(help);

        // Closing help drops the pager but must leave the editor's pin intact.
        app.clear_pager();
        assert!(app.view.project().pager.is_none(), "help pager closed");
        assert_eq!(
            app.view.project().overlay_column,
            Some(state::Side::Left),
            "the still-open V editor must stay pinned to its column after help closes",
        );
    });
}

/// **A wheel tick must not stall the event loop.**
///
/// With `[mouse] pane_scroll_view = "spyc_history"` a qualifying wheel gesture
/// mounts spyc's own scrollback pager. The terminal-capture branch used to settle the pty
/// by sleeping — `3 × 10 ms` inline — so an input event cost 30 ms of dead loop,
/// re-paid on the next qualifying tick whenever scrollback turned out empty and
/// nothing mounted. `docs/archive/native_scroll_plan.md` ruled exactly this out
/// ("the wheel must never mount anything ... at ~30 ticks/s that's a hang").
///
/// Measured rather than asserted structurally: a test that checked for the
/// absence of a `sleep` call would pass the moment the sleep moved one function
/// along. What matters is that the call returns promptly.
#[test]
fn opening_the_scrollback_pager_does_not_sleep_on_the_loop() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, &tmp);
        app.open_landed_tab("cat");

        let started = std::time::Instant::now();
        app.open_pane_scroll_pager();
        let spent = started.elapsed();

        assert!(
            spent < std::time::Duration::from_millis(10),
            "the input path must not block: {spent:?}"
        );
    });
}

/// **#326 — the first keystrokes into a freshly spawned agent pane are eaten
/// by the status-hook consent dialogue, and one of them answers it.**
///
/// `^a c` on an agent, in a project that has not been asked yet, raises the
/// `[Y/n]` `HookConsent` prompt AFTER the pty spawns and after focus has moved
/// to the pane. `handle_hook_consent_key` swallows every key that is not
/// `y`/`n` and re-raises itself, so text aimed at the child is consumed until
/// the typed words happen to contain a `y` — which then records consent.
///
/// The issue reported losing exactly `"how is spy"` and the child reading
/// `"c structured, per these three docs?"`. Both halves are asserted here: the
/// keystrokes must reach the child, and consent must not be granted by a
/// letter the user aimed somewhere else.
#[test]
fn typing_into_a_fresh_agent_pane_is_not_eaten_by_the_consent_prompt() {
    let tmp = short_dir();
    let env = crate::wiring::Env {
        home: tmp.path().join("home"),
        claude_config_dir: None,
        codex_home: tmp.path().join("home/.codex"),
        codex_mcp: true,
        managed_mcp: Vec::new(),
        managed_settings: Vec::new(),
        claude_cli: None,
        spyc: "spyc".to_string(),
    };
    crate::state::with_state_root(tmp.path(), || {
        crate::wiring::with_env(env, || {
            use std::os::unix::fs::PermissionsExt as _;
            let proj = tmp.path().join("proj");
            let bin = proj.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let got = tmp.path().join("received.txt");
            // Stands in for the agent: reads one line and records what it got, so
            // the assertion is about DELIVERY, not about the echo. Written aside and
            // renamed: `>` creates the file before `printf` fills it, and the wait
            // below ends as soon as the file exists.
            let claude = bin.join("claude");
            crate::fork_lock::write_file(
            &claude,
            format!(
                "#!/usr/bin/env bash\nread -r q\nprintf '%s' \"$q\" > {got}.tmp && mv {got}.tmp {got}\nexec tail -f /dev/null\n",
                got = got.display()
            ),
        )
        .unwrap();
            std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();

            let mut app = App::test_app_in_jars(proj.clone(), &tmp);
            app.state
                .active_project_mut()
                .left
                .git_cache
                .current_repo_root = Some(proj);
            // The consent offer is gated on MCP running; without this the pane
            // spawns with no prompt and the bug cannot appear.
            app.view.mcp_running = true;
            app.open_landed_tab(claude.to_str().unwrap());
            assert!(
                matches!(
                    app.state.mode,
                    Mode::Prompting(Prompt {
                        kind: PromptKind::HookConsent { .. },
                        ..
                    })
                ),
                "the first claude launch asks"
            );

            // The reported question. The `y` in "spy" is the tenth character.
            let typed = "how is spyc structured, per these three docs?";
            for ch in typed.chars().chain(std::iter::once('\r')) {
                let key = KeyEvent::new(
                    if ch == '\r' {
                        KeyCode::Enter
                    } else {
                        KeyCode::Char(ch)
                    },
                    KeyModifiers::empty(),
                );
                for e in app.handle_key(key).unwrap() {
                    if let Effect::SendToPane { mut input, .. } = e {
                        let tabs = app
                            .runtime
                            .project_mut()
                            .pane_tabs
                            .as_mut()
                            .expect("a pane tab");
                        input.send_to(tabs.active_mut()).unwrap();
                    }
                }
            }

            // Until the stand-in has recorded what it read: a loaded machine
            // starts it late, and a clock never decides that it read nothing
            // (#1609).
            let mut patience =
                crate::patience::Patience::new("the stand-in agent to record what it read");
            while !got.exists() {
                app.runtime
                    .project_mut()
                    .pane_tabs
                    .as_mut()
                    .expect("a pane tab")
                    .active_mut()
                    .drain_output();
                patience.tick(|| {
                    let shown = app
                        .runtime
                        .project()
                        .pane_tabs
                        .as_ref()
                        .map(|tabs| tabs.active().visible_lines());
                    format!(
                        "the consent prompt is {}; the agent's pane shows {shown:?}",
                        if matches!(
                            app.state.mode,
                            Mode::Prompting(Prompt {
                                kind: PromptKind::HookConsent { .. },
                                ..
                            })
                        ) {
                            "still up, taking the keys"
                        } else {
                            "gone"
                        }
                    )
                });
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let received = std::fs::read_to_string(&got).unwrap();

            assert_eq!(
                received, typed,
                "every typed character must reach the child; the consent prompt ate the prefix"
            );
            assert_ne!(
                crate::state::wiring_consent::answer(crate::state::sessions::AgentKind::Claude),
                Some(true),
                "a `y` typed at the agent must not answer the consent dialogue"
            );
        });
    });
}

/// `^a c`'s command expands `%` to the selection as `!` does, each path named
/// from the directory the tab runs in: browsing `sub/` and starting the tab in
/// its parent, `%` is `sub/notes.txt`. Typed through both prompts, as `tail -f %`
/// was when it reached `tail` as a literal `%`.
#[test]
fn a_new_tab_command_expands_percent_from_the_tabs_directory() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let work = tmp.path().canonicalize().unwrap().join("work");
        let sub = work.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("notes.txt"), "x\n").unwrap();
        let mut app = App::test_app_in_jars(sub.clone(), &tmp);
        app.state.refresh_listing(); // `test_app` doesn't list its dir
        let cur = app.state.cur();
        assert_eq!(cur.rows[cur.cursor.index].path, sub.join("notes.txt"));

        let type_line = |app: &mut App, text: &str| {
            let clear = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
            let keys = std::iter::once(clear)
                .chain(
                    text.chars()
                        .map(|c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty())),
                )
                .chain(std::iter::once(KeyEvent::new(
                    KeyCode::Enter,
                    KeyModifiers::empty(),
                )));
            for key in keys {
                app.handle_key(key).unwrap();
            }
        };
        app.apply(&Action::PaneNewTabAskCwd).unwrap();
        type_line(&mut app, "printf '%%s\\n' % > got.txt");
        type_line(&mut app, work.to_str().unwrap());

        let got = work.join("got.txt");
        crate::patience::until_seen(
            "the tab's command to write its whole line",
            std::time::Duration::from_millis(20),
            || std::fs::read_to_string(&got).is_ok_and(|s| s.ends_with('\n')),
            || format!("got.txt holds {:?}", std::fs::read_to_string(&got).ok()),
        );
        assert_eq!(
            std::fs::read_to_string(&got).ok().as_deref(),
            Some("sub/notes.txt\n")
        );
    });
}

/// Output in a tab behind the one in view marks a frame as its `+` comes up,
/// and none after that: nothing else of it is drawn.
#[test]
fn a_background_tab_s_output_draws_its_mark_once() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
        for _ in 0..2 {
            assert!(app.open_landed_tab_in("cat", tmp.path()));
        }
        let mut frames = 0;
        for line in ["first", "second", "third"] {
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            assert_eq!(tabs.active_index(), 1, "premise: the first is behind");
            let sent = tabs.tabs_mut()[0]
                .pane
                .send_bytes(format!("{line}\n").as_bytes());
            sent.unwrap();
            let mut patience = crate::patience::Patience::new("the tab to print a line");
            loop {
                frames += usize::from(app.drain_pane_output().0);
                let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
                let shown = tabs.tabs()[0].pane.visible_lines();
                // The terminal's echo, then `cat`'s copy.
                if shown.iter().filter(|l| l.contains(line)).count() == 2 {
                    break;
                }
                patience.tick(|| shown.join("\n"));
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            frames += usize::from(app.drain_pane_output().0);
            assert_eq!(frames, 1, "after {line:?}");
        }
    });
}

/// An overlay whose program ends with nothing left to print marks the frame
/// that takes it down: until then it holds the keyboard for a program gone.
#[test]
fn an_overlay_s_silent_end_draws_the_frame_that_closes_it() {
    fn overlay(app: &mut App) -> Option<&mut crate::pane::Pane> {
        let project = app.runtime.project_mut();
        (project.top_overlay.as_mut()).or(project.top_overlay_right.as_mut())
    }
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        for right in [false, true] {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let context = app.view.project().context_path.clone();
            let wake = app.make_pane_wake();
            let program = "/bin/sh -c 'stty -echo; printf UP; read x'";
            let ends =
                crate::pane::Pane::spawn(program, 24, 80, tmp.path(), &context, wake).unwrap();
            let project = app.runtime.project_mut();
            if right {
                project.top_overlay_right = Some(ends);
            } else {
                project.top_overlay = Some(ends);
                app.view.project_mut().overlay_auto_dismiss = true;
            }
            let mut patience = crate::patience::Patience::new("the overlay to start, then end");
            while !app.drain_pane_output().0 {
                patience.tick(String::new);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(!app.drain_pane_output().0, "premise: it printed once");
            overlay(&mut app).unwrap().send_bytes(b"\n").unwrap();
            let marked = loop {
                let marked = app.drain_pane_output().0;
                if overlay(&mut app).unwrap().is_closed() {
                    break marked;
                }
                assert!(!marked, "premise: it prints nothing more");
                patience.tick(String::new);
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            assert!(marked, "right={right}: its end draws no frame");
            screen_rows(&mut app, 80, 24);
            assert!(
                overlay(&mut app).is_none(),
                "right={right}: the frame takes it down"
            );
            assert!(!app.drain_pane_output().0, "right={right}: and only one");
        }
    });
}

/// An overlay whose program has ended where no frame can take it down marks
/// one frame, not one a pass: below the size a frame is laid out in, and with
/// no terminal attached. A mark a pass has the loop wait for nothing, so it
/// spins until the terminal grows or comes back.
#[test]
fn an_ended_overlay_no_frame_can_take_down_marks_one_frame() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        for (right, detached) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut app = App::test_app(tmp.path().to_path_buf());
            if detached {
                let socket = tmp.path().join("SAGE.sock");
                app.runtime.own_jar =
                    Some(crate::pane::jar::session::OwnJar::named("SAGE", socket));
                assert!(!app.has_terminal(), "premise: nothing to draw on");
            } else {
                app.view.term_size = (9, 2);
                assert!(app.frame_too_small(), "premise: no room for a frame");
            }
            let context = app.view.project().context_path.clone();
            let wake = app.make_pane_wake();
            let ends = crate::pane::Pane::spawn("true", 24, 80, tmp.path(), &context, wake);
            let project = app.runtime.project_mut();
            if right {
                project.top_overlay_right = Some(ends.unwrap());
            } else {
                project.top_overlay = Some(ends.unwrap());
            }
            let mut patience = crate::patience::Patience::new("the overlay's end marked");
            while !app.drain_pane_output().0 {
                patience.tick(String::new);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let mut passes = 0;
            for _ in 0..50 {
                if !detached {
                    screen_rows(&mut app, 9, 2);
                }
                passes += usize::from(app.drain_pane_output().0);
            }
            assert!(
                passes <= 1,
                "right={right} detached={detached}: {passes} of 50 idle passes asked for a frame"
            );
        }
    });
}
