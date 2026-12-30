//! What is typed ahead of a program that reads its terminal by the line, as a
//! shell does until it is at its prompt; and what goes first, or nowhere.

use super::super::held_lines::{flash, tab_line};
use super::super::jar_start::{lapse, shows};
use super::*;
use crate::pane::tabs::PendingResumeSend;
use crate::test_programs::held_until;
use std::time::Duration;

/// A program called `name` that reads by the line till `dir/a.go` is there, as
/// a shell in its startup files does; then its terminal is raw, it prints
/// `says`, a `printf` format, and copies what it reads into `dir/a`.
fn by_the_line(dir: &Path, name: &str, says: &str) -> String {
    let at = dir.join("a");
    let body = format!(
        ": > '{at}.up'; {}; stty raw -echo; printf '{says}'; exec cat > '{at}'\n",
        held_until(&dir.join("a.go")),
        at = at.display(),
    );
    script(dir, name, &body).display().to_string()
}

/// Paste a short line and wait until it has gone: from then on the tab holds
/// nothing for its jar's replay, and what holds a paste is its length alone.
fn short_one_goes(app: &mut App) {
    paste(app, "short");
    eventually("a short paste to go", || {
        pass(app);
        !tabs(app).active().holds_input()
    });
}

fn is_up(dir: &Path) {
    eventually("the program to run", || dir.join("a.up").exists());
}

/// When the loop next looks at what tabs hold.
fn wakes(app: &mut App) -> Option<std::time::Instant> {
    let mut ctx = RunCtx::for_test();
    app.handle_restore_resumes(ctx.last_context_write, &mut ctx);
    ctx.scheduler.next()
}

/// A line longer than a terminal takes by the line, and its Enter, wait until
/// the shell has its terminal raw, whether typed as the tab starts or later.
/// Sent sooner, the terminal would cut the line and lose the Enter.
#[test]
fn a_long_line_waits_for_a_shell_that_reads_by_the_line() {
    let long = "x".repeat(5000);
    for (name, says) in [("zsh", "\\033[?2004h"), ("bash", "ready$ ")] {
        for ahead in [true, false] {
            let dir = short_dir();
            crate::state::with_state_root(dir.path(), || {
                let mut app = gated(dir.path());
                let program = by_the_line(dir.path(), name, says);
                assert!(app.open_pane_tab_in(&program, dir.path()));
                if !ahead {
                    open_gate(dir.path());
                    all_land(&mut app);
                    is_up(dir.path());
                }
                paste(&mut app, &long);
                press(&mut app, (KeyCode::Enter, KeyModifiers::empty()));
                open_gate(dir.path());
                all_land(&mut app);
                is_up(dir.path());
                // Past the wait of what was typed ahead.
                for _ in 0..60 {
                    pass(&mut app);
                    std::thread::sleep(Duration::from_millis(20));
                }
                let (holds, next) = (tabs(&mut app).active().holds_input(), wakes(&mut app));
                go(dir.path(), "a");
                let read = read_to(&mut app, dir.path(), "a", b"\r");
                end(&mut app);
                assert!(holds, "{name}, ahead {ahead}: sent by the line");
                assert_eq!(next, None, "{name}, ahead {ahead}: the loop wakes");
                // A shell has its terminal raw a moment before it asks for marks: a
                // single line may go in between, whole all the same.
                let bare = read.replace("\x1b[200~", "").replace("\x1b[201~", "");
                let whole = bare == format!("{long}\r");
                assert!(whole, "{name}, ahead {ahead}: {} read", read.len());
            });
        }
    }
}

/// More keys than a terminal takes by the line, typed into a starting tab, wait
/// past a plain key's wait while its program, no shell, has yet to set its
/// terminal: sent sooner, the terminal would drop all past its limit.
#[test]
fn more_keys_than_a_line_takes_wait_for_a_program_slow_to_start() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        let program = by_the_line(dir.path(), "reader", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        let typed = "0123456789".repeat(500) + ".";
        types(&mut app, &typed);
        open_gate(dir.path());
        all_land(&mut app);
        is_up(dir.path());
        // A plain key typed into a tab that lands later goes: that wait is over.
        assert!(app.open_pane_tab_in("cat", dir.path()));
        types(&mut app, "x");
        eventually("a plain key's wait to end", || {
            pass(&mut app);
            let later = &tabs(&mut app).tabs()[1].pane;
            !later.starting() && !later.holds_input()
        });
        let held = tabs(&mut app).tabs()[0].pane.held_bytes();
        go(dir.path(), "a");
        if held == typed.len() {
            read_to(&mut app, dir.path(), "a", b".");
        }
        let read = std::fs::read_to_string(dir.path().join("a")).unwrap_or_default();
        end_all(&mut app);
        assert_eq!(held, typed.len(), "sent by the line");
        assert!(read == typed, "{} of {} read", read.len(), typed.len());
    });
}

/// A shell that always reads by the line (`dash`) gets a long line by the
/// chord: the tab's line says what waits and why.
#[test]
fn a_long_line_a_shell_may_never_take_is_said() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        let program = by_the_line(dir.path(), "dash", "never");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        open_gate(dir.path());
        all_land(&mut app);
        is_up(dir.path());
        short_one_goes(&mut app);
        paste(&mut app, &"x".repeat(5000));
        let said = tab_line(&mut app, 200);
        app.send_held_lines();
        let holds = tabs(&mut app).active().holds_input();
        end(&mut app);
        assert!(
            said.contains("would cut it") && said.contains("^a >"),
            "{said}"
        );
        assert!(!holds, "the chord sent it");
    });
}

/// Keys that a pager read stand on no line of the shell's: a short paste behind
/// them is no long one (#2779).
#[test]
fn keys_typed_in_a_pager_count_on_no_line_of_the_shell() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        // The pager is a job with the terminal, raw, as a shell's jobs are.
        let body = "set -m; stty -echo; printf ready; read x; \
             sh -c 'stty -icanon; printf pager; dd bs=1 count=5000 >/dev/null 2>&1; stty icanon'; \
             printf back; read y; printf \"<$y>\"; exec tail -f /dev/null\n";
        let program = script(dir.path(), "dash", body).display().to_string();
        assert!(app.open_pane_tab_in(&program, dir.path()));
        open_gate(dir.path());
        all_land(&mut app);
        shows(&mut app, "ready");
        let shell = tabs(&mut app).active().foreground_pgrp();
        press(&mut app, (KeyCode::Enter, KeyModifiers::empty()));
        shows(&mut app, "pager");
        eventually("the pager is in front", || {
            pass(&mut app);
            let front = tabs(&mut app).active().foreground_pgrp();
            front.is_some() && front != shell
        });
        for part in 0..50 {
            types(&mut app, &"j".repeat(100));
            eventually("the keys to go", || {
                pass(&mut app);
                !tabs(&mut app).active().host.input_writing()
            });
            assert!(!tabs(&mut app).active().holds_input(), "premise: {part}");
        }
        shows(&mut app, "back");
        eventually("the shell is in front", || {
            pass(&mut app);
            tabs(&mut app).active().foreground_pgrp() == shell
        });
        paste(&mut app, "eleven byte");
        let holds = tabs(&mut app).active().holds_input();
        press(&mut app, (KeyCode::Enter, KeyModifiers::empty()));
        let said = tab_line(&mut app, 200);
        if !holds {
            shows(&mut app, "<eleven byte>");
        }
        end(&mut app);
        assert!(!holds, "held as a long line: {said}");
    });
}

/// A program that is no shell gets a long line at once, as in any terminal;
/// that its terminal cuts it is said.
#[test]
fn a_long_line_that_a_terminal_cuts_is_said() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        let program = by_the_line(dir.path(), "reader", "never");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        open_gate(dir.path());
        all_land(&mut app);
        is_up(dir.path());
        short_one_goes(&mut app);
        let short = flash(&app);
        paste(&mut app, &"x".repeat(5000));
        pass(&mut app);
        let long = flash(&app);
        end(&mut app);
        assert!(!short.contains("cut"), "{short}");
        assert!(long.contains("cut"), "{long:?}");
    });
}

/// What goes to a tab that only holds it isn't said to have been sent.
#[test]
fn what_a_starting_tab_holds_isnt_said_to_be_sent() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        assert!(app.open_pane_tab_in("cat", dir.path()));
        let sends = |app: &mut App| {
            let input = PaneInput::Bytes(b"a-path ".to_vec());
            let sent = Some("sent 1 path(s) to pane".to_string());
            app.execute_pane_input(PaneTarget::Active, input, sent, None);
            flash(app)
        };
        let held = sends(&mut app);
        open_gate(dir.path());
        all_land(&mut app);
        eventually("what it held to go", || {
            pass(&mut app);
            !tabs(&mut app).active().holds_input()
        });
        let sent = sends(&mut app);
        end(&mut app);
        assert!(held.starts_with("held for the tab's program"), "{held}");
        assert_eq!(sent, "sent 1 path(s) to pane");
    });
}

/// Early lines for a shell that never asks for marks wait for the chord, with
/// nothing that wakes the loop, and what was typed before them goes on.
#[test]
fn early_lines_for_a_shell_wait_for_the_chord_and_wake_nothing() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        go(dir.path(), "a");
        let body =
            asks_once_let_and_copies_to(&dir.path().join("a.go"), "ready", &dir.path().join("a"));
        let program = script(dir.path(), "bash", &body).display().to_string();
        assert!(app.open_pane_tab_in(&program, dir.path()));
        types(&mut app, "k.");
        paste(&mut app, "one\ntwo\n");
        types(&mut app, "!");
        open_gate(dir.path());
        all_land(&mut app);
        let before = read_to(&mut app, dir.path(), "a", b".");
        let (held, next) = (tabs(&mut app).active().lines_held(), wakes(&mut app));
        app.send_held_lines();
        let read = read_to(&mut app, dir.path(), "a", b"!");
        end(&mut app);
        assert_eq!(before, "k.");
        assert_eq!(held.map(|h| (h.lines, h.keys)), Some((2, 1)));
        assert_eq!(
            next, None,
            "the loop wakes for lines that may wait for good"
        );
        assert_eq!(read, "k.one\ntwo\n!");
    });
}

/// A tab running a Claude yet to be typed its `/resume`, with `first` typed
/// ahead; landed.
fn to_resume(dir: &Path, first: &str) -> (App, std::time::Instant) {
    let mut app = gated(dir);
    go(dir, "a");
    let program = reader(dir, "a", "\\033[?2004h");
    assert!(app.open_pane_tab_in(&program, dir));
    let at = RunCtx::for_test().last_context_write;
    tabs(&mut app).tabs_mut()[0].info.pending_resume_send = Some(PendingResumeSend::Text {
        sid: "sid".into(),
        after: at,
    });
    types(&mut app, first);
    open_gate(dir);
    all_land(&mut app);
    is_raw(dir, "a");
    (app, at)
}

/// What the program of [`to_resume`] read, once that has a `.` and the
/// `/resume`.
fn resumed(app: &mut App, dir: &Path, mut at: std::time::Instant) -> String {
    let mut read = String::new();
    eventually("the program to read all it was typed", || {
        at += Duration::from_secs(5);
        app.send_pending_resumes(at);
        pass(app);
        read = std::fs::read_to_string(dir.join("a")).unwrap_or_default();
        read.contains('.') && read.contains("sid\r")
    });
    end(app);
    read
}

/// What is typed as a tab is taken back, its `/resume` still due, goes after
/// that.
#[test]
fn what_is_typed_as_a_tab_is_taken_back_goes_after_its_resume() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (mut app, at) = to_resume(dir.path(), "");
        lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "premise: it is taken back");
        types(&mut app, "typed.");
        all_land(&mut app);
        assert_eq!(resumed(&mut app, dir.path(), at), "/resume sid\rtyped.");
    });
}

/// A `^c` typed at a tab whose `/resume` is still due drops what was typed and
/// goes after that, or it would clear the line.
#[test]
fn an_interrupt_goes_after_a_due_resume() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (mut app, at) = to_resume(dir.path(), "wrong");
        press(&mut app, CTRL_C);
        types(&mut app, "right.");
        assert_eq!(resumed(&mut app, dir.path(), at), "/resume sid\r\x03right.");
    });
}
