//! What is typed far ahead of a slow jar, or pasted by a terminal that marks
//! no paste, goes in whole; past the most that waits it stops at one place
//! (#2645). The jar's slowness is a `SIGSTOP`, never timing. And a paste at a
//! question that one key answers (#2796).

use super::jar_paste::{deliver, paste};
use super::jar_start::{
    built_jar, end, eventually, jar_app, land, script, short_dir, shows, tabs, type_into,
};
use super::*;
use crate::pane::jar::place::HOLD;
use crate::pane::pty_host::MAX_INPUT_BYTES;
use rustix::process::{Pid, Signal, kill_process};
use std::path::{Path, PathBuf};

/// A tab whose program asks for marks and copies what it reads to the file
/// named, and its jar's process.
fn copying_tab(app: &mut App, dir: &Path) -> (PathBuf, Pid) {
    let got = dir.join("got");
    let body = format!(
        "stty raw -echo; printf '\\033[?2004hready' || exit 1; exec cat > '{}'\n",
        got.display()
    );
    let program = script(dir, "copies", &body).display().to_string();
    assert!(app.open_pane_tab_in(&program, dir));
    land(app);
    shows(app, "ready");
    app.set_pane_focus(true);
    let jar = tabs(app).active().host.jar_facts().process.unwrap().pid;
    (got, Pid::from_raw(i32::try_from(jar).unwrap()).unwrap())
}

/// Type `code` at the tab, as the loop has it.
fn key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    let effects = app.handle_key(KeyEvent::new(code, mods)).unwrap();
    let typed = |e: &Effect| matches!(e, Effect::SendToPane { .. });
    deliver(app, effects.into_iter().filter(typed).collect());
}

fn types(app: &mut App, text: &str) {
    for c in text.chars() {
        let code = if c == '\r' {
            KeyCode::Enter
        } else {
            KeyCode::Char(c)
        };
        key(app, code, KeyModifiers::NONE);
    }
}

/// What a frame shows, row by row.
fn drawn(app: &mut App) -> String {
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    let row = |y| (0..100).map(|x| buf[(x, y)].symbol()).collect::<String>();
    (0..30).map(row).collect::<Vec<_>>().join("\n")
}

/// Wait until the program has read `last` at the end; the last `most` bytes read.
fn read_to(app: &mut App, got: &Path, last: &str, most: usize) -> String {
    let mut read = Vec::new();
    eventually("the program to read all it was typed", || {
        app.drain_pane_output();
        read = std::fs::read(got).unwrap_or_default();
        read.ends_with(last.as_bytes())
    });
    String::from_utf8_lossy(&read[read.len().saturating_sub(most)..]).into_owned()
}

/// Lines `from..to`, each unlike the others, ended as Enter ends them.
fn lines(from: usize, to: usize) -> String {
    let all: Vec<String> = (from..to).map(|n| format!("line {n:04}\r")).collect();
    all.concat()
}

/// Four thousand keys typed while the jar answers nothing, a marked paste and a
/// mouse report among them: all reach the program, once and in order, the paste
/// in its marks.
#[test]
fn keys_typed_far_ahead_of_a_slow_jar_all_go_in_order() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), HOLD);
        let (got, jar) = copying_tab(&mut app, dir.path());
        kill_process(jar, Signal::STOP).unwrap();
        types(&mut app, &lines(0, 200));
        paste(&mut app, "one\ntwo");
        let click = b"\x1b[<0;3;4M";
        tabs(&mut app).active_mut().send_bytes(click).ok();
        types(&mut app, &lines(200, 400));
        let said = app.flash_text().unwrap_or_default().to_string();
        kill_process(jar, Signal::CONT).unwrap();
        types(&mut app, "last.");
        let read = read_to(&mut app, &got, "last.", usize::MAX);
        end(&mut app);
        assert_eq!(said, "", "nothing was refused");
        let all = format!(
            "{}\x1b[200~one\ntwo\x1b[201~\x1b[<0;3;4M{}last.",
            lines(0, 200),
            lines(200, 400)
        );
        assert!(read == all, "{} bytes read of {}", read.len(), all.len());
    });
}

/// Past the most that waits, typing stops at one place and says so: what comes
/// after isn't kept, not even once there is room, till `^c` starts afresh.
#[test]
fn past_the_bound_typing_stops_at_one_place_till_an_interrupt() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), HOLD);
        let (got, jar) = copying_tab(&mut app, dir.path());
        kill_process(jar, Signal::STOP).unwrap();
        type_into(&mut app, &vec![b'x'; MAX_INPUT_BYTES - 5]);
        types(&mut app, "0123456789");
        let said = app.flash_text().unwrap_or_default().to_string();
        kill_process(jar, Signal::CONT).unwrap();
        eventually("there is room again", || {
            app.drain_pane_output();
            !tabs(&mut app).active().host.input_writing()
        });
        types(&mut app, "after");
        let still = app.flash_text().unwrap_or_default().to_string();
        key(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
        types(&mut app, "anew.");
        let read = read_to(&mut app, &got, "anew.", 12);
        end(&mut app);
        for said in [&said, &still] {
            assert!(said.contains("8.0 MiB") && said.contains("^c"), "{said:?}");
        }
        assert_eq!(read, "x01234\u{3}anew.");
    });
}

/// `^d` asks about keys that wait in spyc's own queue, few of which the jar has
/// been sent.
#[test]
fn a_detach_asks_about_keys_that_wait_in_spycs_own_queue() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), HOLD);
        app.state.session_name = Some("ANISE".into());
        let (got, jar) = copying_tab(&mut app, dir.path());
        types(&mut app, "k");
        read_to(&mut app, &got, "k", 1);
        kill_process(jar, Signal::STOP).unwrap();
        // More than a terminal holds, on Linux too.
        types(&mut app, &"k".repeat(9000));
        app.detach();
        let asked = match &app.state.mode {
            Mode::Prompting(p) => p.prefix.clone(),
            Mode::Normal => app.flash_text().unwrap_or_default().to_string(),
        };
        let went = app.runtime.handover_state.asked;
        kill_process(jar, Signal::CONT).unwrap();
        app.state.mode = Mode::Normal;
        types(&mut app, ".");
        read_to(&mut app, &got, ".", 1);
        eventually("nothing is left to ask about", || {
            app.unread_input().is_none()
        });
        end(&mut app);
        assert!(asked.contains("hasn't read all its input"), "{asked:?}");
        assert!(!went, "it left");
    });
}

/// What waits in spyc's own queue is unread by itself: the jar was given less than a
/// terminal holds, and the terminal is empty.
#[test]
fn keys_that_wait_in_spycs_own_queue_alone_are_unread() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), HOLD);
        let (got, jar) = copying_tab(&mut app, dir.path());
        kill_process(jar, Signal::STOP).unwrap();
        // An Enter goes by itself, and what follows it waits for the jar's answer.
        types(&mut app, "\r");
        let few = tabs(&mut app).active().host.input_queued_past_terminal();
        types(&mut app, &format!("\r{}", "k".repeat(9000)));
        let outran = tabs(&mut app).active().host.input_outran_terminal();
        let asks = app.unread_input();
        kill_process(jar, Signal::CONT).unwrap();
        types(&mut app, ".");
        let read = read_to(&mut app, &got, ".", usize::MAX);
        end(&mut app);
        assert!(!few, "one key is few");
        assert!(!outran, "premise: the jar was given little");
        assert!(asks.is_some(), "`^d` would leave them behind");
        assert_eq!(read.len(), 9003);
    });
}

/// A paste at a question that one key answers is no answer: the question stays
/// and says that the paste was dropped.
#[test]
fn a_paste_at_a_one_key_question_is_said_to_be_dropped() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = App::test_app_in_jars(dir.path().to_path_buf(), &dir);
        assert!(app.open_landed_tab_in("cat", dir.path()));
        app.set_pane_focus(true);
        key(&mut app, KeyCode::Char('a'), KeyModifiers::CONTROL);
        key(&mut app, KeyCode::Char('x'), KeyModifiers::NONE);
        assert!(
            matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::ClosePane)),
            "premise: it asks"
        );
        assert!(app.handle_paste("yes".into()).is_empty());
        let shown = drawn(&mut app);
        assert!(shown.contains("paste dropped"), "{shown}");
        assert!(matches!(&app.state.mode, Mode::Prompting(p) if p.buffer.is_empty()));
    });
}

/// A key still held from before the question answers it no more than a paste does; the
/// key pressed again does.
#[test]
fn a_held_keys_repeat_answers_no_one_key_question() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = App::test_app_in_jars(dir.path().to_path_buf(), &dir);
        assert!(app.open_landed_tab_in("cat", dir.path()));
        app.set_pane_focus(true);
        key(&mut app, KeyCode::Char('a'), KeyModifiers::CONTROL);
        key(&mut app, KeyCode::Char('x'), KeyModifiers::NONE);
        drawn(&mut app);
        let asks = |app: &App| matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::ClosePane));
        assert!(asks(&app), "premise: it asks");
        let n = |kind| KeyEvent::new_with_kind(KeyCode::Char('n'), KeyModifiers::NONE, kind);
        app.handle_key(n(crossterm::event::KeyEventKind::Repeat))
            .unwrap();
        assert!(asks(&app), "a held key answered");
        app.handle_key(n(crossterm::event::KeyEventKind::Press))
            .unwrap();
        assert!(!asks(&app), "premise: a press answers");
        end(&mut app);
    });
}

/// A letter typed right behind the chord that moved to the pane is the
/// program's, though it is the chord's own (#2796).
#[test]
fn a_letter_typed_right_behind_its_chord_reaches_the_pane() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = App::test_app_in_jars(dir.path().to_path_buf(), &dir);
        assert!(app.open_landed_tab_in("cat", dir.path()));
        app.set_pane_focus(false);
        key(&mut app, KeyCode::Char('a'), KeyModifiers::CONTROL);
        types(&mut app, "j");
        assert!(app.state.pane_focused(), "premise: the chord");
        types(&mut app, "jk");
        shows(&mut app, "jk");
        end(&mut app);
        assert_eq!(app.state.active_project().pane.pane_prompt_buf, "jk");
    });
}
