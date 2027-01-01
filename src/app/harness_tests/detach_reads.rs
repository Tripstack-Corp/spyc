//! `^d` or `:detach` while a program has a long paste to read waits in the loop, where
//! `^c` and `Esc` stop it with nothing begun and nothing lost, any other key
//! keeps spyc too, and the clock given to the step ends it as the wait at the
//! end always did. `:upgrade` has that one alone.

mod ends;

use super::detach_waits::{ESC, asked, ctrl, end_all, flash, focus_pane, notice};
use super::jar_start::{built_jar, eventually, jar_app, land, short_dir, shows, tabs, type_into};
use super::*;
use crate::app::detach::READ_WAIT;
use crate::app::run::RunCtx;
use crate::app::scheduler::Deadline;
use crate::pane::jar::WRITE_STALL;
use crate::pane::jar::place::HOLD;
use crossterm::event::{Event, KeyEventKind, MouseEventKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Far past what a terminal holds, in lines unlike each other.
fn long_paste() -> Vec<u8> {
    (0..60_000)
        .flat_map(|n| format!("{n:07}\r").into_bytes())
        .collect()
}

/// A tab whose program reads nothing until `dir/go-NAME` is there, then all it
/// is sent, into the file this returns.
fn gated_reader(app: &mut App, dir: &Path, name: &str) -> PathBuf {
    let (go, got) = (dir.join(format!("go-{name}")), dir.join(name));
    let program = crate::test_programs::waits_then_prints_and_copies_to(&go, 0, &got);
    let script = super::jar_start::script(dir, &format!("reader-{name}"), &program);
    assert!(app.open_pane_tab_in(&script.display().to_string(), dir));
    land(app);
    shows(app, "READY");
    got
}

fn lets_it_read(dir: &Path, name: &str) {
    std::fs::write(dir.join(format!("go-{name}")), "").unwrap();
}

/// The active tab, whose program reads nothing, is sent a long paste: its jar
/// has it all by now, and its terminal is full.
fn pasted(app: &mut App) -> Vec<u8> {
    let paste = long_paste();
    type_into(app, &paste);
    let mut before = None;
    eventually("the jar has the paste, and the terminal is full", || {
        let host = &tabs(app).active().host;
        let look = host.input_look();
        !host.input_writing() && look.may_hold() && before.replace(look) == Some(look)
    });
    paste
}

/// A plain spyc with one tab that has a long paste to read.
fn with_an_unread_paste(test: impl FnOnce(&mut App, &Path, Vec<u8>)) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), HOLD);
        app.state.session_name = Some("ANISE".into());
        gated_reader(&mut app, dir.path(), "got");
        let paste = pasted(&mut app);
        test(&mut app, dir.path(), paste);
        end_all(&mut app);
    });
}

/// A `y` to the question `^d` asks.
fn yes(app: &mut App) {
    assert!(
        matches!(&app.state.mode, Mode::Prompting(p) if p.prefix.contains("read all")),
        "it didn't ask: {:?}, {:?}, asked {}, unread {:?}",
        flash(app),
        notice(app),
        asked(app),
        app.unread_input()
    );
    app.handle_leave_confirm_key(super::key('y'));
}

/// The clock the wait's steps are given, as the loop starts with it.
fn now() -> Instant {
    RunCtx::for_test().last_refresh
}

/// The wait's step at `now`: whether there is anything to draw, and when it
/// looks again.
fn look(app: &mut App, now: Instant) -> (bool, Option<Instant>) {
    let mut ctx = RunCtx::for_test();
    let drawn = app.settle_read_wait(now, &mut ctx);
    (drawn, ctx.scheduler.at(Deadline::ReadWait))
}

/// `^d`, a `y`, and the loop's first look at `now`.
fn detaches(app: &mut App, now: Instant) {
    app.leave(true);
    yes(app);
    assert!(app.settle_asked_handover(), "premise: it was asked");
    assert!(!begun(app), "a handover began");
    let (drawn, next) = look(app, now);
    assert!(drawn && next.is_some(), "it doesn't wait: {:?}", flash(app));
}

/// Whether anything of a handover was begun.
fn begun(app: &App) -> bool {
    app.runtime.handover_state.held()
        || app.runtime.released
        || app.runtime.handover_state.handover.is_some()
}

/// The program reads now, and gets `paste` whole and as it was typed.
fn gets_it_whole(app: &mut App, dir: &Path, name: &str, paste: &[u8]) {
    lets_it_read(dir, name);
    let got = dir.join(name);
    let len = || std::fs::metadata(&got).map_or(0, |m| m.len());
    crate::patience::until_seen(
        "the program reads all of the paste",
        Duration::from_millis(20),
        || {
            app.drain_pane_output();
            len() >= paste.len() as u64
        },
        || format!("{} of {} bytes", len(), paste.len()),
    );
    assert!(std::fs::read(&got).unwrap() == paste, "not as it was typed");
}

/// The key, or the paste or click, goes where it always goes.
fn goes_on(app: &mut App, key: Option<KeyEvent>) {
    assert!(
        !app.input_held_for_handover(key.as_ref()),
        "{key:?} was dropped"
    );
}

/// What the loop says after what the user did has been taken.
fn says(app: &mut App) -> String {
    app.settle_start_wait(now(), &mut RunCtx::for_test());
    flash(app)
}

/// `^c` and `Esc` stop the wait, from the list and from the pane: spyc stays
/// with nothing begun, and the program gets its paste whole.
#[test]
fn ctrl_c_and_esc_stop_the_wait_and_the_paste_goes_on() {
    for key in [ctrl('c'), ESC] {
        for in_pane in [false, true] {
            with_an_unread_paste(|app, dir, paste| {
                focus_pane(app, in_pane);
                let start = now();
                detaches(app, start);
                let row = notice(app);
                assert!(
                    row.starts_with("detach (^c stops): waiting for ")
                        && row.ends_with(" to read its input"),
                    "{row:?}"
                );
                assert!(app.input_held_for_handover(Some(&key)), "{key:?} went on");
                assert_eq!(flash(app), "detach: stopped waiting; spyc stays");
                assert_eq!(notice(app), "");
                assert_eq!(look(app, start + READ_WAIT * 30), (false, None));
                assert!(!asked(app) && !begun(app), "it went on after {key:?}");
                assert!(!app.input_held_for_handover(Some(&key)), "taken twice");
                gets_it_whole(app, dir, "got", &paste);
            });
        }
    }
}

/// The prompt row says it on the user's usual screen, how to stop in sight at
/// 80 columns.
#[test]
fn the_wait_shows_on_the_usual_screen() {
    with_an_unread_paste(|app, _, _| {
        detaches(app, now());
        let row = notice(app);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        app.view.term_size = (80, 24);
        terminal.draw(|frame| app.render(frame)).unwrap();
        let screen = terminal.backend().to_string();
        println!("{screen}");
        let shown = row.chars().take(60).collect::<String>();
        assert!(screen.contains(&shown), "{row:?} isn't on\n{screen}");
        assert!(app.input_held_for_handover(Some(&ctrl('c'))));
    });
}

/// Any other key, a paste or a click keeps spyc too, and goes on; it says why
/// spyc stays, and a `^d` asks anew.
#[test]
fn what_the_user_does_in_the_wait_keeps_spyc() {
    let does = [
        ("a key", Some(super::key('j')), false),
        ("a key to the pane", Some(super::key('j')), true),
        ("a ^d to the pane's program", Some(ctrl('d')), true),
        ("a paste or a click", None, false),
    ];
    for (what, key, in_pane) in does {
        with_an_unread_paste(|app, dir, paste| {
            focus_pane(app, in_pane);
            let start = now();
            detaches(app, start);
            goes_on(app, key);
            assert_eq!(notice(app), "", "{what}: the wait isn't over");
            let said = says(app);
            assert!(
                said.starts_with("detach stopped because you were using spyc (^d to go now): ")
                    && said.ends_with(" hasn't read all its input"),
                "{what}: {said:?}"
            );
            assert_eq!(look(app, start + READ_WAIT * 30), (false, None));
            assert!(!asked(app) && !begun(app), "{what}: it went on");
            detaches(app, now());
            assert_ne!(notice(app), "", "{what}: ^d doesn't wait again");
            assert!(app.input_held_for_handover(Some(&ctrl('c'))));
            gets_it_whole(app, dir, "got", &paste);
        });
    }
}

/// A key let go of, the wheel, and `^d` again in the list say nothing: the
/// wait goes on, with no question asked twice.
#[test]
fn a_release_the_wheel_and_a_second_detach_change_nothing() {
    with_an_unread_paste(|app, _, _| {
        focus_pane(app, false);
        detaches(app, now());
        let row = notice(app);
        let mut release = ctrl('d');
        release.kind = KeyEventKind::Release;
        goes_on(app, Some(release));
        let wheel = Event::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 1,
            row: 1,
            modifiers: KeyModifiers::NONE,
        });
        assert!(crate::app::detach::says_nothing(&wheel));
        goes_on(app, Some(ctrl('d')));
        app.leave(true);
        assert!(matches!(app.state.mode, Mode::Normal), "it asks again");
        assert_eq!(notice(app), row);
        assert!(!asked(app));
        assert!(app.input_held_for_handover(Some(&ctrl('c'))));
    });
}

/// A program that reads its paste in the wait: the `^d` goes on by itself, and
/// nothing wakes the loop for it any more.
#[test]
fn a_program_that_reads_its_paste_in_the_wait_lets_the_detach_go() {
    with_an_unread_paste(|app, dir, paste| {
        detaches(app, now());
        gets_it_whole(app, dir, "got", &paste);
        eventually("the detach to go on", || {
            look(app, now());
            asked(app)
        });
        assert_eq!(notice(app), "");
        assert_eq!(look(app, now()), (false, None));
        assert!(app.runtime.handover_state.read_wait.given_up.is_none());
        // Begun by a wait, it is still the user's to stop.
        assert!(app.input_held_for_handover(Some(&ctrl('c'))));
        assert!(!asked(app), "^c came too late");
    });
}

/// `^c` as the program is in the middle of the paste: it gets the rest.
#[test]
fn a_program_stopped_waiting_for_in_the_middle_gets_the_rest() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), HOLD);
        let app = &mut app;
        app.state.session_name = Some("ANISE".into());
        let got = dir.path().join("got");
        let program = crate::test_programs::reads_in_steps_to(&got, 4096, "0.02");
        assert!(app.open_pane_tab_in(&crate::test_programs::sh_c(&program), dir.path()));
        land(app);
        shows(app, "READY");
        let paste = long_paste();
        type_into(app, &paste);
        eventually("the jar has the paste", || {
            !tabs(app).active().host.input_writing()
        });
        let read = || std::fs::metadata(&got).map_or(0, |m| m.len());
        detaches(app, now());
        let before = read();
        eventually("it reads on in the wait", || {
            look(app, now());
            read() > before
        });
        let some = read();
        assert!(app.input_held_for_handover(Some(&ctrl('c'))), "too late");
        assert!(some < paste.len() as u64, "premise: {some} read");
        eventually("it reads the rest", || read() >= paste.len() as u64);
        assert!(std::fs::read(&got).unwrap() == paste, "not as it was typed");
        end_all(app);
    });
}

/// At its limit the `^d` goes on, as the `y` allowed. The wait at the end
/// then names the program at once, giving it no second time.
#[test]
fn at_the_limit_the_detach_goes_on_and_names_the_program_at_once() {
    with_an_unread_paste(|app, _, _| {
        // Begun its limit ago, so that the clock of the wait at the end is past it.
        let start = now().checked_sub(READ_WAIT).unwrap();
        detaches(app, start);
        let just_before = start + READ_WAIT.checked_sub(Duration::from_millis(1)).unwrap();
        assert_eq!(
            look(app, just_before),
            (false, Some(just_before + Duration::from_millis(50)))
        );
        assert!(!asked(app), "it went early");
        assert_eq!(look(app, start + READ_WAIT), (true, None));
        assert!(asked(app), "it doesn't go on: {:?}", flash(app));
        assert!(!app.awaits_reads());
        let mut said = Vec::new();
        app.wait_for_reads(&mut said);
        let said = String::from_utf8(said).unwrap();
        assert!(said.contains("hadn't read all its input"), "{said:?}");
        assert!(!said.contains("waiting for"), "it waited again: {said:?}");
        // More sent since is waited for as ever, all of it in the jar already.
        type_into(app, b"more");
        eventually("the jar has it", || {
            !tabs(app).active().host.input_writing()
        });
        let mut said = Vec::new();
        app.wait_for_reads(&mut said);
        let said = String::from_utf8(said).unwrap();
        assert!(said.contains("waiting for"), "no time for more: {said:?}");
    });
}

/// A jar that takes no input holds the wait no longer than it holds a write.
#[test]
fn a_jar_that_takes_nothing_is_waited_for_as_long_as_a_write() {
    use rustix::process::{Pid, Signal, kill_process};
    with_an_unread_paste(|app, _, _| {
        let facts = tabs(app).active().host.jar_facts();
        let jar = Pid::from_raw(i32::try_from(facts.process.unwrap().pid).unwrap()).unwrap();
        kill_process(jar, Signal::STOP).unwrap();
        for _ in 0..4 {
            type_into(app, &long_paste());
        }
        eventually("the jar takes no more", || {
            tabs(app).active().host.input_writing()
        });
        let start = now();
        detaches(app, start);
        let half = READ_WAIT / 2;
        for n in 1..u32::try_from(WRITE_STALL.as_secs() / half.as_secs()).unwrap() {
            assert!(look(app, start + half * n).1.is_some(), "over at look {n}");
        }
        look(app, start + WRITE_STALL + READ_WAIT);
        let went = asked(app);
        kill_process(jar, Signal::CONT).unwrap();
        assert!(went, "it waits on past the limit");
    });
}

/// Two tabs with input unread, one in a project out of view: both are waited
/// for, and the row names the one left.
#[test]
fn two_tabs_with_input_unread_are_both_waited_for() {
    with_an_unread_paste(|app, dir, paste| {
        let first = app.state.active;
        let one = notice_of(app);
        let home = dir.join("yproj");
        std::fs::create_dir_all(&home).unwrap();
        let other = app.add_test_project(&home);
        app.make_active(other);
        gated_reader(app, dir, "other");
        let label = crate::pane::tabs::TabLabel::new("SECOND");
        tabs(app).active_info_mut().label = label;
        pasted(app);
        let two = notice_of(app);
        assert_ne!(one, two, "premise: they are named apart");
        detaches(app, now());
        // The one named has all of its paste, then the other ends.
        let named = notice(app);
        let ((at, name), (left_at, left)) = if named == one {
            ((first, "got"), (other, two))
        } else {
            assert_eq!(named, two);
            ((other, "other"), (first, one))
        };
        app.make_active(at);
        gets_it_whole(app, dir, name, &paste);
        eventually("the row names the one left", || {
            look(app, now());
            assert!(!asked(app), "it went without the other");
            notice(app) == left
        });
        end_all(app);
        app.make_active(left_at);
        end_all(app);
        eventually("the detach to go on", || {
            look(app, now());
            asked(app)
        });
        app.make_active(first);
    });
}

/// The row for the active tab.
fn notice_of(app: &mut App) -> String {
    let tab = tabs(app).active_info().shown_label();
    format!("detach (^c stops): waiting for {tab} to read its input")
}

/// The tab closed in the wait, or its program ended, leaves nothing to wait
/// for.
#[test]
fn a_tab_closed_or_ended_in_the_wait_ends_it() {
    for closed in [true, false] {
        with_an_unread_paste(|app, dir, _| {
            assert!(app.open_pane_tab_in("cat", dir));
            land(app);
            tabs(app).switch_to(0);
            detaches(app, now());
            if closed {
                app.close_active_tab_now();
            } else {
                let pid = tabs(app).active().process_id().unwrap();
                let pid = rustix::process::Pid::from_raw(i32::try_from(pid).unwrap()).unwrap();
                rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
            }
            eventually("the detach to go on", || {
                app.drain_pane_output();
                look(app, now());
                asked(app)
            });
            assert!(app.runtime.handover_state.read_wait.given_up.is_none());
        });
    }
}

/// A question that comes up in the wait is answered first, and an input read
/// but not yet taken is taken first. Neither has the loop look on meanwhile.
#[test]
fn a_question_and_an_input_read_are_taken_first() {
    with_an_unread_paste(|app, _, _| {
        let start = now();
        detaches(app, start);
        app.state.mode = Mode::Prompting(Prompt::shell(PromptKind::Command, ":"));
        assert!(!app.gives_up_start_wait(&ESC), "the prompt's Esc went");
        assert_eq!(look(app, start + READ_WAIT), (false, None));
        assert!(!asked(app), "it went on over the prompt");
        app.state.mode = Mode::Normal;
        app.runtime.inputs_read.fetch_add(1, Ordering::SeqCst);
        assert_eq!(look(app, start + READ_WAIT), (false, None));
        assert!(!asked(app), "it went over a key not yet taken");
        app.runtime.inputs_handled += 1;
        assert_eq!(look(app, start + READ_WAIT), (true, None));
        assert!(asked(app), "it didn't go on: {:?}", flash(app));
    });
}

/// `:detach` waits here as `^d` does, and `^c` or `Esc` stops it, spyc staying with
/// nothing begun and the paste read whole.
#[test]
fn a_detach_command_waits_in_the_loop_and_is_stopped_there() {
    for key in [ctrl('c'), ESC] {
        with_an_unread_paste(|app, dir, paste| {
            app.detach();
            yes(app);
            assert!(app.settle_asked_handover(), "premise: it was asked");
            assert!(!begun(app), "a handover began");
            let start = now();
            let (drawn, next) = look(app, start);
            assert!(drawn && next.is_some(), "it doesn't wait: {:?}", flash(app));
            assert!(app.input_held_for_handover(Some(&key)), "{key:?} went on");
            assert_eq!(flash(app), "detach: stopped waiting; spyc stays");
            assert_eq!(look(app, start + READ_WAIT * 30), (false, None));
            assert!(!asked(app) && !begun(app), "it went on after {key:?}");
            gets_it_whole(app, dir, "got", &paste);
        });
    }
}

/// `:upgrade` starts its handover at once, as ever: the wait at the end is its.
/// So does a `^d` or a `:detach` with nothing unread.
#[test]
fn an_upgrade_and_a_detach_with_nothing_unread_dont_wait_in_the_loop() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), HOLD);
        let app = &mut app;
        app.state.session_name = Some("ANISE".into());
        gated_reader(app, dir.path(), "got");
        let older = dir.path().join("older");
        std::fs::write(&older, "").unwrap();
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(&older);
        // The installed spyc is agreed to, so `:upgrade` looks at none.
        app.accept_upgrade(1);
        assert!(std::mem::take(&mut app.runtime.upgrade_pending));
        pasted(app);
        // A `^d` answered no leaves nothing behind.
        app.leave(true);
        app.handle_leave_confirm_key(super::key('n'));
        app.upgrade();
        yes(app);
        assert!(std::mem::take(&mut app.runtime.upgrade_pending));
        app.upgrade();
        hands_over_at_once(app, dir.path());
        end_all(app);
    });
    for by_key in [true, false] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), HOLD);
            app.state.session_name = Some("ANISE".into());
            assert!(app.open_pane_tab_in("cat", dir.path()));
            land(&mut app);
            if by_key {
                app.leave(true);
            } else {
                app.detach();
            }
            hands_over_at_once(&mut app, dir.path());
            end_all(&mut app);
        });
    }
}

/// The loop's step starts the session's own jar, which fails here.
fn hands_over_at_once(app: &mut App, dir: &Path) {
    assert!(asked(app), "it wasn't asked: {:?}", flash(app));
    let failing = super::jar_start::script(dir, "failing-jar", "exit 1\n");
    app.runtime.jar_place.as_mut().unwrap().binary = failing;
    assert!(app.settle_asked_handover());
    assert!(!app.awaits_reads(), "it waits in the loop");
    assert!(begun(app), "no handover began: {:?}", flash(app));
    crate::patience::until("the jar's start to land", Duration::from_millis(5), || {
        app.runtime.handover_starts.wait(Duration::from_millis(50))
    });
    app.apply_handover_starts();
}

/// `spyc attach -d` and `spyc attach`'s upgrade are refused in the wait: a key
/// here would call the user's own `^d` off, and theirs with it.
#[test]
fn a_take_over_is_refused_in_the_wait() {
    use crate::mcp_cmd::{McpCommand, McpResponse};
    with_an_unread_paste(|app, _, _| {
        app.state.session_id = Some(7);
        detaches(app, now());
        let (ask, _outcome) = crate::mcp::DetachAsk::of(7, 1);
        let answer = app.execute_mcp_command(McpCommand::Detach { ask });
        assert!(
            matches!(&answer, McpResponse::Error { message } if message == "its user's own ^d is under way"),
            "{answer:?}"
        );
        assert!(app.awaits_reads(), "it ended the wait");
    });
}
