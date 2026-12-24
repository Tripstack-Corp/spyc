//! A tab closed, or its spyc quit, while its program is still being taken back
//! from its jar: here the session's spyc waits for a `spyc-jar` that hasn't
//! said its build (#1926), so no tab is back yet. The program is ended in the
//! jar it runs in, which needs nothing of the new `spyc-jar` (owner ruling
//! 93), and one whose own jar doesn't answer is named.
//!
//! Each program ignores the ask to end and the hangup, so only a kill ends it.
//!
//! So for a background task, and for one brought to the front as a capture:
//! a quit ends it, and the person who ends it, and nothing else does.

use super::closes::{NOT_SEEN_TO_END, Stopped, Waiting, asks_to_close};
use super::quit_tasks::{Prints, background, no_task_saved, run_capture, script};
use super::restarted::restored;
use super::*;

/// `:q` in `w`'s session, answered.
fn quits(w: &Waiting) {
    let from = w.terminal.text().len();
    w.terminal.type_keys(b"\x011\x01k:q\r");
    eventually(
        "spyc asks whether to quit",
        || squeezed(&w.terminal.text()[from..]).contains("quitanyway?"),
        || w.terminal.text()[from..].to_string(),
    );
    w.terminal.type_keys(b"y");
}

/// spyc goes, and as it has gone so has each of `ended`'s programs, the tabs
/// counted from 0.
fn gone_with(w: &Waiting, ended: &[usize]) {
    eventually("spyc quits", || !alive(w.own), || w.noted());
    let run_on: Vec<_> = ended.iter().filter(|n| w.runs(**n)).collect();
    assert!(
        run_on.is_empty(),
        "the programs of tabs {run_on:?} run on after the quit: {}",
        w.noted()
    );
}

#[test]
fn a_quit_ends_the_tabs_a_silent_spyc_jar_keeps_waiting() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    quits(&w);
    gone_with(&w, &[0, 1]);
    assert!(!w.noted().contains(NOT_SEEN_TO_END), "{}", w.noted());
    assert_eq!(world.starts().len(), TABS, "a program started again");
    no_check_fired(&world, "a quit past a silent spyc-jar");
}

/// #2594: a quit while the tabs wait saves the programs it ends by name, so the
/// next `spyc -r` finds each ended and starts it again, once.
#[test]
fn a_quit_before_the_tabs_are_back_leaves_them_to_start_again() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    quits(&w);
    gone_with(&w, &[0, 1]);
    assert_eq!(world.starts().len(), TABS, "a program started again");
    std::fs::write(&w.go, "").unwrap();
    let r = restored(&world);
    let refused = || squeezed(&r.text()).contains("can'tberestarted");
    eventually(
        "spyc -r starts each tab's program again, or refuses to",
        || world.starts().len() == 2 * TABS || refused(),
        || format!("starts {:?}\n{}", world.starts(), r.tail()),
    );
    assert!(!refused(), "a tab was refused: {}", r.tail());
    no_check_fired(&world, "a spyc -r after a quit past a silent spyc-jar");
}

/// The `spyc-jar` answers as spyc quits: a take-back that wins has its
/// program ended as a landed tab's is, and one that doesn't in its old jar.
#[test]
fn a_quit_ends_the_tabs_a_spyc_jar_that_answers_late_kept_waiting() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    quits(&w);
    std::fs::write(&w.go, "").unwrap();
    gone_with(&w, &[0, 1]);
    assert_eq!(world.starts().len(), TABS, "a program started again");
    no_check_fired(&world, "a quit as a slow spyc-jar answers");
}

/// One tab's own jar is stopped: the quit names that tab and its jar, and
/// goes, the other tab's program ended.
#[test]
fn a_quit_names_a_waiting_tab_whose_own_jar_doesnt_answer() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    let stopped = Stopped::stop(answered_pid(&w.tabs[0], "pid"));
    quits(&w);
    gone_with(&w, &[1]);
    let jar = w.tabs[0].display().to_string();
    let noted = w.noted();
    assert!(
        (noted.lines()).any(|l| l.contains(NOT_SEEN_TO_END) && l.contains(&jar)),
        "the quit didn't name the tab whose jar at {jar} didn't answer: {noted}"
    );
    drop(stopped);
    no_check_fired(&world, "a quit with a waiting tab's jar stopped");
}

/// `^a R` on a tab that waits, then a quit: the program the restart was to
/// end first is ended, and none starts in its place.
#[test]
fn a_quit_ends_the_program_a_waiting_restart_was_to_replace() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    let from = w.terminal.text().len();
    let since = || squeezed(&w.terminal.text()[from..]);
    w.terminal.type_keys(b"\x011\x01R");
    eventually(
        "spyc asks whether to restart the tab",
        || since().contains("restart") && since().contains("[y/N]"),
        since,
    );
    w.terminal.type_keys(b"y");
    eventually(
        // The words past those of the note it is drawn over: a letter the
        // two share in place isn't drawn again.
        "the restart waits to end the tab's program",
        || since().contains("startingitagain"),
        since,
    );
    quits(&w);
    gone_with(&w, &[0, 1]);
    assert_eq!(world.starts().len(), TABS, "a program started again");
    no_check_fired(&world, "a quit with a restart that waits");
}

/// A tab closed while it waits, spyc running on: its program ends, and the
/// other tab's runs on.
#[test]
fn a_waiting_tab_closed_ends_its_program() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    asks_to_close(1, |k| w.terminal.type_keys(k), || w.terminal.text());
    w.terminal.type_keys(b"y");
    eventually(
        "the closed tab's program ends, the spyc-jar still silent",
        || !w.runs(0),
        || w.noted(),
    );
    assert!(alive(w.own) && w.runs(1), "{}", w.noted());
    std::fs::write(&w.go, "").unwrap();
    wait_owned(&world, std::slice::from_ref(&w.tabs[1]), w.own);
    assert_eq!(world.starts().len(), TABS, "a program started again");
    no_check_fired(&world, "a close past a silent spyc-jar");
}

/// A tab closed while it waits, then `:upgrade` in place: the closed tab's
/// program has ended as the new image starts, the `spyc-jar` still silent,
/// and the open tab's runs on, for the upgraded spyc to take back.
#[test]
fn an_upgrade_ends_a_closed_tab_that_waited_and_leaves_the_open_one() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    asks_to_close(1, |k| w.terminal.type_keys(k), || w.terminal.text());
    w.terminal.type_keys(b"y\x01k:upgrade\r");
    eventually("the upgraded spyc starts", || w.upgraded(), || w.noted());
    assert!(
        !w.runs(0),
        "the closed tab's program runs on after the upgrade: {}",
        w.noted()
    );
    assert!(w.runs(1), "the open tab's program ended: {}", w.noted());
    std::fs::write(&w.go, "").unwrap();
    let kept = &w.tabs[1];
    wait_owned(&world, std::slice::from_ref(kept), w.own);
    assert_eq!(program_held(kept, w.before.jars[kept]), Ok(()));
    assert_eq!(world.starts().len(), TABS, "a program started again");
    no_check_fired(&world, "an upgrade past a closed tab that waited");
}

/// [`Waiting`] with a background task too, taken back as the tabs are: its
/// program, which ignores the ask to end, and its jar.
fn waiting_with_a_task(world: &World) -> (Waiting, i32, PathBuf) {
    let mut task = None;
    let w = Waiting::after(world, |a| {
        let before = world.jars();
        let command = format!(
            "trap \"\" TERM; exec sh {}",
            script(world, Prints::Nothing).display()
        );
        let program = run_capture(world, |k| a.type_keys(k), &command, || a.tail());
        background(world, a, 1);
        let jar = (world.jars().into_iter()).find(|s| !before.contains(s));
        let jar = jar.expect("premise: the task has a jar");
        // Saved, so the next spyc takes it back.
        eventually(
            "a save lists the task",
            || world.saved().iter().any(|s| s.jars.contains(&jar)),
            || a.tail(),
        );
        task = Some((program, jar));
    });
    let (program, jar) = task.unwrap();
    assert!(alive(program), "premise: the task was kept");
    (w, program, jar)
}

/// The quit has ended the task's program too, and saved no word of it.
fn task_gone_with(world: &World, w: &Waiting, program: i32) {
    gone_with(w, &[0, 1]);
    assert!(!alive(program), "the task's program runs on: {}", w.noted());
    no_task_saved(world);
    assert_eq!(world.starts().len(), TABS + 1, "a program started again");
}

#[test]
fn a_quit_ends_a_task_a_silent_spyc_jar_keeps_waiting() {
    let _turn = Turn::take();
    let world = World::new();
    let (w, program, _) = waiting_with_a_task(&world);
    quits(&w);
    task_gone_with(&world, &w, program);
    assert!(!w.noted().contains(NOT_SEEN_TO_END), "{}", w.noted());
    no_check_fired(&world, "a quit with a task past a silent spyc-jar");
}

#[test]
fn a_quit_ends_a_task_a_spyc_jar_that_answers_late_kept_waiting() {
    let _turn = Turn::take();
    let world = World::new();
    let (w, program, _) = waiting_with_a_task(&world);
    quits(&w);
    std::fs::write(&w.go, "").unwrap();
    task_gone_with(&world, &w, program);
    no_check_fired(&world, "a quit with a task as a slow spyc-jar answers");
}

/// The task's own jar is stopped: the quit names it and goes, and the saved
/// session still lists the task, whose program may run on.
#[test]
fn a_quit_names_a_waiting_task_whose_own_jar_doesnt_answer() {
    let _turn = Turn::take();
    let world = World::new();
    let (w, _, jar) = waiting_with_a_task(&world);
    let stopped = Stopped::stop(answered_pid(&jar, "pid"));
    quits(&w);
    gone_with(&w, &[0, 1]);
    let (noted, shown) = (w.noted(), jar.display().to_string());
    assert!(
        (noted.lines())
            .any(|l| l.contains(NOT_SEEN_TO_END) && l.contains("task #1") && l.contains(&shown)),
        "the quit didn't name the task whose jar at {shown} didn't answer: {noted}"
    );
    assert!(
        world.saved().iter().any(|s| s.jars.contains(&jar)),
        "the saved session forgot a task that may run on"
    );
    drop(stopped);
    no_check_fired(&world, "a quit with a waiting task's jar stopped");
}

/// `:fg`, then `^\`: the person ends the task while it waits, and spyc and
/// the tabs run on.
#[test]
fn a_waiting_task_a_person_ends_ends_its_program() {
    let _turn = Turn::take();
    let world = World::new();
    let (w, program, _) = waiting_with_a_task(&world);
    let from = w.terminal.text().len();
    w.terminal.type_keys(b"\x01k:fg\r");
    eventually(
        "the task comes to the front",
        || squeezed(&w.terminal.text()[from..]).contains("running..."),
        || w.terminal.text()[from..].to_string(),
    );
    w.terminal.type_keys(b"\x1c");
    eventually(
        "the task's program ends, the spyc-jar still silent",
        || !alive(program),
        || w.noted(),
    );
    assert!(alive(w.own) && w.runs(0) && w.runs(1), "{}", w.noted());
    no_check_fired(&world, "a task ended past a silent spyc-jar");
}

/// #2595: `:task-to-pane` on a task that waits leaves it as it is, saying so:
/// its program runs on, and is taken back.
#[test]
fn a_waiting_task_isnt_made_a_tab() {
    let _turn = Turn::take();
    let world = World::new();
    let (w, program, jar) = waiting_with_a_task(&world);
    asks(&w, "task-to-pane 1");
    goes_on_waiting(&world, &w, (&jar, program));
}

/// #2595: nor is a tab that waits made a task by `:pane-to-task`.
#[test]
fn a_waiting_tab_isnt_made_a_task() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    let jar = w.tabs[0].clone();
    w.terminal.type_keys(b"\x011");
    asks(&w, "pane-to-task");
    let program = w.before.jars[&jar];
    goes_on_waiting(&world, &w, (&jar, program));
}

/// Type `:command` off the pane. spyc drops a `k` typed within 60 ms of the
/// `^a k` that leaves the pane, so its own comes later.
fn asks(w: &Waiting, command: &str) {
    let (head, tail) = command.split_once('k').expect("a command with a k");
    let from = w.terminal.text().len();
    w.terminal.type_keys(format!("\x01k:{head}").as_bytes());
    eventually(
        "spyc shows the command typed",
        || shows_typed(&w.terminal.text(), head),
        || w.terminal.text()[from..].to_string(),
    );
    std::thread::sleep(Duration::from_millis(100));
    w.terminal.type_keys(format!("k{tail}\r").as_bytes());
}

/// The size of a [`Terminal`]'s screen, rows then columns.
const SCREEN: (usize, usize) = (30, 120);

/// Whether the screen of a terminal sent `text` shows `command` typed at the
/// `:` prompt, the cursor, a `_`, after it.
fn shows_typed(text: &str, command: &str) -> bool {
    screen::shown(text, SCREEN).contains(&format!(":{command}_"))
}

/// #2634: spyc draws its whole screen again between two letters, and two others
/// come in one frame, as a failed run's terminal was sent them. The command
/// shows once its last letter is drawn, and no sooner.
#[test]
fn a_command_typed_across_a_whole_redraw_shows() {
    let frame = |drawn: &str| {
        format!("\x1b[?2026h{drawn}\x1b[39m\x1b[49m\x1b[59m\x1b[0m\x1b[?25l\x1b[?2026l")
    };
    let letters = |col: u16, typed: &str| {
        frame(&format!(
            "\x1b[9;{col}H\x1b[38;5;153;49m{typed}\x1b[38;5;60;49m_"
        ))
    };
    let sent = [
        frame("\x1b[9;1H\x1b[1m\x1b[38;5;60;49m[I] \x1b[38;5;179;49m:\x1b[22m\x1b[38;5;60;49m_"),
        letters(6, "p"),
        frame(
            "\x1b[2J\x1b[2;1H\x1b[39;48;5;131m  \x1b[38;5;231;48;5;131malpha-files.txt\
             \x1b[9;1H\x1b[38;5;60;49m[I] \x1b[38;5;179;49m:\x1b[22m\x1b[38;5;153;49mpa\
             \x1b[38;5;60;49m_\x1b[10;1H─\x1b[7m\x1b[1m\x1b[38;5;179;49m[1]  sh \x1b[27m\
             \x1b[11;1H\x1b[2m\x1b[39;49mTaking this tab's program back from its jar…",
        ),
        letters(8, "n"),
        letters(9, "e-"),
        letters(11, "t"),
        letters(12, "o"),
        letters(13, "-"),
        letters(14, "t"),
        letters(15, "a"),
        letters(16, "s"),
    ]
    .concat();
    let last = sent.rfind('s').expect("the last letter");
    let early: Vec<usize> = (0..=last)
        .filter(|&end| sent.is_char_boundary(end) && shows_typed(&sent[..end], "pane-to-tas"))
        .collect();
    assert!(early.is_empty(), "shown before its last letter: {early:?}");
    assert!(shows_typed(&sent, "pane-to-tas"), "never shown");
}

/// spyc says that what was to move is still starting, and once the
/// `spyc-jar` answers has it back, its program the one that ran.
fn goes_on_waiting(world: &World, w: &Waiting, (jar, program): (&Path, i32)) {
    eventually(
        "spyc says that it is still starting",
        || squeezed(&w.terminal.text()).contains("stillstarting"),
        || w.noted(),
    );
    std::fs::write(&w.go, "").unwrap();
    wait_owned(world, &[jar.to_path_buf()], w.own);
    assert_eq!(program_held(jar, program), Ok(()));
    no_check_fired(world, "a move of what waits");
}

/// `:upgrade` in place keeps the task, as it does an open tab: the next
/// image takes it back.
#[test]
fn an_upgrade_keeps_a_task_that_waited() {
    let _turn = Turn::take();
    let world = World::new();
    let (w, program, jar) = waiting_with_a_task(&world);
    w.terminal.type_keys(b"\x01k:upgrade\r");
    eventually("the upgraded spyc starts", || w.upgraded(), || w.noted());
    assert!(alive(program), "the upgrade ended the task: {}", w.noted());
    std::fs::write(&w.go, "").unwrap();
    wait_owned(&world, std::slice::from_ref(&jar), w.own);
    assert_eq!(program_held(&jar, program), Ok(()));
    assert_eq!(world.starts().len(), TABS + 1, "a program started again");
    no_check_fired(&world, "an upgrade with a task that waited");
}
