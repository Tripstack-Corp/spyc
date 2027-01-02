//! Harness-driven tests for the App event loop / lifecycle.
//!
//! Each file here opens with `use super::*`, so these imports are the vocabulary
//! every harness file shares. A name one or two files need, they import.

use crate::app::effect::matchers::EffectSliceExt;
use crate::app::{
    App, Effect, Message, Mode, PaneTextKind, PaneTextSink, Prompt, PromptKind, RunCtx, Wake, state,
};
use crate::keymap::Action;
use crate::ui::pager::PagerView;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty())
}

/// A saved session's JSON, of either version, read as `spyc -r` reads it.
fn parsed(json: serde_json::Value) -> crate::state::sessions::Manifest {
    crate::state::sessions::parse_manifest(json).expect("a session `-r` can read")
}

/// `saved` as a spyc that has gone left it, by a quit or a crash. One that
/// names no spyc is a handover's (`Manifest::handed_over`).
fn left_by_a_gone_spyc(saved: &mut crate::state::sessions::Manifest) {
    // No process has it: Linux's and macOS's pids stop well short.
    saved.pid = Some(i32::MAX.unsigned_abs());
    saved.process_started = Some(1);
    saved.process_exact = crate::state::sessions::ProcessExact::default();
}

/// A stand-in agent `dir/bin/<name>` that writes the arguments it was started
/// with to `dir/<name>.argv`, one per line, and waits. A path-qualified
/// command is detected by its last component, so the pane treats it as `name`.
///
/// `dir/bin/<name>` is a symlink to [`fake_agent_script`], never a new file:
/// macOS scans an executable the first time it runs, and a copy per test paid
/// that scan (about a second, longer while parallel tests queue on it) inside
/// [`agent_argv`]'s wait.
fn fake_agent(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let exe = bin.join(name);
    let _ = std::fs::remove_file(&exe);
    std::os::unix::fs::symlink(fake_agent_script(), &exe).unwrap();
    exe
}

/// The script every [`fake_agent`] runs. It finds the test's dir and its own
/// name from `$0`, the symlink's path.
///
/// The list is written beside the file and renamed into place. Written in
/// place, a reader could catch it after its first line, since nothing stops a
/// shell writing `printf`'s lines one at a time.
///
/// It sits beside the test binary, named by a hash of its text: written once
/// per version, and test builds sharing a target dir never run each other's.
fn fake_agent_script() -> std::path::PathBuf {
    use std::hash::{Hash, Hasher};
    use std::os::unix::fs::PermissionsExt;
    const TEXT: &str = "#!/bin/sh\n\
        argv=\"$(dirname \"$(dirname \"$0\")\")/$(basename \"$0\").argv\"\n\
        printf '%s\\n' \"$@\" > \"$argv.tmp\"\n\
        printf '%s\n' \"$CODEX_HOME\" > \"$argv.home\"\n\
        printf '%s\n' \"$SPYC_PANE_ID\" > \"$argv.pane\"\n\
        mv \"$argv.tmp\" \"$argv\"\n\
        exec tail -f /dev/null\n";
    static SCRIPT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    SCRIPT
        .get_or_init(|| {
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            TEXT.hash(&mut hash);
            let exe = std::env::current_exe().expect("the test binary has a path");
            let script = exe
                .parent()
                .expect("the test binary is in a directory")
                .join(format!("spyc-fake-agent-{:016x}", hash.finish()));
            if !script.exists() {
                let tmp = script.with_extension(format!("{}.tmp", std::process::id()));
                crate::fork_lock::write_file(&tmp, TEXT).unwrap();
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
                std::fs::rename(&tmp, &script).unwrap();
            }
            script
        })
        .clone()
}

/// The arguments [`fake_agent`] `name` was started with, once it has started.
///
/// The wait only detects an agent that never starts, so it is generous: a
/// loaded machine can take seconds to start a pty child.
fn agent_argv(dir: &std::path::Path, name: &str) -> Vec<String> {
    let path = dir.join(format!("{name}.argv"));
    for _ in 0..1_000 {
        if let Ok(text) = std::fs::read_to_string(&path)
            && text.ends_with('\n')
        {
            return text
                .lines()
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect();
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the fake {name} never started");
}

/// Deliver `effects`' pane input to the active pane the way the executor does,
/// then press Enter so a line-reading child hands the line over.
fn deliver(app: &mut App, effects: Vec<Effect>) {
    let tabs = app
        .runtime
        .project_mut()
        .pane_tabs
        .as_mut()
        .expect("a pane tab");
    for e in effects {
        if let Effect::SendToPane { mut input, .. } = e {
            input.send_to(tabs.active_mut()).expect("send");
        }
    }
    tabs.active_mut().send_bytes(b"\r").expect("enter");
}

/// What a `cat > file` pane child wrote, once it has a whole line.
fn received(app: &mut App, got: &std::path::Path) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Ok(s) = std::fs::read_to_string(got)
            && s.ends_with('\n')
        {
            return s;
        }
        if let Some(tabs) = app.runtime.project_mut().pane_tabs.as_mut() {
            tabs.active_mut().drain_output();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("the pane child never received a line");
}

/// Acceptance: a fresh harness starts with a deterministic cwd,
/// listing, cursor, focus, and no pane/pager.
#[test]
fn fresh_harness_is_deterministic() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
        assert_eq!(app.state.active_project().focus, state::Focus::FileList);
        assert!(!app.state.pane_focused());
        assert!(matches!(app.state.mode, Mode::Normal));
        assert_eq!(app.state.active_project().left.cursor.index, 0);
        assert!(app.runtime.project().pane_tabs.is_none());
        assert!(app.view.project().pager.is_none());
        assert!(app.flash_text().is_none());
        assert_eq!(
            app.state.active_project().left.listing.dir,
            std::path::PathBuf::from("/tmp/harness")
        );
    });
}

/// Acceptance: the harness can apply an `Action` and observe the
/// resulting state (cursor movement here) plus a `PostAction`.
#[test]
fn apply_action_moves_cursor() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
        app.seed_rows(&["a", "b", "c"]);
        assert_eq!(app.state.active_project().left.cursor.index, 0);
        let post = app.apply(&Action::Down(1)).unwrap();
        assert_eq!(app.state.active_project().left.cursor.index, 1);
        assert!(post.is_empty());
        app.apply(&Action::Up(1)).unwrap();
        assert_eq!(app.state.active_project().left.cursor.index, 0);
    });
}

/// PR 5b: `gf`/`gF` emit a `ReadPaneText`/`GotoFile` effect (the pickable
/// read + navigation run in `run_effects`); `gF` sets `open_at_line`.
#[test]
fn goto_file_actions_emit_read_pane_text_pickable() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
        let fx = app.apply(&Action::GotoFile).unwrap();
        let (kind, then) = fx.read_pane_text().expect("gf emits one ReadPaneText");
        assert!(
            matches!(kind, PaneTextKind::Pickable(200)),
            "gf reads pickable(200)"
        );
        assert!(
            matches!(
                then,
                PaneTextSink::GotoFile {
                    open_at_line: false
                }
            ),
            "gf navigates without opening at a line"
        );
        let fx = app.apply(&Action::GotoFileLine).unwrap();
        let (kind, then) = fx.read_pane_text().expect("gF emits one ReadPaneText");
        assert!(
            matches!(kind, PaneTextKind::Pickable(200)),
            "gF reads pickable(200)"
        );
        assert!(
            matches!(then, PaneTextSink::GotoFile { open_at_line: true }),
            "gF opens the target at its line"
        );
    });
}

/// Acceptance: a `KeyEvent` routes through the full `handle_key`
/// path (resolver → route → dispatch) with no pane/overlay open.
#[test]
fn handle_key_routes_j_to_cursor_down() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
        app.seed_rows(&["a", "b", "c"]);
        app.handle_key(key('j')).unwrap();
        assert_eq!(
            app.state.active_project().left.cursor.index,
            1,
            "j should move the cursor down"
        );
    });
}

/// The term-title compose + dedup stay loop-side. First call emits a
/// `SetTerminalTitle` effect; an unchanged title dedups to `None` (so
/// `term_title::set` only runs when the title changed).
#[test]
fn term_title_effect_emits_then_dedups() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
        assert!(
            matches!(
                app.term_title_effect(),
                Some(Effect::SetTerminalTitle { .. })
            ),
            "first call emits the title effect"
        );
        assert!(
            app.term_title_effect().is_none(),
            "unchanged title is deduped to None"
        );
    });
}

/// The send/pipe pre-pane guards short-circuit with no effect (and flash
/// inline) when no pane is open.
#[test]
fn send_and_pipe_no_pane_emit_no_effect() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
        assert!(
            app.send_selection_to_pane().is_empty(),
            "no-pane send emits nothing"
        );
        assert!(
            app.pipe_content_to_pane(false).is_empty(),
            "no-pane pipe emits nothing"
        );
    });
}

/// What needs a tab and finds no pane names the key that opens one, `^a c`; `^\\`
/// shows or hides a pane there is.
#[test]
fn without_a_pane_each_refusal_names_the_key_that_opens_one() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
        type Asks = fn(&mut App) -> Vec<Effect>;
        let refused: [(&str, Asks); 5] = [
            ("^a s", App::send_selection_to_pane),
            ("^a ^a", |app| {
                app.send_prefix_to_pane(crate::keymap::PanePrefix::CtrlA)
            }),
            ("^a Esc", App::send_esc_to_pane),
            ("^a >", App::send_held_to_pane),
            (":prompt", |app| app.send_prompt("any")),
        ];
        for (what, run) in refused {
            app.state.flash = None;
            assert!(run(&mut app).is_empty(), "{what}");
            let said = app.flash_text().unwrap_or_default();
            assert!(
                said.contains("no tab is open (^a c opens one)")
                    && said.contains("^a c")
                    && !said.contains("Ctrl-"),
                "{what}: {said}"
            );
        }
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
            .unwrap();
        app.handle_key(key('c')).unwrap();
        assert!(
            matches!(app.state.mode, Mode::Prompting(_)),
            "^a c asks for a tab's command"
        );
    });
}

fn esc() -> KeyEvent {
    KeyEvent::new(KeyCode::Esc, KeyModifiers::empty())
}

/// Routing: while a prompt is open, a printable key edits the prompt
/// buffer and does NOT move the list cursor (prompt wins).
#[test]
fn prompt_input_wins_over_list() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
        app.seed_rows(&["a", "b", "c"]);
        app.state.mode = Mode::Prompting(Prompt::simple(PromptKind::Jump, "jump: "));
        app.handle_key(key('x')).unwrap();
        assert_eq!(
            app.state.active_project().left.cursor.index,
            0,
            "cursor must not move while prompting"
        );
        match &app.state.mode {
            Mode::Prompting(p) => assert_eq!(p.buffer, "x"),
            Mode::Normal => panic!("prompt should still be open"),
        }
    });
}

/// A `J` jump to a typo'd / nonexistent path flashes an error rather than
/// silently no-op'ing (was `let _ = jump_to(..)`).
#[test]
fn jump_prompt_flashes_on_bad_path() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let mut p = Prompt::simple(PromptKind::Jump, "jump: ");
        p.buffer = "/no/such/path/xyz123".to_string();
        let jump = app.dispatch_prompt(p);
        app.open_folders(jump);
        assert!(
            app.flash_text().unwrap_or_default().contains("jump"),
            "a typo'd jump target must flash, not silently no-op"
        );
    });
}

/// Routing: an Overlay-mounted in-app pager consumes normal keys —
/// `j` is handled by the pager, the list cursor stays put.
#[test]
fn overlay_pager_consumes_keys_not_list() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
        app.seed_rows(&["a", "b", "c"]);
        let lines: Vec<String> = (0..50).map(|i| format!("line {i}")).collect();
        app.view.project_mut().pager = Some(PagerView::new_plain("t", lines));
        app.handle_key(key('j')).unwrap();
        assert_eq!(
            app.state.active_project().left.cursor.index,
            0,
            "list cursor must not move with a pager open"
        );
        assert!(app.view.project().pager.is_some(), "pager stays open on j");
    });
}

/// Worktree picker: `j`/`k` move the highlighted `picker_cursor` (not the pager
/// scroll), clamping at the ends, and don't close the picker.
#[test]
fn worktree_picker_jk_moves_highlight() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
        // Simulate an open worktree picker: 3 entries, cursor on the first.
        app.open_test_worktrees(&["/tmp/wt0", "/tmp/wt1", "/tmp/wt2"].map(std::path::Path::new));

        let cursor = |app: &App| app.view.project().pager.as_ref().unwrap().picker_cursor;
        app.handle_key(key('j')).unwrap();
        assert_eq!(cursor(&app), Some(1), "j moves down");
        app.handle_key(key('j')).unwrap();
        assert_eq!(cursor(&app), Some(2));
        app.handle_key(key('j')).unwrap();
        assert_eq!(cursor(&app), Some(2), "clamps at the last row");
        app.handle_key(key('k')).unwrap();
        assert_eq!(cursor(&app), Some(1), "k moves up");
        assert!(
            app.view.project().pager.is_some(),
            "j/k keep the picker open"
        );
        assert!(app.view.project().worktree_list.is_some());
    });
}

/// Routing: a paste while the F-finder is open feeds the text into the
/// picker query (type-to-filter), not the bottom pane. Regression for the
/// key/paste dispatch asymmetry — keys hit the modal finder first
/// (`handle_find_picker_key`) but paste used to fall through to the pane arm
/// and land in claude/shell. Newlines are stripped (single-line fuzzy query).
#[test]
fn paste_into_open_finder_filters_not_pane() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
        app.runtime.find_picker = Some(super::find_picker::FindPicker {
            candidates: vec![std::path::PathBuf::from("src/app/foo.rs")],
            root: std::path::PathBuf::from("/tmp/harness"),
            query: String::new(),
            filtered: Vec::new(),
            selected: 0,
            limit: 200,
            walk_rx: None,
            walk_complete: true,
            passed: crate::fs::Tally::default(),
            there: None,
            top: crate::fs::finder::TopK::default(),
        });
        app.handle_paste("foo\n".to_string());
        let picker = app
            .runtime
            .find_picker
            .as_ref()
            .expect("finder stays open after paste");
        assert_eq!(
            picker.query, "foo",
            "paste feeds the query, newline stripped"
        );
        assert_eq!(picker.filtered.len(), 1, "query refilters the candidates");
    });
}

/// Routing: Esc on an open overlay pager closes it.
#[test]
fn esc_closes_overlay_pager() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
        app.view.project_mut().pager = Some(PagerView::new_plain("t", vec!["a".to_string()]));
        app.handle_key(esc()).unwrap();
        assert!(
            app.view.project().pager.is_none(),
            "Esc should close the pager"
        );
    });
}

/// `:notify test` fires every channel (bell + both desktop mechanisms) and
/// starts the visual border pulse regardless of `[notify]` config — the
/// on-demand diagnostic. A bare `:notify` is a usage no-op that fires nothing.
#[test]
fn notify_test_command_fires_all_channels() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(std::path::PathBuf::from("/tmp/harness"));
        // Bare `:notify` → usage flash, no effect, no pulse.
        assert!(super::commands::cmd_notify(&mut app, "").is_empty());
        assert!(app.view.visual_bell.is_none());
        // `:notify test` → one Notify carrying every channel, and the pulse starts.
        let fx = super::commands::cmd_notify(&mut app, "test");
        assert!(app.view.visual_bell.is_some(), "the visual pulse starts");
        match fx.as_slice() {
            [Effect::Notify { system, osc9, bell }] => {
                assert!(system.is_some(), "OS notifier fires");
                assert!(osc9.is_some(), "OSC-9 fires");
                assert!(*bell, "bell rings");
            }
            other => panic!("expected one Effect::Notify, got {other:?}"),
        }
    });
}

/// Regression: a hook-driven `report_status` pre-sets `activity` for an instant
/// dot (`mcp.rs`), which used to erase the Idle→Blocked edge before
/// `settle_agent_activity` observed it — so the dot went red but the ping never
/// fired. The edge now keys off the settle-owned `notified` field, so the
/// transition still emits `Effect::Notify` even with `activity` pre-set.
#[test]
fn agent_transition_notifies_even_when_activity_preset_by_report() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        // `cat` stands in for the agent process; the "claude" command makes the
        // tab detect as an agent. Same spawn idiom as the pane harness tests.
        let wake = app.make_pane_wake();
        let pane =
            crate::pane::Pane::spawn("cat", 24, 80, &dir, &app.view.project().context_path, wake)
                .expect("spawn cat");
        let entry =
            crate::pane::tabs::TabEntry::new(pane, crate::pane::tabs::TabInfo::new("claude", &dir));
        app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(entry));

        // The state right after the MCP report handler applied a `blocked`
        // report: `reported` + `activity` are Blocked (the instant-dot pre-set),
        // but the settle-owned `notified` still lags at Idle. The tab isn't
        // pane-focused (default focus is the file list) → not suppressed.
        let now = std::time::Instant::now();
        {
            let info = app
                .runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .unwrap()
                .active_info_mut();
            info.reported = Some(crate::pane::ReportedStatus::new(
                crate::pane::AgentActivity::Blocked,
                now,
                now + std::time::Duration::from_secs(300),
            ));
            info.activity = crate::pane::AgentActivity::Blocked;
            info.notified = crate::pane::AgentActivity::Idle;
        }

        let mut ctx = RunCtx::for_test();
        let (_drew, effects) = app.settle_agent_activity(now, &mut ctx);
        assert!(
            effects.iter().any(|e| matches!(e, Effect::Notify { .. })),
            "a Blocked transition must ping even when `activity` was pre-set by the report",
        );
    });
}

/// The prelude above names its imports: a glob of `super` here would hand every
/// harness file the whole of `app/mod.rs`'s namespace, its imports included.
#[test]
fn the_harness_prelude_names_what_it_imports() {
    let src = include_str!("mod.rs");
    assert!(
        src.contains("use crate::app::{"),
        "the harness prelude moved; point this guard at it"
    );
    assert!(
        !src.lines().any(|line| line.trim() == "use super::*;"),
        "`harness_tests/mod.rs` globs `app/mod.rs`; import the names it needs instead"
    );
}

mod agent_approval;
mod agent_board;
mod agent_hint;
mod agent_readiness;
mod agent_spawn;
mod agent_waiting;
mod agy_live;
mod archive;
mod attach_asks;
mod autosave;
mod autosave_worker;
mod away_recap;
mod blocked_label;
mod board_background;
mod board_checkouts;
mod board_files;
mod board_later;
mod board_news;
mod board_places;
mod board_posts;
mod board_reads;
mod board_threads;
mod branch_diff;
mod broken_config;
#[cfg(unix)]
mod broken_config_ways;
mod check_view_3;
mod claim_marks;
mod claimed_files;
mod claims_kept;
mod claims_paged;
mod claims_popup;
mod claims_pressed;
mod claims_shown;
mod claims_still;
mod claude_dots;
mod claude_fixtures;
mod claude_home;
mod clicks;
mod codex_elsewhere;
mod codex_home;
mod codex_images;
mod codex_pins;
mod codex_questions;
mod codex_writers;
mod column_state;
mod command_settings;
mod config_saves;
mod copied_tabs;
mod copies_and_picks;
mod copy_answer;
mod ctrl_w;
mod cwd_file;
mod default_strip;
mod detach_asks;
mod detach_at_work;
mod detach_reads;
mod detach_waits;
mod detach_words;
mod diff_outline;
mod disk_tree;
mod ended_words;
mod error_drawn_first;
mod esc_guard;
mod far_agent;
mod far_moves;
mod file_work;
mod finder_batches;
mod focused_column;
mod folder_opening;
mod git_looks;
mod git_unread;
mod git_view_parts;
mod handover;
mod harpoon_columns;
mod held_keys;
mod held_lines;
mod held_sizes;
mod history_editor;
mod host_addresses;
mod hostile_label;
mod hud_model;
mod image_copy;
mod jar_cancel;
mod jar_captures;
mod jar_ends;
// macOS only: Linux makes each descriptor close-on-exec as it makes it.
#[cfg(target_os = "macos")]
mod jar_fds;
mod jar_input;
mod jar_kitty_owner;
mod jar_lapse;
mod jar_later_kind;
mod jar_lost_restart;
mod jar_names;
mod jar_orphans;
mod jar_paste;
mod jar_queue;
mod jar_signals;
mod jar_silence;
pub(super) mod jar_start;
mod jar_unread;
mod jar_unwelcomed;
mod jar_upgrade_silent;
mod jar_upgrade_which;
mod jump_default;
mod key_popups;
mod kitty_keys;
mod large_files;
mod lines_of_several;
mod list_double_click;
mod list_headers;
mod loop_reads;
mod manifest_v2;
mod many_agents;
mod mcp;
mod mcp_answers;
mod mcp_bind;
mod move_names;
mod names_in_sight;
mod never_twice;
mod no_agents_guard;
mod no_colour;
mod no_jar_place;
mod no_threads;
mod other_case;
mod outline_panel;
mod pager_click_away;
mod pager_resize;
mod pager_tail;
mod pane;
mod pane_fork;
mod pane_history_key;
mod pane_info;
mod pane_sizes;
mod path_clicks;
mod paused_lines;
mod per_column;
mod pick_jump;
mod picker_routing;
mod process_cwd;
mod production_hosts;
mod program_status;
mod project_config;
mod project_landings;
mod project_move;
mod project_switch;
mod project_tabs;
mod projects_attention;
mod projects_close;
mod projects_dumps;
mod projects_mcp;
mod projects_open;
mod projects_order;
mod projects_plumbing;
mod projects_reopen;
mod projects_switcher;
mod prompt_nudge;
mod prompt_templates;
#[cfg(target_os = "macos")]
mod purge_flushed;
#[cfg(target_os = "linux")]
mod purge_trash;
mod quick_select;
mod remote_hosts;
mod remote_tab;
mod reopen_preview;
mod restart_resume;
mod restore_keys;
mod restore_prompts;
mod row_clicks;
mod saved_in_time;
mod script_work;
mod second_commander;
mod send_at_a_question;
mod send_selection;
mod sessions_elsewhere;
mod setenv;
mod shell_ends;
mod slow_clipboard;
mod ssh_agent_links;
mod ssh_names;
mod start_fresh;
mod startup_commands;
mod stays_old;
mod stopped_ends;
pub(super) mod stuck_start;
mod tab_completion;
mod tab_cwd;
pub(super) mod tab_order;
mod tab_order_model;
mod taken_back_whole;
mod task_tab_ids;
mod task_tab_screen;
mod thinking_history;
mod tiny_terminal_input;
mod transcript_codex;
mod transcript_mermaid;
mod transcript_newest_first;
mod transcript_parts_land;
mod typed_ahead;
mod unseen_ends;
mod unseen_questions;
mod upgrade_answers;
mod view_chords;
mod view_keys;
mod view_own_keys;
mod visits;
mod vsplit;
mod why_status;
mod worktree_commits;
mod worktree_delete;
mod worktree_list;
mod worktree_marked;
mod worktree_place;
mod worktree_unread;
mod writes_to_pane;
mod yank_dir;
mod yank_lines;

mod session_restore;
mod shell_agents;

mod codex_output;
mod pane_program_life;
