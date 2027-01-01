//! The scenarios of [`crate::perf`] that need an `App`, a real one, built in
//! the scenario's directory. The example gives it a state folder and a home
//! of its own.
//!
//! `handover_fault`'s guard reads calls by name, and a local handed on as one
//! too: a function here named as a local elsewhere (`wake`) reads as called there.

use std::path::Path;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::find_picker::FindPicker;
use crate::app::git_view_session::perf::{open_500_files, scroll_500_files};
use crate::app::pane_tabs::TabSlot;
use crate::app::state::Focus;
use crate::app::{App, Effect, PaneInput, PaneTarget, RunCtx};
use crate::pane::Pane;
use crate::pane::output_tail::OutputTail;
use crate::pane::tabs::{TabEntry, TabInfo};
use crate::perf::{COLS, ROWS, Scenario, scenario, test_terminal};
use crate::ui::pager::PagerView;

impl App {
    pub(crate) fn perf_scenarios() -> Vec<Scenario> {
        vec![
            Scenario {
                files: json_file,
                ..scenario("json_open_formatted_1mb", 5, json_open)
            },
            scenario("capture_stream_1mb_chunks", 3, |_| capture_stream()),
            scenario("capture_stream_1mb_line", 3, |_| capture_long_line()),
            Scenario {
                files: many_files,
                ..scenario("commander_pick_and_jk_10k_rows", 100, pick_and_step)
            },
            scenario("find_picker_stream_50k_paths", 3, |_| stream_paths()),
            scenario("wake_quiet_8_tabs", 2_000, |dir| wake_tabs(dir, 8, "cat")),
            scenario("wake_busy_tab", 2_000, |dir| wake_tabs(dir, 1, "yes")),
            scenario("wake_agent_strip", 2_000, wake_agent_strip),
            scenario("key_to_pane", 1_000, key_to_pane),
            scenario("app_frame_200x60", 300, app_frame),
            Scenario {
                files: small_file,
                ..scenario("small_file_enter_to_frame", 2_000, enter_to_frame)
            },
            Scenario {
                files: two_small_files,
                ..scenario("j_beside_a_split_to_frame", 2_000, step_beside_a_split)
            },
            Scenario {
                files: two_small_files,
                ..scenario("next_file_in_the_split_to_frame", 1_000, next_in_the_split)
            },
            scenario("diff_open_500_files", 30, open_500_files),
            scenario("diff_scroll_500_files", 300, scroll_500_files),
        ]
    }

    /// An `App` on `dir`, its screen [`COLS`] by [`ROWS`], with no tab.
    pub(in crate::app) fn perf_app(dir: &Path) -> Self {
        std::env::set_current_dir(dir).expect("the scenario's directory exists");
        let mut app = Self::new(
            false,
            true,
            crate::config::ColorMode::TrueColor,
            &crate::ui::color_depth::Hints::default(),
        );
        app.view.term_size = (COLS, ROWS);
        app
    }

    /// [`Self::perf_app`] with `tabs` tabs of `cmd`, each on a PTY of its own:
    /// the example has no `spyc-jar` to run them in.
    fn perf_tabs(dir: &Path, tabs: usize, cmd: &str) -> Self {
        let mut app = Self::perf_app(dir);
        for _ in 0..tabs {
            let wake = app.make_pane_wake();
            let launch = crate::pane::Launch {
                command: cmd,
                rows: ROWS / 2,
                cols: COLS,
                cwd: dir,
                context_path: &app.view.project().context_path,
                extra_env: &[],
                project_env: &[],
                shell: None,
                ssh_agent: None,
                jar: None,
                earlier: crate::pane::earlier::Earlier::None,
                forget: crate::pane::earlier::Forget::default(),
            };
            let pane = Pane::launch(launch, wake).expect("the tab opens");
            app.state.active_project_mut().focus = Focus::Pane;
            app.put_in_slot(TabEntry::new(pane, TabInfo::new(cmd, dir)), TabSlot::Append);
        }
        app
    }
}

/// What a wake with nothing new in it costs, or one racing a parser at work.
fn wake_tabs(dir: &Path, tabs: usize, cmd: &str) -> Box<dyn FnMut()> {
    let mut app = App::perf_tabs(dir, tabs, cmd);
    Box::new(move || {
        std::hint::black_box(app.drain_pane_output());
        std::hint::black_box(app.settle_key_event_types());
    })
}

/// What the agent strip costs a wake that changes nothing in it.
fn wake_agent_strip(dir: &Path) -> Box<dyn FnMut()> {
    let (mut app, mut ctx) = strip_app(dir);
    Box::new(move || {
        let effects = app.settle_agent_hud(Instant::now(), &mut ctx);
        assert!(effects.is_empty(), "the strip is settled");
    })
}

/// A Claude Code tab with its strip up and both plan windows reported.
fn strip_app(dir: &Path) -> (App, RunCtx) {
    use crate::agent::claude_statusline::{RateWindow, Statusline};
    const SESSION: &str = "c1a0de00-0000-4000-8000-000000000001";
    let mut app = App::perf_tabs(dir, 1, "cat");
    let hud = &mut app.state.active_project_mut().pane.agent_hud;
    hud.claude_home = Some(dir.to_owned());
    hud.choice = Some(crate::config::AgentHudMode::Full);
    let tabs = app.runtime.project_mut().pane_tabs.as_mut();
    let info = tabs.expect("a tab is open").active_info_mut();
    *info = crate::pane::tabs::TabInfo::new("claude", dir);
    info.live_session_id = Some(SESSION.to_owned());
    let id = info.id.clone();
    let now = jiff::Timestamp::now().as_second();
    let window = |used_percent, days: i64| RateWindow {
        used_percent,
        resets_at: Some(now + days * 86_400),
    };
    let statusline = Statusline {
        five_hour: Some(window(23, 1)),
        seven_day: Some(window(61, 3)),
        ..Statusline::default()
    };
    app.land_statusline(&id, statusline);
    let mut ctx = RunCtx::unwatched();
    for effect in app.settle_agent_hud(Instant::now(), &mut ctx) {
        if let Effect::AgentHud(binding) = effect {
            app.execute_agent_hud(binding);
        }
    }
    (app, ctx)
}

fn key_to_pane(dir: &Path) -> Box<dyn FnMut()> {
    let mut app = App::perf_tabs(dir, 1, "cat");
    Box::new(move || {
        let key = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        app.execute_pane_input(PaneTarget::Active, PaneInput::Key(key), None, None);
    })
}

/// One frame of a file list over a pane, nothing changed since the last.
fn app_frame(dir: &Path) -> Box<dyn FnMut()> {
    let mut app = App::perf_tabs(dir, 1, "cat");
    let mut terminal = test_terminal();
    Box::new(move || {
        terminal
            .draw(|frame| app.render(frame))
            .expect("a test backend never fails");
    })
}

fn small_file() -> Vec<(String, String)> {
    let text = "/// Adds one.\nfn next(n: u32) -> u32 {\n    n + 1 // a comment\n}\n\n";
    vec![("small.rs".to_owned(), text.repeat(40))]
}

/// `Enter` on a file of 200 lines, up to the first frame that shows it, and `q`.
fn enter_to_frame(dir: &Path) -> Box<dyn FnMut()> {
    let mut app = App::perf_app(dir);
    app.state.chdir(dir).expect("the folder is read");
    app.state.focus_on_path(&dir.join("small.rs"));
    let (wake, woken) = std::sync::mpsc::channel();
    app.runtime.pane_wake_tx = Some(wake);
    let mut terminal = test_terminal();
    let press = |app: &mut App, code| {
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        app.handle_key(key).expect("a key is taken")
    };
    Box::new(move || {
        for effect in press(&mut app, KeyCode::Enter) {
            if let Effect::FileOp(op) = effect {
                app.spawn_file_op(op);
            }
        }
        while app.view.project().pager.is_none() {
            woken.recv().expect("the worker wakes the loop");
            app.apply_file_outcomes();
        }
        terminal
            .draw(|frame| app.render(frame))
            .expect("a test backend never fails");
        press(&mut app, KeyCode::Char('q'));
        assert!(app.view.project().pager.is_none(), "`q` closes it");
    })
}

fn two_small_files() -> Vec<(String, String)> {
    let (_, text) = small_file().remove(0);
    ["a.rs", "b.rs"]
        .map(|name| (name.to_owned(), text.clone()))
        .to_vec()
}

/// The keys of an `App` on `dir` with `a.rs` in the split, each up to a frame:
/// one that sends a file to the split, up to the frame that shows it.
fn beside_a_split(dir: &Path) -> impl FnMut(&str, Option<&str>) + use<> {
    let mut app = App::perf_app(dir);
    app.state.chdir(dir).expect("the folder is read");
    app.state.focus_on_path(&dir.join("a.rs"));
    let (wake, woken) = std::sync::mpsc::channel();
    app.runtime.pane_wake_tx = Some(wake);
    let mut terminal = test_terminal();
    let mut keys = move |keys: &str, shows: Option<&str>| {
        for c in keys.chars() {
            let key = match c {
                '^' => KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
                c => KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
            };
            for effect in app.handle_key(key).expect("a key is taken") {
                if let Effect::FileOp(op) = effect {
                    app.spawn_file_op(op);
                }
            }
        }
        let shown = |app: &App| {
            let view = app.view.project().right_pager.as_ref();
            shows.is_none_or(|name| view.is_some_and(|view| view.title == name))
        };
        while !shown(&app) {
            woken.recv().expect("the worker wakes the loop");
            app.apply_file_outcomes();
        }
        terminal
            .draw(|frame| app.render(frame))
            .expect("a test backend never fails");
    };
    keys("^|", Some("a.rs"));
    keys
}

/// `j` and `k` in the list with a file in the split, each up to its frame.
fn step_beside_a_split(dir: &Path) -> Box<dyn FnMut()> {
    let mut keys = beside_a_split(dir);
    let mut down = false;
    Box::new(move || {
        down = !down;
        keys(if down { "j" } else { "k" }, None);
    })
}

/// `j ^s |` and `k ^s |`: the next file into the split, up to its frame.
fn next_in_the_split(dir: &Path) -> Box<dyn FnMut()> {
    let mut keys = beside_a_split(dir);
    let mut down = false;
    Box::new(move || {
        down = !down;
        if down {
            keys("j^|", Some("b.rs"));
        } else {
            keys("k^|", Some("a.rs"));
        }
    })
}

fn many_files() -> Vec<(String, String)> {
    (0..10_000)
        .map(|i| (format!("file_{i:05}.txt"), String::new()))
        .collect()
}

/// A pick, a step down and the frame that shows them, in [`many_files`].
fn pick_and_step(dir: &Path) -> Box<dyn FnMut()> {
    let mut app = App::perf_app(dir);
    let mut terminal = test_terminal();
    Box::new(move || {
        app.state.toggle_pick_cursor();
        let (rows, len) = (
            app.state.cur().grid_dims.rows_per_col,
            app.state.cur().rows.len(),
        );
        app.state.cursor_move_vertical(1, usize::from(rows), len);
        terminal
            .draw(|frame| app.render(frame))
            .expect("a test backend never fails");
    })
}

/// A walk of 50,000 paths arriving in the walker's batches under a query.
fn stream_paths() -> Box<dyn FnMut()> {
    let paths: Vec<_> = (0..50_000)
        .map(|i| std::path::PathBuf::from(format!("src/dir_{:03}/module_{i:05}.rs", i % 500)))
        .collect();
    Box::new(move || {
        let mut picker = FindPicker {
            candidates: Vec::new(),
            root: std::path::PathBuf::from("/"),
            query: "mod42".into(),
            filtered: Vec::new(),
            selected: 0,
            limit: 200,
            walk_rx: None,
            walk_complete: false,
            passed: crate::fs::Tally::default(),
            there: None,
            top: crate::fs::finder::TopK::default(),
        };
        for batch in paths.chunks(256) {
            picker.candidates.extend_from_slice(batch);
            picker.refilter();
        }
        std::hint::black_box(picker.filtered.len());
    })
}

const JSON_FILE: &str = "formatted.json";

fn json_file() -> Vec<(String, String)> {
    let rows = (0..25_000).map(|i| (format!("key_{i:05}"), serde_json::Value::from(i)));
    let value = serde_json::Value::Object(rows.collect());
    let text = serde_json::to_string_pretty(&value).expect("a plain object serializes");
    vec![(JSON_FILE.to_owned(), text)]
}

/// A formatted 1 MB JSON file opened in the pager.
fn json_open(dir: &Path) -> Box<dyn FnMut()> {
    let path = dir.join(JSON_FILE);
    let theme = crate::ui::theme::Theme::default();
    Box::new(move || {
        let view = crate::app::pager_handler::build_pager_view(&path, &theme, true, Some(100));
        std::hint::black_box(view.is_ok());
    })
}

/// 1 MB of coloured output shown as each 8 KiB chunk of it arrives.
fn capture_stream() -> Box<dyn FnMut()> {
    let line = "\x1b[32m   Compiling\x1b[0m some-crate v1.2.3 (/home/user/src/some-crate)\r\n";
    shown_as_it_comes(line.repeat(1_048_576 / line.len()))
}

/// The same amount as one line with no end.
fn capture_long_line() -> Box<dyn FnMut()> {
    let word = "\x1b[32mword\x1b[0m and more ";
    shown_as_it_comes(word.repeat(1_048_576 / word.len()))
}

fn shown_as_it_comes(output: String) -> Box<dyn FnMut()> {
    Box::new(move || {
        let mut view = PagerView::new_plain("", Vec::new());
        let mut buffer = OutputTail::default();
        for chunk in output.as_bytes().chunks(8 * 1024) {
            buffer.extend_from_slice(chunk);
            view.read_output(&buffer);
        }
        std::hint::black_box(view.finish_output());
    })
}
