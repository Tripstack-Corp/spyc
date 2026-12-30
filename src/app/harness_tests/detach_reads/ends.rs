//! How `^d`'s wait for a paste ends: what spyc says is so, what the wait kept
//! goes with it, and what comes at the same moment changes nothing of either.

use super::super::detach_waits::{gate, jars_by, open, settle};
use super::*;
use crate::mcp_cmd::{McpCommand, McpResponse, ReleaseAnswer};

/// The loop's step at `now`, on one run's scheduler as the loop has it.
fn look_on(app: &mut App, now: Instant, ctx: &mut RunCtx) -> Option<Instant> {
    app.settle_read_wait(now, ctx);
    ctx.scheduler.at(Deadline::ReadWait)
}

/// A key read in the pass in which the program has read the last of it: spyc
/// stays, and doesn't say that some is unread.
#[test]
fn a_key_read_as_the_last_is_read_isnt_told_that_some_is_unread() {
    with_an_unread_paste(|app, dir, paste| {
        detaches(app, now());
        gets_it_whole(app, dir, "got", &paste);
        app.runtime.inputs_read.fetch_add(1, Ordering::SeqCst);
        eventually("the wait is over but for the key", || {
            look(app, now()).1.is_none()
        });
        assert!(!asked(app), "it went over a key not yet taken");
        app.runtime.inputs_handled += 1;
        goes_on(app, Some(super::super::key('j')));
        let said = says(app);
        assert!(said.contains("you're at work, so spyc stays"), "{said:?}");
        assert!(!said.contains("hasn't read"), "it has read all: {said:?}");
    });
}

/// The tab closed in the wait: its program has read nothing, and isn't said
/// to have.
#[test]
fn a_closed_tabs_program_isnt_said_to_have_read_its_input() {
    with_an_unread_paste(|app, dir, _| {
        assert!(app.open_pane_tab_in("cat", dir));
        land(app);
        tabs(app).switch_to(0);
        detaches(app, now());
        app.close_active_tab_now();
        eventually("the detach to go on", || {
            look(app, now());
            asked(app)
        });
        goes_on(app, Some(super::super::key('j')));
        let said = says(app);
        assert!(said.contains("you're at work, so spyc stays"), "{said:?}");
        assert!(!said.contains("has read"), "it read nothing: {said:?}");
    });
}

/// At the limit the program named is one that is left, not one whose tab was
/// closed since the last look.
#[test]
fn the_program_named_at_the_limit_is_one_that_is_left() {
    with_an_unread_paste(|app, dir, _| {
        gated_reader(app, dir, "other");
        tabs(app).active_info_mut().label = crate::pane::tabs::TabLabel::new("SECOND");
        pasted(app);
        let start = now();
        detaches(app, start);
        tabs(app).switch_to(0);
        assert_eq!(notice(app), notice_of(app), "premise: the first is named");
        app.close_active_tab_now();
        look(app, start + WRITE_STALL * 3);
        assert!(asked(app), "premise: it goes at the limit");
        goes_on(app, Some(super::super::key('j')));
        let said = says(app);
        assert!(
            said.ends_with("SECOND hasn't read all its input"),
            "{said:?}"
        );
    });
}

/// `^d` typed right behind the key that ended a wait: what spyc said of that
/// one, to stay, isn't said of the next, which goes on.
#[test]
fn a_detach_asked_anew_isnt_said_to_stay() {
    with_an_unread_paste(|app, _, _| {
        detaches(app, now());
        goes_on(app, Some(super::super::key('j')));
        // Both read before the loop's step.
        detaches(app, now());
        let said = says(app);
        assert!(!said.contains("spyc stays"), "it waits: {said:?}");
        assert_ne!(notice(app), "");
        assert!(app.input_held_for_handover(Some(&ctrl('c'))));
        assert_eq!(flash(app), "detach: stopped waiting; spyc stays");
    });
}

/// Passes of the loop that come at once, for a program's output or an agent's
/// call, aren't so many looks: a jar gets its time to write on.
#[test]
fn passes_that_come_at_once_are_one_look() {
    with_an_unread_paste(|app, dir, paste| {
        let mut ctx = RunCtx::for_test();
        let start = now();
        detaches(app, start);
        gets_it_whole(app, dir, "got", &paste);
        // Its writer has gone back to sleep.
        eventually("nothing is on its way", || {
            crate::pane::unread::unread(app.jar_hosts()).is_empty()
        });
        // Once the thread that writes the input has seen it all read, on a busy
        // machine, no look is needed and the wait is rightly over.
        let counted = |app: &App| {
            app.jar_hosts()
                .any(|(_, host)| host.input_outran_terminal())
        };
        let at = start + Duration::from_millis(60);
        for n in 0..100 {
            let waits = look_on(app, at, &mut ctx).is_some();
            assert!(waits || !counted(app), "over at pass {n}");
        }
        for n in 1..100 {
            look_on(app, at + Duration::from_millis(5) * n, &mut ctx);
        }
        assert!(asked(app), "it never goes on");
        assert_eq!(ctx.scheduler.next(), None, "it still wakes the loop");
    });
}

/// Nothing of a stopped wait wakes the loop: its deadline is gone at the
/// loop's next step.
#[test]
fn a_stopped_wait_leaves_no_deadline() {
    with_an_unread_paste(|app, _, _| {
        let mut ctx = RunCtx::for_test();
        let start = now();
        detaches(app, start);
        assert!(look_on(app, start, &mut ctx).is_some(), "premise: it looks");
        assert!(app.input_held_for_handover(Some(&ctrl('c'))));
        look_on(app, start, &mut ctx);
        assert_eq!(ctx.scheduler.next(), None);
    });
}

/// `^c` held down: a repeat of the one that stopped the wait is that one's,
/// and never interrupts the pane's program. `^c` pressed anew is the program's.
#[test]
fn a_held_ctrl_c_goes_no_further_than_the_wait() {
    with_an_unread_paste(|app, _, _| {
        focus_pane(app, true);
        detaches(app, now());
        let of = |kind| KeyEvent { kind, ..ctrl('c') };
        assert!(app.input_held_for_handover(Some(&of(KeyEventKind::Press))));
        for _ in 0..3 {
            let repeat = of(KeyEventKind::Repeat);
            assert!(
                app.input_held_for_handover(Some(&repeat)),
                "a repeat reached the program"
            );
        }
        assert_eq!(flash(app), "detach: stopped waiting; spyc stays");
        goes_on(app, Some(of(KeyEventKind::Release)));
        goes_on(app, Some(of(KeyEventKind::Press)));
        goes_on(app, Some(of(KeyEventKind::Repeat)));
    });
}

/// `^d`, `^c`, `^d` again: each wait is a whole one, whatever came of the
/// one before.
#[test]
fn a_detach_after_a_wait_given_up_waits_as_long_again() {
    with_an_unread_paste(|app, dir, paste| {
        let start = now();
        detaches(app, start);
        look(app, start + READ_WAIT * 30);
        assert!(asked(app), "premise: the limit");
        assert!(app.input_held_for_handover(Some(&ctrl('c'))));
        assert!(!asked(app));
        let again = start + READ_WAIT * 60;
        detaches(app, again);
        assert!(app.runtime.handover_state.read_wait.given_up.is_none());
        assert!(look(app, again + READ_WAIT / 2).1.is_some(), "cut short");
        assert!(app.input_held_for_handover(Some(&ctrl('c'))));
        gets_it_whole(app, dir, "got", &paste);
    });
}

/// `^d` that waits for a tab to start, then, its question answered, for a
/// paste: `^c` stops the second wait as it would the first.
#[test]
fn a_detach_waits_for_a_start_and_then_for_a_paste() {
    with_an_unread_paste(|app, dir, paste| {
        jars_by(app, gate(dir, "b", &built_jar()));
        assert!(app.open_pane_tab_in("cat", dir));
        app.leave(true);
        assert!(notice(app).contains("jar to start"), "{:?}", notice(app));
        open(dir, "b");
        land(app);
        settle(app);
        yes(app);
        assert!(app.settle_asked_handover());
        assert!(!begun(app) && app.awaits_reads(), "it doesn't wait");
        assert!(look(app, now()).1.is_some());
        assert!(app.input_held_for_handover(Some(&ctrl('c'))));
        assert!(!asked(app) && !begun(app) && !app.awaits_reads());
        gets_it_whole(app, dir, "got", &paste);
    });
}

/// A tab that starts while `^d` waits for a paste is waited for next, and
/// the paste, asked about again, in the loop again: `^c` stops that wait too.
#[test]
fn a_start_met_as_the_paste_wait_ends_leaves_the_next_one_to_stop() {
    with_an_unread_paste(|app, dir, paste| {
        let start = now();
        detaches(app, start);
        jars_by(app, gate(dir, "b", &built_jar()));
        assert!(app.open_pane_tab_in("cat", dir));
        look(app, start + READ_WAIT * 30);
        assert!(app.settle_asked_handover());
        assert!(notice(app).contains("jar to start"), "{:?}", notice(app));
        open(dir, "b");
        land(app);
        settle(app);
        yes(app);
        assert!(app.settle_asked_handover());
        assert!(!begun(app), "it went where ^c can't stop it");
        assert!(app.awaits_reads());
        assert!(
            app.runtime.handover_state.read_wait.given_up.is_none(),
            "what the first wait gave up on would cut the last one short"
        );
        assert!(app.input_held_for_handover(Some(&ctrl('c'))));
        gets_it_whole(app, dir, "got", &paste);
    });
}

/// What another spyc asks in the wait is refused: `spyc attach`'s upgrade and
/// `:attach`. The wait goes on.
#[test]
fn another_spycs_requests_are_refused_in_the_wait() {
    with_an_unread_paste(|app, dir, _| {
        let older = dir.join("older");
        std::fs::write(&older, "").unwrap();
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(&older);
        detaches(app, now());
        let answer = app.execute_mcp_command(McpCommand::Upgrade { ask: 1 });
        assert!(
            matches!(&answer, McpResponse::Error { message } if message.contains("under way") || message.contains("read all")),
            "{answer:?}"
        );
        let release = McpCommand::Release {
            answer: ReleaseAnswer::written(),
        };
        let answer = app.execute_mcp_command(release);
        assert!(matches!(answer, McpResponse::Error { .. }), "{answer:?}");
        assert!(app.awaits_reads() && !app.runtime.released && !app.state.should_quit);
    });
}

/// `:detach` typed in the wait takes the `^d`'s place, with its own question
/// and its own handover: never both.
#[test]
fn a_detach_command_takes_the_waits_place() {
    with_an_unread_paste(|app, _, _| {
        let start = now();
        detaches(app, start);
        app.detach();
        assert!(!app.awaits_reads(), "both are under way");
        assert_eq!(look(app, start + READ_WAIT * 30), (false, None));
        assert!(!asked(app), "the ^d went on behind the question");
        yes(app);
        assert!(asked(app));
    });
}

/// The session is still this spyc's after a stopped wait: saved as its own,
/// under its name.
#[test]
fn a_stopped_wait_leaves_the_session_this_spycs() {
    with_an_unread_paste(|app, _, _| {
        app.state.session_id = Some(31);
        assert!(app.autosave_now(), "premise: it saves");
        detaches(app, now());
        assert!(app.input_held_for_handover(Some(&ctrl('c'))));
        app.autosave_now();
        app.finish_autosave();
        let saved = crate::state::sessions::load_manifests();
        let of: Vec<_> = saved.iter().map(|m| (m.name.as_str(), m.pid)).collect();
        assert_eq!(of, [("ANISE", Some(std::process::id()))]);
    });
}

/// `^c` held down as the session's own jar starts, the wait over: its repeats
/// after spyc has stayed are still that one's.
#[test]
fn a_held_ctrl_c_that_stops_the_jars_start_goes_no_further() {
    with_an_unread_paste(|app, dir, _| {
        focus_pane(app, true);
        let start = now();
        detaches(app, start);
        look(app, start + READ_WAIT * 30);
        assert!(asked(app), "premise: the limit");
        let failing = super::super::jar_start::script(dir, "failing-jar", "exit 1\n");
        app.runtime.jar_place.as_mut().unwrap().binary = failing;
        assert!(app.settle_asked_handover());
        assert!(app.keeps_input(&Event::Key(ctrl('c'))), "premise: it stops");
        crate::patience::until("the jar's start to land", Duration::from_millis(5), || {
            app.runtime.handover_starts.wait(Duration::from_millis(50))
        });
        app.apply_handover_starts();
        assert!(!begun(app), "premise: spyc stays: {:?}", flash(app));
        let mut repeat = ctrl('c');
        repeat.kind = KeyEventKind::Repeat;
        assert!(
            app.input_held_for_handover(Some(&repeat)),
            "a repeat reached the program"
        );
    });
}

/// A stopped wait takes back the yes: a later end drops nothing on it.
#[test]
fn a_stopped_wait_takes_the_yes_back() {
    for key in [Some(ctrl('c')), Some(super::super::key('j')), None] {
        with_an_unread_paste(|app, dir, _| {
            detaches(app, now());
            app.let_go_of(vec![crate::mcp_cmd::UnwrittenArchive {
                path: dir.join("a.zip").display().to_string(),
                state: String::new(),
            }]);
            let agreed = |app: &App| format!("{:?}", app.runtime.handover_state.unwritten);
            assert!(agreed(app).contains("a.zip"), "premise");
            app.input_held_for_handover(key.as_ref());
            assert!(!agreed(app).contains("a.zip"), "{key:?}: {}", agreed(app));
        });
    }
}

/// Input that never went before the `^d` was agreed to, and is asked about no
/// more. What is lost in the wait is, and a key typed ahead of that question
/// doesn't answer it.
#[test]
fn only_what_is_lost_in_the_wait_is_asked_about_again() {
    for lost_since in [false, true] {
        with_an_unread_paste(|app, dir, _| {
            // A tab whose program has gone, and what was typed to it since.
            assert!(app.open_pane_tab_in("cat", dir));
            land(app);
            let pid = tabs(app).active().process_id().unwrap();
            let pid = rustix::process::Pid::from_raw(i32::try_from(pid).unwrap()).unwrap();
            rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
            eventually("its end is known", || {
                app.drain_pane_output();
                tabs(app).active().left_for_good()
            });
            let loses = |app: &mut App| tabs(app).tabs()[1].pane.host.note_lost_input(5);
            loses(app);
            tabs(app).switch_to(0);
            let start = now();
            detaches(app, start);
            if lost_since {
                loses(app);
            }
            look(app, start + READ_WAIT * 30);
            assert_eq!(asked(app), !lost_since);
            let asks = |app: &App| matches!(&app.state.mode, Mode::Prompting(p) if p.prefix.contains("detach anyway?"));
            assert_eq!(asks(app), lost_since);
            if !lost_since {
                return;
            }
            let y = |app: &mut App| {
                app.runtime.inputs_handled += 1;
                app.handle_input(Event::Key(super::super::key('y')))
                    .unwrap();
            };
            y(app);
            assert!(asks(app) && !asked(app), "a key typed ahead answered it");
            app.note_frame_drawn(app.runtime.inputs_handled);
            y(app);
            assert!(asked(app), "a y doesn't answer it");
            assert!(app.settle_asked_handover());
            assert!(app.awaits_reads() && !begun(app), "^c can't stop it");
        });
    }
}

/// A terminal that can say which keys repeat is asked to for the wait, and
/// until the key that stopped it is let go.
#[test]
fn key_repeats_are_asked_for_while_a_held_key_could_stop_the_wait() {
    with_an_unread_paste(|app, _, _| {
        assert!(!app.key_releases_wanted(), "premise: no program asks");
        detaches(app, now());
        assert!(app.key_releases_wanted(), "not in the wait");
        assert!(app.input_held_for_handover(Some(&ctrl('c'))));
        assert!(app.key_releases_wanted(), "not while ^c is held");
        let mut release = ctrl('c');
        release.kind = KeyEventKind::Release;
        goes_on(app, Some(release));
        assert!(!app.key_releases_wanted(), "asked for with nothing held");
    });
}

/// The program had no press of the `^c` that stopped the wait, so it has no
/// release of it either.
#[test]
fn the_release_of_the_key_that_stopped_the_wait_is_spycs() {
    with_an_unread_paste(|app, _, _| {
        focus_pane(app, true);
        detaches(app, now());
        assert!(app.input_held_for_handover(Some(&ctrl('c'))));
        let mut release = ctrl('c');
        release.kind = KeyEventKind::Release;
        goes_on(app, Some(release));
        let sent = app.handle_key_release(release);
        assert!(sent.is_empty(), "the program is sent {sent:?}");
    });
}
