//! #2788: `spyc -r` runs a tab's command again only where a quit ended it, as
//! its save says. After any other end the tab comes back ended, and `^a R` or
//! `:start-held` runs it. A shell or an agent stays ended where its save says that
//! it had. `tests/jar_adopt/ended_away.rs` has it by the real
//! binaries.

use super::survivors::end_it;
use super::*;
use crate::app::harness_tests::detach_waits::end_all;
use crate::app::harness_tests::jar_start::type_into;
use crate::app::harness_tests::restore_prompts::session_of;
use crate::proc_group::table::{INITIAL_PID_NS, Whereabouts};
use crate::state::sessions::{Manifest, SavedProgramState, SavedTab};

/// The active tab's name, and how it ended if it has.
pub(super) fn label(app: &mut App) -> String {
    tabs(app).active_info().shown_with_end()
}

/// The session as a spyc that crashes now leaves it, its one tab's program
/// saved as running.
pub(super) fn saved_running(app: &mut App) -> Manifest {
    let mut saved = app.build_manifest();
    left_by_a_gone_spyc(&mut saved);
    let state = saved.projects[0].tabs[0].program_state;
    assert_eq!(state, SavedProgramState::Running, "premise");
    saved
}

/// Restore `saved` and do what the loop does until its tab runs a program, or
/// shows how it ended, on its screen too.
pub(super) fn restore(app: &mut App, saved: &Manifest) {
    app.restore_session(saved);
    settles(app);
}

pub(super) fn settles(app: &mut App) {
    eventually("the tab to run, or to read how it ended", || {
        // `left_by_a_gone_spyc` changes only what was read, so a claim takes the
        // record on the disk for a later save, whose jar is asked off the loop: one
        // that is still there has its tab opened once its answer is taken in.
        let _ = app.apply_sessions_judged();
        app.apply_pane_starts();
        app.drain_pane_output();
        let Some(tabs) = app.runtime.project_mut().pane_tabs.as_mut() else {
            return false;
        };
        tabs.mark_exited();
        let pane = tabs.active();
        // A jar taken back names its program, though that may have ended and its
        // end not be read yet, and the end is read before the screen is parsed.
        let program = pane.process_id().map(|pid| i32::try_from(pid).unwrap());
        !pane.starting()
            && (pane.is_closed() && pane.has_parsed_all()
                || !pane.is_closed() && program.is_some_and(runs))
    });
}

/// The one session on the disk, as a quit left it, that spyc gone.
pub(super) fn the_quits_save() -> Manifest {
    let mut saved = crate::state::sessions::load_manifests();
    assert_eq!(saved.len(), 1, "premise: the quit saved its session");
    let mut saved = saved.remove(0);
    left_by_a_gone_spyc(&mut saved);
    saved
}

/// How the jar at `socket` says its program ended.
fn has_the_end(socket: &Path, exit: &str) {
    eventually("the jar to have the end", || {
        jar_says(socket, "exit").is_some_and(|said| said == exit)
    });
}

/// `:start-held`, answered `y`: the question it asked, if it asked.
fn start_held(app: &mut App) -> Option<String> {
    app.state.flash = None;
    let _ = app.dispatch_command("start-held");
    let Mode::Prompting(prompt) = &app.state.mode else {
        return None;
    };
    let asked = prompt.prefix.clone();
    app.note_frame_drawn(app.runtime.inputs_handled);
    app.runtime.inputs_handled += 1;
    app.handle_key(key('y')).unwrap();
    Some(asked)
}

/// `saved` restored, its tab's start held between the look at its jar and the
/// take-back, until the caller sends.
fn restore_held(app: &mut App, saved: &Manifest) -> std::sync::mpsc::Sender<()> {
    let (go, held) = std::sync::mpsc::channel::<()>();
    let hold = Box::new(move || {
        let _ = held.recv();
    });
    let id = saved.projects[0].tabs[0].pane_id.clone();
    let before = &crate::app::pane_starts::BEFORE_LAUNCH;
    before.lock().unwrap().push((id, hold));
    app.restore_session(saved);
    assert!(tabs(app).active().starting(), "premise: not yet back");
    go
}

/// The jar goes between the restore's look at it and the take-back: that finds
/// no jar, and starts nothing in its place. Nor does the next restore.
#[test]
fn a_command_whose_jar_goes_as_it_is_taken_back_isnt_run_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let saved = saved_running(&mut app);
        crash_away(&mut app, &socket);
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let go = restore_held(&mut app, &saved);
        end_it(first);
        end_it(jar);
        go.send(()).unwrap();
        settles(&mut app);
        assert_eq!(starts(dir.path()), [first], "it ran a second time");
        assert!(
            tabs(&mut app).active_info().ended.is_some(),
            "{}",
            label(&mut app)
        );

        let mut saved = app.build_manifest();
        left_by_a_gone_spyc(&mut saved);
        app.runtime.project_mut().pane_tabs = None;
        restore(&mut app, &saved);
        let said = held_text(&mut app);
        assert_eq!(starts(dir.path()), [first], "the next ran it: {said}");
    });
}

/// A quit as the tab is taken back tells its program to end only where that
/// still runs: one that had ended by itself isn't said to be ended by the quit.
#[test]
fn a_quit_as_an_ended_command_is_taken_back_doesnt_say_it_ended_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let saved = saved_running(&mut app);
        crash_away(&mut app, &socket);
        let go = restore_held(&mut app, &saved);
        end_it(first);
        has_the_end(&socket, "signal 9");
        app.save_session();
        // Let go once the quit has ended the tab's stand-in, so that the start
        // gives up; one let go sooner lands, and is saved as it is.
        let lets_go = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(500));
            go.send(()).unwrap();
        });
        app.run_teardown();
        lets_go.join().unwrap();
        let saved = the_quits_save();
        let state = saved.projects[0].tabs[0].program_state;
        assert_ne!(
            state,
            SavedProgramState::ToldToEnd,
            "the quit ended nothing"
        );
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        restore(&mut app, &saved);
        let said = held_text(&mut app);
        assert_eq!(starts(dir.path()), [first], "it ran again: {said}");
    });
}

/// A signal ends a command with no spyc there, and its tab shows it. Where the save
/// says that a quit told it to end, the signal is the quit's, and it starts again.
/// A shell starts again after either. So it is for a save made as the jar started.
#[test]
fn a_commands_signal_is_a_quits_only_where_the_save_says_so() {
    for command in ["sh", "cat"] {
        for state in [
            SavedProgramState::Running,
            SavedProgramState::Starting,
            SavedProgramState::ToldToEnd,
        ] {
            let told = state == SavedProgramState::ToldToEnd;
            let dir = short_dir();
            crate::state::with_state_root(dir.path(), || {
                let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
                assert!(app.open_pane_tab_in(command, dir.path()));
                land(&mut app);
                let first = tabs(&mut app).active().process_id().unwrap();
                let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
                let mut saved = saved_running(&mut app);
                saved.projects[0].tabs[0].program_state = state;
                crash_away(&mut app, &socket);
                end_it(i32::try_from(first).unwrap());
                has_the_end(&socket, "signal 9");
                restore(&mut app, &saved);
                let (label, now) = (label(&mut app), tabs(&mut app).active().process_id());
                let ended = tabs(&mut app).active().is_closed();
                let again = told || command == "sh";
                assert_eq!(ended, !again, "{command}, {state:?}: {label}");
                if again {
                    assert_ne!(now, Some(first), "{command}: not started again");
                    end(&mut app);
                } else {
                    assert!(label.ends_with("(ended by signal 9)"), "{command}: {label}");
                }
            });
        }
    }
}

/// #2563: a tab whose program had ended when its jar was asked isn't said in the
/// session's log to be taken back as one that runs is: a restart cut off once it
/// had told the program to end starts it again, and a crash leaves it ended.
#[test]
fn the_log_doesnt_say_that_an_ended_program_was_taken_back() {
    for state in [SavedProgramState::ToldToEnd, SavedProgramState::Running] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let (first, socket) = marked_tab(&mut app, dir.path());
            let mut saved = saved_running(&mut app);
            saved.projects[0].tabs[0].program_state = state;
            crash_away(&mut app, &socket);
            end_it(first);
            has_the_end(&socket, "signal 9");
            restore(&mut app, &saved);
            let _ends = Ends(starts(dir.path()));
            app.settle_events();
            let said: Vec<String> = (app.state.events.iter()).map(|e| e.text.clone()).collect();
            let as_running = |t: &&String| t.ends_with("taken back from its jar");
            assert_eq!(said.iter().find(as_running), None, "{state:?}: {said:?}");
            let as_ended = said.iter().any(|t| t.contains("its program had ended"));
            let left_ended = state == SavedProgramState::Running;
            assert_eq!(as_ended, left_ended, "{state:?}: {said:?}");
        });
    }
}

/// A program a quit told to end that runs on is taken back, and is told no
/// more: the save says so, and its next end is its own.
#[test]
fn a_program_taken_back_is_no_longer_told_to_end() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let mut saved = saved_running(&mut app);
        saved.projects[0].tabs[0].program_state = SavedProgramState::ToldToEnd;
        crash_away(&mut app, &socket);
        restore(&mut app, &saved);
        assert!(tabs(&mut app).active().adopted(), "premise: taken back");
        let saved = saved_running(&mut app);
        crash_away(&mut app, &socket);
        end_it(first);
        has_the_end(&socket, "signal 9");
        restore(&mut app, &saved);
        assert_eq!(starts(dir.path()), [first], "its own end read as a quit's");
        assert!(label(&mut app).ends_with("(ended by signal 9)"));
    });
}

/// A spyc before 3.1 may have run it outside a jar, its own child: the save names
/// the program and no jar.
#[test]
fn a_command_an_older_spyc_ran_outside_a_jar_isnt_run_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (mut child, mut tab) = running_command_tab(dir.path());
        tab.jar_socket = None;
        let mut saved = session_of(&[tab]);
        saved.process_table = crate::proc_group::table::here();
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        // It runs on past the spyc that had it.
        restore(&mut app, &saved);
        let said = held_text(&mut app);
        assert!(starts(dir.path()).is_empty(), "beside the first: {said}");
        assert!(tabs(&mut app).active().process_id().is_none(), "{said}");

        child.kill().unwrap();
        child.wait().unwrap();
        app.runtime.project_mut().pane_tabs = None;
        restore(&mut app, &saved);
        let said = held_text(&mut app);
        assert!(starts(dir.path()).is_empty(), "it ran again: {said}");
        assert!(said.contains("ended while no spyc was here"), "{said}");
    });
}

/// `spyc attach` took the tab back, running, and that spyc crashed too:
/// `spyc -r` leaves the command ended.
#[test]
fn a_command_attached_since_isnt_run_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let saved = saved_running(&mut app);
        crash_away(&mut app, &socket);
        app.set_handed_save(Some(saved.id));
        restore(&mut app, &saved);
        assert!(tabs(&mut app).active().adopted(), "premise: taken back");
        let saved = saved_running(&mut app);
        app.set_handed_save(None);
        crash_away(&mut app, &socket);
        end_it(first);
        end_it(jar_says(&socket, "pid").unwrap().parse().unwrap());
        restore(&mut app, &saved);
        let said = held_text(&mut app);
        assert_eq!(starts(dir.path()), [first], "it ran again: {said}");
        assert!(label(&mut app).ends_with("(exit unknown)"), "{said}");
        assert!(said.contains("^a R runs it again"), "{said}");
    });
}

/// A quit's save says that the quit told a program to end, and `spyc -r` runs
/// it again.
#[test]
fn a_quit_says_what_it_ended_and_that_is_run_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _) = marked_tab(&mut app, dir.path());
        app.save_session();
        app.run_teardown();
        assert!(!alive(first), "premise: the quit ended it");
        let saved = the_quits_save();
        let state = saved.projects[0].tabs[0].program_state;
        assert_eq!(state, SavedProgramState::ToldToEnd);

        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.restore_session(&saved);
        app.land_starting_tabs();
        eventually("the command to run again", || starts(dir.path()).len() == 2);
        end(&mut app);
    });
}

/// `:start-held` starts a command left ended, whether its jar had its end or
/// nothing did, each once. Its question says what that may do.
#[test]
fn start_held_offers_a_command_left_ended() {
    for jar_has_it in [true, false] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let (first, socket) = marked_tab(&mut app, dir.path());
            let saved = saved_running(&mut app);
            crash_away(&mut app, &socket);
            let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
            end_it(first);
            if jar_has_it {
                has_the_end(&socket, "signal 9");
            } else {
                end_it(jar);
            }
            restore(&mut app, &saved);
            eventually("the tab to show its end", || {
                app.drain_pane_output();
                matches!(
                    label(&mut app).as_str(),
                    label if label.ends_with("(ended by signal 9)") || label.ends_with("(exit unknown)")
                )
            });
            assert_eq!(starts(dir.path()), [first], "premise: left ended");
            let asked = start_held(&mut app);
            let said = app.flash_text().unwrap_or_default().to_owned();
            assert!(
                asked.is_some_and(|q| q.contains("may do again what it did")),
                "jar has it: {jar_has_it}; it says {said:?}"
            );
            land(&mut app);
            eventually("it to run", || starts(dir.path()).len() == 2);
            assert_eq!(start_held(&mut app), None, "offered while it runs");
            end(&mut app);
            assert_eq!(starts(dir.path()).len(), 2);
        });
    }
}

/// A command that ends while spyc has its tab is no held one.
#[test]
fn start_held_leaves_a_command_that_ended_here() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let saved = saved_running(&mut app);
        crash_away(&mut app, &socket);
        restore(&mut app, &saved);
        assert!(tabs(&mut app).active().adopted(), "premise: taken back");
        end_it(first);
        eventually("the tab to see its end", || {
            app.drain_pane_output();
            tabs(&mut app).active().is_closed()
        });
        assert_eq!(start_held(&mut app), None);
        assert!(!held_text(&mut app).contains("while no spyc was here"));
    });
}

/// The jar has the end: the last screen, and one line under it.
#[test]
fn a_command_whose_jar_has_its_end_shows_its_last_screen() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let done = dir.path().join("done");
        let command = format!(
            "sh -c 'echo $$ >> {}; echo release 212 is live; {}'",
            dir.path().join("pid").display(),
            crate::test_programs::held_until(&done)
        );
        let (first, socket) = tab_noting_its_pid(&mut app, dir.path(), &command);
        let saved = saved_running(&mut app);
        crash_away(&mut app, &socket);
        std::fs::write(&done, "").unwrap();
        has_the_end(&socket, "0");
        restore(&mut app, &saved);
        let said = held_text(&mut app);
        assert_eq!(starts(dir.path()), [first]);
        assert!(label(&mut app).ends_with("(exited 0)"), "{said}");
        let line = "[spyc: this ended while no spyc was here. ^a R runs it again]";
        let (last, _) = said.split_once(line).expect(&said);
        assert!(last.contains("release 212 is live"), "{said}");
    });
}

/// Nothing has the end. The tab says that the machine has restarted only where
/// the save is from an earlier boot.
#[test]
fn a_command_saved_before_a_restart_says_the_machine_restarted() {
    for restarted in [false, true] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let mut saved = session_of(&[command_tab(dir.path())]);
            saved.process_table = crate::proc_group::table::here();
            if restarted {
                saved.process_table.boot = Some(uuid::Uuid::from_u128(1));
                // A machine with no id, or a container, can't tell a boot of its
                // own from another machine: such a session comes back as a copy.
                let table = &mut saved.process_table;
                if table.place.is_none() || table.pid_ns.is_some_and(|ns| ns != INITIAL_PID_NS) {
                    assert_ne!(saved.whereabouts(), Some(Whereabouts::EarlierBoot));
                    return;
                }
            }
            restore(&mut app, &saved);
            let said = held_text(&mut app);
            assert!(starts(dir.path()).is_empty(), "it was run: {said}");
            assert!(said.contains("ended while no spyc was here"), "{said}");
            assert_eq!(
                said.contains("The machine has restarted since"),
                restarted,
                "{said}"
            );
        });
    }
}

/// A tab running [`marking`], saved as it ran, its program and its jar gone.
pub(super) fn command_tab(dir: &Path) -> SavedTab {
    let (mut child, tab) = running_command_tab(dir);
    child.kill().unwrap();
    child.wait().unwrap();
    tab
}

/// A tab running [`marking`], saved as it ran, its jar gone and its program, by
/// the save, one that runs yet: a `cat` leading a group of its own.
fn running_command_tab(dir: &Path) -> (std::process::Child, SavedTab) {
    use std::os::unix::process::CommandExt as _;
    let child = std::process::Command::new("cat")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .process_group(0)
        .fork_spawn()
        .unwrap();
    let program = crate::pane::jar::process_of(child.id()).expect("premise: it runs");
    let mut tab: SavedTab = serde_json::from_value(serde_json::json!({
        "command": marking(dir), "label": "deploy", "cwd": dir, "pane_id": "p",
    }))
    .unwrap();
    tab.jar_socket = Some(dir.join("gone.sock"));
    tab.jar_program = Some(program);
    tab.program_state = SavedProgramState::Running;
    (child, tab)
}

/// A tab whose jar another spyc owns, detached here, its stand-in's end not read
/// yet: a quit tells its program nothing, and its save doesn't say that it did,
/// or the program's own end would read as the quit's.
#[test]
fn a_quit_beside_another_spycs_jar_doesnt_say_it_told_its_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _, _other) = landed_detached(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        app.save_session();
        app.run_teardown();
        assert!(alive(first), "premise: the quit leaves it to that spyc");
        let saved = the_quits_save();
        let state = saved.projects[0].tabs[0].program_state;
        assert_eq!(state, SavedProgramState::Running, "it was told nothing");
    });
}

/// A command started by `:start-held` that has ended since ended here: another
/// `:start-held` leaves it alone.
#[test]
fn a_second_start_held_leaves_what_the_first_started_and_has_ended() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let mut saved = session_of(&[command_tab(dir.path())]);
        saved.process_table = crate::proc_group::table::here();
        restore(&mut app, &saved);
        assert!(start_held(&mut app).is_some(), "premise: left ended");
        land(&mut app);
        eventually("it to run", || starts(dir.path()).len() == 1);
        end_it(starts(dir.path())[0]);
        eventually("the tab to see its end", || {
            app.drain_pane_output();
            tabs(&mut app).active().is_closed()
        });
        assert_eq!(start_held(&mut app), None, "offered again");
        assert_eq!(starts(dir.path()).len(), 1);
    });
}

/// A shell does nothing by itself: one saved as it ran starts again once its
/// program and its jar have gone, whether or not a quit told it to end.
#[test]
fn a_shell_whose_program_has_gone_starts_again() {
    for state in [SavedProgramState::Running, SavedProgramState::ToldToEnd] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut tab = command_tab(dir.path());
            tab.command = "sh".into();
            tab.program_state = state;
            let mut saved = session_of(&[tab]);
            saved.process_table = crate::proc_group::table::here();
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            restore(&mut app, &saved);
            let ended = tabs(&mut app).active().is_closed();
            assert!(!ended, "{state:?}: {}", held_text(&mut app));
            end(&mut app);
        });
    }
}

/// A shell that its spyc saw end stays ended, in the words a command's tab has, and
/// `:start-held` starts it. Its save names what ran. One that names nothing may
/// have run nothing, and one spyc 2.4.1 wrote doesn't say: those start, as ever.
#[test]
fn a_shell_saved_as_ended_stays_ended() {
    for (names_it, state) in [
        (true, SavedProgramState::Ended),
        (false, SavedProgramState::Ended),
        (true, SavedProgramState::WrittenBefore),
    ] {
        let stays = names_it && state == SavedProgramState::Ended;
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut tab = command_tab(dir.path());
            tab.command = "sh".into();
            tab.program_state = state;
            if !names_it {
                tab.jar_program = None;
            }
            let mut saved = session_of(&[tab]);
            saved.process_table = crate::proc_group::table::here();
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            restore(&mut app, &saved);
            let said = held_text(&mut app);
            let ended = tabs(&mut app).active().is_closed();
            assert_eq!(ended, stays, "{names_it}, {state:?}: {said}");
            if stays {
                assert!(said.contains("had ended when spyc last saved"), "{said}");
                assert!(said.contains("^a R runs it again"), "{said}");
                assert!(label(&mut app).ends_with("(exit unknown)"), "{said}");
                assert!(start_held(&mut app).is_some(), "not offered: {said}");
                land(&mut app);
                assert!(tabs(&mut app).active().process_id().is_some());
            }
            end(&mut app);
        });
    }
}

/// Two shells, one ended by its `exit` before the quit and one the quit ended:
/// the first stays ended and the second starts. So it is when each had ended,
/// and the session opens all the same.
#[test]
fn of_two_shells_only_the_one_a_quit_ended_starts_again() {
    for both in [false, true] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            for exits in [true, both] {
                assert!(app.open_pane_tab_in("sh", dir.path()));
                land(&mut app);
                if exits {
                    type_into(&mut app, b"exit 0\r");
                    eventually("the shell to end", || {
                        app.drain_pane_output();
                        tabs(&mut app).mark_exited();
                        tabs(&mut app).active().is_closed()
                    });
                }
            }
            app.save_session();
            app.run_teardown();
            let saved = the_quits_save();
            let states: Vec<_> = (saved.projects[0].tabs.iter())
                .map(|tab| tab.program_state)
                .collect();
            let second = if both {
                SavedProgramState::Ended
            } else {
                SavedProgramState::ToldToEnd
            };
            assert_eq!(states, [SavedProgramState::Ended, second], "premise");

            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            app.restore_session(&saved);
            app.land_starting_tabs();
            let runs: Vec<_> = (tabs(&mut app).tabs().iter())
                .map(|entry| entry.pane.process_id().is_some())
                .collect();
            assert_eq!(runs, [false, !both], "{}", held_text(&mut app));
            end_all(&mut app);
        });
    }
}

/// A tab saved as ended whose jar is still there is asked for its end. A save made
/// meanwhile says that it had ended, so a crash then has no shell started.
#[test]
fn a_save_as_an_ended_shell_is_taken_back_says_it_ended() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        assert!(app.open_pane_tab_in("sh", dir.path()));
        land(&mut app);
        let first = tabs(&mut app).active().process_id().unwrap();
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let mut saved = saved_running(&mut app);
        saved.projects[0].tabs[0].program_state = SavedProgramState::Ended;
        crash_away(&mut app, &socket);
        end_it(i32::try_from(first).unwrap());
        has_the_end(&socket, "signal 9");
        let go = restore_held(&mut app, &saved);
        let meanwhile = app.build_manifest().projects[0].tabs[0].clone();
        go.send(()).unwrap();
        settles(&mut app);
        assert_eq!(meanwhile.program_state, SavedProgramState::Ended);
        assert!(meanwhile.says_it_ran(), "it would be started");
        assert!(tabs(&mut app).active().is_closed(), "it was started");
    });
}
