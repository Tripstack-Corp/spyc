//! What is typed into a tab that is still starting is held and goes to its
//! program once that is there: in order, once, and to no other. A start that
//! starts nothing drops it and says so. A jar's slowness comes from a gate the
//! test opens, a program's from a file it waits for, never from timing.

mod at_a_shell;
mod checker;
mod checker_probes;
mod slow_to_set;

use super::jar_paste::paste;
use super::jar_start::{built_jar, end, eventually, gated_jar, jar_app, script, short_dir, tabs};
use super::*;
use crate::app::effect::{PaneInput, PaneTarget};
use crate::pane::jar::place::HOLD;
use crate::test_programs::asks_once_let_and_copies_to;
use crossterm::event::KeyEventKind;
use std::path::{Path, PathBuf};

const SHIFT_ENTER: (KeyCode, KeyModifiers) = (KeyCode::Enter, KeyModifiers::SHIFT);
const CTRL_C: (KeyCode, KeyModifiers) = (KeyCode::Char('c'), KeyModifiers::CONTROL);

/// Type `(code, mods)` into the tab in view, as the loop's executor does.
fn press(app: &mut App, (code, mods): (KeyCode, KeyModifiers)) {
    let input = PaneInput::Key(KeyEvent::new(code, mods));
    app.execute_pane_input(PaneTarget::Active, input, None, None);
}

fn types(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, (KeyCode::Char(c), KeyModifiers::empty()));
    }
}

/// A program that reads what it is typed byte for byte into `dir/name`, once
/// `dir/name.go` is there and it has printed `asks`, a `printf` format. Its
/// terminal is raw once `dir/name.raw` is there.
fn reader(dir: &Path, name: &str, asks: &str) -> String {
    let go = dir.join(format!("{name}.go"));
    let body = asks_once_let_and_copies_to(&go, asks, &dir.join(name));
    script(dir, &format!("{name}.sh"), &body)
        .display()
        .to_string()
}

/// [`reader`] as an agent, whose early keys wait until it asks however slow the
/// machine is: any other program's plain keys go after a second.
fn agent_reader(dir: &Path, name: &str, asks: &str) -> String {
    let go = dir.join(format!("{name}.go"));
    let body = asks_once_let_and_copies_to(&go, asks, &dir.join(name));
    script(dir, "claude", &body).display().to_string()
}

fn is_raw(dir: &Path, name: &str) {
    let raw = dir.join(format!("{name}.raw"));
    eventually("the program to set its terminal", || raw.exists());
}

fn go(dir: &Path, name: &str) {
    std::fs::write(dir.join(format!("{name}.go")), "").unwrap();
}

/// Drain and settle as a pass of the loop does.
fn pass(app: &mut App) {
    app.apply_pane_starts();
    app.drain_pane_output();
}

/// Wait until every tab's start has landed.
fn all_land(app: &mut App) {
    eventually("every tab to land", || {
        pass(app);
        tabs(app).tabs().iter().all(|t| !t.pane.starting())
    });
}

/// Wait until `dir/name` holds `last` at its end; all it holds.
fn read_to(app: &mut App, dir: &Path, name: &str, last: &[u8]) -> String {
    let got = dir.join(name);
    let mut read = Vec::new();
    eventually("the program to read all it was typed", || {
        pass(app);
        read = std::fs::read(&got).unwrap_or_default();
        read.ends_with(last)
    });
    String::from_utf8_lossy(&read).into_owned()
}

fn end_all(app: &mut App) {
    for tab in tabs(app).tabs_mut() {
        tab.pane
            .shutdown_reporting(std::time::Duration::from_millis(500), || {});
    }
}

/// An app whose jars start once `dir/go` is there.
fn gated(dir: &Path) -> App {
    jar_app(dir, gated_jar(dir), HOLD)
}

fn open_gate(dir: &Path) {
    std::fs::write(dir.join("go"), "").unwrap();
}

/// What the flash says.
fn said(app: &App) -> &str {
    app.flash_text().unwrap_or_default()
}

/// The ids of the event that says that what a tab held wasn't sent.
fn never_sent_by(app: &mut App) -> String {
    let events = app.state.events.take_pending();
    let event = events.iter().find(|e| e.text.contains("wasn't sent"));
    event.expect("an event says so").ids.clone()
}

/// The screen as drawn, a line a row.
fn drawn(app: &mut App) -> String {
    let (w, h) = (100, 30);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf.cell((x, y)).map_or(" ", |c| c.symbol()))
                .collect::<String>()
                + "\n"
        })
        .collect()
}

/// Two tabs start at once, each typed into, the focus moved between: each
/// program reads what was typed into its own tab, whole, once and in order.
#[test]
fn each_starting_tabs_program_reads_what_was_typed_into_its_tab() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        for name in ["a", "b"] {
            go(dir.path(), name);
            let program = reader(dir.path(), name, "\\033[?2004h");
            assert!(app.open_pane_tab_in(&program, dir.path()));
        }
        tabs(&mut app).switch_to(0);
        types(&mut app, "one ");
        tabs(&mut app).switch_to(1);
        types(&mut app, "two ");
        tabs(&mut app).switch_to(0);
        types(&mut app, "three ");
        tabs(&mut app).switch_to(1);
        open_gate(dir.path());
        all_land(&mut app);
        types(&mut app, "after.");
        let b = read_to(&mut app, dir.path(), "b", b".");
        tabs(&mut app).switch_to(0);
        types(&mut app, "after.");
        let a = read_to(&mut app, dir.path(), "a", b".");
        end_all(&mut app);
        assert_eq!((a.as_str(), b.as_str()), ("one three after.", "two after."));
    });
}

/// What is typed goes to its tab's program though its project is left before
/// the tab has started.
#[test]
fn a_starting_tab_whose_project_is_left_gets_what_was_typed() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        let home = app.state.active;
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let other = app.add_test_project(&elsewhere);
        app.make_active(home);
        go(dir.path(), "a");
        let program = reader(dir.path(), "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        types(&mut app, "typed.");
        app.make_active(other);
        open_gate(dir.path());
        let read = read_to(&mut app, dir.path(), "a", b".");
        app.make_active(home);
        end_all(&mut app);
        assert_eq!(read, "typed.");
    });
}

/// An arrow and Shift+Enter typed before an agent runs wait for it to say
/// how it wants its keys: it turns the kitty keyboard flags on well after its
/// tab has landed, and gets Shift+Enter as `CSI 13;2u`, never as the newline
/// of the legacy encoding.
#[test]
fn keys_typed_early_are_encoded_as_the_program_asks_once_it_runs() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        let program = agent_reader(dir.path(), "a", "\\033[?2004h\\033[>1u");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        press(&mut app, (KeyCode::Up, KeyModifiers::empty()));
        press(&mut app, SHIFT_ENTER);
        types(&mut app, ".");
        open_gate(dir.path());
        all_land(&mut app);
        go(dir.path(), "a");
        let read = read_to(&mut app, dir.path(), "a", b".");
        end(&mut app);
        assert_eq!(read, "\x1b[A\x1b[13;2u.");
    });
}

/// A paste goes whole and marked, in its place among the keys, to a program
/// that asks for marks only after its tab has landed.
#[test]
fn a_paste_into_a_starting_tab_keeps_its_place_and_its_marks() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        let program = reader(dir.path(), "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        types(&mut app, "k");
        paste(&mut app, "one\ntwo\n");
        types(&mut app, ".");
        open_gate(dir.path());
        all_land(&mut app);
        go(dir.path(), "a");
        let read = read_to(&mut app, dir.path(), "a", b".");
        end(&mut app);
        assert_eq!(read, "k\x1b[200~one\ntwo\n\x1b[201~.");
    });
}

/// More keys than the program's input queue takes at once all arrive.
#[test]
fn more_keys_than_the_queue_takes_all_arrive() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        go(dir.path(), "a");
        let program = reader(dir.path(), "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        let typed = "0123456789abcdef".repeat(100);
        types(&mut app, &typed);
        types(&mut app, ".");
        open_gate(dir.path());
        // Its tab lands at the next pass: a terminal not yet raw would cut the line.
        is_raw(dir.path(), "a");
        let read = read_to(&mut app, dir.path(), "a", b".");
        end(&mut app);
        assert_eq!(read, typed + ".");
    });
}

/// `^c` in a starting tab drops what was typed before it, as in a terminal's
/// line, and goes on to the program with what is typed after.
#[test]
fn an_interrupt_drops_what_was_held_and_goes_on() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        go(dir.path(), "a");
        let program = reader(dir.path(), "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        types(&mut app, "wrong");
        press(&mut app, CTRL_C);
        types(&mut app, "right.");
        open_gate(dir.path());
        // Its tab lands at the next pass: a terminal not yet raw would take the `^c`.
        is_raw(dir.path(), "a");
        let read = read_to(&mut app, dir.path(), "a", b".");
        end(&mut app);
        assert_eq!(read, "\x03right.");
    });
}

/// A key let go in a starting tab isn't held: its press was spyc's, as the
/// `y` that restarts a tab is, or goes as a press alone.
#[test]
fn a_key_let_go_in_a_starting_tab_is_not_held() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        assert!(app.open_pane_tab_in("cat", dir.path()));
        let let_go = KeyEvent::new_with_kind(
            KeyCode::Char('y'),
            KeyModifiers::empty(),
            KeyEventKind::Release,
        );
        app.execute_pane_input(
            PaneTarget::Active,
            PaneInput::KeyRelease(let_go),
            None,
            None,
        );
        assert!(!tabs(&mut app).active().holds_input(), "the release waits");
        types(&mut app, "y");
        assert!(tabs(&mut app).active().holds_input(), "premise: keys wait");
        open_gate(dir.path());
        all_land(&mut app);
        end(&mut app);
    });
}

/// While keys are held the tab says so, and once they have gone it doesn't.
#[test]
fn a_tab_that_holds_keys_says_so() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        go(dir.path(), "a");
        let program = reader(dir.path(), "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        assert!(!drawn(&mut app).contains("[input held]"), "nothing typed");
        types(&mut app, "x.");
        let held = drawn(&mut app);
        open_gate(dir.path());
        read_to(&mut app, dir.path(), "a", b".");
        let gone = drawn(&mut app);
        end(&mut app);
        assert!(held.contains("[input held]"), "{held}");
        assert!(!gone.contains("[input held]"), "{gone}");
    });
}

/// `^d` and `:upgrade` ask about what a starting tab holds, naming the tab.
#[test]
fn what_a_starting_tab_holds_is_asked_about() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        go(dir.path(), "a");
        let program = reader(dir.path(), "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        assert_eq!(app.unread_input(), None, "premise: nothing was typed");
        types(&mut app, "x.");
        let asks = app.unread_input().unwrap_or_default();
        open_gate(dir.path());
        read_to(&mut app, dir.path(), "a", b".");
        eventually("nothing left to ask about", || {
            pass(&mut app);
            app.unread_input().is_none()
        });
        end(&mut app);
        assert!(asks.contains("hasn't read all its input"), "{asks:?}");
    });
}

/// A `spyc-jar` that ends at once until `dir/answers` is there.
fn failing_jar(dir: &Path) -> PathBuf {
    let body = format!(
        "if [ -e '{}' ]; then exec '{}' \"$@\"; fi\nexit 3\n",
        dir.join("answers").display(),
        built_jar().display()
    );
    script(dir, "failing-jar", &body)
}

/// A start that fails drops what was typed and says how much. `^a R` then
/// starts a program that reads none of it, nor what was typed into the tab
/// that had failed.
#[test]
fn a_failed_start_drops_what_was_typed_and_says_so() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), failing_jar(dir.path()), HOLD);
        go(dir.path(), "a");
        let program = reader(dir.path(), "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        types(&mut app, "early");
        all_land(&mut app);
        let told = said(&app).to_string();
        types(&mut app, "between");
        std::fs::write(dir.path().join("answers"), "").unwrap();
        app.restart_active_tab_now();
        all_land(&mut app);
        types(&mut app, "after.");
        let read = read_to(&mut app, dir.path(), "a", b".");
        end(&mut app);
        assert!(
            told.contains("5 bytes") && told.contains("wasn't sent"),
            "{told}"
        );
        assert_eq!(read, "after.");
    });
}

/// A program that ends before it asked for anything never had what was typed:
/// said, and no longer asked about.
#[test]
fn a_program_that_ends_at_once_drops_what_was_typed_and_says_so() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        assert!(app.open_pane_tab_in("sh -c 'exit 0'", dir.path()));
        // The paste has it wait for longer than the program runs.
        paste(&mut app, "a\nb\nc");
        open_gate(dir.path());
        eventually("what was typed to be said not to have gone", || {
            pass(&mut app);
            said(&app).contains("wasn't sent")
        });
        assert!(said(&app).contains("5 bytes"), "{}", said(&app));
        assert_eq!(app.unread_input(), None);
    });
}

/// A starting tab that is closed, or started again by `^a R`, drops what was
/// typed into it and says how much; the program `^a R` starts reads only what
/// is typed after it.
#[test]
fn a_closed_or_replaced_start_drops_what_was_typed_and_says_so() {
    for restarts in [false, true] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = gated(dir.path());
            assert!(app.open_pane_tab_in("cat", dir.path()));
            types(&mut app, "early");
            if restarts {
                app.restart_active_tab_now();
                assert!(!tabs(&mut app).active().holds_input(), "handed on");
            } else {
                app.drop_active_tab();
            }
            let told = said(&app).to_string();
            open_gate(dir.path());
            eventually("the starts to end", || {
                pass(&mut app);
                app.runtime.pane_starts.awaited() == 0
            });
            assert!(
                told.contains("5 bytes") && told.contains("wasn't sent"),
                "restarts {restarts}: {told}"
            );
            if restarts {
                end(&mut app);
            }
        });
    }
}

/// `^a R` on a live tab: what is typed while the old program is ended goes to
/// the new one, and to it alone.
#[test]
fn what_is_typed_as_a_tab_restarts_goes_to_the_new_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), HOLD);
        go(dir.path(), "a");
        let program = reader(dir.path(), "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        all_land(&mut app);
        types(&mut app, "old.");
        read_to(&mut app, dir.path(), "a", b"old.");
        app.restart_active_tab_now();
        assert!(tabs(&mut app).active().starting(), "premise: it starts");
        types(&mut app, "new!");
        let read = read_to(&mut app, dir.path(), "a", b"!");
        end(&mut app);
        assert_eq!(read, "new!");
    });
}

/// What a landed tab holds wakes the loop at the end of its wait, `cat` never
/// asking for anything; while the tab starts, its landing does.
#[test]
fn what_a_landed_tab_holds_wakes_the_loop() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        assert!(app.open_pane_tab_in("cat", dir.path()));
        types(&mut app, "x");
        let wakes = |app: &mut App| {
            let mut ctx = RunCtx::for_test();
            app.handle_restore_resumes(ctx.last_context_write, &mut ctx);
            ctx.scheduler.next()
        };
        let starting = wakes(&mut app);
        open_gate(dir.path());
        eventually("the tab to land", || app.apply_pane_starts());
        let landed = wakes(&mut app);
        let still_held = tabs(&mut app).active().holds_input();
        eventually("what it held to go", || {
            pass(&mut app);
            !tabs(&mut app).active().holds_input()
        });
        let gone = wakes(&mut app);
        end(&mut app);
        assert!(still_held, "landing sent it");
        assert_eq!((starting, gone), (None, None));
        assert!(landed.is_some(), "nothing wakes the loop");
    });
}

/// A Claude put back in its conversation reads its `/resume` first, whole,
/// and what was typed as its tab started after it.
#[test]
fn what_was_typed_goes_after_the_resume_spyc_types() {
    use crate::pane::tabs::PendingResumeSend;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        go(dir.path(), "a");
        let program = reader(dir.path(), "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        // Each step's time is the test's to say.
        let mut at = RunCtx::for_test().last_context_write;
        tabs(&mut app).tabs_mut()[0].info.pending_resume_send = Some(PendingResumeSend::Text {
            sid: "sid".into(),
            after: at,
        });
        types(&mut app, "typed.");
        open_gate(dir.path());
        all_land(&mut app);
        // A terminal that still echoes would show the `/resume` as unsent.
        is_raw(dir.path(), "a");
        eventually("the program to read all it was typed", || {
            at += std::time::Duration::from_secs(5);
            // Once the `/resume` is over only a deadline wakes the loop.
            let mut ctx = RunCtx::for_test();
            app.handle_restore_resumes(at, &mut ctx);
            let done = tabs(&mut app).tabs()[0].info.pending_resume_send.is_none();
            let holds = tabs(&mut app).active().holds_input();
            assert!(!done || !holds || ctx.scheduler.next().is_some());
            pass(&mut app);
            std::fs::read(dir.path().join("a")).is_ok_and(|read| read.ends_with(b"."))
        });
        let read = std::fs::read_to_string(dir.path().join("a")).unwrap();
        end(&mut app);
        assert_eq!(read, "/resume sid\rtyped.");
    });
}

/// A tab holds so much and no more, and says so: past the limit nothing is
/// kept, so no key goes without what was typed before it.
#[test]
fn past_the_limit_nothing_more_is_held() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        go(dir.path(), "a");
        let program = reader(dir.path(), "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        types(&mut app, "kept.");
        paste(&mut app, &"x".repeat(2 << 20));
        let told = said(&app).to_string();
        types(&mut app, "\u{e9}");
        open_gate(dir.path());
        let read = read_to(&mut app, dir.path(), "a", b".");
        eventually("nothing is held any more", || {
            pass(&mut app);
            !tabs(&mut app).active().holds_input()
        });
        types(&mut app, "after!");
        let all = read_to(&mut app, dir.path(), "a", b"!");
        end(&mut app);
        assert!(told.contains("MiB"), "{told}");
        assert_eq!((read.as_str(), all.as_str()), ("kept.", "kept.after!"));
    });
}

/// `:pane-to-task` waits until what a tab holds has gone: a task holds none.
#[test]
fn a_tab_that_holds_input_isnt_made_a_task() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        let program = reader(dir.path(), "a", "\\033[?2004h");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        paste(&mut app, "one\ntwo.");
        open_gate(dir.path());
        all_land(&mut app);
        app.demote_pane_to_task();
        assert_eq!(app.runtime.background_tasks.tasks.len(), 0, "a task");
        go(dir.path(), "a");
        let read = read_to(&mut app, dir.path(), "a", b"\x1b[201~");
        end(&mut app);
        assert_eq!(read, "\x1b[200~one\ntwo.\x1b[201~");
    });
}

/// `^c` in a tab that has landed, its agent yet to ask for anything, goes at
/// once; what is typed after it waits still, and is encoded as asked.
#[test]
fn what_follows_an_interrupt_in_a_landed_tab_still_waits() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        let program = agent_reader(dir.path(), "a", "\\033[?2004h\\033[>1u");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        press(&mut app, SHIFT_ENTER);
        open_gate(dir.path());
        all_land(&mut app);
        is_raw(dir.path(), "a");
        assert!(tabs(&mut app).active().holds_input(), "premise: it waits");
        press(&mut app, CTRL_C);
        assert!(!tabs(&mut app).active().holds_input(), "^c waits");
        press(&mut app, SHIFT_ENTER);
        types(&mut app, ".");
        go(dir.path(), "a");
        let read = read_to(&mut app, dir.path(), "a", b".");
        end(&mut app);
        assert_eq!(read, "\x03\x1b[13;2u.");
    });
}

/// #2638: what is typed while a tab says that it takes its program back from
/// its jar reaches that program, ahead of what is typed once it is back.
#[test]
fn keys_typed_as_a_tab_is_taken_back_reach_its_program() {
    use rustix::process::{Pid, Signal, kill_process};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), HOLD);
        let program = reader(dir.path(), "a", "");
        go(dir.path(), "a");
        assert!(app.open_pane_tab_in(&program, dir.path()));
        all_land(&mut app);
        is_raw(dir.path(), "a");
        let tab = app.build_manifest().projects[0].tabs[0].clone();
        let socket = tab.jar_socket.clone().expect("the tab's jar");
        // As a crash of spyc leaves it: the jar and its program run on.
        let gone = app.runtime.project_mut().pane_tabs.take().unwrap();
        gone.active().host.sever_jar();
        drop(gone);
        let mut jar = None;
        eventually("the jar to have no owner", || {
            let says = spyc_jar::client::describe(&socket).unwrap_or_default();
            let field = |key: &str| says.iter().find(|(k, _)| k == key).map(|(_, v)| v);
            jar = field("pid").and_then(|v| v.parse::<i32>().ok());
            field("owner").is_some_and(|o| o.starts_with("none"))
        });
        let jar = Pid::from_raw(jar.expect("the jar's pid")).unwrap();
        // It answers nothing, so the tab waits for it.
        kill_process(jar, Signal::STOP).unwrap();
        let slot = crate::app::pane_tabs::TabSlot::Append;
        assert!(app.spawn_pane_tab(&tab.command, dir.path(), slot, None, Some(&tab), None));
        super::jar_start::shows(&mut app, "Taking this tab's program back");
        types(&mut app, "early ");
        kill_process(jar, Signal::CONT).unwrap();
        all_land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "premise: taken back");
        types(&mut app, "late.");
        let read = read_to(&mut app, dir.path(), "a", b".");
        end_all(&mut app);
        assert_eq!(read, "early late.");
    });
}

/// What a program out of view never had is said at once, of its own tab and
/// project, not of the one in view.
#[test]
fn what_a_tab_out_of_view_never_had_is_said_of_that_tab() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        let home = app.state.active;
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let other = app.add_test_project(&elsewhere);
        app.make_active(home);
        assert!(app.open_pane_tab_in("sh -c 'exit 0'", dir.path()));
        let id = tabs(&mut app).active_info().id.clone();
        paste(&mut app, "a\nb\nc");
        app.make_active(other);
        open_gate(dir.path());
        let mut draws = false;
        eventually("what was typed to be said not to have gone", || {
            app.apply_pane_starts();
            draws = app.drain_pane_output().0;
            said(&app).contains("wasn't sent")
        });
        let ids = never_sent_by(&mut app);
        assert!(ids.contains(&id), "said of another tab: {ids:?}");
        assert!(draws, "no frame shows it");
    });
}

/// #2090: what two tabs say of their input in one pass is said for each,
/// as that tab's.
#[test]
fn what_two_tabs_say_of_their_input_at_once_is_all_said() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), HOLD);
        let program = script(dir.path(), "by-the-line", "printf ready\nexec cat\n");
        let mut ids = Vec::new();
        for _ in 0..2 {
            assert!(app.open_pane_tab_in(&program.display().to_string(), dir.path()));
            super::jar_start::land(&mut app);
            super::jar_start::shows(&mut app, "ready");
            ids.push(tabs(&mut app).active_info().id.clone());
        }
        app.state.events.take_pending();
        for at in 0..2 {
            tabs(&mut app).switch_to(at);
            // Past what a terminal takes of one line, on each platform.
            paste(&mut app, &"x".repeat(5000));
        }
        app.drain_pane_output();
        let events = app.state.events.take_pending();
        end_all(&mut app);
        let said: Vec<&str> = (events.iter())
            .filter(|e| e.text.contains("may have cut"))
            .map(|e| e.ids.as_str())
            .collect();
        assert_eq!(said.len(), 2, "said of {said:?}, not of each of {ids:?}");
        for (id, said) in ids.iter().zip(&said) {
            assert!(said.contains(id), "{id}'s was said of another: {said}");
        }
    });
}

/// A project closed while a tab of it starts says what that tab held, as that
/// tab's.
#[test]
fn a_project_closed_with_a_starting_tab_says_what_that_held() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = gated(dir.path());
        let home = app.state.active;
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let other = app.add_test_project(&elsewhere);
        app.make_active(home);
        assert!(app.open_pane_tab_in("cat", dir.path()));
        let id = tabs(&mut app).active_info().id.clone();
        types(&mut app, "early");
        app.make_active(other);
        app.forget_project(home, "closed");
        let ids = never_sent_by(&mut app);
        open_gate(dir.path());
        eventually("the start to end", || {
            app.apply_pane_starts();
            app.runtime.pane_starts.awaited() == 0
        });
        assert!(ids.contains(&id), "not said of its tab: {ids:?}");
    });
}
