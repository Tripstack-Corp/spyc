//! Lines held from a program that would run them (#2635, `app::held_lines`):
//! the tab's own line says so from the first moment, nothing typed at the
//! program answers for them or is lost behind them, and the chords, the mouse
//! and whatever leaves the tab say what they do with them.

use super::jar_paste::{Slow, deliver, paste};
use super::jar_start::{built_jar, eventually, jar_app, land, lapse, script, shows, tabs};
use super::*;
use std::time::Duration;

/// A test's program is ended before the test is: a pane's jar outlives it.
const END: Duration = Duration::from_millis(500);

fn end(app: &mut App) {
    for entry in tabs(app).tabs_mut() {
        entry.pane.shutdown_reporting(END, || {});
    }
}

/// The pane's divider, which names its tabs, as a frame `width` wide draws it.
pub(super) fn tab_line(app: &mut App, width: u16) -> String {
    let area = ratatui::layout::Rect::new(0, 0, width, 30);
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 30)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let y = app.frame_layout(area).divider.expect("a pane is open").y;
    let buf = terminal.backend().buffer();
    (0..width).map(|x| buf[(x, y)].symbol()).collect()
}

/// Press `code` with the pane in focus, and do what it asks.
fn press(app: &mut App, code: KeyCode) {
    let effects = app
        .handle_key(KeyEvent::new(code, KeyModifiers::NONE))
        .unwrap();
    let typed = |e: &Effect| matches!(e, Effect::SendToPane { .. });
    deliver(app, effects.into_iter().filter(typed).collect());
}

fn type_keys(app: &mut App, text: &str) {
    for c in text.chars() {
        let code = if c == '\r' {
            KeyCode::Enter
        } else {
            KeyCode::Char(c)
        };
        press(app, code);
    }
}

pub(super) fn ctrl_a(app: &mut App, code: KeyCode) {
    app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
        .unwrap();
    press(app, code);
}

pub(super) fn flash(app: &App) -> String {
    app.flash_text().unwrap_or_default().to_string()
}

/// From the first moment, the shell still in its startup file: how many lines
/// wait, for which program, what lets them in and the two chords, at any width
/// a terminal has; and what is typed behind them is counted.
#[test]
fn the_tabs_line_says_at_once_that_lines_wait_and_for_what() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("bash", "ready");
        // As a user's own, not the test script's path.
        tabs(&mut app).active_info_mut().label = "bash".to_string().into();
        let before = tab_line(&mut app, 160);
        paste(&mut app, "one\ntwo\n");
        let [wide, usual, narrow] = [160, 80, 50].map(|width| tab_line(&mut app, width));
        type_keys(&mut app, "ls\r");
        paste(&mut app, "three\n");
        let more = tab_line(&mut app, 160);
        end(&mut app);
        assert!(!before.contains("held"), "{before:?}");
        for line in [&wide, &usual, &narrow] {
            for part in ["2 lines", "held", "^a >", "^a Del"] {
                assert!(line.contains(part), "no {part:?} in {line:?}");
            }
        }
        for line in [&wide, &usual] {
            assert!(line.contains("asks for paste marks"), "{line:?}");
        }
        assert!(wide.contains("bash would run"), "{wide:?}");
        assert!(more.contains("3 lines and 3 keys"), "{more:?}");
    });
}

/// Nothing typed at the shell is an answer: not a `y`, an `n` or an Enter.
/// Pasted again or typed, it all goes behind the lines, in order, once the
/// shell asks for marks.
#[test]
fn nothing_typed_or_pasted_at_the_shell_answers_or_is_lost() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("zsh", "\\033[?2004hready");
        paste(&mut app, "one\ntwo\n");
        type_keys(&mut app, "yarn\rno\r");
        paste(&mut app, "three\nfour\n");
        type_keys(&mut app, "k");
        slow.goes_on();
        let got = slow.got_up_to(&mut app, 'k');
        let after = tab_line(&mut app, 160);
        end(&mut app);
        assert_eq!(
            got,
            "\x1b[200~one\ntwo\n\x1b[201~yarn\rno\r\x1b[200~three\nfour\n\x1b[201~k"
        );
        assert!(!after.contains("held"), "{after:?}");
    });
}

/// `^a >` sends the lines as they are with what came behind them, and that
/// program's later pastes go straight in.
#[test]
fn the_send_chord_sends_the_lines_and_lets_later_pastes_in() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("sh", "ready");
        slow.goes_on();
        shows(&mut app, "ready");
        paste(&mut app, "one\ntwo\n");
        type_keys(&mut app, "k");
        ctrl_a(&mut app, KeyCode::Char('>'));
        let said = flash(&app);
        assert!(said.contains("sent 2 lines and 1 key"), "{said:?}");
        slow.got_up_to(&mut app, 'k');
        paste(&mut app, "three\nfour\n");
        let line = tab_line(&mut app, 160);
        type_keys(&mut app, "m");
        let got = slow.got_up_to(&mut app, 'm');
        end(&mut app);
        assert!(!line.contains("held"), "held again: {line:?}");
        assert_eq!(got, "one\ntwo\nkthree\nfour\nm");
    });
}

/// That the user let a program's pastes in goes with its tab when it is taken
/// back, and not to the program a restart starts.
#[test]
fn a_program_let_in_stays_so_over_a_take_back_and_not_a_restart() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("sh", "ready");
        slow.goes_on();
        shows(&mut app, "ready");
        paste(&mut app, "one\ntwo\n");
        ctrl_a(&mut app, KeyCode::Char('>'));
        lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        paste(&mut app, "three\nfour\n");
        type_keys(&mut app, "k");
        land(&mut app);
        let got = slow.got_up_to(&mut app, 'k');
        std::fs::remove_file(slow.dir.path().join("go")).unwrap();
        app.restart_active_tab_now();
        land(&mut app);
        shows(&mut app, "starting up");
        paste(&mut app, "five\nsix\n");
        let held = app.active_lines_held();
        end(&mut app);
        assert_eq!(got, "one\ntwo\nthree\nfour\nk");
        assert!(held.is_some(), "the new program's lines weren't held");
    });
}

/// `^a Del`, as either key of that name comes, drops the lines and what came
/// behind them, and says so; the next paste is held again. With nothing held
/// both chords say that, and allow nothing.
#[test]
fn the_drop_chord_drops_the_lines_and_what_came_behind_them() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("sh", "ready");
        slow.goes_on();
        shows(&mut app, "ready");
        app.set_pane_focus(true);
        for code in [KeyCode::Char('>'), KeyCode::Delete] {
            ctrl_a(&mut app, code);
            let said = flash(&app);
            assert!(said.contains("no lines are held"), "{code:?}: {said:?}");
        }
        for code in [KeyCode::Delete, KeyCode::Backspace] {
            paste(&mut app, "one\ntwo\n");
            type_keys(&mut app, "k");
            let held = tab_line(&mut app, 160);
            assert!(held.contains("2 lines and 1 key"), "{code:?}: {held:?}");
            ctrl_a(&mut app, code);
            let said = flash(&app);
            assert!(said.contains("discarded 2 lines and 1 key"), "{said:?}");
        }
        type_keys(&mut app, "z");
        let got = slow.got_up_to(&mut app, 'z');
        end(&mut app);
        assert_eq!(got, "z");
    });
}

/// Press the left button on `chord` where the tab's line shows it; what spyc
/// then says.
fn click_on(app: &mut App, chord: &str) -> String {
    let line = tab_line(app, 120);
    let at = line.find(chord).unwrap_or_else(|| panic!("{line:?}"));
    let area = ratatui::layout::Rect::new(0, 0, 120, 30);
    let effects = app.handle_mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: u16::try_from(line[..at].chars().count()).unwrap() + 1,
        row: app.frame_layout(area).divider.unwrap().y,
        modifiers: KeyModifiers::NONE,
    });
    let typed = |e: &Effect| matches!(e, Effect::SendToPane { .. });
    deliver(app, effects.into_iter().filter(typed).collect());
    flash(app)
}

/// A press on either chord in the line does what the chord does.
#[test]
fn the_mouse_presses_the_chords_in_the_line() {
    let _lock = crate::mouse_test_lock();
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("sh", "ready");
        slow.goes_on();
        shows(&mut app, "ready");
        app.view.term_size = (120, 30);
        crate::set_mouse_capture_for_test(true);
        paste(&mut app, "one\ntwo\n");
        let dropped = click_on(&mut app, "^a Del");
        paste(&mut app, "three\nfour\n");
        let sent = click_on(&mut app, "^a >");
        crate::set_mouse_capture_for_test(false);
        assert!(dropped.contains("discarded 2 lines"), "{dropped:?}");
        assert!(sent.contains("sent 2 lines"), "{sent:?}");
        type_keys(&mut app, "z");
        let got = slow.got_up_to(&mut app, 'z');
        end(&mut app);
        assert_eq!(got, "three\nfour\nz");
    });
}

/// The question on screen, answered with `n`.
fn refused(app: &mut App) -> String {
    let Mode::Prompting(prompt) = &app.state.mode else {
        return "no question".to_string();
    };
    let asked = prompt.prefix.clone();
    press(app, KeyCode::Char('n'));
    asked
}

/// What leaves the tab works as it does and names what waits: closing it or
/// its project, restarting it, quitting, detaching, moving it and going to another tab. A
/// move to the tasks, which would lose them, is refused.
#[test]
fn whatever_leaves_the_tab_names_the_lines_that_wait() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("sh", "ready");
        assert!(app.open_pane_tab_in("cat", slow.dir.path()));
        land(&mut app);
        app.set_pane_focus(true);
        ctrl_a(&mut app, KeyCode::Char('1'));
        paste(&mut app, "one\ntwo\n");
        let mut said = Vec::new();
        ctrl_a(&mut app, KeyCode::Char('x'));
        said.push(("^a x", refused(&mut app)));
        ctrl_a(&mut app, KeyCode::Char('R'));
        said.push(("^a R", refused(&mut app)));
        app.quit_command();
        said.push((":q", refused(&mut app)));
        let other = slow.dir.path().join("other");
        std::fs::create_dir(&other).unwrap();
        app.add_test_project(&other);
        app.close_project();
        said.push(("Space x", refused(&mut app)));
        said.push(("^d", app.unread_input().unwrap_or_default()));
        let moved = crate::app::detach::unread_tab(tabs(&mut app).tabs());
        said.push((":detach tab", moved.unwrap_or_default()));
        app.state.flash = None;
        app.demote_pane_to_task();
        said.push((":pane-to-task", flash(&app)));
        let tabs_left = tabs(&mut app).len();
        app.state.flash = None;
        ctrl_a(&mut app, KeyCode::Char('2'));
        said.push(("^a 2", flash(&app)));
        ctrl_a(&mut app, KeyCode::Char('1'));
        let line = tab_line(&mut app, 160);
        end(&mut app);
        for (what, said) in said {
            assert!(said.contains("2 lines"), "{what}: {said:?}");
        }
        assert_eq!(tabs_left, 2, "moved to the tasks all the same");
        assert!(line.contains("2 lines"), "kept: {line:?}");
    });
}

/// Tabs that fill their line give way to what waits.
#[test]
fn a_line_full_of_tabs_still_says_that_lines_wait() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("sh", "ready");
        for _ in 0..4 {
            assert!(app.open_pane_tab_in("cat", slow.dir.path()));
            land(&mut app);
        }
        for entry in tabs(&mut app).tabs_mut() {
            entry.info.label = "a tab with quite a long name".to_string().into();
        }
        app.set_pane_focus(true);
        ctrl_a(&mut app, KeyCode::Char('1'));
        paste(&mut app, "one\ntwo\n");
        let line = tab_line(&mut app, 80);
        end(&mut app);
        for part in ["[1]", "[5]", "2 lines held", "^a >", "^a Del"] {
            assert!(line.contains(part), "no {part:?} in {line:?}");
        }
    });
}

/// Where the tabs leave the line no room at all, each paste and key that waits
/// says so in the status line; where the line shows, nothing says it twice.
#[test]
fn lines_that_wait_are_said_where_the_tabs_leave_no_room() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("sh", "ready");
        for _ in 0..4 {
            assert!(app.open_pane_tab_in("cat", slow.dir.path()));
            land(&mut app);
        }
        app.set_pane_focus(true);
        ctrl_a(&mut app, KeyCode::Char('1'));
        app.state.flash = None;
        app.view.term_size = (40, 30);
        let mut said = Vec::new();
        paste(&mut app, "one\ntwo\n");
        said.push(flash(&app));
        type_keys(&mut app, "k");
        said.push(flash(&app));
        let narrow = tab_line(&mut app, 40);
        app.state.flash = None;
        app.view.term_size = (120, 30);
        type_keys(&mut app, "k");
        let twice = flash(&app);
        let wide = tab_line(&mut app, 120);
        end(&mut app);
        assert!(!narrow.contains("held"), "premise: no room: {narrow:?}");
        for (said, held) in said.iter().zip(["2 lines held", "2 lines and 1 key held"]) {
            for part in [held, "^a >", "^a Del"] {
                assert!(said.contains(part), "no {part:?} in {said:?}");
            }
        }
        assert!(wide.contains("2 lines and 2 keys"), "{wide:?}");
        assert_eq!(twice, "", "said twice");
    });
}

/// A shell that asked for marks and turned them off for the program it runs
/// gets that program's paste at once, once its tab is taken back as before.
#[test]
fn a_program_a_shell_runs_gets_its_paste_at_once_after_a_take_back() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let dir = slow.dir.path().to_path_buf();
        let body = format!(
            "stty raw -echo\nmkfifo '{dir}/go'\nprintf '\\033[?2004hprompt'\n\
             : < '{dir}/go'\nprintf '\\033[?2004lrunning'\nexec cat > '{dir}/got'\n",
            dir = dir.display()
        );
        let program = script(&dir, "zsh", &body).display().to_string();
        let mut app = jar_app(&dir, built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&program, &dir));
        land(&mut app);
        shows(&mut app, "prompt");
        app.set_pane_focus(true);
        type_keys(&mut app, "cat\r");
        slow.goes_on();
        shows(&mut app, "running");
        lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        land(&mut app);
        shows(&mut app, "running");
        eventually("the replay read", || {
            app.drain_pane_output();
            tabs(&mut app).active().host.replay_ended()
        });
        paste(&mut app, "three\nfour\n");
        let holds = tabs(&mut app).active().holds_a_paste();
        end(&mut app);
        assert!(!holds, "held from a program the shell runs");
    });
}

/// The same once the program has printed more than its jar keeps, so that no
/// replay shows the shell's asking: the pane the tab had knew.
#[test]
fn a_shells_asking_is_known_after_a_take_back_past_what_the_jar_kept() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let dir = slow.dir.path().to_path_buf();
        let body = format!(
            "stty raw -echo\nmkfifo '{dir}/go'\nprintf '\\033[?2004hprompt'\n\
             : < '{dir}/go'\nprintf '\\033[?2004l'\n\
             head -c 5000000 /dev/zero | tr '\\000' y\n\
             printf '\\r\\nrunning'\nexec cat > /dev/null\n",
            dir = dir.display()
        );
        let program = script(&dir, "zsh", &body).display().to_string();
        let mut app = jar_app(&dir, built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&program, &dir));
        land(&mut app);
        shows(&mut app, "prompt");
        app.set_pane_focus(true);
        type_keys(&mut app, "cat\r");
        slow.goes_on();
        shows(&mut app, "running");
        lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        land(&mut app);
        eventually("the replay read", || {
            app.drain_pane_output();
            tabs(&mut app).active().host.replay_ended()
        });
        paste(&mut app, "three\nfour\n");
        let holds = tabs(&mut app).active().holds_a_paste();
        end(&mut app);
        assert!(!holds, "held from a program the shell runs");
    });
}

/// A shell with a command typed ahead asks for marks at its first prompt and
/// turns them off at once to run it. Lines that wait for the marks go on
/// waiting: sent then, they would be read at the next prompt as typed, and run.
#[test]
fn lines_that_wait_arent_sent_unmarked_as_a_shell_first_asks() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("zsh", "\\033[?2004hprompt\\033[?2004lrunning");
        type_keys(&mut app, "make\r");
        paste(&mut app, "one\ntwo\n");
        slow.goes_on();
        shows(&mut app, "running");
        app.drain_pane_output();
        let held = app.active_lines_held();
        let line = tab_line(&mut app, 160);
        end(&mut app);
        assert!(held.is_some(), "sent with no marks: {:?}", slow.got());
        assert!(line.contains("2 lines"), "{line:?}");
    });
}

/// #2785: `spyc shutdown` loses the lines as `:q` does, so it is told of them in
/// the words `:q` asks in.
#[test]
fn a_shutdown_is_told_of_the_lines_held() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let mut app = slow.open("bash", "ready");
        tabs(&mut app).active_info_mut().label = "bash".to_string().into();
        paste(&mut app, "one\ntwo\n");
        let told = super::file_work::told_unfinished(&mut app);
        let asked = app.what_quitting_ends().unwrap_or_default();
        end(&mut app);
        let what = "bash hasn't read 2 lines held for it, which would be lost";
        assert!(asked.contains(what), "premise: {asked}");
        assert!(told.to_string().contains(what), "it says less: {told}");
    });
}

/// Marks turned on and off again in one write, for a command typed ahead, were
/// asked for: the command, a job of the shell's as a real one makes it, gets
/// its paste at once.
#[test]
fn marks_on_and_off_in_one_write_were_asked_for() {
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let dir = slow.dir.path().to_path_buf();
        let body = "stty raw -echo\nset -m\nprintf '\\033[?2004h\\033[?2004l'\n\
                    /bin/sh -c 'printf ready; exec cat > /dev/null'\n";
        let program = script(&dir, "zsh", body).display().to_string();
        let mut app = jar_app(&dir, built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&program, &dir));
        land(&mut app);
        shows(&mut app, "ready");
        let pane = tabs(&mut app).active();
        let is_a_job = pane.foreground_pgrp() != pane.process_id();
        paste(&mut app, "one\ntwo\n");
        let holds = tabs(&mut app).active().holds_a_paste();
        end(&mut app);
        assert!(is_a_job, "premise: it has a group of its own");
        assert!(!holds, "held from what a shell that asked runs");
    });
}

/// The same with the command seen in front before spyc has read the asking: the
/// jar says who is in front at spyc's next word, and reads the output after it.
#[test]
fn marks_asked_for_before_a_command_already_seen_in_front_were_the_shells() {
    use crate::fork_lock::Fork as _;
    let slow = Slow::new();
    crate::state::with_state_root(slow.dir.path(), || {
        let dir = slow.dir.path().to_path_buf();
        let (point, go) = (dir.join("output-logged"), dir.join("go"));
        let made = std::process::Command::new("mkfifo")
            .args([&point, &go])
            .fork_status()
            .unwrap();
        assert!(made.success());
        // It stops after each read of the program's output while `point` is there.
        let held_jar = format!(
            "SPYC_JAR_PAUSE=output-logged SPYC_JAR_PAUSE_DIR='{}' exec '{}' \"$@\"\n",
            dir.display(),
            built_jar().display()
        );
        let jar = script(&dir, "held-jar", &held_jar);
        let body = format!(
            "stty raw -echo\nset -m\nprintf starting\n: < '{}'\n\
             printf '\\033[?2004h\\033[?2004l'\n\
             /bin/sh -c 'printf ready; exec cat > /dev/null'\n",
            go.display()
        );
        let program = script(&dir, "zsh", &body).display().to_string();
        let mut app = jar_app(&dir, jar, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&program, &dir));
        land(&mut app);
        shows(&mut app, "starting");
        app.set_pane_focus(true);
        type_keys(&mut app, "cat\r");
        let mut held = None;
        eventually("the jar held between two reads", || {
            held = spyc_jar::pause::Gate::open_now(&point).ok();
            held.is_some()
        });
        slow.goes_on();
        eventually("the command in front", || {
            let pane = tabs(&mut app).active();
            (pane.foreground_pgrp()).is_some_and(|front| Some(front) != pane.process_id())
        });
        app.drain_pane_output();
        std::fs::remove_file(&point).unwrap();
        drop(held);
        shows(&mut app, "ready");
        paste(&mut app, "one\ntwo\n");
        let holds = tabs(&mut app).active().holds_a_paste();
        end(&mut app);
        assert!(!holds, "held from what a shell that asked runs");
    });
}
