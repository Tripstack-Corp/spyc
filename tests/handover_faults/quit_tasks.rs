//! Ruling 93: a quit ends the background tasks and the `!` capture as it ends
//! the tabs: asked to end, given a moment to, then killed, one whose jar is
//! still starting too, once its start lands. `:q`, `Q`, `ZZ` and
//! `spyc shutdown` all do. The session a quit saves lists no task it ended.
//!
//! Each task's program answers a poke (`test_programs::answers_pokes_at`),
//! so one that runs on after its jar let spyc go fails the test on that fact
//! (`panics::ran_on_unowned`). How each ended is read from the session's
//! event log: a signal 15 says it was asked, a signal 9 that it was killed.

use super::panics::{plain_with, quit, ran_on_unowned};
use super::*;

/// A script that runs a program answering pokes in its own process, for a
/// `!` command to `exec`.
fn answering_script(world: &World) -> PathBuf {
    let pokes = world.root.join("pokes");
    std::fs::create_dir(&pokes).unwrap();
    let script = world.root.join("task.sh");
    let program = test_programs::answers_pokes_at(&pokes, &world.starts_file());
    std::fs::write(&script, format!("exec {program}\n")).unwrap();
    script
}

/// Type `command` at the `!` prompt through `type_keys`, and wait for its
/// program to start: its pid.
fn run_capture(
    world: &World,
    type_keys: impl Fn(&[u8]),
    command: &str,
    tail: impl Fn() -> String,
) -> i32 {
    let before = world.starts();
    type_keys(format!("!{command}\r").as_bytes());
    let mut started = None;
    eventually(
        "the capture's program starts",
        || {
            started = (world.starts().into_iter())
                .find(|s| !before.contains(s))
                .map(|(pid, _)| pid);
            started.is_some()
        },
        tail,
    );
    started.unwrap()
}

/// Send the capture in front of `a` to the background, as task `id`.
fn background(world: &World, a: &Spyc, id: usize) {
    a.type_keys(b"\x1a");
    let noted = format!("task #{id} backgrounded");
    eventually(
        &noted,
        || noted_by(world, a.pid()).iter().any(|l| l.contains(&noted)),
        || a.tail(),
    );
}

/// Each jar's pid, with its program's.
fn jar_pids(before: &Before) -> Vec<(i32, i32)> {
    (before.jars.iter())
        .map(|(socket, program)| (answered_pid(socket, "pid"), *program))
        .collect()
}

/// Wait for each program of `every` and its jar to end. One that answers a
/// poke once its jar has let spyc go ran on, and fails it at once.
fn all_end(world: &World, every: &[(i32, i32)], said: impl Fn() -> String) {
    let mut poked = Vec::new();
    eventually(
        "every program and its jar ends",
        || {
            if let Some(fact) = ran_on_unowned(world, &mut poked) {
                panic!("{fact}");
            }
            every
                .iter()
                .all(|(jar, program)| !alive(*jar) && !alive(*program))
        },
        || {
            let left: Vec<_> = (every.iter())
                .filter(|(jar, program)| alive(*jar) || alive(*program))
                .collect();
            format!("still running (jar, program): {left:?}\n{}", said())
        },
    );
}

/// Spyc `pid`'s quit noted that `what` ended on `signal`.
fn ended_on(world: &World, pid: i32, what: &str, signal: i32) {
    let noted = noted_by(world, pid);
    let (start, end) = (
        format!("quit: {what} ("),
        format!("ended \u{2014} signal {signal}"),
    );
    assert!(
        noted
            .iter()
            .any(|l| l.contains(&start) && l.ends_with(&end)),
        "the quit didn't note that {what} ended on signal {signal}: {noted:?}"
    );
}

/// The one session saved lists no task's jar.
fn no_task_saved(world: &World) {
    let saved = world.saved();
    assert_eq!(saved.len(), 1, "premise: one session is saved: {saved:?}");
    assert_eq!(
        saved[0].jars, saved[0].tabs,
        "the saved session lists a task the quit ended, so `spyc -r` would say its program may \
         still run"
    );
}

/// A spyc started after the quit offers no jar as one no spyc owns.
fn none_offered(world: &World) {
    let next = Spyc::start_with(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&world.home("next", 0), &world.project("gamma")),
        &[],
        &[("SPYC_DEBUG", "1")],
    );
    let mut said = None;
    eventually(
        "the next spyc's look for jars no spyc owns lands",
        || {
            said = super::detach_window::looked(world);
            said.is_some()
        },
        || next.tail(),
    );
    assert_eq!(
        said.unwrap(),
        format!("{}0", super::detach_window::LOOKED),
        "the next spyc offered a jar the quit left running: {}",
        next.tail()
    );
}

/// `Q` or `ZZ`, and the second press each wants, and `a`'s exit, a success.
/// A press slower than the two seconds spyc gives it only arms the first
/// again, so the pair is typed again now and then.
fn quit_on_presses(a: &mut Spyc, keys: &[u8]) {
    let pair = [keys, keys].concat();
    let mut looks = 0_u32;
    let seen = Arc::clone(&a.seen);
    eventually(
        "spyc quits on two presses",
        || {
            if looks.is_multiple_of(100) {
                a.type_keys(&pair);
            }
            looks += 1;
            a.child.try_wait().unwrap().is_some()
        },
        || squeezed(&String::from_utf8_lossy(&seen.lock().unwrap())),
    );
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
}

/// Two tasks, landed and saved, meet the quit `leave` makes: one that ends
/// when asked, and one that ignores that and is killed.
fn tasks_end_at(leave: impl Fn(&mut Spyc)) {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, _) = plain_with(&world, false, &[]);
    let script = answering_script(&world);
    let run = |command: &str, id| {
        run_capture(&world, |k| a.type_keys(k), command, || a.tail());
        background(&world, &a, id);
    };
    run(&format!("exec sh {}", script.display()), 1);
    run(&format!("trap \"\" TERM; exec sh {}", script.display()), 2);
    let pid = a.pid();
    // Each task's jar listed by a save, so each has landed.
    let before = running(&world, &[(pid, TABS + 2)]);
    let every = jar_pids(&before);
    leave(&mut a);
    all_end(&world, &every, || a.tail());
    ended_on(&world, pid, "task #1", 15);
    ended_on(&world, pid, "task #2", 9);
    no_task_saved(&world);
    none_offered(&world);
    no_check_fired(&world, "a quit with tasks running");
}

#[test]
fn colon_q_ends_the_background_tasks() {
    tasks_end_at(quit);
}

#[test]
fn q_pressed_twice_ends_the_background_tasks() {
    tasks_end_at(|a| quit_on_presses(a, b"Q"));
}

#[test]
fn zz_pressed_twice_ends_the_background_tasks() {
    tasks_end_at(|a| quit_on_presses(a, b"ZZ"));
}

/// `spyc shutdown` of a detached session ends the `!` capture in front in
/// it, whose output its terminal shows, so its start has landed.
#[test]
fn spyc_shutdown_ends_the_capture_in_front() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, tabs) = plain_with(&world, false, &[]);
    a.type_keys(b"\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || format!("{:?}", world.sessions()),
    );
    let session = world.sessions()[0].clone();
    let own = answered_pid(&session, "program_pid");
    let jars: Vec<PathBuf> = tabs.jars.keys().cloned().collect();
    wait_owned(&world, &jars, own);
    let terminal = Terminal::attach(&world, &session);
    eventually(
        "the session draws",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    let script = answering_script(&world);
    run_capture(
        &world,
        |k| terminal.type_keys(k),
        &format!("echo up-$((40+2)); exec sh {}", script.display()),
        || terminal.text(),
    );
    eventually(
        "the capture's output shows",
        || squeezed(&terminal.text()).contains("up-42"),
        || terminal.text(),
    );
    let every: Vec<(i32, i32)> = (world.jars().iter())
        .map(|s| (answered_pid(s, "pid"), answered_pid(s, "program_pid")))
        .collect();
    assert_eq!(every.len(), TABS + 1, "premise: the capture has a jar");
    let home = world.root.join("ha");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_spyc"))
        .args(["shutdown", "-y"])
        .current_dir(&home)
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(world.env(&home))
        .fork_output()
        .unwrap();
    assert!(out.status.success(), "spyc shutdown failed: {out:?}");
    all_end(&world, &every, || log_of(&world, own));
    ended_on(&world, own, "the capture", 15);
    no_task_saved(&world);
    no_check_fired(&world, "a shutdown with a capture running");
}

/// A `:q` while a task's start stands on its worker, its jar owned and its
/// program running (`capture.jar-started`): spyc says it waits, and ends the
/// program once the start lands.
#[test]
fn a_quit_ends_a_task_whose_jar_is_still_starting() {
    let _turn = Turn::take();
    let (world, landing) = World::pausing_spyc_at("capture.jar-started");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, _) = plain_with(&world, false, &[]);
    let script = answering_script(&world);
    run_capture(
        &world,
        |k| a.type_keys(k),
        &format!("exec sh {}", script.display()),
        || a.tail(),
    );
    let mut held = None;
    eventually(
        "the task's start stands on its worker, not yet landed",
        || {
            held = held.take().or_else(|| opened_to_write(&landing));
            held.is_some()
        },
        || a.tail(),
    );
    background(&world, &a, 1);
    let every: Vec<(i32, i32)> = (world.jars().iter())
        .map(|s| (answered_pid(s, "pid"), answered_pid(s, "program_pid")))
        .collect();
    assert_eq!(every.len(), TABS + 1, "premise: the task has a jar");
    let pid = a.pid();
    a.type_keys(b":q\r");
    eventually(
        "spyc asks whether to quit",
        || squeezed(&a.text()).contains("quitanyway?[y/N]"),
        || a.tail(),
    );
    a.type_keys(b"y");
    // Let go only once spyc waits for it, or has left: sooner, the start
    // could land before the quit, and prove nothing.
    let waits = || {
        (noted_by(&world, pid).iter())
            .any(|l| l.contains("quit: waiting for 1 task(s) still starting"))
    };
    eventually(
        "spyc leaves, or notes that it waits for the task still starting",
        || a.child.try_wait().unwrap().is_some() || waits(),
        || format!("spyc noted: {:?}", noted_by(&world, pid)),
    );
    drop(held);
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
    all_end(&world, &every, || a.tail());
    ended_on(&world, pid, "task #1", 15);
    assert!(
        squeezed(&a.text()).contains("waitingfor1task(s)stillstarting,toendthem"),
        "the terminal wasn't told what the quit waited for: {}",
        a.tail()
    );
    no_task_saved(&world);
    none_offered(&world);
    no_check_fired(&world, "a quit while a task's jar starts");
}

/// A `:q` while a task's jar has yet to start its program, and never does
/// (the jar stands at `program-spawn`): the quit gives that start up rather
/// than wait on it, its jar ended and its program never run.
#[test]
fn a_quit_gives_up_a_task_whose_jar_never_starts_its_program() {
    let _turn = Turn::take();
    let world = World::pausing_at("program-spawn");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, tabs) = plain_with(&world, false, &[]);
    let fifo = world.pause_fifo();
    a.type_keys(b"!exec cat\r");
    let mut held = None;
    eventually(
        "the task's jar stands before its program's start",
        || {
            held = held.take().or_else(|| opened_to_write(&fifo));
            held.is_some()
        },
        || a.tail(),
    );
    background(&world, &a, 1);
    let jar = (world.jars().into_iter())
        .find(|s| !tabs.jars.contains_key(s))
        .expect("the task's jar");
    quit(&mut a);
    eventually(
        "the task's jar ends",
        || spyc_jar::lock::state(&jar) == spyc_jar::lock::LockState::Free || !jar.exists(),
        || a.tail(),
    );
    drop(held);
    no_task_saved(&world);
    no_check_fired(&world, "a quit while a task's jar never starts its program");
}
