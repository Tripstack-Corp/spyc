//! A program still being taken back as its tab closes is ended in its own jar
//! (`jar::LeftJar`): only that tab's, in the jar its record names, never one
//! another spyc owns or an open tab has.

use super::super::super::pane_tabs::TabSlot;
use super::*;
use crate::pane::jar::LeftJar;

/// The jar `saved` names, as a start of its tab leaves it.
fn left(app: &App, saved: &crate::state::sessions::SavedTab) -> LeftJar {
    LeftJar {
        socket: saved.jar_socket.clone().unwrap(),
        process: saved.jar_process,
        program: None,
        tokens: app.runtime.jar_place.as_ref().unwrap().tokens.clone(),
    }
}

/// `left`'s end is asked for, and says whether its program `ended`.
fn ends(left: &LeftJar, ended: bool) {
    assert_eq!(left.end_its_program(END, || None).unwrap(), ended);
}

/// A tab whose spyc crashed: its program, and its save, the jar's process in
/// it.
fn crashed(app: &mut App, dir: &Path) -> (i32, crate::state::sessions::SavedTab) {
    let (program, socket) = marked_tab(app, dir);
    let mut saved = saved_tab(app, dir, &socket);
    let jar = jar_says(&socket, "pid").unwrap().parse().unwrap();
    saved.jar_process = crate::pane::jar::process_of(jar);
    assert!(saved.jar_process.is_some(), "premise: the jar's process");
    crash_away(app, &socket);
    (program, saved)
}

fn restore(app: &mut App, dir: &Path, saved: &crate::state::sessions::SavedTab) {
    assert!(app.spawn_pane_tab(
        &saved.command,
        dir,
        TabSlot::Append,
        None,
        Some(saved),
        None
    ));
}

fn jar_of(saved: &crate::state::sessions::SavedTab) -> rustix::process::Pid {
    let pid = i32::try_from(saved.jar_process.unwrap().pid).unwrap();
    rustix::process::Pid::from_raw(pid).unwrap()
}

fn close(app: &mut App) {
    app.close_active_tab();
    if matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::ClosePane)) {
        app.handle_key(key('y')).unwrap();
    }
}

#[test]
fn a_left_jars_program_is_ended_in_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, saved) = crashed(&mut app, dir.path());
        ends(&left(&app, &saved), true);
        assert!(!alive(program), "its program runs on");
    });
}

/// The record names another process than the jar at that socket now.
#[test]
fn a_jar_that_is_another_process_than_the_record_names_is_left_alone() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, saved) = crashed(&mut app, dir.path());
        // One that runs, and one that has gone, whose pid this jar has since.
        let runs = crate::pane::jar::process_of(std::process::id()).unwrap();
        let jar = saved.jar_process.unwrap();
        let gone = crate::state::sessions::JarProcess {
            started: jar.started + 1_000_000,
            exact: crate::proc_group::Exact::default(),
            ..jar
        };
        for (process, ended) in [(runs, false), (gone, true)] {
            let left = LeftJar {
                process: Some(process),
                ..left(&app, &saved)
            };
            ends(&left, ended);
            assert!(alive(program), "another tab's program was ended");
        }
        ends(&left(&app, &saved), true);
    });
}

#[test]
fn a_left_jar_another_spyc_owns_is_left_alone() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, saved) = crashed(&mut app, dir.path());
        let left = left(&app, &saved);
        let other = OtherSpyc::owning(&left.socket, &token_of(&app, &left.socket));
        ends(&left, false);
        assert!(alive(program), "another spyc's program was ended");
        drop(other);
        ends(&left, true);
    });
}

/// The tab closes while its jar, stopped, holds the take-back up: once the
/// jar runs again the program ends, with no tab to say so.
#[test]
fn a_tab_closed_while_its_jar_is_silent_ends_its_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, saved) = crashed(&mut app, dir.path());
        let jar = jar_of(&saved);
        stop(jar);
        restore(&mut app, dir.path(), &saved);
        assert!(tabs(&mut app).active().starting(), "premise: it waits");
        close(&mut app);
        assert!(
            app.runtime.project().pane_tabs.is_none(),
            "premise: the tab closed"
        );
        rustix::process::kill_process(jar, rustix::process::Signal::CONT).unwrap();
        land(&mut app);
        assert!(
            app.closes().wait().is_empty(),
            "its program wasn't seen to end"
        );
        assert!(!alive(program), "its program runs on");
        assert_eq!(starts(dir.path()), vec![program], "it started again");
    });
}

/// A start whose tab is gone, for a jar an open tab has since, as a restart
/// in its place does: that tab keeps the program, which ends once no tab has
/// the jar.
#[test]
fn a_start_no_tab_wants_leaves_a_jar_an_open_tab_has() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, saved) = crashed(&mut app, dir.path());
        restore(&mut app, dir.path(), &saved);
        land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "premise: taken back");
        let unwanted = |app: &App| {
            let left = Some(("tab x".to_string(), left(app, &saved)));
            app.end_unwanted_start(Err(anyhow::anyhow!("the tab closed")), left);
            assert!(app.closes().wait().is_empty(), "named as not seen to end");
        };
        unwanted(&app);
        assert!(alive(program), "the open tab's program was ended");
        crash_away(&mut app, saved.jar_socket.as_ref().unwrap());
        unwanted(&app);
        assert!(!alive(program), "its program runs on");
    });
}

/// A tab closed as its jar's lease ends, that jar answering nothing: a quit
/// names it and its jar, as its program may run on.
#[test]
fn a_tab_closed_as_its_lease_ends_whose_jar_is_silent_is_named() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, socket) = marked_tab(&mut app, dir.path());
        let jar = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let jar = rustix::process::Pid::from_raw(jar).unwrap();
        stop(jar);
        tabs(&mut app).active().host.lapse_jar();
        close(&mut app);
        let unseen = app.closes().wait();
        rustix::process::kill_process(jar, rustix::process::Signal::CONT).unwrap();
        let [named] = &unseen[..] else {
            panic!("named otherwise than once: {unseen:?}");
        };
        for part in [program.to_string(), socket.display().to_string()] {
            assert!(named.what.contains(&part), "{part} isn't named: {named:?}");
        }
        super::survivors::end_it(program);
    });
}

/// A tab whose start failed once its program ran: a stand-in that names the
/// program and, by its start, the jar, told to end and not gone yet. The tab
/// before it had no jar there: a first start, or one of a tab left ended (#2788).
fn failed_once_it_ran(app: &mut App, dir: &Path) -> i32 {
    let (first, socket, jar) = hup_tab(app, dir);
    let process = |pid: i32| crate::pane::jar::process_of(pid.unsigned_abs());
    let left = crate::pane::earlier::LeftToEnd {
        jar: process(jar.as_raw_nonzero().get()),
        program: process(first),
    };
    assert!(left.jar.is_some(), "premise: the jar's process");
    let program = left.program.expect("premise: the program runs");
    crash_away(app, &socket);
    let size = (24, 80);
    let why = crate::pane::jar::ended("its start failed", crate::pane::jar::Lost::Unstarted, size);
    let mut pane = crate::pane::Pane::standing_in(why, false, size, app.make_pane_wake()).unwrap();
    pane.host.forget.leaves(left, socket);
    pane.host.forget.forget();
    pane.host.set_told_to_end(true);
    pane.host.keep_looking_for(program);
    let info = crate::pane::tabs::TabInfo::new(&hup_ignoring(dir), dir);
    let entry = crate::pane::tabs::TabEntry::new(pane, info);
    app.put_in_slot(entry, TabSlot::Append);
    first
}

/// `^a R` ends that program in its jar and starts the tab, as it does for any
/// tab whose jar still holds one, and never gives a `kill` for it.
#[test]
fn a_restart_after_a_start_that_failed_ends_what_it_left_in_its_jar() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let first = failed_once_it_ran(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        super::survivors::starts_one_copy(&mut app, dir.path(), first);
        assert!(!runs(first), "started beside it");
    });
}
