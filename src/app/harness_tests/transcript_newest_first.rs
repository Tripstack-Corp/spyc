//! `^a v` on a long Claude conversation: the newest messages are there to read
//! while the older ones load, and loading ends with the view.

use super::transcript_mermaid::{app_in, claude_conversation, claude_user, press, screen};
use super::*;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};

/// How long a hole each endless conversation begins with: far more than any
/// machine reads while a test waits.
const HOLE: u64 = 1 << 40;

/// Run `body` with an app in a directory of its own.
fn with_app(body: impl FnOnce(&mut App, &Path)) {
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
fn drain_until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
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

fn scrollback(app: &App) -> &PagerView {
    let view = app.view.project().scroll_pager.as_ref();
    view.expect("a scrollback is open")
}

/// `^a v`, drained until its newest messages show.
fn open(app: &mut App) {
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

/// A reload while the old conversation loads ends that reading, and none of
/// it lands in the new view. Nothing is left to wake an idle spyc.
#[test]
fn a_reload_takes_nothing_from_the_reading_it_replaces() {
    with_app(|app, dir| {
        endless_conversation(app, dir);
        open(app);
        let path = conversation_file(dir);
        let new = path.with_extension("new");
        std::fs::write(&new, format!("{}\n", claude_user("a fresh start"))).unwrap();
        std::fs::rename(&new, &path).unwrap();

        app.reload_pane_scroll_pager();
        drain_until(app, "both readings to end", |app| {
            !app.runtime.cooking.any()
        });
        app.drain_pager_stream();
        let lines: Vec<String> = scrollback(app)
            .lines
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(lines, ["❯ a fresh start"]);
        assert!(!scrollback(app).more_above);
        assert!(app.runtime.project().scroll_stream.is_none());
        assert!(!app.drain_pager_stream());
    });
}

/// The scrollback's own word to the user.
fn said(app: &App) -> &str {
    scrollback(app).flash.as_deref().unwrap_or_default()
}

fn type_keys(app: &mut App, keys: &str) {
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
