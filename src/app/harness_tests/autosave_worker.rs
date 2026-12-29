//! The debounced autosave reads and writes off the loop (#2101): each is as slow
//! as the disk, and no key waits for one. The saves still reach the file in the
//! order they were made.

use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use super::jar_start::short_dir;
use super::*;
use crate::fork_lock::Fork;
use crate::fs::atomic::steps_of;

const ID: u64 = 991;

/// An app with a variable to save, in a state directory of its own.
fn with_something_to_save(body: impl FnOnce(&mut App)) {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app_in_jars(std::fs::canonicalize(tmp.path()).unwrap(), &tmp);
        app.state.session_id = Some(ID);
        set(&mut app, "one");
        body(&mut app);
    });
}

fn set(app: &mut App, value: &str) {
    app.dispatch_command(&format!("setenv -p SPYC_AUTOSAVE_TEST={value}"));
}

/// The loop's autosave: the change seen, then its debounce run out, on
/// instants from the start of the app rather than the clock.
fn settle(app: &mut App, ctx: &mut RunCtx) {
    let at = app.view.started_at;
    app.settle_autosave(at, ctx);
    app.settle_autosave(at + Duration::from_secs(3), ctx);
}

#[test]
fn the_loop_waits_for_no_sync_of_an_autosave() {
    with_something_to_save(|app| {
        let on_the_loop = steps_of(|| settle(app, &mut RunCtx::for_test()));
        assert_eq!(on_the_loop, [], "the loop itself wrote the session");
        app.finish_autosave();
        assert_eq!(saved(), "one");
    });
}

/// The variable as the session on disk has it.
fn saved() -> String {
    let manifests = crate::state::sessions::load_manifests();
    let session = manifests.iter().find(|m| m.id == ID).expect("a save");
    let json = serde_json::to_value(session).unwrap();
    json["projects"][0]["env"]["SPYC_AUTOSAVE_TEST"]
        .as_str()
        .expect("the variable, saved")
        .to_string()
}

/// A save in place with an autosave in flight comes after it, whichever the
/// disk would have finished first.
#[test]
fn a_save_in_place_waits_for_the_autosave_in_flight() {
    let quit: fn(&mut App) = App::save_session;
    let kept: fn(&mut App) = |app| assert!(app.autosave_now());
    let released: fn(&mut App) = |app| {
        app.save_released(crate::handover_fault::Point::DetachSaved)
            .expect("a save");
    };
    for (what, save) in [
        ("a quit's", quit),
        ("a restore's", kept),
        ("a handover's", released),
    ] {
        with_something_to_save(|app| {
            settle(app, &mut RunCtx::for_test());
            assert_eq!(app.runtime.autosaves.awaited(), 1, "premise: in flight");
            set(app, "two");
            save(app);
            assert_eq!(
                app.runtime.autosaves.awaited(),
                0,
                "{what} save didn't wait for the autosave before it"
            );
            assert_eq!(saved(), "two", "{what} save");
        });
    }
}

/// A quit with nothing left to save waits too: the autosave in flight may be
/// making the very file that has to say so.
#[test]
fn a_quit_with_nothing_left_overwrites_the_autosave_in_flight() {
    with_something_to_save(|app| {
        settle(app, &mut RunCtx::for_test());
        app.dispatch_command("unsetenv SPYC_AUTOSAVE_TEST");
        assert!(
            !app.state.active_project().env.has_saved(),
            "premise: nothing to restore: {:?}",
            app.flash_text()
        );
        app.save_session();
        let manifests = crate::state::sessions::load_manifests();
        let session = manifests.iter().find(|m| m.id == ID).expect("the session");
        assert!(session.projects[0].env.is_empty(), "{:?}", session.projects);
    });
}

/// A change due while an autosave is in flight waits for it, asking for no
/// wake of its own meanwhile, and is saved once that one has landed.
#[test]
fn one_autosave_is_in_flight_at_a_time() {
    with_something_to_save(|app| {
        let mut ctx = RunCtx::for_test();
        let slow = app
            .runtime
            .autosaves
            .sender_awaited(app.loop_waker(Wake::Autosave));
        settle(app, &mut ctx);
        assert_eq!(app.runtime.autosaves.awaited(), 1, "a second one started");
        assert!(app.runtime.autosave.due.is_some(), "the change was dropped");
        assert!(
            ctx.scheduler.next().is_none(),
            "the loop would spin on a deadline that has passed"
        );
        let _ = slow.send(Err(std::io::Error::other("a full disk")));
        app.apply_autosaves();
        settle(app, &mut ctx);
        app.finish_autosave();
        assert_eq!(saved(), "one");
    });
}

/// A change made while an autosave is in flight isn't in what that one
/// wrote, so its landing doesn't count the change as saved.
#[test]
fn a_change_made_as_an_autosave_is_in_flight_is_saved_after_it() {
    with_something_to_save(|app| {
        let mut ctx = RunCtx::for_test();
        settle(app, &mut ctx);
        assert_eq!(app.runtime.autosaves.awaited(), 1, "premise: in flight");
        set(app, "two");
        app.finish_autosave();
        assert_eq!(
            saved(),
            "one",
            "premise: the first one wrote the first value"
        );
        settle(app, &mut ctx);
        app.finish_autosave();
        assert_eq!(saved(), "two", "the change made meanwhile is unsaved");
    });
}

/// #2539: a tab whose start lands while an autosave is in flight is saved as
/// soon as that one has landed, with no debounce after it: a crash in those two
/// seconds would lose the tab.
#[test]
fn a_start_that_lands_as_an_autosave_is_in_flight_is_saved_right_after_it() {
    with_something_to_save(|app| {
        let mut ctx = RunCtx::for_test();
        settle(app, &mut ctx);
        assert_eq!(app.runtime.autosaves.awaited(), 1, "premise: in flight");
        app.open_landed_tab("cat");
        assert!(app.runtime.autosave.start_landed, "premise: a start landed");
        let at = app.view.started_at + Duration::from_secs(4);
        app.settle_autosave(at, &mut ctx);
        app.finish_autosave();
        app.settle_autosave(at, &mut ctx);
        assert_eq!(
            app.runtime.autosaves.awaited(),
            1,
            "the tab waits unsaved for a debounce"
        );
        app.finish_autosave();
        let manifests = crate::state::sessions::load_manifests();
        let session = manifests.iter().find(|m| m.id == ID).expect("a save");
        assert_eq!(session.projects[0].tabs.len(), 1, "the tab isn't saved");
    });
}

/// A session with a claude tab no hook has named, whose conversation is looked
/// for in a file that answers nothing until told to: a disk as slow as it can
/// be.
fn with_a_slow_disk(body: impl FnOnce(&mut App, std::thread::JoinHandle<()>, Sender<()>)) {
    with_something_to_save(|app| {
        let home = app.state.cur().listing.dir.join("claude");
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        let record = home.join("sessions/1.json");
        let made = std::process::Command::new("mkfifo")
            .arg(&record)
            .fork_status();
        assert!(made.unwrap().success());
        app.state.active_project_mut().pane.agent_hud.claude_home = Some(home);
        app.open_landed_tab("cat");
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.tabs_mut()[0].info.command = "claude".into();
        let (answer, asked) = channel();
        let disk = std::thread::spawn(move || {
            asked.recv().unwrap();
            // Opens once the reader has: only that read waits, not a later one.
            let writer = std::fs::File::options().write(true).open(&record);
            std::fs::remove_file(&record).unwrap();
            drop(writer);
        });
        body(app, disk, answer);
    });
}

/// The loop goes on while the disk doesn't answer an autosave, and a quit
/// waits for it, so what the quit saves is the last word.
#[test]
fn a_quit_saves_over_an_autosave_the_disk_still_holds() {
    with_a_slow_disk(|app, disk, answer| {
        settle(app, &mut RunCtx::for_test());
        assert_eq!(app.runtime.autosaves.awaited(), 1, "premise: in flight");
        assert!(app.runtime.autosaves.is_empty(), "premise: it still reads");
        set(app, "two");
        answer.send(()).unwrap();
        app.save_session();
        disk.join().unwrap();
        assert_eq!(app.runtime.autosaves.awaited(), 0, "the autosave is behind");
        assert_eq!(saved(), "two");
    });
}

/// The pass that an autosave's landing wakes, `secs` into the test. Whether it
/// starts another.
fn lands(app: &mut App, ctx: &mut RunCtx, secs: u64) -> bool {
    app.finish_autosave();
    app.settle_autosave(app.view.started_at + Duration::from_secs(secs), ctx);
    app.runtime.autosaves.awaited() == 1
}

/// #2704: what changes while an autosave waits on a slow disk is saved as that
/// one lands, whatever is left of its debounce: a crash in those two seconds
/// would lose it, late as it is.
#[test]
fn what_changes_while_an_autosave_reads_is_saved_as_that_one_lands() {
    with_a_slow_disk(|app, disk, answer| {
        let mut ctx = RunCtx::for_test();
        settle(app, &mut ctx);
        assert!(app.runtime.autosaves.is_empty(), "premise: it still reads");
        let picks = ["x", "y", "z"].map(|name| app.state.cur().listing.dir.join(name));
        for pick in &picks {
            app.state.cur_mut().picks.insert(pick);
        }
        set(app, "two");
        app.settle_autosave(app.view.started_at + Duration::from_secs(9), &mut ctx);
        assert_eq!(app.runtime.autosaves.awaited(), 1, "two saves at once");
        answer.send(()).unwrap();
        assert!(lands(app, &mut ctx, 10), "it waits for a debounce");
        assert!(!lands(app, &mut ctx, 10), "nothing changed since");
        disk.join().unwrap();
        assert_eq!(saved(), "two");
        let session = crate::state::sessions::load_manifests().remove(0);
        let column = session.projects[0].left_column.as_ref().unwrap();
        assert_eq!(column.picks, picks);
    });
}

/// A session that changes during every save isn't saved over and over: the save
/// made right after another is followed by a debounce, though the change waited
/// longer than that for it to land.
#[test]
fn a_session_that_keeps_changing_is_not_saved_in_a_row_without_end() {
    with_something_to_save(|app| {
        let mut ctx = RunCtx::for_test();
        settle(app, &mut ctx);
        set(app, "two");
        assert!(lands(app, &mut ctx, 10), "the first is followed at once");
        set(app, "three");
        app.settle_autosave(app.view.started_at + Duration::from_secs(11), &mut ctx);
        assert!(!lands(app, &mut ctx, 20), "a third save in a row");
        assert!(ctx.scheduler.next().is_some(), "the change was dropped");
        assert!(!lands(app, &mut ctx, 21), "sooner than the debounce");
        assert!(lands(app, &mut ctx, 22), "it is never saved");
        set(app, "four");
        assert!(
            lands(app, &mut ctx, 23),
            "that one is followed as the first"
        );
        app.finish_autosave();
        assert_eq!(saved(), "four");
    });
}

/// Changes, landed starts, passes, saves in place and a disk that fails and
/// comes back, in any order: one autosave is in flight at a time, none puts an
/// older session over a newer one, no more than two follow each other with no
/// rest, and the last change is saved in the end, with nothing due after it.
#[test]
fn autosaves_in_any_order_keep_theirs_and_come_to_rest() {
    for seed in 1..=12_u64 {
        with_something_to_save(|app| {
            let mut ctx = RunCtx::for_test();
            let sessions = crate::state::sessions::sessions_dir().unwrap();
            let aside = sessions.with_extension("aside");
            let (mut secs, mut value, mut on_disk, mut in_a_row) = (0, 0_u64, 0, 0);
            let mut fails = false;
            let mut rng = seed;
            let mut did = Vec::new();
            let mend = |fails: &mut bool| {
                if std::mem::take(fails) {
                    std::fs::remove_file(&sessions).unwrap();
                    std::fs::rename(&aside, &sessions).unwrap();
                }
            };
            set(app, "0");
            settle(app, &mut ctx);
            app.finish_autosave();
            for _ in 0..60 {
                rng = rng.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let step = (rng >> 33) % 14;
                did.push(step);
                match step {
                    0..=3 => {
                        value += 1;
                        set(app, &value.to_string());
                    }
                    4..=5 => app.runtime.autosave.start_landed = true,
                    6..=9 => {
                        secs += 1;
                        in_a_row = 0;
                    }
                    10 if !fails => {
                        app.finish_autosave();
                        std::fs::rename(&sessions, &aside).unwrap();
                        std::fs::write(&sessions, "in the way").unwrap();
                        fails = true;
                    }
                    10 => {
                        app.finish_autosave();
                        mend(&mut fails);
                    }
                    11 => {
                        app.finish_autosave();
                        assert_eq!(app.autosave_now(), !fails, "{seed}: {did:?}");
                    }
                    _ => app.finish_autosave(),
                }
                let before = app.runtime.autosaves.awaited();
                // A start that landed is saved with no rest, each once.
                let for_a_start = app.runtime.autosave.start_landed;
                app.settle_autosave(
                    app.view.started_at + Duration::from_secs(10 + secs),
                    &mut ctx,
                );
                let out = app.runtime.autosaves.awaited();
                assert!(out <= 1, "two at once, {seed}: {did:?}");
                if !for_a_start {
                    in_a_row += out - before;
                }
                assert!(in_a_row <= 2, "saved without a rest, {seed}: {did:?}");
                if !fails && out == 0 {
                    let now = saved().parse::<u64>().unwrap();
                    assert!(now >= on_disk, "an older one last, {seed}: {did:?}");
                    on_disk = now;
                }
            }
            app.finish_autosave();
            mend(&mut fails);
            for later in [100, 200, 300] {
                lands(app, &mut ctx, secs + later);
            }
            app.finish_autosave();
            assert_eq!(saved(), value.to_string(), "{seed}: {did:?}");
            assert!(!lands(app, &mut ctx, secs + 400), "{seed}: {did:?}");
            assert!(ctx.scheduler.next().is_none(), "due with nothing to save");
        });
    }
}

/// A tab closed while an autosave reads is in what that one writes, as it was
/// there when it was due, and the next one leaves it out.
#[test]
fn a_tab_closed_while_an_autosave_reads_is_left_out_of_the_next() {
    with_a_slow_disk(|app, disk, answer| {
        let tabs = || {
            let manifests = crate::state::sessions::load_manifests();
            let session = manifests.iter().find(|m| m.id == ID).expect("a save");
            session.projects[0].tabs.len()
        };
        let mut ctx = RunCtx::for_test();
        settle(app, &mut ctx);
        app.close_active_tab_now();
        answer.send(()).unwrap();
        app.finish_autosave();
        disk.join().unwrap();
        assert_eq!(tabs(), 1, "premise: the draft had it");
        settle(app, &mut ctx);
        app.finish_autosave();
        assert_eq!(tabs(), 0, "the closed tab stays saved");
    });
}

/// How many tabs the burst below starts at once.
const BURST: usize = 20;

/// #2539: starts that land are saved without the debounce, once the last under
/// way has landed: one save for a burst of them, on the worker.
#[test]
fn a_burst_of_starts_is_saved_once_as_its_last_lands() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let hold = crate::pane::jar::place::HOLD;
        let mut app = super::jar_start::jar_app(dir.path(), super::jar_start::built_jar(), hold);
        for _ in 0..BURST {
            assert!(app.open_pane_tab_in("cat", dir.path()));
        }
        super::jar_start::eventually("every start to finish", || {
            app.runtime.pane_starts.len() == BURST
        });
        let mut ctx = RunCtx::for_test();
        let at = app.view.started_at;
        let mut saves = 0;
        for (landed, start) in app.runtime.pane_starts.drain().into_iter().enumerate() {
            app.runtime.pane_starts.land(start);
            assert!(app.apply_pane_starts());
            let on_the_loop = steps_of(|| app.settle_autosave(at, &mut ctx));
            assert_eq!(on_the_loop, [], "the loop itself wrote the session");
            saves += app.runtime.autosaves.awaited();
            let last = landed + 1 == BURST;
            assert_eq!(saves, usize::from(last), "saves by landing {landed}");
        }
        app.finish_autosave();
        app.settle_autosave(at, &mut ctx);
        assert_eq!(app.runtime.autosaves.awaited(), 0, "nothing changed since");
        let tabs = super::jar_start::tabs(&mut app);
        for tab in tabs.tabs_mut() {
            tab.pane.shutdown_reporting(Duration::from_secs(10), || {});
        }
    });
}

/// #2539: a `!` capture's start is saved as it lands, not at the debounce,
/// and so is a background task's: a crash in between would leave its program
/// running in a jar no save names.
#[test]
fn a_capture_or_task_is_saved_as_its_start_lands() {
    for background in [false, true] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let hold = crate::pane::jar::place::HOLD;
            let mut app =
                super::jar_start::jar_app(dir.path(), super::jar_start::built_jar(), hold);
            let mut ctx = RunCtx::for_test();
            let at = app.view.started_at;
            app.start_capture("exec cat", "cat", "cat");
            if background {
                app.background_capture();
            }
            app.settle_autosave(at, &mut ctx);
            assert_eq!(app.runtime.autosaves.awaited(), 0, "premise: no jar yet");
            super::jar_start::eventually("the capture's start to finish", || {
                app.runtime.capture_starts.len() == 1
            });
            assert!(app.apply_capture_starts());
            app.settle_autosave(at, &mut ctx);
            let saves = app.runtime.autosaves.awaited();
            assert_eq!(saves, 1, "it waits for the debounce (a task: {background})");
            app.finish_autosave();
            let runtime = &mut app.runtime;
            let host = if background {
                &mut runtime.background_tasks.tasks[0].host
            } else {
                &mut runtime.pending_capture.as_mut().unwrap().host
            };
            let jar = host.jar_socket().expect("premise: it runs in a jar");
            let saved = crate::state::sessions::load_manifests();
            let named: Vec<_> = (saved.iter().flat_map(|m| &m.tasks))
                .map(|task| task.jar_socket.as_path())
                .collect();
            assert_eq!(named, [jar], "(a task: {background})");
            host.shutdown(Duration::from_millis(500));
        });
    }
}
