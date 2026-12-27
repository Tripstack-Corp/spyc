//! `^a v` on a long codex session: as on Claude's, the newest messages are
//! there to read while the older ones load, and loading ends with the view.

use super::transcript_mermaid::{agent_tab, press, screen};
use super::transcript_newest_first::{HOLE, drain_until, open, said, scrollback, with_app};
use super::*;
use serde_json::json;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};

const FIRST: &str = "019e8b21-9e7c-7553-a118-d1cdada7d1a6";
const SECOND: &str = "019e8b21-9e7c-7553-a118-d1cdada7d1a7";

/// A line of a rollout, written at minute `at`.
fn line(at: usize, kind: &str, payload: &serde_json::Value) -> String {
    let at = format!("2026-12-18T{:02}:{:02}:00.151Z", at / 60 % 24, at % 60);
    format!(
        r#"{{"timestamp":"{at}","type":"{kind}","payload":{payload}}}{}"#,
        "\n"
    )
}

/// `n` prompts, a minute apart, which begin with `word`.
fn prompts(n: usize, word: &str) -> String {
    let prompt = |i| json!({"type": "user_message", "message": format!("{word} {i:04}")});
    (0..n).map(|i| line(i, "event_msg", &prompt(i))).collect()
}

/// A codex tab on session `id`, and the file its rollout is to be in.
fn codex_tab(app: &mut App, dir: &Path, id: &str) -> PathBuf {
    let home = dir.join("codex-home");
    let day = home.join("sessions/2026/12/18");
    std::fs::create_dir_all(&day).unwrap();
    let info = agent_tab(app, dir, "codex");
    info.codex_home = Some(home);
    info.codex_session_id = Some(id.into());
    day.join(format!("rollout-2026-12-18T00-00-00-{id}.jsonl"))
}

/// Write a rollout that ends in 2,000 prompts and starts with a hole, so that
/// reading it to the start never ends.
fn endless(path: &Path, word: &str) {
    let file = std::fs::File::create(path).unwrap();
    file.write_all_at(b"\n", HOLE).unwrap();
    file.write_all_at(prompts(2_000, word).as_bytes(), HOLE + 1)
        .unwrap();
}

/// The newest message is on the screen though the start of the file is a
/// terabyte away; and closing the view ends the reading.
#[test]
fn the_newest_messages_of_a_codex_session_show_however_long_it_is() {
    with_app(|app, dir| {
        endless(&codex_tab(app, dir, FIRST), "prompt");
        open(app);
        assert!(scrollback(app).more_above);
        let shown = screen(app);
        assert!(shown.contains("❯ prompt 1999"), "{shown}");

        app.close_pane_scroll_pager();
        drain_until(app, "the reading to end", |app| !app.runtime.cooking.any());
        assert!(app.runtime.project().scroll_stream.is_none());
        assert!(app.view.project().scroll_pager.is_none());
    });
}

/// A session of many megabytes is there to its first message, and `g` goes to
/// it.
#[test]
fn a_long_codex_session_reaches_its_first_message() {
    with_app(|app, dir| {
        let path = codex_tab(app, dir, FIRST);
        let output = json!({"type": "function_call_output", "call_id": "call-1",
                            "output": "x".repeat(6 << 20)});
        let meta = json!({"id": FIRST, "cwd": dir, "timestamp": "2026-12-18T00:00:00Z"});
        let rollout = [
            line(0, "session_meta", &meta),
            prompts(1, "the very first"),
            line(1, "response_item", &output),
            prompts(100, "prompt"),
        ];
        std::fs::write(path, rollout.concat()).unwrap();
        open(app);
        drain_until(app, "the first message", |app| !scrollback(app).more_above);
        press(app, KeyCode::Char('g'));
        let shown = screen(app);
        assert!(shown.contains("❯ the very first 0000"), "{shown}");
    });
}

/// Two codex tabs whose sessions both load: `T` with no terminal lines, `H` and
/// a switch of tabs leave each its own conversation, still loading, and closing
/// both ends both readings.
#[test]
fn two_codex_tabs_each_keep_their_own_loading_view() {
    with_app(|app, dir| {
        endless(&codex_tab(app, dir, SECOND), "other");
        let tabs = app.runtime.project_mut().pane_tabs.as_mut();
        let second = tabs.unwrap().take_active().unwrap();
        endless(&codex_tab(app, dir, FIRST), "prompt");
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.push(second);
        tabs.switch_to(0);

        let words = ["❯ prompt 1999", "❯ other 1999"];
        for (tab, word) in words.iter().enumerate() {
            app.go_to_tab(|tabs| tabs.switch_to(tab));
            open(app);
            press(app, KeyCode::Char('T'));
            assert!(
                said(app).contains("no terminal scrollback"),
                "{}",
                said(app)
            );
            press(app, KeyCode::Char('H'));
            assert!(!screen(app).contains(word), "the help shows");
        }
        for tab in [0, 1, 0, 1] {
            app.go_to_tab(|tabs| tabs.switch_to(tab));
            if scrollback(app).is_help() {
                press(app, KeyCode::Esc);
            }
            app.drain_pager_stream();
            let shown = screen(app);
            assert!(shown.contains(words[tab]), "tab {tab}: {shown}");
            assert!(!shown.contains(words[1 - tab]), "tab {tab}: {shown}");
            assert!(scrollback(app).more_above, "tab {tab}");
        }
        for tab in 0..2 {
            app.go_to_tab(|tabs| tabs.switch_to(tab));
            app.close_pane_scroll_pager();
        }
        drain_until(app, "both readings to end", |app| {
            !app.runtime.cooking.any()
        });
    });
}
