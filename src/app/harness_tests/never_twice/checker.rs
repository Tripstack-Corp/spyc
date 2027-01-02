//! A checker's probes of `lead/random-orders`: a project closed and opened
//! again more than once while a start of its tab is held, a tab whose jar
//! another spyc has since, and each way a Claude is started again as an
//! upgrade in place is asked for.

use super::super::jar_start::gated_jar;
use super::super::projects_open::{Three, leader, with_three};
use super::*;
use crate::pane::tabs::PendingResumeSend;

const SID: &str = "c1a0de00-0000-4000-8000-00000000c4ec";

/// The programs of `dir` that run.
fn running(dir: &Path) -> Vec<i32> {
    (starts(dir).into_iter()).filter(|p| runs(*p)).collect()
}

fn pass(app: &mut App) {
    app.apply_pane_starts();
    app.drain_pane_output();
    tabs(app).mark_exited();
    app.retake_lapsed_tabs();
}

/// Close the project in view, its question answered `y`.
fn close_project(app: &mut App) {
    super::super::projects_close::leader_from_pane(app, 'x');
    if matches!(app.state.mode, Mode::Prompting(_)) {
        app.handle_key(key('y')).unwrap();
    }
}

/// Open the one closed project again from `Space j`: what spyc said.
fn reopen(app: &mut App) -> String {
    app.state.flash = None;
    leader(app, 'j');
    let listed = |app: &App| app.state.pending_projects.as_ref().map_or(0, Vec::len) == 2;
    assert!(app.land_closed_rows(listed), "premise: it can be reopened");
    app.handle_key(key('2')).unwrap();
    app.land_open_folders();
    app.flash_text().unwrap_or_default().to_string()
}

/// Project `y` in view, a claude in conversation [`SID`] in its one tab, its
/// jar one that stops with its files gone once its program has ended.
fn claude_in_y(t: &mut Three, dir: &Path) -> i32 {
    let home = dir.join("claude-home");
    super::super::claude_home::conversation(&home, &t.y_home, SID, "hello", false);
    let app = &mut t.app;
    app.state.session_name = Some("OTTER".into());
    app.runtime.jar_place.as_mut().unwrap().binary = pausing_at(dir, "files-gone");
    leader(app, '2');
    assert!(app.open_pane_tab_in(&claude_in(dir), &t.y_home));
    land(app);
    eventually("its program started", || !starts(dir).is_empty());
    let info = tabs(app).active_info_mut();
    info.claude_home = Some(home);
    info.live_session_id = Some(SID.into());
    starts(dir)[0]
}

/// Hold the next start of the tab `tab` before it does anything, until the
/// sender given back is dropped.
pub(super) fn hold_next_start(tab: &str) -> std::sync::mpsc::Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let held: crate::app::pane_tabs::Between = Box::new(move || {
        let _ = rx.recv();
    });
    crate::app::pane_starts::BEFORE_LAUNCH
        .lock()
        .unwrap()
        .push((tab.to_string(), held));
    tx
}

/// The first reopening's start is still held as the project closes and opens
/// again: the second starts the program, and the first, let go, starts none
/// beside it and ends none of it.
#[test]
fn a_closed_projects_late_start_leaves_the_next_ones_program_alone() {
    with_three(|t| {
        let dir = short_dir();
        let first = claude_in_y(t, dir.path());
        let app = &mut t.app;
        let id = tabs(app).active_info().id.clone();
        close_project(app);
        let going = reached(&dir.path().join("files-gone"));
        assert!(!alive(first), "premise: the close ended it");
        let late = hold_next_start(&id);
        let said = reopen(app);
        assert!(said.contains("reopened"), "premise: {said}");
        assert_eq!(tabs(app).active_info().id, id, "premise: the same tab");
        close_project(app);
        let said = reopen(app);
        assert!(said.contains("reopened"), "the second time: {said}");
        drop(going);
        eventually("the second start's program", || {
            pass(app);
            starts(dir.path()).len() == 2 && !tabs(app).active().starting()
        });
        drop(late);
        eventually("the first start to land", || {
            pass(app);
            app.runtime.pane_starts.awaited() == 0
        });
        let unseen = app.closes().wait();
        pass(app);
        let run = running(dir.path());
        let label = tabs(app).active_info().shown_with_end();
        let all = starts(dir.path());
        end(app);
        assert_eq!(run, [all[1]], "{all:?}, {label:?}, {unseen:?}");
        assert!(!label.ends_with(')'), "{label:?}");
    });
}

/// The same, the project closed a second time with the second start's program
/// begun and not landed: what the first start says, landing late, isn't taken
/// for what the second began.
#[test]
fn a_closed_projects_late_start_isnt_taken_for_the_next_ones() {
    with_three(|t| {
        let dir = short_dir();
        claude_in_y(t, dir.path());
        let app = &mut t.app;
        let id = tabs(app).active_info().id.clone();
        close_project(app);
        let going = reached(&dir.path().join("files-gone"));
        let late = hold_next_start(&id);
        reopen(app);
        close_project(app);
        let said = reopen(app);
        assert!(said.contains("reopened"), "premise: {said}");
        drop(going);
        // Nothing lands on the loop meanwhile.
        eventually("the second start's program", || {
            starts(dir.path()).len() == 2
        });
        close_project(app);
        let saved = app.state.closed_projects[0].project.clone();
        let before = app.as_its_starts_left_it(saved).is_err();
        drop(late);
        eventually("both starts to land", || {
            app.apply_pane_starts();
            app.runtime.pane_starts.awaited() == 0
        });
        app.closes().wait();
        let said = reopen(app);
        let opened = said.contains("reopened");
        let mut most = running(dir.path()).len();
        if opened {
            eventually("the tab to land", || {
                pass(app);
                most = most.max(running(dir.path()).len());
                // Landed, its program may have yet to note its start.
                !tabs(app).active().starting()
                    && (most > 0 || tabs(app).active_info().ended.is_some())
            });
        }
        let label = opened.then(|| tabs(app).active_info().shown_with_end());
        let (run, all) = (running(dir.path()), starts(dir.path()));
        if opened {
            end(app);
        }
        assert!(
            before,
            "it says what the second start began, not yet landed"
        );
        assert!(opened, "{said}");
        assert!(most <= 1, "two at once: {all:?}");
        let label = label.unwrap_or_default();
        assert!(
            run.len() == 1 && !label.ends_with(')'),
            "the tab can't be started: {label:?}, {all:?} started, {run:?} runs"
        );
    });
}

/// Project `y` closed with two starts of its one tab in flight, the program of
/// the second begun: the first start, then the second, landed and not taken.
fn closed_on_two_starts(t: &mut Three, dir: &Path) -> Vec<crate::app::pane_starts::PaneStart> {
    claude_in_y(t, dir);
    let app = &mut t.app;
    let id = tabs(app).active_info().id.clone();
    close_project(app);
    let going = reached(&dir.join("files-gone"));
    let late = hold_next_start(&id);
    reopen(app);
    close_project(app);
    reopen(app);
    drop(going);
    eventually("the second start's program", || starts(dir).len() == 2);
    close_project(app);
    let next_one = |app: &mut App, what: &str| {
        let mut landed = Vec::new();
        eventually(what, || {
            landed.extend(app.runtime.pane_starts.drain());
            !landed.is_empty()
        });
        landed
    };
    let second = next_one(app, "the second start to land");
    drop(late);
    let mut landed = next_one(app, "the first start to land");
    landed.extend(second);
    assert_eq!(landed.len(), 2, "premise: the first, then the second");
    landed
}

/// Whichever of the two lands first, the first says nothing of the tab, whose
/// save names the second's program: the tab starts again.
#[test]
fn a_tab_closed_on_its_second_start_starts_again_whichever_lands_first() {
    for first_lands_first in [true, false] {
        with_three(|t| {
            let dir = short_dir();
            let mut landed = closed_on_two_starts(t, dir.path());
            if !first_lands_first {
                landed.reverse();
            }
            let app = &mut t.app;
            app.runtime.pane_starts.put_back(landed);
            app.apply_pane_starts();
            app.closes().wait();
            let said = reopen(app);
            assert!(said.contains("reopened"), "{first_lands_first}: {said}");
            eventually("the tab to land", || {
                pass(app);
                !tabs(app).active().starting()
            });
            let label = tabs(app).active_info().shown_with_end();
            let said = held_text(app);
            end(app);
            assert!(
                !label.ends_with(')'),
                "{first_lands_first}: {label:?}: {said}"
            );
        });
    }
}

/// Another tab here has the closed one's id, as one brought from another spyc's
/// copy of the session does: what the closed tab's start began is still noted, so
/// its project opens again.
#[test]
fn a_closed_tabs_start_is_noted_though_another_tab_has_its_id() {
    with_three(|t| {
        let dir = short_dir();
        claude_in_y(t, dir.path());
        let app = &mut t.app;
        let id = tabs(app).active_info().id.clone();
        close_project(app);
        drop(reached(&dir.path().join("files-gone")));
        reopen(app);
        eventually("its program", || starts(dir.path()).len() == 2);
        close_project(app);
        let other = short_dir();
        app.runtime.jar_place.as_mut().unwrap().binary = built_jar();
        assert!(app.open_pane_tab_in(&marking(other.path()), &t.x_home));
        tabs(app).active_info_mut().id = id;
        eventually("the closed tab's start to land", || {
            app.apply_pane_starts();
            app.runtime.pane_starts.awaited() == 0
        });
        app.closes().wait();
        end(app);
        let saved = app.state.closed_projects[0].project.clone();
        let refused = app.as_its_starts_left_it(saved).err();
        assert!(refused.is_none(), "still being ended: {refused:?}");
    });
}

/// A start of a closed project that has landed, its tab's id another tab's by
/// then: whoever has the tab, the program it began ends, since nothing names it.
#[test]
fn a_closed_projects_program_ends_though_another_tab_has_its_id() {
    with_three(|t| {
        let (dir, other) = (short_dir(), short_dir());
        let app = &mut t.app;
        app.runtime.jar_place.as_mut().unwrap().binary = built_jar();
        leader(app, '2');
        assert!(app.open_pane_tab_in(&hup_ignoring(dir.path()), &t.y_home));
        let id = tabs(app).active_info().id.clone();
        let mut landed = Vec::new();
        eventually("its start to land", || {
            landed.extend(app.runtime.pane_starts.drain());
            !landed.is_empty()
        });
        eventually("its program", || starts(dir.path()).len() == 1);
        close_project(app);
        app.runtime.closed.starts.clear();
        assert!(app.open_pane_tab_in(&marking(other.path()), &t.x_home));
        land(app);
        tabs(app).active_info_mut().id = id;
        app.runtime.pane_starts.put_back(landed);
        app.apply_pane_starts();
        app.closes().wait();
        let run = running(dir.path());
        let _ends = Ends(run.clone());
        end(app);
        assert!(run.is_empty(), "{run:?} runs, and no tab names it");
    });
}

/// A tab whose lease ended, another spyc owning its jar before this one saw
/// it: closed here, or its project closed, that spyc's program runs on.
#[test]
fn a_close_after_a_lapse_leaves_the_next_owners_program_alone() {
    for project in [false, true] {
        with_three(|t| {
            let dir = short_dir();
            let app = &mut t.app;
            app.runtime.jar_place.as_mut().unwrap().binary = built_jar();
            leader(app, '2');
            assert!(app.open_pane_tab_in(&marking(dir.path()), &t.y_home));
            land(app);
            eventually("its program started", || !starts(dir.path()).is_empty());
            let first = starts(dir.path())[0];
            let socket = tabs(app).active().jar_socket().unwrap().to_path_buf();
            let token = token_of(app, &socket);
            tabs(app).active().host.lapse_jar();
            eventually("the jar to have let it go", || owner_none(&socket));
            let other = OtherSpyc::owning(&socket, &token);
            if project {
                close_project(app);
            } else {
                close_tab(app);
            }
            let unseen = app.closes().wait();
            let (ran, owned) = (alive(first), !owner_none(&socket));
            drop(other);
            super::survivors::end_it(first);
            assert!(ran, "project {project}: another spyc's program was ended");
            assert!(owned, "project {project}: its jar was taken from it");
            assert!(unseen.len() <= 1, "{unseen:?}");
        });
    }
}

/// Whether an upgrade in place would wait now, and whether it would say which
/// `/resume` it leaves.
fn upgrade_looks_after_it(app: &mut App, root: &Path) -> (bool, bool) {
    let own = crate::pane::jar::session::OwnJar::named("OTTER", root.join("own.sock"));
    app.runtime.own_jar = Some(own);
    let waits = app.upgrade_too_soon().is_some();
    app.runtime.own_jar = None;
    (waits, !app.resumes_left().is_empty())
}

fn owes_a_resume(app: &mut App) -> bool {
    matches!(
        tabs(app).active_info().pending_resume_send,
        Some(PendingResumeSend::Text { .. })
    )
}

/// A project opened again as its claude's old jar goes, for as long as that
/// takes: an upgrade in place either waits or says which `/resume` to type.
#[test]
fn an_upgrade_as_a_reopened_claude_waits_for_its_old_jar_looks_after_its_resume() {
    with_three(|t| {
        let dir = short_dir();
        claude_in_y(t, dir.path());
        let app = &mut t.app;
        close_project(app);
        let going = reached(&dir.path().join("files-gone"));
        reopen(app);
        eventually("the tab to wait for its jar", || {
            pass(app);
            says_it_waits(&held_text(app))
        });
        let owes = owes_a_resume(app);
        let (waits, says) = upgrade_looks_after_it(app, dir.path());
        drop(going);
        eventually("its program", || {
            pass(app);
            starts(dir.path()).len() == 2 && !tabs(app).active().starting()
        });
        let after = upgrade_looks_after_it(app, dir.path());
        end(app);
        assert!(owes, "premise: a /resume is to come");
        assert!(after.0, "premise: it waits once the program has started");
        assert!(waits || says, "it goes ahead and says nothing");
    });
}

/// Each other way this spyc starts a Claude again, its new jar held: `^a R`,
/// `:hooks on!`, and a `^a R` after a start that failed.
#[test]
fn an_upgrade_waits_for_each_claude_started_again() {
    for way in ["restart", "hooks", "after a failed start"] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let root = std::fs::canonicalize(dir.path()).unwrap();
            let go = root.join("go");
            std::fs::write(&go, "").unwrap();
            let mut app = jar_app(&root, gated_jar(&root), crate::pane::jar::place::HOLD);
            app.state.session_name = Some("OTTER".into());
            let home = root.join("claude-home");
            super::super::claude_home::conversation(&home, &root, SID, "hello", false);
            assert!(app.open_pane_tab_in(&claude_in(&root), &root));
            land(&mut app);
            eventually("claude started", || !starts(&root).is_empty());
            let info = tabs(&mut app).active_info_mut();
            info.claude_home = Some(home);
            info.live_session_id = Some(SID.into());
            let id = info.id.clone();
            if way == "after a failed start" {
                let missing = root.join("no-such-jar");
                let place = app.runtime.jar_place.as_mut().unwrap();
                let binary = std::mem::replace(&mut place.binary, missing);
                app.restart_tab_now(0);
                land(&mut app);
                app.runtime.jar_place.as_mut().unwrap().binary = binary;
                app.state.mode = Mode::Normal;
            }
            std::fs::remove_file(&go).unwrap();
            if way == "hooks" {
                app.restart_claude_tab(&id);
            } else {
                app.restart_tab_now(0);
            }
            let starting = tabs(&mut app).active().starting();
            let owes = owes_a_resume(&mut app);
            let (waits, says) = upgrade_looks_after_it(&mut app, &root);
            std::fs::write(&go, "").unwrap();
            land(&mut app);
            let label = tabs(&mut app).active_info().shown_with_end();
            let later = upgrade_looks_after_it(&mut app, &root).0;
            end(&mut app);
            assert!(starting, "{way}: premise: its jar is held: {label:?}");
            assert!(owes, "{way}: no /resume is to come: {label:?}");
            assert!(waits || says, "{way}: the upgrade goes ahead, unsaid");
            assert!(later, "{way}: it goes ahead once claude has started");
        });
    }
}

/// The same upgrade carried out: the next spyc hands claude its conversation,
/// or the user was told which `/resume` to type. `late`: the old jar goes, and
/// claude starts, once spyc has said what it leaves and before its `exec`, as it
/// may while the upgrade waits for a closing tab (`App::hand_over`).
fn upgraded_as_a_reopened_claude_waits(late: bool) {
    with_three(|t| {
        let dir = short_dir();
        claude_in_y(t, dir.path());
        let app = &mut t.app;
        close_project(app);
        let going = reached(&dir.path().join("files-gone"));
        reopen(app);
        eventually("the tab to wait for its jar", || {
            pass(app);
            says_it_waits(&held_text(app))
        });
        let own = || crate::pane::jar::session::OwnJar::named("OTTER", dir.path().join("own.sock"));
        app.runtime.own_jar = Some(own());
        let older = dir.path().join("older");
        std::fs::write(&older, "").unwrap();
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(&older);
        app.agree_to_installed();
        app.upgrade();
        crate::mcp::leaving_for_upgrade(false);
        let handover = app.take_handover();
        let refused = app.flash_text().unwrap_or_default().to_string();
        let Some(handover) = handover else {
            drop(going);
            land(app);
            end(app);
            println!("late {late}: the upgrade waits: {refused}");
            return;
        };
        let id = app.state.session_id;
        app.release_jars(
            handover.saved,
            crate::handover_fault::Point::UpgradeReleased,
        );
        let told = (app.state.events.iter()).any(|e| e.text.contains("type /resume"));
        let mut going = Some(going);
        if late {
            drop(going.take());
            eventually("claude to start under the spyc that goes", || {
                starts(dir.path()).len() == 2
            });
        }
        let place = app.runtime.jar_place.take();
        assert!(tabs(app).active().host.leave_start(), "premise: it starts");
        std::mem::forget(app.runtime.project_mut().pane_tabs.take());
        let mut next = App::test_app(t.x_home.clone());
        next.runtime.jar_place = place;
        next.set_handed_save(id);
        next.runtime.own_jar = Some(own());
        let fx = next.restore_own_session_here();
        super::super::jar_signals::run(&mut next, fx);
        drop(going);
        let mut patience = crate::patience::Patience::new("the next spyc's tab");
        while tabs(&mut next).active().starting() {
            next.apply_pane_starts();
            patience.tick(|| all_shown(&mut next));
            std::thread::sleep(Duration::from_millis(20));
        }
        let owes = owes_a_resume(&mut next);
        let (all, run) = (starts(dir.path()), running(dir.path()));
        let shown = all_shown(&mut next);
        println!("late {late}: told {told}, owes {owes}, {all:?} started, {run:?} run: {shown}");
        end(&mut next);
        assert!(run.len() <= 1, "two at once: {all:?}");
        assert!(
            run.is_empty() || owes || told,
            "claude has no conversation, unsaid"
        );
    });
}

#[test]
fn an_upgrade_before_a_reopened_claudes_jar_goes_keeps_its_conversation() {
    upgraded_as_a_reopened_claude_waits(false);
}

#[test]
fn an_upgrade_as_a_reopened_claudes_jar_goes_keeps_its_conversation_or_says_so() {
    upgraded_as_a_reopened_claude_waits(true);
}

/// `^a R`, `y`, and what it starts landed, when it starts something.
fn restart_if_it_goes(app: &mut App) {
    app.restart_active_tab();
    if restart_asked(app) {
        app.handle_key(key('y')).unwrap();
    }
    lands(app);
    app.drain_pane_output();
}

/// A stopped tab whose jar is killed: on macOS the terminal's hangup doesn't
/// wake a stopped program, so it stays. Nothing starts beside it, spyc names
/// it, and what spyc says ends it does.
#[test]
fn a_stopped_tab_whose_jar_is_killed_is_named_and_can_be_ended() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let tool = dir.path().join("tool");
        let body = crate::test_programs::notes_its_starts_and_lines();
        crate::fork_lock::write_program(&tool, format!("#!/bin/sh\n{body}\n")).unwrap();
        let (first, socket) = tab_noting_its_pid(&mut app, dir.path(), &tool.display().to_string());
        // All it started stands still with it, and `end_it` ends it alone.
        let _ends = Ends(vec![first]);
        let z = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
        app.set_pane_focus(true);
        app.snapshot_pane_routing();
        let fx = app.handle_key(z).unwrap();
        super::super::jar_signals::run(&mut app, fx);
        let program = rustix::process::Pid::from_raw(first).unwrap();
        eventually("it to stop", || stopped(program));
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let jar = rustix::process::Pid::from_raw(jar).unwrap();
        rustix::process::kill_process(jar, rustix::process::Signal::KILL).unwrap();
        eventually("the tab to say what became of it", || {
            pass(&mut app);
            tabs(&mut app).active_info().ended.is_some()
        });
        // Long enough for a hangup that comes to end it.
        std::thread::sleep(Duration::from_secs(3));
        let outlived = runs(first);
        println!(
            "outlived its jar: {outlived}; before ^a R: {}",
            all_shown(&mut app)
        );
        for _ in 0..2 {
            restart_if_it_goes(&mut app);
        }
        let said = all_shown(&mut app);
        let all = starts(dir.path());
        println!("after ^a R twice: {said}\n{all:?} started");
        let both = running(dir.path()).len();
        if outlived {
            rustix::process::kill_process(program, rustix::process::Signal::TERM).unwrap();
            std::thread::sleep(Duration::from_secs(1));
            println!("runs on after a plain kill: {}", runs(first));
            super::survivors::end_it(first);
            restart_if_it_goes(&mut app);
            println!("then ^a R: {}", all_shown(&mut app));
        }
        end(&mut app);
        assert!(both <= 1, "two at once: {all:?}");
        assert!(
            !outlived || said.contains(&first.to_string()),
            "unnamed: {said}"
        );
    });
}
