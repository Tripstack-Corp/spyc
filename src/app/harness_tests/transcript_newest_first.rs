//! `^a v` on a long Claude conversation: the newest messages are there to read
//! while the older ones load, and loading ends with the view.

use super::transcript_mermaid::{app_in, claude_conversation, claude_user, press, screen};
use super::*;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};

/// How long a hole each endless conversation begins with: far more than any
/// machine reads while a test waits.
pub(super) const HOLE: u64 = 1 << 40;

/// Run `body` with an app in a directory of its own.
pub(super) fn with_app(body: impl FnOnce(&mut App, &Path)) {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        body(&mut app_in(&dir), &dir);
    });
}

/// `n` prompts, a minute apart.
fn prompts(n: usize) -> Vec<serde_json::Value> {
    let prompt = |i: usize| {
        let mut record = claude_user(&format!("prompt {i:04}"));
        record["timestamp"] = format!("2026-12-18T{:02}:{:02}:00Z", i / 60 % 24, i % 60).into();
        record
    };
    (0..n).map(prompt).collect()
}

/// The conversation file of the app's Claude tab.
fn conversation_file(dir: &Path) -> PathBuf {
    let slug = crate::state::sessions::project_slug(dir);
    let name = format!("{}.jsonl", super::transcript_mermaid::CLAUDE_SID);
    dir.join("claude-home/projects").join(slug).join(name)
}

/// A Claude tab whose conversation ends in 2,000 prompts and starts with a
/// hole, so that reading it to the start never ends.
fn endless_conversation(app: &mut App, dir: &Path) {
    claude_conversation(app, dir, &prompts(2_000));
    let path = conversation_file(dir);
    let records = std::fs::read(&path).unwrap();
    let file = std::fs::File::create(&path).unwrap();
    file.write_all_at(b"\n", HOLE).unwrap();
    file.write_all_at(&records, HOLE + 1).unwrap();
}

/// Drain as the loop does until `done`.
pub(super) fn drain_until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    let mut patience = crate::patience::Patience::new(what);
    loop {
        app.drain_pager_stream();
        if done(app) {
            return;
        }
        patience.tick(|| format!("never: {what}"));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

pub(super) fn scrollback(app: &App) -> &PagerView {
    let view = app.view.project().scroll_pager.as_ref();
    view.expect("a scrollback is open")
}

/// `^a v`, drained until its newest messages show.
pub(super) fn open(app: &mut App) {
    app.apply(&Action::PaneScrollEnter).unwrap();
    drain_until(app, "the newest messages to land", |app| {
        !scrollback(app).streaming
    });
    screen(app);
}

/// The newest message is on the screen though the start of the file is a
/// terabyte away; and closing the view ends the reading.
#[test]
fn the_newest_messages_show_however_long_the_conversation_is() {
    with_app(|app, dir| {
        endless_conversation(app, dir);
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

/// Read again (`r`) or with tool calls off (`t`) while the old conversation
/// loads, the view ends that reading, and none of it lands in the new one.
/// Nothing is left to wake an idle spyc.
#[test]
fn a_reload_takes_nothing_from_the_reading_it_replaces() {
    for key in ['r', 't'] {
        with_app(|app, dir| {
            endless_conversation(app, dir);
            open(app);
            let path = conversation_file(dir);
            let new = path.with_extension("new");
            std::fs::write(&new, format!("{}\n", claude_user("a fresh start"))).unwrap();
            std::fs::rename(&new, &path).unwrap();

            press(app, KeyCode::Char(key));
            drain_until(app, "both readings to end", |app| {
                !app.runtime.cooking.any()
            });
            app.drain_pager_stream();
            let lines = scrollback(app).lines.iter();
            let lines: Vec<String> = lines.map(ToString::to_string).collect();
            assert_eq!(lines, ["❯ a fresh start"], "{key}");
            assert!(!scrollback(app).more_above);
            assert!(app.runtime.project().scroll_stream.is_none());
            assert!(!app.drain_pager_stream());
        });
    }
}

/// `T` to the terminal's own lines while the transcript loads ends that
/// reading, and `T` back shows the newest messages again. With no such lines
/// it says so, and the loading goes on.
#[test]
fn the_other_source_ends_the_reading_and_comes_back_to_it() {
    with_app(|app, dir| {
        endless_conversation(app, dir);
        open(app);
        press(app, KeyCode::Char('T'));
        assert!(app.runtime.project().scroll_stream.is_some());
        assert!(scrollback(app).more_above);

        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        let pane = tabs.active_mut();
        pane.send_bytes("typed\r".repeat(60).as_bytes()).unwrap();
        let mut patience = crate::patience::Patience::new("the terminal's lines");
        while pane.with_screen_mut(crate::ui::scrollback::scrollback_len) == 0 {
            pane.catch_up();
            patience.tick(|| "nothing scrolled off the screen".to_owned());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        press(app, KeyCode::Char('T'));
        // What the loop does once the pane has settled.
        app.mount_terminal_scrollback();
        drain_until(app, "the reading to end", |app| !app.runtime.cooking.any());
        assert!(app.runtime.project().scroll_stream.is_none());
        assert!(!scrollback(app).more_above);
        assert!(!screen(app).contains("❯ prompt"));

        press(app, KeyCode::Char('T'));
        drain_until(app, "the newest messages to land", |app| {
            !scrollback(app).streaming
        });
        assert!(screen(app).contains("❯ prompt 1999"));
    });
}

/// The scrollback's own word to the user.
pub(super) fn said(app: &App) -> &str {
    scrollback(app).flash.as_deref().unwrap_or_default()
}

pub(super) fn type_keys(app: &mut App, keys: &str) {
    for key in keys.chars() {
        let code = if key == '\n' {
            KeyCode::Enter
        } else {
            KeyCode::Char(key)
        };
        press(app, code);
    }
}

/// Paging up to the first line there is says that more is to come, as `g`
/// does, and leaving it takes the words away.
#[test]
fn the_top_says_that_older_lines_are_loading() {
    with_app(|app, dir| {
        endless_conversation(app, dir);
        open(app);
        press(app, KeyCode::Char('k'));
        let loading = "older lines are still loading";
        assert!(!screen(app).contains(loading));
        // One more part may land as the pages go by, and puts lines above.
        let mut patience = crate::patience::Patience::new("the top");
        while scrollback(app).scroll > 0 {
            press(app, KeyCode::PageUp);
            patience.tick(|| "never at the top".to_owned());
        }
        let shown = screen(app);
        assert!(shown.contains(loading), "{shown}");
        press(app, KeyCode::PageDown);
        assert!(!screen(app).contains(loading));
    });
}

/// A line's number counts from the first line of the conversation, so there
/// is none to show, or to go to, until that has come.
#[test]
fn lines_have_no_number_while_older_ones_load() {
    with_app(|app, dir| {
        endless_conversation(app, dir);
        open(app);
        let row = |app: &mut App| {
            let shown = screen(app);
            let row = shown.lines().find(|row| row.contains("prompt 1999"));
            row.expect("the newest prompt shows").to_owned()
        };
        press(app, KeyCode::Char('l'));
        let numbered = row(app);
        let before = numbered.split('❯').next().unwrap();
        let mut gutters = before.split_whitespace();
        assert!(gutters.all(|shown| shown.contains(':')), "{numbered}");

        let scroll = scrollback(app).scroll;
        type_keys(app, ":5\n");
        assert_eq!(scrollback(app).scroll, scroll);
        assert!(said(app).contains("still loading"), "{}", said(app));
    });
}

/// A search says when it hasn't looked through all of it, and the keys that
/// take the whole view wait until it is there.
#[test]
fn a_search_and_a_copy_know_that_older_lines_are_loading() {
    with_app(|app, dir| {
        endless_conversation(app, dir);
        open(app);
        type_keys(app, "/nowhere to be found\n");
        assert!(said(app).contains("no matches so far"), "{}", said(app));
        for key in ['y', 'Y', 's', 'v'] {
            press(app, KeyCode::Char('k'));
            assert_eq!(said(app), "");
            let took = press(app, KeyCode::Char(key)).iter().any(|effect| {
                matches!(
                    effect,
                    Effect::CopyToPagerClipboard { .. } | Effect::SavePagerOutput { .. }
                )
            });
            assert!(!took, "`{key}`");
            assert!(
                said(app).contains("still loading"),
                "`{key}`: {}",
                said(app)
            );
        }
    });
}
