//! `Shift-PgUp` opens a pane's history a page up, as `^a v` does (#66), but not
//! where the program has the alternate screen or has asked for its keys: the
//! key goes to the program there, as before. `Shift-PgDn` pages down in that
//! history, and past its end leaves it as `PgDn` leaves `^a v`'s.

use super::*;
use crate::app::PaneInput;

fn shift(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::SHIFT)
}

/// Whether `fx` sends `key` to the pane.
fn sends(fx: &[Effect], key: KeyEvent) -> bool {
    fx.iter().any(
        |e| matches!(e, Effect::SendToPane { input: PaneInput::Key(sent), .. } if *sent == key),
    )
}

/// Mount the terminal's history as the loop does once its settle is due: the
/// settle is taken first.
fn mount(app: &mut App) {
    app.runtime.pane_scroll_settle = None;
    app.mount_terminal_scrollback();
}

/// The history's top line once a frame `h` rows high has put it in place.
fn settled_top(app: &mut App, h: u16) -> usize {
    let view = app.view.project_mut().scroll_pager.as_mut();
    let view = view.expect("the history is open");
    assert!(view.pending_scroll_to_bottom.get(), "it waits for a frame");
    view.settle_tail(h);
    view.last_viewport_h.set(h);
    view.scroll
}

/// A spyc in a temporary state root, with a pane whose program printed 160 lines and
/// now reads. It prints them itself: a macOS terminal takes no more than 1,024 bytes
/// typed ahead, so it echoes a part of as many lines typed at it.
fn with_history(body: impl FnOnce(&mut App)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        let numbers = (1..=160)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let prints = format!("/bin/sh -c 'printf \"captured line %s\\n\" {numbers}; exec cat'");
        let wake = app.make_pane_wake();
        let context = app.view.project().context_path.clone();
        let pane = crate::pane::Pane::spawn(&prints, 24, 80, &dir, &context, wake);
        let entry = crate::pane::tabs::TabEntry::new(
            pane.expect("the program starts"),
            crate::pane::tabs::TabInfo::new("claude", dir),
        );
        app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(entry));
        // All of it: the cursor's row is under the lines, on a screen of 24 rows.
        crate::patience::until(
            "the whole history",
            std::time::Duration::from_millis(10),
            || {
                let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
                let pane = tabs.active_mut();
                pane.drain_output();
                pane.with_screen_mut(crate::ui::scrollback::scrollback_len) >= 160 + 1 - 24
            },
        );
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        // As the loop notes of what it drains.
        tabs.active_info_mut().last_output_at = Some(app.view.started_at);
        app.state.active_project_mut().focus = state::Focus::Pane;
        body(&mut app);
    });
}

/// The top line of `^a v`'s history at its end, `h` rows high.
fn end_of_the_history(app: &mut App, h: u16) -> usize {
    app.open_pane_scroll_pager();
    mount(app);
    let end = settled_top(app, h);
    app.close_pane_scroll_pager();
    app.state.active_project_mut().focus = state::Focus::Pane;
    end
}

/// `Shift-PgUp` in the pane opens what `^a v` opens, a page above its end, and
/// the program doesn't get the key.
#[test]
fn shift_page_up_opens_the_history_a_page_up() {
    with_history(|app| {
        let end = end_of_the_history(app, 10);
        assert!(end >= 10, "premise: more than a page of history: {end}");

        let fx = app.handle_key(shift(KeyCode::PageUp)).unwrap();
        assert!(!sends(&fx, shift(KeyCode::PageUp)), "not the program's");
        assert!(app.runtime.pane_scroll_settle.is_some(), "as `^a v` opens");
        mount(app);
        // Nine rows of text over the footer, which says how to leave.
        assert_eq!(settled_top(app, 10), end - 9, "a page above the end");

        // `^a v` again opens at the end, as it did.
        app.close_pane_scroll_pager();
        app.state.active_project_mut().focus = state::Focus::Pane;
        assert_eq!(end_of_the_history(app, 10), end);
    });
}

/// In that history `Shift-PgDn` pages down, and past the end leaves it, as
/// `PgDn` does in `^a v`'s.
#[test]
fn shift_page_down_pages_down_and_leaves_past_the_end_as_page_down_does() {
    with_history(|app| {
        let end = end_of_the_history(app, 10);
        app.open_pane_scroll_pager();
        mount(app);
        settled_top(app, 10);
        let _ = app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        assert!(app.view.project().scroll_pager.is_none(), "PgDn at the end");
        app.state.active_project_mut().focus = state::Focus::Pane;

        let _ = app.handle_key(shift(KeyCode::PageUp)).unwrap();
        mount(app);
        settled_top(app, 10);
        let _ = app.handle_key(shift(KeyCode::PageDown)).unwrap();
        let view = app.view.project().scroll_pager.as_ref();
        assert_eq!(view.map(|v| v.scroll), Some(end), "a page down");
        let _ = app.handle_key(shift(KeyCode::PageDown)).unwrap();
        assert!(app.view.project().scroll_pager.is_none(), "past the end");
    });
}

/// A pane running `program`, which prints `ready` once it has set its modes,
/// with the keyboard.
fn with_program(program: &str, body: impl FnOnce(&mut App)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        let wake = app.make_pane_wake();
        let context = app.view.project().context_path.clone();
        let pane = crate::pane::Pane::spawn(program, 24, 80, &dir, &context, wake);
        let entry = crate::pane::tabs::TabEntry::new(
            pane.expect("the program starts"),
            crate::pane::tabs::TabInfo::new("sh", dir),
        );
        app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(entry));
        app.state.active_project_mut().focus = state::Focus::Pane;
        crate::patience::until(
            "the program to set its modes",
            std::time::Duration::from_millis(10),
            || {
                let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
                tabs.active_mut().drain_output();
                tabs.active()
                    .visible_lines()
                    .iter()
                    .any(|l| l.contains("ready"))
            },
        );
        body(&mut app);
    });
}

/// Where the program has the alternate screen, has pushed kitty keyboard
/// flags or has asked for modified keys (xterm's modifyOtherKeys), the key
/// is the program's, as it was.
#[test]
fn shift_page_up_is_the_programs_where_it_takes_its_own_keys() {
    for (asks, modes) in [
        ("the alternate screen", "\\033[?1049h"),
        ("kitty keyboard flags", "\\033[>1u"),
        ("modified keys", "\\033[>4;2m"),
    ] {
        let program = format!("/bin/sh -c 'printf \"{modes}ready\"; exec tail -f /dev/null'");
        with_program(&program, |app| {
            let fx = app.handle_key(shift(KeyCode::PageUp)).unwrap();
            assert!(sends(&fx, shift(KeyCode::PageUp)), "{asks}: {fx:?}");
            assert!(app.runtime.pane_scroll_settle.is_none(), "{asks}");
            assert!(app.view.project().scroll_pager.is_none(), "{asks}");
        });
    }
    // The same program without them gives the key to the history.
    with_program("/bin/sh -c 'printf ready; exec tail -f /dev/null'", |app| {
        let fx = app.handle_key(shift(KeyCode::PageUp)).unwrap();
        assert!(!sends(&fx, shift(KeyCode::PageUp)), "{fx:?}");
    });
}

/// The first time in a run that a pane has the keyboard, the flash names the
/// key for two seconds, and not again. `:hints off`, and a key used as often as
/// a menu hint takes to fade, keep it back; each use is counted.
#[test]
fn a_hint_names_the_key_once_in_a_run() {
    use crate::app::pane_history_key::{HINT, HINT_FOR, LEARNED_AS};
    use std::time::Duration;
    with_history(|app| {
        let mut ctx = RunCtx::for_test();
        let start = app.view.started_at;
        assert!(app.settle_pane_history_hint(start, &mut ctx));
        assert_eq!(app.flash_text(), Some(HINT));
        let soon = start + Duration::from_secs(1);
        assert!(!app.settle_pane_history_hint(soon, &mut ctx));
        assert_eq!(app.flash_text(), Some(HINT));
        assert!(app.settle_pane_history_hint(start + HINT_FOR, &mut ctx));
        assert_eq!(app.flash_text(), None, "gone after two seconds");

        app.set_pane_focus(false);
        app.set_pane_focus(true);
        app.state.flash = None;
        let later = start + Duration::from_secs(10);
        assert!(!app.settle_pane_history_hint(later, &mut ctx));
        assert_eq!(app.flash_text(), None, "once in a run");

        let fx = app.handle_key(shift(KeyCode::PageUp)).unwrap();
        assert_eq!(app.state.learned.count(LEARNED_AS), 1);
        assert!(
            fx.iter().any(|e| matches!(e, Effect::SaveLearned(_))),
            "{fx:?}"
        );
    });
    with_history(|app| {
        let _ = app.dispatch_command("hints off");
        app.state.flash = None;
        let start = app.view.started_at;
        assert!(!app.settle_pane_history_hint(start, &mut RunCtx::for_test()));
        assert_eq!(app.flash_text(), None, "`:hints off`");
    });
    with_history(|app| {
        let learned = app.state.active_project().config.ui.menu_hints_fade_after;
        app.state.learned.counts.insert(LEARNED_AS.into(), learned);
        let start = app.view.started_at;
        assert!(!app.settle_pane_history_hint(start, &mut RunCtx::for_test()));
        assert_eq!(app.flash_text(), None, "learned");
    });
}

/// A flash that took the hint's place isn't taken back with it.
#[test]
fn a_flash_in_the_hints_place_stays() {
    use crate::app::pane_history_key::HINT_FOR;
    with_history(|app| {
        let mut ctx = RunCtx::for_test();
        let start = app.view.started_at;
        assert!(app.settle_pane_history_hint(start, &mut ctx));
        app.state.flash_hint("saved");
        assert!(!app.settle_pane_history_hint(start + HINT_FOR, &mut ctx));
        assert_eq!(app.flash_text(), Some("saved"));
    });
}

/// The history's top line once a frame has drawn it.
fn drawn_top(app: &mut App) -> usize {
    let (w, h) = app.view.term_size;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let view = app.view.project().scroll_pager.as_ref();
    view.expect("the history is open").scroll
}

/// `Shift-PgUp` shows what `^a v` and then `PgUp` show: the footer's row isn't
/// text, so a page counted with it would skip a line of the history.
#[test]
fn shift_page_up_shows_what_the_history_and_a_page_up_show() {
    with_history(|app| {
        app.view.term_size = (100, 40);
        app.state.active_project_mut().pane.pane_height_pct = 50;
        app.open_pane_scroll_pager();
        mount(app);
        let end = drawn_top(app);
        let _ = app.handle_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        let by_two_keys = drawn_top(app);
        assert!(by_two_keys < end, "premise: a page up moves");
        app.close_pane_scroll_pager();
        app.state.active_project_mut().focus = state::Focus::Pane;

        let _ = app.handle_key(shift(KeyCode::PageUp)).unwrap();
        mount(app);
        assert_eq!(drawn_top(app), by_two_keys, "the end is at {end}");
    });
}

/// In a pane with no history the key opens nothing, so it isn't counted
/// toward the hint's fade, however long it is held.
#[test]
fn a_key_that_opens_no_history_isnt_counted() {
    use crate::app::pane_history_key::LEARNED_AS;
    with_program("/bin/sh -c 'printf ready; exec tail -f /dev/null'", |app| {
        for _ in 0..3 {
            let fx = app.handle_key(shift(KeyCode::PageUp)).unwrap();
            assert!(!sends(&fx, shift(KeyCode::PageUp)), "{fx:?}");
            mount(app);
        }
        assert!(app.view.project().scroll_pager.is_none(), "no history");
        assert_eq!(app.state.learned.count(LEARNED_AS), 0);
    });
}

/// Wait until the pane shows `needle`.
fn until_shown(app: &mut App, needle: &str) {
    crate::patience::until(
        "the pane to show what its program prints",
        std::time::Duration::from_millis(10),
        || {
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.active_mut().drain_output();
            let lines = tabs.active().visible_lines();
            lines.iter().any(|l| l.contains(needle))
        },
    );
}

/// A program that ended with kitty keyboard flags on leaves them to its shell,
/// which asked for no keys: `Shift-PgUp` opens the history there, as every
/// other key goes to that shell the legacy way.
#[test]
fn flags_an_ended_program_left_on_dont_keep_the_key() {
    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("job.sh");
    // `set -m` gives the job a process group of its own, as a user's shell does.
    let job = "set -m\n/bin/sh -c 'printf \"\\033[>1uready\"; read x'\n\
               printf ended\nexec tail -f /dev/null\n";
    std::fs::write(&script, job).unwrap();
    with_program(&format!("/bin/sh {}", script.display()), |app| {
        let key = shift(KeyCode::PageUp);
        let fx = app.handle_key(key).unwrap();
        assert!(sends(&fx, key), "the program that asked has it: {fx:?}");

        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.active_mut().send_bytes(b"\n").unwrap();
        until_shown(app, "ended");
        let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
        assert_ne!(tabs.active().kitty_keyboard_flags(), 0, "premise: left on");
        let fx = app.handle_key(key).unwrap();
        assert!(!sends(&fx, key), "the shell never asked: {fx:?}");
    });
}

/// A tab just taken back from its jar has yet to read what its program asked
/// for, so the key goes to the program, as it did before the tab was away.
#[test]
fn a_tab_being_taken_back_leaves_the_key_to_its_program() {
    use crate::pane::engine::Engine as _;
    with_history(|app| {
        let (jar, mut host) = crate::pane::jar::fake::host_in_fake_jar_at(std::process::id(), 8);
        host.had_an_earlier_spyc();
        assert!(!host.replay_ended(), "premise: nothing of it is read yet");
        let engine = crate::pane::PaneEngine::new(24, 80, 100);
        let pane = crate::pane::Pane::adopt(host, engine, std::sync::Arc::new(|| {}));
        let info = crate::pane::tabs::TabInfo::new("sh", app.state.cur().listing.dir.clone());
        let entry = crate::pane::tabs::TabEntry::new(pane, info);
        app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(entry));
        let key = shift(KeyCode::PageUp);
        let fx = app.handle_key(key).unwrap();
        assert!(sends(&fx, key), "{fx:?}");
        jar.vanish();
    });
}

/// The hint takes no other message's place, and waits for its turn: while a
/// message shows, while a prompt has the keys and until the pane's program has
/// printed something, since until then it hasn't said if it takes the key.
#[test]
fn the_hint_waits_for_its_turn() {
    use crate::app::pane_history_key::HINT;
    with_history(|app| {
        let mut ctx = RunCtx::for_test();
        let now = app.view.started_at;
        app.state.flash_info("copied 3 files");
        assert!(!app.settle_pane_history_hint(now, &mut ctx));
        assert_eq!(app.flash_text(), Some("copied 3 files"));
        app.state.flash = None;

        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        let printed = tabs.active_info_mut().last_output_at.take();
        assert!(!app.settle_pane_history_hint(now, &mut ctx));
        assert_eq!(app.flash_text(), None, "nothing printed yet");
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.active_info_mut().last_output_at = printed;

        app.state.active_project_mut().pane.pane_snapshot.is_closed = true;
        assert!(!app.settle_pane_history_hint(now, &mut ctx));
        assert_eq!(app.flash_text(), None, "an ended tab has no use for it");
        app.state.active_project_mut().pane.pane_snapshot.is_closed = false;

        assert!(app.settle_pane_history_hint(now, &mut ctx));
        assert_eq!(app.flash_text(), Some(HINT), "then it is given");
    });
}
