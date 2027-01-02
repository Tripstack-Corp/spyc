//! What a tab says of its program held against what the program does, once the
//! tab has gone from one spyc to another or its program has ended: a stopped
//! program, one told to end, a conversation not handed back yet and input held
//! for a tab being taken back.

use super::super::jar_signals::run;
use super::super::jar_start::{gated_jar, shows, type_into};
use super::*;
use crate::pane::tabs::PendingResumeSend;
use crate::state::sessions::{Manifest, SavedProgramState};

const CLAUDES: &str = "c1a0de00-0000-4000-8000-000000002672";

fn ctrl_z(app: &mut App) {
    let z = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
    let fx = app.handle_key(z).unwrap();
    run(app, fx);
}

/// A program of its own, no shell `^z` would go to, that adds its pid to
/// `dir/pid`, then echoes what's typed. It reads itself: macOS loses a SIGSTOP
/// that arrives in an `exec` (#2710).
fn marks(dir: &Path) -> String {
    let pid = dir.join("pid");
    let reads = crate::test_programs::echoes_lines();
    let body = format!("echo $$ >> {}\n{reads}\n", pid.display());
    let path = super::super::jar_start::script(dir, "marks", &body);
    path.display().to_string()
}

/// The session as a handover saves it, or as a spyc that has gone left it.
fn session(app: &mut App, handover: bool) -> Manifest {
    let mut saved = app.build_manifest();
    left_by_a_gone_spyc(&mut saved);
    if handover {
        saved.pid = None;
        saved.process_started = None;
    }
    assert_eq!(saved.handed_over(), handover);
    saved
}

fn program(pid: i32) -> rustix::process::Pid {
    rustix::process::Pid::from_raw(pid).unwrap()
}

/// Wait for the active tab's jar to have `word` of its program being stopped.
fn says_suspended(app: &mut App, word: &str) {
    let socket = tabs(app).active().jar_socket().unwrap().to_path_buf();
    eventually("its jar to have the word", || {
        let fields = spyc_jar::client::describe(&socket).unwrap_or_default();
        (fields.iter()).any(|(k, v)| k == "suspended" && v == word)
    });
}

/// A tab `^z` stopped, taken back by the next spyc: its program is still
/// stopped, and the tab must say so.
fn a_stopped_program_taken_back(handover: bool) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program_run = marks(dir.path());
        let (first, socket) = tab_noting_its_pid(&mut app, dir.path(), &program_run);
        let _ends = Ends(vec![first]);
        ctrl_z(&mut app);
        eventually("the program to stop", || stopped(program(first)));
        assert!(
            tabs(&mut app).active_info().suspended,
            "premise: it says so"
        );
        let saved = session(&mut app, handover);
        crash_away(&mut app, &socket);
        app.restore_session(&saved);
        land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "premise: taken back");
        assert_eq!(starts(dir.path()), vec![first], "premise: nothing started");
        says_suspended(&mut app, "yes");
        eventually("the tab to say that its program is stopped", || {
            app.settle_stopped_programs();
            tabs(&mut app).active_info().suspended
        });
        assert!(stopped(program(first)), "the program runs");
        ctrl_z(&mut app);
        eventually("one ^z to wake it", || !stopped(program(first)));
        assert!(!tabs(&mut app).active_info().suspended);
        says_suspended(&mut app, "");
    });
}

#[test]
fn a_stopped_tab_handed_over_says_it_is_stopped() {
    a_stopped_program_taken_back(true);
}

#[test]
fn a_stopped_tab_restored_after_a_crash_says_it_is_stopped() {
    a_stopped_program_taken_back(false);
}

/// `^z` whose signal can't be sent leaves the program running, and the tab
/// says it runs.
#[test]
fn a_tab_whose_stop_never_went_says_it_runs() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program_run = marks(dir.path());
        let (first, socket) = tab_noting_its_pid(&mut app, dir.path(), &program_run);
        let _ends = Ends(vec![first]);
        tabs(&mut app).active().host.sever_jar();
        eventually("the jar let spyc go", || owner_none(&socket));
        // Its writer ends a moment later, and until then takes a signal that
        // goes nowhere.
        eventually("its connection to take no signal", || {
            tabs(&mut app).active().host.suspend(true).is_err()
        });
        ctrl_z(&mut app);
        let said = app.flash_text().unwrap_or_default().to_owned();
        assert!(
            said.contains("couldn't signal it"),
            "premise: ^z said {said:?}"
        );
        eventually("the tab's lease lapsed", || {
            app.drain_pane_output();
            tabs(&mut app).active().lease_lapsed()
        });
        assert!(app.retake_lapsed_tabs());
        land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "premise: taken back");
        assert_eq!(
            tabs(&mut app).active_info().suspended,
            stopped(program(first)),
            "whether the tab says its program is stopped, and whether it is; ^z said {said:?}"
        );
    });
}

/// A tab shown stopped, its jar letting spyc go: taken back it is shown as its
/// program is, whether the stop went through, was lost with the connection, or
/// was lost once its jar had been told of it.
#[test]
fn a_tab_shown_stopped_as_its_lease_ends_is_shown_as_its_program_is() {
    for (stops, told) in [(true, true), (false, false), (false, true)] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let program_run = marks(dir.path());
            let (first, _) = tab_noting_its_pid(&mut app, dir.path(), &program_run);
            let _ends = Ends(vec![first]);
            if stops {
                ctrl_z(&mut app);
                eventually("the program to stop", || stopped(program(first)));
            } else {
                tabs(&mut app).active_info_mut().suspended = true;
            }
            if told {
                tabs(&mut app)
                    .active()
                    .host
                    .tell_jar(&[("suspended", "yes")]);
                says_suspended(&mut app, "yes");
            }
            super::super::jar_start::lapse(&mut app);
            assert!(app.retake_lapsed_tabs());
            land(&mut app);
            app.state.flash = None;
            eventually("a look at the program", || {
                app.settle_stopped_programs();
                !tabs(&mut app).active().host.awaits_its_jars_word()
            });
            let said = app.flash_text().unwrap_or_default().to_owned();
            assert_eq!(
                tabs(&mut app).active_info().suspended,
                stops,
                "told: {told}"
            );
            assert_eq!(stopped(program(first)), stops, "premise: the program");
            assert_eq!(said.contains("still runs"), !stops, "it says {said:?}");
        });
    }
}

/// `^z` in a tab whose jar is still starting: there is no program to stop yet,
/// and once one runs the tab says so.
#[test]
fn a_tab_told_to_stop_as_it_starts_says_what_its_program_does() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let jar_bin = gated_jar(dir.path());
        let mut app = jar_app(dir.path(), jar_bin, crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in(&marks(dir.path()), dir.path()));
        eventually("the jar began", || dir.path().join("began").exists());
        ctrl_z(&mut app);
        let said = app.flash_text().unwrap_or_default().to_owned();
        std::fs::write(dir.path().join("go"), "").unwrap();
        land(&mut app);
        eventually("its program started", || starts(dir.path()).len() == 1);
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        assert_eq!(
            tabs(&mut app).active_info().suspended,
            stopped(program(first)),
            "whether the tab says its program is stopped, and whether it is; ^z said {said:?}"
        );
    });
}

/// `^a x` on a stopped tab ends all that stands still in it, what its program
/// started too.
#[test]
fn a_stopped_tab_closed_leaves_none_of_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _) = tab_noting_its_pid(&mut app, dir.path(), &marks(dir.path()));
        let _ends = Ends(vec![first]);
        ctrl_z(&mut app);
        eventually("the program to stop", || stopped(program(first)));
        app.close_active_tab_now();
        assert!(app.closes().wait().is_empty(), "its end wasn't seen");
        let group = u32::try_from(first).unwrap();
        eventually(
            "its group to end",
            crate::proc_group::zombie_tests::killed_group_gone(group),
        );
    });
}

/// A stopped program that is killed: its tab says it ended, not that it sleeps.
#[test]
fn a_stopped_tab_whose_program_is_killed_isnt_shown_asleep() {
    use ratatui::{Terminal, backend::TestBackend};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program_run = marks(dir.path());
        let (first, _) = tab_noting_its_pid(&mut app, dir.path(), &program_run);
        let _ends = Ends(vec![first]);
        ctrl_z(&mut app);
        eventually("the program to stop", || stopped(program(first)));
        rustix::process::kill_process(program(first), rustix::process::Signal::KILL).unwrap();
        eventually("its end to be seen", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            tabs(&mut app).active().is_closed() && tabs(&mut app).active_info().ended.is_some()
        });
        app.view.term_size = (120, 40);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let drawn: String = (terminal.backend().buffer().content().iter())
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        let label = tabs(&mut app).active_info().shown_with_end();
        assert!(drawn.contains("ended by signal 9"), "premise: {label}");
        assert!(!drawn.contains('\u{1f4a4}'), "{label} is drawn asleep");
    });
}

/// A tab whose program was told to end and outlived its jar, restored beside
/// it, and the program ended since: a handover starts nothing for it, as for
/// any ended one (SPYC-TRAP `handover-starts-no-ended-tab`).
#[test]
fn a_handover_starts_no_tab_told_to_end_that_has_ended() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = hup_ignoring(dir.path());
        let (first, mut saved) =
            super::survivors::outlived_its_spyc_and_jar(&mut app, dir.path(), &program);
        let _ends = Ends(vec![first]);
        // As the mark of a start that failed has it (`started_since`).
        saved.program_state = SavedProgramState::ToldToEnd;
        super::saved::restored(&mut app, dir.path(), &saved, 1);
        super::survivors::end_it(first);
        assert_eq!(app.unjarred(), None, "premise: ^d goes ahead");
        let handed = session(&mut app, true);
        std::mem::forget(app.runtime.project_mut().pane_tabs.take());
        app.restore_session(&handed);
        eventually("the restore to start or settle", || {
            super::saved::started_or_settled(&mut app, dir.path(), 1)
        });
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(all, vec![first], "the handover started it again");
    });
}

/// How a tab comes to be taken back.
#[derive(Clone, Copy)]
enum TakenBack {
    /// Its lease lapsed.
    Lapsed,
    /// Its session was handed over already, and another spyc took it.
    HandedOver,
}

/// A tab still being taken back as its session is handed over, its program then
/// ended by a signal before the next spyc asks its jar, which has `gone` or
/// holds that end: nobody asked for a start, so there is none (SPYC-TRAP
/// `handover-starts-no-ended-tab`).
fn a_tab_being_taken_back_ends_before_it_is_asked_for(back: TakenBack, gone: bool) {
    ended_as_it_was_taken_back(back, gone, true);
}

/// The next spyc has the session by a `handover`, or else restores it after a
/// crash: neither runs a command again that has ended.
fn ended_as_it_was_taken_back(back: TakenBack, gone: bool, handover: bool) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        if matches!(back, TakenBack::Lapsed) {
            super::super::jar_start::lapse(&mut app);
        }
        let (go, held) = std::sync::mpsc::channel::<()>();
        let id = tabs(&mut app).active_info().id.clone();
        let hold = Box::new(move || {
            let _ = held.recv();
        });
        let before = &crate::app::pane_starts::BEFORE_LAUNCH;
        before.lock().unwrap().push((id, hold));
        match back {
            TakenBack::Lapsed => {
                assert!(app.retake_lapsed_tabs(), "premise: the tab is taken back");
            }
            TakenBack::HandedOver => {
                let handed = session(&mut app, true);
                crash_away(&mut app, &socket);
                app.restore_session(&handed);
            }
        }
        assert!(tabs(&mut app).active().starting(), "premise: not yet back");
        let waits_on = (app.ends_in_place(), app.still_taken_back());
        assert_eq!(waits_on, (None, None), "premise: an `:upgrade` goes ahead");
        let handed = session(&mut app, handover);
        let state = handed.projects[0].tabs[0].program_state;
        rustix::process::kill_process(program(first), rustix::process::Signal::KILL).unwrap();
        eventually("the program to end", || !runs(first));
        if gone {
            killed(&socket, program(jar));
            eventually("its jar to have gone", || {
                !runs(jar) && crate::pane::jar::held(Some(&socket), None).is_none()
            });
        }
        std::mem::forget(app.runtime.project_mut().pane_tabs.take());
        app.restore_session(&handed);
        // A tab taken back lands before its jar has said that its program ended.
        eventually("the restore to start a copy, or the tab to end", || {
            super::saved::started_or_settled(&mut app, dir.path(), 1)
                && (starts(dir.path()).len() > 1 || tabs(&mut app).active().is_closed())
        });
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        drop(go);
        assert_eq!(all.len(), 1, "saved {state:?}, its starts");
        assert!(tabs(&mut app).active().is_closed());
    });
}

/// The same, the jar standing still between the tab's landing and its word that
/// the program has ended: the tab shows the program as running until then, and
/// nothing starts, before that word or after it.
#[test]
fn a_handover_starts_no_tab_whose_jar_is_late_to_say_its_end() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let jar = pausing_at(dir.path(), "exit-taken");
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let handed = session(&mut app, true);
        crash_away(&mut app, &socket);
        rustix::process::kill_process(program(first), rustix::process::Signal::KILL).unwrap();
        eventually("the program to end", || !runs(first));
        app.restore_session(&handed);
        eventually("the restore to start or settle", || {
            super::saved::started_or_settled(&mut app, dir.path(), 1)
        });
        let late = reached(&dir.path().join("exit-taken"));
        app.drain_pane_output();
        assert!(
            !tabs(&mut app).active().is_closed(),
            "premise: not yet said"
        );
        assert_eq!(starts(dir.path()), [first]);
        drop(late);
        eventually("the tab to end", || {
            app.apply_pane_starts();
            app.drain_pane_output();
            tabs(&mut app).active().is_closed()
        });
        assert_eq!(starts(dir.path()), [first]);
    });
}

#[test]
fn a_handover_starts_no_tab_being_taken_back_whose_jar_holds_its_end() {
    a_tab_being_taken_back_ends_before_it_is_asked_for(TakenBack::Lapsed, false);
    a_tab_being_taken_back_ends_before_it_is_asked_for(TakenBack::HandedOver, false);
}

#[test]
fn a_handover_starts_no_tab_being_taken_back_whose_jar_has_gone() {
    a_tab_being_taken_back_ends_before_it_is_asked_for(TakenBack::Lapsed, true);
}

#[test]
fn a_second_handover_starts_no_tab_the_first_is_still_taking_back() {
    a_tab_being_taken_back_ends_before_it_is_asked_for(TakenBack::HandedOver, true);
}

/// A crash as the tab was taken back told nothing to end: `spyc -r` leaves its
/// command ended (#2788).
#[test]
fn a_crash_as_a_tab_is_taken_back_leaves_its_command_ended() {
    ended_as_it_was_taken_back(TakenBack::Lapsed, true, false);
}

/// A spyc whose jars are `jar`, its one tab running `claude` in the
/// conversation [`CLAUDES`].
fn in_a_conversation(root: &Path, jar: PathBuf, claude: &str) -> App {
    let home = root.join("claude-home");
    super::super::claude_home::conversation(&home, root, CLAUDES, "hello", false);
    let mut app = jar_app(root, jar, crate::pane::jar::place::HOLD);
    app.state.session_name = Some("OTTER".into());
    assert!(app.open_pane_tab_in(claude, root));
    land(&mut app);
    let info = tabs(&mut app).active_info_mut();
    info.claude_home = Some(home);
    info.live_session_id = Some(CLAUDES.into());
    app
}

/// When the next of the active tab's sends is due, if one is to come.
fn next_send(app: &mut App) -> Option<std::time::Instant> {
    match tabs(app).active_info().pending_resume_send.as_ref()? {
        PendingResumeSend::Text { after, .. }
        | PendingResumeSend::Enter { after, .. }
        | PendingResumeSend::Verify { after, .. } => Some(*after),
    }
}

/// Make the active tab's next send, its time come.
fn send_due(app: &mut App) {
    app.drain_pane_output();
    if let Some(due) = next_send(app) {
        app.send_pending_resumes(due);
    }
}

/// Why an upgrade in place, in a session jar of its own, must wait.
fn upgrade_waits_for(app: &mut App, root: &Path) -> Option<String> {
    let own = crate::pane::jar::session::OwnJar::named("OTTER", root.join("own.sock"));
    app.runtime.own_jar = Some(own);
    let why = app.upgrade_too_soon();
    app.runtime.own_jar = None;
    why
}

/// claude restarted, its `/resume` still to be typed or its Enter to be
/// checked: a handover, an upgrade in place and a move each refuse, naming the
/// tab, since the next spyc would do neither, and go ahead after the last
/// check, whatever claude does: this one never clears the line.
#[test]
fn a_handover_waits_for_a_conversation_to_be_handed_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let root = std::fs::canonicalize(dir.path()).unwrap();
        // One that reads: input left unread holds a move up by itself.
        let claude = super::super::jar_start::script(&root, "claude", "exec cat\n");
        let mut app = in_a_conversation(&root, built_jar(), &claude.display().to_string());
        app.restart_tab_now(0);
        land(&mut app);
        let tab = tabs(&mut app);
        assert!(!tab.active().adopted(), "premise: claude started again");
        let saved = session(&mut app, true);
        assert_eq!(
            saved.projects[0].tabs[0].agent_session_id.as_deref(),
            Some(CLAUDES),
            "premise: the save says that the tab is in it"
        );
        let refused = |app: &mut App| {
            let active = app.state.active;
            let detach = app.handover_refusal();
            let upgrade = upgrade_waits_for(app, &root);
            let project = app.what_cant_move(active);
            let tab = (app.tab_to_move("").is_none())
                .then(|| app.flash_text().unwrap_or_default().to_string());
            [detach, upgrade, project, tab]
        };
        let why = "still resuming its conversation";
        // The text, its Enter, then each check, at its own time.
        let mut sends = 0;
        while next_send(&mut app).is_some() {
            for said in refused(&mut app) {
                let said = said.unwrap_or_default();
                assert!(said.contains(why), "before send {sends}: {said:?}");
            }
            send_due(&mut app);
            sends += 1;
            assert!(sends < 20, "the checks don't end");
        }
        assert!(sends > 2, "premise: the Enter was checked");
        eventually("each to go ahead", || {
            refused(&mut app).iter().all(Option::is_none)
        });
        end(&mut app);
    });
}

/// claude restarted, its `/resume` still to be typed, and a tab starting
/// beside it: `^d` and an upgrade in place refuse at once for the first, and
/// don't wait for the second.
#[test]
fn a_conversation_to_be_handed_back_is_not_waited_for() {
    use super::super::detach_waits::{end_all, gate, jars_by, notice, open};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let claude = super::super::jar_start::script(&root, "claude", "exec cat\n");
        let mut app = in_a_conversation(&root, built_jar(), &claude.display().to_string());
        let app = &mut app;
        app.state.session_name = Some("ANISE".into());
        app.restart_tab_now(0);
        land(app);
        jars_by(app, gate(&root, "a", &built_jar()));
        assert!(app.open_pane_tab_in("cat", &root));
        assert!(tabs(app).active().starting(), "premise: it starts");
        assert!(app.not_in_its_conversation().is_some(), "premise");
        let said = |app: &App| (notice(app), app.flash_text().unwrap_or_default().to_owned());
        app.detach();
        let detach = said(app);
        let older = root.join("older");
        std::fs::write(&older, "").unwrap();
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(&older);
        let own = crate::pane::jar::session::OwnJar::named("ANISE", root.join("own.sock"));
        app.runtime.own_jar = Some(own);
        app.state.flash = None;
        app.upgrade();
        let upgrade = said(app);
        let left = app.take_handover().is_some();
        app.runtime.own_jar = None;
        open(&root, "a");
        land(app);
        end_all(app);
        for (row, flash) in [detach, upgrade] {
            assert!(
                row.is_empty() && flash.contains("still resuming its conversation"),
                "{row:?} {flash:?}"
            );
        }
        assert!(!left, "upgraded over it");
    });
}

/// claude restarted, its `/resume` typed and the first Enter lost to its slow
/// start: `^d` waits for spyc's checks to send another, so the next spyc has
/// claude in the conversation that its save names.
#[test]
fn a_handover_waits_for_a_lost_enter_to_be_sent_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let body = crate::test_programs::drops_enter_until_ready(&root);
        let claude = super::super::jar_start::script(&root, "claude", &body);
        let mut app = in_a_conversation(&root, built_jar(), &claude.display().to_string());
        eventually("claude started", || starts(&root).len() == 1);
        app.restart_tab_now(0);
        land(&mut app);
        eventually("claude started again", || starts(&root).len() == 2);
        send_due(&mut app);
        eventually("claude shows the line", || {
            screen(&mut app).replace('\n', "").contains(CLAUDES)
        });
        send_due(&mut app);
        eventually("claude drops the Enter", || root.join("dropped").exists());
        let refused = app.handover_refusal();
        // `^d` is asked again, as it says, claude ready by then.
        std::fs::write(root.join("ready"), "").unwrap();
        eventually("^d to go ahead", || {
            send_due(&mut app);
            app.handover_refusal().is_none()
        });
        let sent = std::fs::read_to_string(root.join("sent")).unwrap_or_default();
        end(&mut app);
        assert!(refused.is_some(), "^d went ahead, the /resume not entered");
        assert!(sent.contains(CLAUDES), "^d went ahead, claude had {sent:?}");
    });
}

/// A restored claude whose jar is slow to start holds up an `:upgrade` in
/// place, and one whose jar never starts doesn't do so for ever.
#[test]
fn an_upgrade_isnt_held_for_ever_by_a_claude_that_never_starts() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (go, began) = (root.join("go"), root.join("began"));
        std::fs::write(&go, "").unwrap();
        let mut app = in_a_conversation(&root, gated_jar(&root), &claude_in(&root));
        let mut saved = session(&mut app, false);
        end(&mut app);
        drop(app.runtime.project_mut().pane_tabs.take());
        std::fs::remove_file(&began).unwrap();
        std::fs::remove_file(&go).unwrap();
        // A save from before its program was named, so that it starts again.
        let tab = &mut saved.projects[0].tabs[0];
        (tab.jar_socket, tab.jar_process, tab.jar_program) = (None, None, None);
        tab.program_state = SavedProgramState::WrittenBefore;
        app.restore_session(&saved);
        eventually("its jar began", || {
            app.drain_pane_output();
            began.exists()
        });
        assert!(tabs(&mut app).active().starting(), "premise: no jar yet");
        // What waits, its `/resume` due then and its jar still starting.
        let restored = next_send(&mut app).expect("premise: its /resume waits");
        let mut waits_when_due = |due: Option<std::time::Instant>| {
            let send = &mut tabs(&mut app).active_info_mut().pending_resume_send;
            if let Some(PendingResumeSend::Text { after, .. }) = send {
                *after = due.unwrap();
            }
            upgrade_waits_for(&mut app, &root)
        };
        let hour = Duration::from_secs(3600);
        let at_first = waits_when_due(restored.checked_add(hour));
        let later = waits_when_due(restored.checked_sub(Duration::from_secs(60)));
        let ends = app.ends_in_place();
        std::fs::write(&go, "").unwrap();
        land(&mut app);
        // Once it has started, its `/resume` is waited for again.
        let landed = upgrade_waits_for(&mut app, &root);
        end(&mut app);
        assert!(at_first.is_some(), "it goes ahead as the jar starts");
        assert_eq!(later, None, "it waits for a jar that never starts");
        assert_eq!(ends, None, "a tab still starting isn't ended by it");
        assert!(landed.is_some(), "it goes ahead, the /resume not typed");
    });
}

/// What is typed into a tab being taken back after its jar ended spyc's lease
/// waits in spyc for the program (#2535): an upgrade in place, which nothing
/// else holds up there, says that it would be lost.
#[test]
fn an_upgrade_names_the_input_held_for_a_tab_being_taken_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        super::super::jar_start::live_tab(&mut app, dir.path());
        super::super::jar_start::lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "premise: the tab is taken back");
        assert!(tabs(&mut app).active().starting(), "premise: not yet back");
        type_into(&mut app, b"held\r");
        assert!(
            app.still_taken_back().is_none(),
            "premise: nothing to wait for"
        );
        let (ends, unread) = (app.ends_in_place(), app.unread_input());
        land(&mut app);
        shows(&mut app, "held");
        end(&mut app);
        assert!(
            ends.is_some() || unread.is_some(),
            "nothing says that what was typed would be lost"
        );
    });
}

/// #2711: the jar answers nothing it is asked on its own for longer than spyc
/// waits, and is asked again as it answers something else: the tab says then
/// that its program is stopped.
#[test]
fn a_stopped_tab_whose_jar_is_slow_to_say_so_is_shown_stopped_once_it_does() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let jar = pausing_jar(dir.path(), "lookup-asked", "");
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let program_run = marks(dir.path());
        let (first, socket) = tab_noting_its_pid(&mut app, dir.path(), &program_run);
        let _ends = Ends(vec![first]);
        ctrl_z(&mut app);
        eventually("the program to stop", || stopped(program(first)));
        says_suspended(&mut app, "yes");
        let saved = session(&mut app, false);
        crash_away(&mut app, &socket);
        let point = dir.path().join("lookup-asked");
        // Not before: the restore's own looks at the jar wait for their answers.
        let made = point.clone();
        crate::pane::jar::ONCE_OWNED.at(&socket, move || fifo(&made));
        app.restore_session(&saved);
        eventually("spyc to own the jar", || point.exists());
        let asked = reached(&point);
        land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "premise: taken back");
        eventually("the jar's word, or spyc to give up on it", || {
            app.settle_stopped_programs();
            !tabs(&mut app).active().host.awaits_its_jars_word()
        });
        let says = tabs(&mut app).active_info().suspended;
        drop(asked);
        assert!(stopped(program(first)), "premise: the program is stopped");
        assert!(says, "the tab says that its program runs");
        ctrl_z(&mut app);
        eventually("one ^z to wake it", || !stopped(program(first)));
    });
}

/// A shell task paused with `:pause`, handed over and taken back, its jar's word
/// on it not yet read: `then` is given its program's pid.
fn a_paused_task_handed_over(then: impl FnOnce(&mut App, i32)) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let pid = dir.path().join("pid");
        // The shell itself reads, as in `marks`.
        let reads = crate::test_programs::echoes_lines();
        let command = format!("echo $$ >> {}; {reads}", pid.display());
        app.start_capture(&command, "x", "x");
        super::super::jar_captures::land(&mut app);
        eventually("its program noted its pid", || {
            starts(dir.path()).len() == 1
        });
        let first = starts(dir.path())[0];
        let _ends = Ends(vec![first]);
        app.background_capture();
        let fx = app.pause_task(None);
        run(&mut app, fx);
        eventually("the program to stop", || stopped(program(first)));
        assert!(
            app.runtime.background_tasks.tasks[0].paused,
            "premise: it says so"
        );
        let saved = session(&mut app, true);
        let task = app.runtime.background_tasks.tasks.remove(0);
        task.host.sever_jar();
        std::mem::forget(task);
        app.restore_tasks(&saved.tasks);
        super::super::jar_captures::land(&mut app);
        assert_eq!(starts(dir.path()), vec![first], "premise: nothing started");
        then(&mut app, first);
    });
}

/// A paused task handed over says that it is paused, so `:resume` can wake it.
#[test]
fn a_paused_task_handed_over_says_it_is_paused() {
    a_paused_task_handed_over(|app, first| {
        eventually("the task to say that its program is stopped", || {
            app.settle_stopped_programs();
            app.runtime.background_tasks.tasks[0].paused
        });
        assert!(stopped(program(first)), "the program runs");
        let fx = app.resume_task(None);
        run(app, fx);
        eventually("one :resume to wake it", || !stopped(program(first)));
        assert!(!app.runtime.background_tasks.tasks[0].paused);
    });
}

/// The loop reads what the jar says of the program `first`, which then runs.
fn wakes(app: &mut App, first: i32) {
    eventually("the program to run", || {
        app.settle_stopped_programs();
        !stopped(program(first))
    });
}

/// #2711: `:fg` of it before its jar says so wakes the program, as one of a task
/// that says that it is paused does.
#[test]
fn a_paused_task_brought_to_the_front_before_its_jar_says_so_runs() {
    a_paused_task_handed_over(|app, first| {
        assert!(!app.runtime.background_tasks.tasks[0].paused, "premise");
        app.foreground_task(None);
        assert!(app.runtime.pending_capture.is_some(), "premise: `:fg`");
        wakes(app, first);
    });
}

/// #2711: the same as the task is still being taken back, its jar not yet its own.
#[test]
fn a_paused_task_brought_to_the_front_as_it_is_taken_back_runs() {
    a_paused_task_handed_over(|app, first| {
        let saved = session(app, true);
        let task = app.runtime.background_tasks.tasks.remove(0);
        task.host.sever_jar();
        std::mem::forget(task);
        app.restore_tasks(&saved.tasks);
        app.foreground_task(None);
        let capture = app.runtime.pending_capture.as_ref();
        assert!(
            capture.is_some_and(|c| c.jar_start.is_some()),
            "premise: `:fg` before its jar has landed"
        );
        super::super::jar_captures::land(app);
        wakes(app, first);
    });
}

/// #2711: `:task-to-pane` of it before its jar says so wakes the program too, and
/// the tab doesn't say that it is stopped.
#[test]
fn a_paused_task_made_a_tab_before_its_jar_says_so_runs() {
    a_paused_task_handed_over(|app, first| {
        app.promote_task_to_pane(None);
        wakes(app, first);
        assert!(!tabs(app).active_info().suspended, "it says it is stopped");
    });
}

/// End spyc's connection to the jar of the task `host` runs, which then takes no
/// signal: the program stays as it is.
fn cut_off(host: &crate::pane::pty_host::PtyHost) {
    host.sever_jar();
    let stop = spyc_jar::proto::JarSignal::Stop;
    eventually("the connection to end", || host.signal(stop).is_err());
}

/// A task that says that it is paused, its jar out of reach as `brings` brings it
/// back: what spyc says then, and whether a tab it is now says that it is stopped.
fn brought_back_out_of_reach(brings: impl Fn(&mut App)) -> (String, Option<bool>) {
    let mut seen = None;
    a_paused_task_handed_over(|app, first| {
        eventually("the task to say that its program is stopped", || {
            app.settle_stopped_programs();
            app.runtime.background_tasks.tasks[0].paused
        });
        cut_off(&app.runtime.background_tasks.tasks[0].host);
        brings(app);
        assert!(stopped(program(first)), "premise: no signal went");
        let said = app.flash_text().unwrap_or_default().to_owned();
        let tab = app.runtime.project().pane_tabs.as_ref();
        seen = Some((said, tab.map(|tabs| tabs.active_info().suspended)));
    });
    seen.expect("the task came back")
}

/// `:fg` and `:task-to-pane` of a paused task that can't be woken say that it is
/// still stopped, and the tab says so too.
#[test]
fn a_paused_task_that_cant_be_woken_is_said_to_be_stopped_still() {
    let (said, tab) = brought_back_out_of_reach(|app| app.foreground_task(None));
    assert!(tab.is_none() && said.contains("still paused"), "{said}");
    let (said, tab) = brought_back_out_of_reach(|app| app.promote_task_to_pane(None));
    assert!(said.contains("still paused"), "{said}");
    assert_eq!(tab, Some(true), "the tab says that its program runs");
}

/// The jar's word that a program brought to the front is stopped, its connection
/// over: that it can't be woken is an error the loop has to draw.
#[test]
fn a_program_that_cant_be_woken_once_its_jar_says_it_is_stopped_is_said_at_once() {
    a_paused_task_handed_over(|app, first| {
        cut_off(&app.runtime.background_tasks.tasks[0].host);
        app.foreground_task(None);
        app.state.flash = None;
        let mut draws = false;
        eventually("the jar's word", || {
            draws |= app.settle_stopped_programs();
            let capture = app.runtime.pending_capture.as_ref().expect("`:fg`");
            !capture.host.awaits_its_jars_word()
        });
        let said = app.flash_text().unwrap_or_default();
        assert!(stopped(program(first)), "premise: no signal went");
        assert!(said.contains("couldn't be resumed"), "{said}");
        assert!(draws, "nothing draws it");
    });
}
