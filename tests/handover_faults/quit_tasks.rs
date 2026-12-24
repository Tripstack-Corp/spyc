//! Ruling 93: a quit ends the background tasks and the `!` capture as it ends
//! the tabs: asked to end, given a moment to, then killed, one whose jar is
//! still starting too, once its start lands. `:q`, `Q`, `ZZ` and
//! `spyc shutdown` all do. The session a quit saves lists no task it ended.
//!
//! Each task's program answers a poke (`test_programs::answers_pokes_at`),
//! so one that runs on after its jar let spyc go fails the test on that fact
//! (`panics::ran_on_unowned`). How each ended is read from the session's
//! event log: a signal 15 says it was asked, a signal 9 that it was killed.
//!
//! Each quit is made of programs that print without end too, beside tabs
//! that ignore the ask: what spyc has yet to take of their output must not
//! keep their exits from it, or their jars, which wait for that to be read,
//! stay for good.

use super::panics::{plain_in, quit, ran_on_unowned};
use super::*;

/// What a task or the capture that a quit ends prints.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Prints {
    /// Nothing: it answers pokes.
    Nothing,
    /// [`LOUD_LINE`], for ever, as fast as its terminal takes it.
    WithoutEnd,
}

/// The line a program that prints without end repeats.
const LOUD_LINE: &str = "a-line-of-a-loud-program";

/// A script that runs such a program in its own process, for a `!` command
/// to `exec`.
pub fn script(world: &World, prints: Prints) -> PathBuf {
    let script = world.root.join("task.sh");
    let starts = world.starts_file();
    let body = match prints {
        Prints::Nothing => {
            let pokes = world.root.join("pokes");
            std::fs::create_dir_all(&pokes).unwrap();
            format!(
                "exec {}\n",
                test_programs::answers_pokes_at(&pokes, &starts)
            )
        }
        Prints::WithoutEnd => format!(
            "echo $$ $(pwd -P) >> {} || exit 1\nexec yes {LOUD_LINE}\n",
            starts.display()
        ),
    };
    std::fs::write(&script, body).unwrap();
    script
}

/// The `!` command of a task that prints without end, for a handover to keep.
pub fn loud_command(world: &World) -> String {
    format!("exec sh {}", script(world, Prints::WithoutEnd).display())
}

/// The task of [`loud_command`] prints on for a spyc that takes its output.
/// With an owner, its jar reads no more of the program than a window past
/// what the owner took, so the program can print this much, far past what
/// every buffer between them holds, only while a spyc goes on taking it.
pub fn prints_on(world: &World) {
    const MUCH: u64 = 64 << 20;
    let task = (world.jars().into_iter())
        .find(|s| described(s, "program").is_some_and(|p| p.contains("task.sh")))
        .expect("the task's jar");
    let printed = || {
        let log = described(&task, "log")?;
        let (before, _) = log.split_once(" printed")?;
        before.rsplit(' ').next()?.parse::<u64>().ok()
    };
    let from = std::cell::Cell::new(None);
    eventually(
        "the kept task prints on, its output taken",
        || {
            if pid_of(&task, "owner_pid").is_none() {
                from.set(None);
                return false;
            }
            let Some(now) = printed() else { return false };
            from.set(from.get().or(Some(now)));
            from.get().is_some_and(|from| now >= from + MUCH)
        },
        || {
            format!(
                "from {:?} to {:?} bytes, its owner {:?}",
                from.get(),
                printed(),
                described(&task, "owner_pid")
            )
        },
    );
}

/// A plain spyc for a quit beside programs that print so: beside those that
/// print without end, each tab's program ignores the ask to end, so the
/// quit takes each its moment while the output waits.
fn plain_beside(world: &World, prints: Prints) -> (Spyc, Before) {
    let home = world.home("ha", TABS);
    if prints == Prints::WithoutEnd {
        configure(world, &home, true);
    }
    plain_in(world, &home, false, &[])
}

/// Have `home` open [`TABS`] tabs that ignore the ask to end, everything run
/// in jars as `jars` says.
fn configure(world: &World, home: &Path, jars: bool) {
    let tab = format!(
        "sh -c 'trap \"\" TERM; echo $$ $(pwd -P) >> {} || exit 1; exec cat'",
        world.starts_file().display()
    );
    let config = format!("[pane]\njars = {jars}\ntabs = {:?}\n", vec![tab; TABS]);
    std::fs::write(home.join(".spycrc.toml"), config).unwrap();
}

/// Type `command` at the `!` prompt through `type_keys`, and wait for its
/// program to start: its pid.
pub fn run_capture(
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
pub fn background(world: &World, a: &Spyc, id: usize) {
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
pub fn no_task_saved(world: &World) {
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

/// Two tasks that print so, landed and saved, meet the quit `leave` makes:
/// one that ends when asked, and one that ignores that and is killed.
fn tasks_end_at(prints: Prints, leave: impl Fn(&mut Spyc)) {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, _) = plain_beside(&world, prints);
    let script = script(&world, prints);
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
    ended_on(&world, pid, "task #1", 15);
    ended_on(&world, pid, "task #2", 9);
    all_end(&world, &every, || a.tail());
    no_task_saved(&world);
    none_offered(&world);
    no_check_fired(&world, "a quit with tasks running");
}

#[test]
fn colon_q_ends_the_background_tasks() {
    tasks_end_at(Prints::Nothing, quit);
}

#[test]
fn colon_q_ends_background_tasks_that_print_without_end() {
    tasks_end_at(Prints::WithoutEnd, quit);
}

/// With `[pane] jars = false` each task runs on a PTY of spyc's own. macOS
/// holds a program there in its exit until its terminal's output is read,
/// and the loop that took it has stopped, so there this quit hung.
#[test]
fn colon_q_ends_tasks_without_jars_that_print_without_end() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let home = world.home("ha", 0);
    configure(&world, &home, false);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let mut a = Spyc::start_with(&world, spyc, (&home, &world.project("alpha")), &[], &[]);
    a.wait_drawn("alpha-files.txt");
    eventually(
        "each tab's program starts",
        || world.starts().len() == TABS,
        || a.tail(),
    );
    let script = script(&world, Prints::WithoutEnd);
    for (id, asked) in [(1, ""), (2, "trap \"\" TERM; ")] {
        let command = format!("{asked}exec sh {}", script.display());
        run_capture(&world, |k| a.type_keys(k), &command, || a.tail());
        background(&world, &a, id);
    }
    let programs: Vec<i32> = world.starts().iter().map(|(pid, _)| *pid).collect();
    assert_eq!(programs.len(), TABS + 2, "premise: each program runs");
    assert!(world.jars().is_empty(), "premise: none in a jar");
    let pid = a.pid();
    quit(&mut a);
    eventually(
        "every program ends",
        || !programs.iter().any(|p| alive(*p)),
        || format!("{programs:?}: {}", a.tail()),
    );
    // Linux names a signal without its number.
    let noted = noted_by(&world, pid);
    for (task, ends) in [
        ("task #1", ["signal 15", "Terminated"]),
        ("task #2", ["signal 9", "Killed"]),
    ] {
        assert!(
            (noted.iter())
                .filter(|l| l.contains(&format!("quit: {task} (")))
                .any(|l| ends
                    .iter()
                    .any(|e| l.ends_with(&format!(" ended \u{2014} {e}")))),
            "the quit didn't note that {task} ended on {}: {noted:?}",
            ends[0]
        );
    }
    no_check_fired(&world, "a quit with tasks running without jars");
}

#[test]
fn q_pressed_twice_ends_the_background_tasks() {
    tasks_end_at(Prints::Nothing, |a| quit_on_presses(a, b"Q"));
}

#[test]
fn zz_pressed_twice_ends_the_background_tasks() {
    tasks_end_at(Prints::Nothing, |a| quit_on_presses(a, b"ZZ"));
}

/// `spyc shutdown` of a detached session ends the `!` capture in front in
/// it, whose output its terminal shows, so its start has landed.
#[test]
fn spyc_shutdown_ends_the_capture_in_front() {
    shutdown_ends_the_capture(Prints::Nothing);
}

#[test]
fn spyc_shutdown_ends_a_capture_in_front_that_prints_without_end() {
    shutdown_ends_the_capture(Prints::WithoutEnd);
}

fn shutdown_ends_the_capture(prints: Prints) {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, tabs) = plain_beside(&world, prints);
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
    let script = script(&world, prints);
    run_capture(
        &world,
        |k| terminal.type_keys(k),
        &format!("echo up-$((40+2)); exec sh {}", script.display()),
        || terminal.text(),
    );
    eventually(
        "the capture's output shows",
        || {
            let shown = squeezed(&terminal.text());
            shown.contains("up-42") || shown.contains(LOUD_LINE)
        },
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
    ended_on(&world, own, "the capture", 15);
    all_end(&world, &every, || log_of(&world, own));
    no_task_saved(&world);
    no_check_fired(&world, "a shutdown with a capture running");
}

/// A `:q` while a task's start stands on its worker, its jar owned and its
/// program running (`capture.jar-started`): spyc says it waits, and ends the
/// program once the start lands.
#[test]
fn a_quit_ends_a_task_whose_jar_is_still_starting() {
    quit_ends_a_starting_task(Prints::Nothing);
}

/// Nothing takes that task's output before its start lands.
#[test]
fn a_quit_ends_a_task_still_starting_that_prints_without_end() {
    quit_ends_a_starting_task(Prints::WithoutEnd);
}

fn quit_ends_a_starting_task(prints: Prints) {
    let _turn = Turn::take();
    let (world, landing) = World::pausing_spyc_at("capture.jar-started");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, _) = plain_beside(&world, prints);
    let script = script(&world, prints);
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
    ended_on(&world, pid, "task #1", 15);
    all_end(&world, &every, || a.tail());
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
    let (mut a, tabs) = plain_beside(&world, Prints::Nothing);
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

/// How a terminal with the kitty keyboard protocol sends `^\`.
const KITTY_CTRL_BACKSLASH: &[u8] = b"\x1b[92;5u";

/// The `!` capture in front, printing so, is killed with `key`: its program
/// ends and its jar too, spyc's tabs running on.
fn kills_the_capture(prints: Prints, jars: bool, key: &[u8]) {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let home = world.home("ha", 0);
    configure(&world, &home, jars);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let a = Spyc::start_with(&world, spyc, (&home, &world.project("alpha")), &[], &[]);
    a.wait_drawn("alpha-files.txt");
    let ours = if jars { TABS } else { 0 };
    eventually(
        "each tab's program starts",
        || world.starts().len() == TABS && world.jars().len() == ours,
        || a.tail(),
    );
    let tabs = world.jars();
    let script = script(&world, prints);
    let program = run_capture(
        &world,
        |k| a.type_keys(k),
        &format!("echo up-$((40+2)); exec sh {}", script.display()),
        || a.tail(),
    );
    // Its output shows, so its start has landed.
    eventually(
        "the capture's output shows",
        || {
            let shown = squeezed(&a.text());
            shown.contains("up-42") || shown.contains(LOUD_LINE)
        },
        || a.tail(),
    );
    let jar = (world.jars().iter())
        .find(|s| !tabs.contains(s))
        .map(|s| answered_pid(s, "pid"));
    assert_eq!(jar.is_some(), jars, "premise: the capture's jar");
    a.type_keys(key);
    eventually(
        "the killed capture's program and its jar end",
        || !alive(program) && jar.is_none_or(|j| !alive(j)),
        || {
            format!(
                "its program {program} runs: {}; its jar {jar:?} runs: {}; {}",
                alive(program),
                jar.is_some_and(alive),
                a.tail()
            )
        },
    );
    assert!(alive(a.pid()), "spyc ended with it: {}", a.tail());
    let tabs_run = (world.starts().into_iter()).filter(|(pid, _)| *pid != program && alive(*pid));
    assert_eq!(tabs_run.count(), TABS, "a tab's program ended with it");
    no_check_fired(&world, "a capture killed");
}

/// #2467: what the program printed and nobody read must not keep its exit
/// from spyc, or its jar waits for that to be read, for good.
#[test]
fn a_killed_captures_jar_ends_while_the_program_prints() {
    kills_the_capture(Prints::WithoutEnd, true, KITTY_CTRL_BACKSLASH);
}

/// Without a jar, macOS holds the program in its exit until its terminal's
/// output is read.
#[test]
fn a_killed_capture_without_a_jar_ends_while_it_prints() {
    kills_the_capture(Prints::WithoutEnd, false, KITTY_CTRL_BACKSLASH);
}

/// #2466: a terminal without the kitty keyboard protocol sends `^\` as one
/// byte, which reaches spyc as `Ctrl+4`.
#[test]
fn the_plain_byte_for_ctrl_backslash_kills_a_capture() {
    kills_the_capture(Prints::Nothing, true, b"\x1c");
}

/// What `a` left on the terminal once its screen had gone.
fn last_line(a: &Spyc) -> String {
    let text = a.text();
    let from = text
        .rfind("\x1b[?1049l")
        .expect("premise: it left its screen");
    text[from..].to_string()
}

/// Run a task in `a`, saved with its session, and quit: `a`'s last line.
fn quit_with_a_task(world: &World, a: &mut Spyc) -> String {
    let command = format!("exec sh {}", script(world, Prints::Nothing).display());
    run_capture(world, |k| a.type_keys(k), &command, || a.tail());
    background(world, a, 1);
    eventually(
        "the task is saved",
        || {
            let saved = world.saved();
            (saved.iter()).any(|m| m.pid == Some(a.pid()) && m.jars.len() == 1)
        },
        || a.tail(),
    );
    quit(a);
    last_line(a)
}

/// #2501: a quit that ends the only task of a session with no tab keeps the
/// session when it has two projects and a name the user gave, made here or
/// brought back by `spyc -r`, and says it is saved. Its first fix removed the
/// file and said that what it had to restore had ended.
#[test]
fn colon_q_keeps_a_named_session_of_two_projects_whose_task_it_ends() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (home, alpha, beta) = (
        world.home("ha", 0),
        world.project("alpha"),
        world.project("beta"),
    );
    let kept = |when: &str, said: &str| {
        let names: Vec<String> = world.saved().into_iter().map(|m| m.name).collect();
        assert_eq!(names, ["WORKSHOP"], "{when}, the session went: {said:?}");
        assert!(
            said.contains("session saved") && said.contains("restore with spyc -r"),
            "{when}, its last line: {said:?}"
        );
    };
    let mut a = Spyc::start_with(&world, spyc, (&home, &alpha), &[], &[]);
    a.wait_drawn("alpha-files.txt");
    a.type_keys(b" n\x15");
    a.type_keys(format!("{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    a.type_keys(b":name WORKSHOP\r");
    let said = quit_with_a_task(&world, &mut a);
    kept("made here", &said);

    let elsewhere = world.project("gamma");
    let mut b = Spyc::start_with(&world, spyc, (&home, &elsewhere), &["-r"], &[]);
    eventually("the picker", || b.text().contains("WORKSHOP"), || b.tail());
    b.type_keys(b"1");
    b.wait_drawn("beta-files.txt");
    let said = quit_with_a_task(&world, &mut b);
    kept("brought back", &said);
    no_check_fired(&world, "a quit that keeps its session");
}

/// #2501: a session that only ever had the task a quit ends isn't left in the
/// list, and no `spyc -r` is offered.
#[test]
fn colon_q_leaves_no_session_that_only_had_the_task_it_ends() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let home = world.home("ha", 0);
    let mut a = Spyc::start_with(&world, spyc, (&home, &world.project("alpha")), &[], &[]);
    a.wait_drawn("alpha-files.txt");
    let said = quit_with_a_task(&world, &mut a);
    assert!(
        world.saved().is_empty(),
        "left {:?}: {said:?}",
        world.saved()
    );
    assert!(
        said.contains("no session saved") && !said.contains("spyc -r"),
        "its last line: {said:?}"
    );
    no_check_fired(&world, "a quit that leaves no session");
}
