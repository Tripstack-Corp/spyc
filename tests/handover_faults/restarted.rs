//! A spyc that crashes between starting a tab's program and saving the
//! session that names it (#2541, #2539). `^a R` ends a tab's program and
//! starts another in a jar of its own, and the save on disk still names the
//! first: `spyc -r` takes back the second, never starts a third, and leaves
//! none running in a jar with no tab (#2493). A first start a save caught in
//! flight names a jar and no program: once that program has ended, `spyc -r`
//! leaves the tab ended, as any whose command a crash ended (#2788), and `^a R`
//! starts it.

use super::detach_window::{crash, hold, judged_row, spyc_r_row_in};
use super::*;

#[path = "began_nothing.rs"]
mod began_nothing;
#[path = "chk_not_begun.rs"]
mod chk_not_begun;
#[path = "chk_not_begun_2.rs"]
mod chk_not_begun_2;
#[path = "handed_states.rs"]
mod handed_states;
#[path = "mid_start.rs"]
mod mid_start;
#[path = "not_begun.rs"]
mod not_begun;
#[path = "restored_in_part_twice.rs"]
mod restored_in_part_twice;
#[path = "waiting_starts.rs"]
mod waiting_starts;
#[path = "waits_for_its_jar.rs"]
mod waits_for_its_jar;

#[cfg(target_os = "linux")]
#[path = "mark_kept.rs"]
mod mark_kept;
#[cfg(target_os = "linux")]
#[path = "told_unheard.rs"]
mod told_unheard;

/// A world whose spycs stop at `points` (comma-separated), each once a test
/// makes its FIFO ([`fifo`]).
fn world_pausing_at(points: &str) -> World {
    let mut world = World::new();
    std::fs::create_dir(world.root.join("sp")).unwrap();
    world.spyc_pausing = Some(points.to_string());
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    world
}

/// The FIFO of the pause point `point`, made now: from now, a spyc that
/// reaches the point stands there.
fn fifo(world: &World, point: &str) -> PathBuf {
    let fifo = world.root.join("sp").join(point);
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo {}", fifo.display());
    fifo
}

/// A plain spyc with one tab, its program started.
fn one_tab(world: &World) -> Spyc {
    one_tab_in(world, &world.home("ha", 1))
}

/// [`one_tab`], its spyc's configuration in `home`.
fn one_tab_in(world: &World, home: &Path) -> Spyc {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let a = Spyc::start(world, spyc, (home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    started(world, 1, &a);
    a
}

/// Wait for `n` programs to have started.
fn started(world: &World, n: usize, s: &Spyc) {
    eventually(
        &format!("{n} programs have started"),
        || world.starts().len() >= n,
        || format!("starts {:?}\n{}", world.starts(), s.tail()),
    );
}

/// The one saved session's tabs, each as its save has it.
fn saved_tabs(world: &World) -> Vec<serde_json::Value> {
    std::fs::read_dir(world.state().join("spyc/sessions"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .flat_map(|v| {
            v["projects"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["tabs"].as_array())
                .flatten()
                .cloned()
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Wait for the save to say its one tab's program is `state`.
fn saved_as(world: &World, state: &str, s: &Spyc) {
    eventually(
        &format!("the save says its tab is {state}"),
        || {
            let tabs = saved_tabs(world);
            tabs.len() == 1 && tabs[0]["program_state"] == state
        },
        || format!("saved {:?}\n{}", saved_tabs(world), s.tail()),
    );
}

/// Wait until `r`, a `-r` spyc, shows its one tab ended: `n` programs have
/// started in all, and none runs.
fn left_ended(world: &World, n: usize, r: &Spyc) {
    let refused = || squeezed(&r.text()).contains("can'tberestarted");
    eventually(
        "the -r spyc shows the tab ended, refuses it or starts a program",
        || squeezed(&r.text()).contains("[exitunknown]") || refused() || world.starts().len() > n,
        || format!("starts {:?}\n{}", world.starts(), r.tail()),
    );
    assert_eq!(
        (
            refused(),
            world.starts().len(),
            running_programs(world).len()
        ),
        (false, n, 0),
        "(refused, started, running): {}",
        r.tail()
    );
}

/// `^a R` on the tab in front, which has ended: that asks nothing.
fn start_ended(s: &Spyc) {
    s.type_keys(b"\x01R");
}

/// `^a R` on the tab in front, and its `y`.
fn restart(s: &Spyc) {
    let at = s.seen.lock().unwrap().len();
    s.type_keys(b"\x01R");
    eventually(
        "spyc asks whether to restart the tab",
        || {
            let seen = s.seen.lock().unwrap();
            squeezed(&String::from_utf8_lossy(&seen[at..])).contains("restartrunningtab")
        },
        || s.tail(),
    );
    s.type_keys(b"y");
}

/// The programs still running, of every one started.
fn running_programs(world: &World) -> Vec<i32> {
    let pids = world.starts().into_iter().map(|(pid, _)| pid);
    pids.filter(|pid| alive(*pid)).collect()
}

/// Every jar left is `r`'s, a tab of it: none runs on with no tab to show it
/// (#2493).
fn no_jar_left_over(world: &World, r: &Spyc) {
    let others = || -> Vec<PathBuf> {
        let mut jars = world.jars();
        jars.retain(|s| matches!(ask(s, "pid"), Said::Is(_)) && answered_owner(s) != Some(r.pid()));
        jars
    };
    eventually(
        "every jar to be the -r spyc's",
        || others().is_empty(),
        || format!("not its own: {:?}\n{}", others(), r.tail()),
    );
}

/// `spyc -r`, its one session picked.
pub fn restored(world: &World) -> Spyc {
    restored_as(world, &session_name(world))
}

/// [`restored`], the session `name`: for one a `-r` spyc was killed in, which
/// may leave its log under the name it drew, beside the session's.
fn restored_as(world: &World, name: &str) -> Spyc {
    let (r, _, number) = spyc_r_row_in(world, name, "hr");
    r.type_keys(&[number]);
    r
}

/// The crash comes after `^a R` and before a save names what it started, the
/// spyc standing at `point`: `spyc -r` takes back the restarted tab's
/// program, and starts none.
fn a_restarted_tab_comes_back_once(point: &str) {
    let world = world_pausing_at(point);
    let home = world.home("ha", 1);
    comes_back_once(&world, &home, point);
}

/// [`a_restarted_tab_comes_back_once`], in `world`, the tab `home`'s.
fn comes_back_once(world: &World, home: &Path, point: &str) {
    let _turn = Turn::take();
    let mut a = one_tab_in(world, home);
    saved_as(world, "running", &a);
    let before = saved_tabs(world);
    let go = fifo(world, point);
    restart(&a);
    let held = hold(&go, "the spyc stands after its restart");
    started(world, 2, &a);
    assert_eq!(
        saved_tabs(world),
        before,
        "premise: no save since the restart"
    );
    let second = world.starts()[1].0;
    crash(&mut a);
    drop(held);
    let r = restored(world);
    let owned = || {
        world.jars().iter().any(|s| {
            pid_of(s, "program_pid") == Some(second) && pid_of(s, "owner_pid") == Some(r.pid())
        })
    };
    eventually(
        "the -r spyc has the restarted program, or starts another",
        || owned() || world.starts().len() > 2,
        || format!("starts {:?}\n{}", world.starts(), r.tail()),
    );
    assert_eq!(
        (world.starts().len(), running_programs(world)),
        (2, vec![second]),
        "a program was started beside the one ^a R started: {}",
        r.tail()
    );
    no_jar_left_over(world, &r);
    no_check_fired(world, "after the -r");
}

/// #2541, the start's pane not yet landed on the loop.
#[test]
fn a_crash_as_a_restart_lands_brings_back_the_restarted_program_alone() {
    a_restarted_tab_comes_back_once("tab.jar-started");
}

/// #2541, the start landed and its save not yet made.
#[test]
fn a_crash_before_the_save_after_a_restart_brings_back_the_restarted_program_alone() {
    a_restarted_tab_comes_back_once("autosave");
}

/// A `-r` spyc that stops at `point` too, session `name` picked.
fn restored_pausing(world: &World, name: &str, point: &str) -> Spyc {
    let home = world.home("hp", 0);
    let r = Spyc::start_with(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.root),
        &["-r"],
        &[("SPYC_PAUSE", point)],
    );
    let (_, number) = judged_row(&r, name);
    r.type_keys(&[number]);
    r
}

/// `spyc -r` of session `name`, whose save names the first of the three
/// programs started, takes back the third, the only one running.
fn the_third_comes_back(world: &World, name: &str) {
    let third = world.starts()[2].0;
    let (r, _, number) = spyc_r_row_in(world, name, "hr");
    r.type_keys(&[number]);
    let owned = || {
        world.jars().iter().any(|s| {
            pid_of(s, "program_pid") == Some(third) && pid_of(s, "owner_pid") == Some(r.pid())
        })
    };
    eventually(
        "the last -r spyc has the third program, or starts another",
        || owned() || world.starts().len() > 3,
        || format!("starts {:?}\n{}", world.starts(), r.tail()),
    );
    assert_eq!(
        (world.starts().len(), running_programs(world)),
        (3, vec![third]),
        "a program was started beside the one the crashed -r spyc left: {}",
        r.tail()
    );
    no_jar_left_over(world, &r);
    no_check_fired(world, "after the last -r");
}

/// A crash before the save after a `^a R`, the jar and its program gone since,
/// as a power cut leaves them. `spyc -r` leaves the tab ended, `^a R` starts it
/// there, and that spyc crashes before its save too: the save on disk still
/// names the first program.
#[test]
fn a_crash_of_the_restore_that_started_a_restarted_tab_starts_no_second_program() {
    let _turn = Turn::take();
    let world = world_pausing_at("autosave");
    let mut a = one_tab(&world);
    saved_as(&world, "running", &a);
    let (name, before) = (session_name(&world), saved_tabs(&world));
    let go = fifo(&world, "autosave");
    restart(&a);
    let held = hold(&go, "the spyc stands after its restart");
    started(&world, 2, &a);
    let second = world.starts()[1].0;
    let jars = world.jars();
    let jar = jars
        .iter()
        .find(|s| pid_of(s, "program_pid") == Some(second));
    let jar = answered_pid(jar.expect("the restarted tab's jar"), "pid");
    marked_as_running(&world, second, &a);
    crash(&mut a);
    drop(held);
    for pid in [jar, second] {
        let pid = rustix::process::Pid::from_raw(pid).unwrap();
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
    eventually(
        "the restarted tab's jar and program have ended",
        || !alive(jar) && !alive(second),
        String::new,
    );
    // Its loop goes on, for the `^a R`.
    let point = "autosave.writing";
    let go = fifo(&world, point);
    let mut r = restored_pausing(&world, &name, point);
    let held = hold(&go, "the -r spyc's save stands");
    left_ended(&world, 2, &r);
    start_ended(&r);
    started(&world, 3, &r);
    assert_eq!(saved_tabs(&world), before, "premise: no save since");
    crash(&mut r);
    drop(held);
    the_third_comes_back(&world, &name);
}

/// A crash before the save after a `^a R`; `spyc -r` takes the program back,
/// `^a R` restarts the tab there, and that spyc crashes before its save too.
#[test]
fn a_crash_after_a_restart_in_the_spyc_that_took_a_restarted_tab_back_brings_back_the_last() {
    let _turn = Turn::take();
    let point = "autosave.writing";
    let world = world_pausing_at(point);
    let mut a = one_tab(&world);
    saved_as(&world, "running", &a);
    let (name, before) = (session_name(&world), saved_tabs(&world));
    let go = fifo(&world, point);
    restart(&a);
    let held = hold(&go, "the spyc's save stands after its restart");
    started(&world, 2, &a);
    let second = world.starts()[1].0;
    crash(&mut a);
    drop(held);
    let mut r = restored_pausing(&world, &name, point);
    let held = hold(&go, "the -r spyc's save stands");
    eventually(
        "the -r spyc has the restarted program",
        || {
            world.jars().iter().any(|s| {
                pid_of(s, "program_pid") == Some(second) && pid_of(s, "owner_pid") == Some(r.pid())
            })
        },
        || format!("starts {:?}\n{}", world.starts(), r.tail()),
    );
    restart(&r);
    started(&world, 3, &r);
    assert_eq!(saved_tabs(&world), before, "premise: no save since");
    crash(&mut r);
    drop(held);
    the_third_comes_back(&world, &name);
}

/// #2539: a save made while the tab's first start was still going names no
/// program. The spyc, the jar and the program all gone since, `spyc -r`
/// leaves the tab ended, and `^a R` starts it: the jar's welcome named the
/// program, which has ended.
#[test]
fn a_tab_a_save_caught_starting_is_left_ended_once_its_program_has_ended() {
    let _turn = Turn::take();
    let world = world_pausing_at("tab.jar-started");
    let go = fifo(&world, "tab.jar-started");
    let mut a = one_tab(&world);
    let held = hold(&go, "the tab's start stands, not yet landed");
    saved_as(&world, "starting", &a);
    let socket = world.jars().remove(0);
    let jar = answered_pid(&socket, "pid");
    let program = world.starts()[0].0;
    crash(&mut a);
    drop(held);
    for pid in [jar, program] {
        let pid = rustix::process::Pid::from_raw(pid).unwrap();
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
    eventually(
        "the jar and its program have ended",
        || !alive(jar) && !alive(program),
        String::new,
    );
    comes_back_ended(&world, &session_name(&world), 1);
}

/// #2563: a save made between a restart's mark and its jar, then a crash:
/// nothing runs, and `spyc -r` starts the tab again.
#[test]
fn a_crash_after_a_save_between_a_restarts_mark_and_its_jar_starts_the_tab_again() {
    let _turn = Turn::take();
    let world = world_pausing_at("jar-marked");
    let mut a = one_tab_in(&world, &world.home("ha", 1));
    saved_as(&world, "running", &a);
    let go = fifo(&world, "jar-marked");
    restart(&a);
    let held = hold(&go, "the restart stands, marked, its jar not started");
    saved_as(&world, "starting_told", &a);
    crash(&mut a);
    drop(held);
    let r = restored(&world);
    let refused = || squeezed(&r.text()).contains("can'tberestarted");
    eventually(
        "the -r spyc starts the tab, or refuses to",
        || world.starts().len() > 1 || refused(),
        || r.tail(),
    );
    assert!(!refused(), "nothing of it runs: {}", r.tail());
    assert_eq!(world.starts().len(), 2, "{}", r.tail());
    no_check_fired(&world, "after the -r");
}

/// A quit while the tab's first start stands at `point`, the save made and
/// `ran` programs started: the quit ends what there is, so `spyc -r` starts
/// the tab again.
fn a_tab_quit_as_it_starts_starts_again(point: &str, ran: usize) {
    let _turn = Turn::take();
    let world = world_pausing_at(point);
    let go = fifo(&world, point);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let mut a = Spyc::start(
        &world,
        spyc,
        (&world.home("ha", 1), &world.project("alpha")),
        &[],
        None,
    );
    let held = hold(&go, "the tab's start stands");
    // Its jar says that the program runs before the program has noted its start.
    started(&world, ran, &a);
    a.type_keys(b"\x01k:q\r");
    let says = |what: &str| squeezed(&a.text()).contains(what);
    eventually("spyc asks to quit", || says("quitanyway?"), || a.tail());
    a.type_keys(b"y");
    eventually(
        "the quit waits for the start",
        || says("stillstarting,toendthem"),
        || a.tail(),
    );
    drop(held);
    std::fs::remove_file(&go).unwrap();
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
    assert_eq!(world.starts().len(), ran, "premise: what the start ran");
    let left = running_programs(&world);
    assert!(left.is_empty(), "the quit left the programs {left:?}");
    let r = restored(&world);
    let refused = || squeezed(&r.text()).contains("can'tberestarted");
    eventually(
        "the -r spyc starts the tab, or refuses to",
        || world.starts().len() > ran || refused(),
        || r.tail(),
    );
    assert!(
        !refused() && world.starts().len() == ran + 1,
        "the tab wasn't started, though the quit ended all it had: {}",
        r.tail()
    );
    no_check_fired(&world, "after the -r");
}

#[test]
fn a_tab_quit_before_its_jar_is_asked_starts_again() {
    a_tab_quit_as_it_starts_starts_again("jar-spawned", 0);
}

#[test]
fn a_tab_quit_once_its_program_runs_starts_again() {
    a_tab_quit_as_it_starts_starts_again("tab.jar-started", 1);
}

/// A home whose one tab runs `program` once it has noted its start, in a jar
/// if `jars` says.
fn home_running(world: &World, program: &str, jars: bool) -> PathBuf {
    let home = world.root.join("hs");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(
        home.join(".spycrc.toml"),
        format!(
            "[pane]\njars = {jars}\ntabs = [\"sh -c '{program}'\"]\n",
            program = program.replace(
                "NOTE",
                &format!("echo $$ $(pwd -P) >> {}", world.starts_file().display())
            ),
        ),
    )
    .unwrap();
    home
}

/// A program that notes its start and ignores the end `^a R` asks for: a
/// signal the shell ignores stays ignored in what it `exec`s.
const STUBBORN: &str = "trap \\\"\\\" HUP TERM; NOTE; exec sleep 600";

/// The old program ignores its end, so the restart kills it.
#[test]
fn a_crash_after_a_restart_of_a_program_that_ignores_its_end_brings_back_one() {
    let world = world_pausing_at("autosave");
    let home = home_running(&world, STUBBORN, true);
    comes_back_once(&world, &home, "autosave");
}

/// `^a R`, the spyc killed as it stands at `point`, before the new jar's
/// program is known: `spyc -r` has the tab running, one copy of it.
fn a_restart_crashed_early_runs_once(point: &str) {
    let _turn = Turn::take();
    let world = world_pausing_at(point);
    let mut a = one_tab(&world);
    saved_as(&world, "running", &a);
    let go = fifo(&world, point);
    restart(&a);
    let held = hold(&go, "the spyc stands in its restart");
    crash(&mut a);
    drop(held);
    comes_back_running(&world);
}

/// `spyc -r` has the tab running, one copy of it, after a crash in its
/// restart.
fn comes_back_running(world: &World) {
    comes_back_as_the_start(world, &session_name(world), 2);
}

/// `spyc -r` of session `name` has the tab running, one copy of it, its
/// program the `nth` started.
fn comes_back_as_the_start(world: &World, name: &str, nth: usize) {
    runs_as_the_start(world, &restored_as(world, name), nth);
}

/// `spyc -r` of session `name` leaves the tab ended, `n` programs having
/// started and none running. It isn't refused: `^a R` starts it, one copy.
fn comes_back_ended(world: &World, name: &str, n: usize) {
    let r = restored_as(world, name);
    left_ended(world, n, &r);
    start_ended(&r);
    runs_as_the_start(world, &r, n + 1);
}

/// The `-r` spyc `r` has the tab running, one copy of it, its program the
/// `nth` started.
fn runs_as_the_start(world: &World, r: &Spyc, nth: usize) {
    let refused = || squeezed(&r.text()).contains("can'tberestarted");
    let runs = || {
        world.jars().iter().any(|s| {
            pid_of(s, "owner_pid") == Some(r.pid())
                && pid_of(s, "program_pid").is_some_and(|p| running_programs(world).contains(&p))
        })
    };
    eventually(
        "the -r spyc has the tab's program, or refuses to start it",
        || runs() || refused(),
        || format!("starts {:?}\n{}", world.starts(), r.tail()),
    );
    assert_eq!(
        (
            refused(),
            world.starts().len(),
            running_programs(world).len()
        ),
        (false, nth, 1),
        "(refused, started, running): {}",
        r.tail()
    );
    no_jar_left_over(world, r);
    no_check_fired(world, "after the -r");
}

/// What the mark of the last restart says of its start.
fn restart_mark(world: &World) -> serde_json::Value {
    let marks = std::fs::read_dir(world.state().join("spyc/jar-tokens")).unwrap();
    marks
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "starting"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|said| serde_json::from_str::<serde_json::Value>(&said).ok())
        .map(|said| said["start"].clone())
        .find(|start| start["replaces"].is_array())
        .expect("a restart's mark")
}

/// Wait for a start's mark to name `program`, as the spyc `s` has it do once
/// the jar's welcome has come. Killed before that, with the jar gone too, `s`
/// leaves a tab `spyc -r` rightly refuses to start.
fn marked_as_running(world: &World, program: i32, s: &Spyc) {
    let named = || {
        std::fs::read_dir(world.state().join("spyc/jar-tokens"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "starting"))
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .filter_map(|said| serde_json::from_str::<serde_json::Value>(&said).ok())
            .any(|said| said["start"]["program"]["pid"] == program)
    };
    eventually("a start's mark names the program", named, || s.tail());
}

/// Wait until the jar of the restart the spyc `a` stands in listens. It has
/// left that spyc's session by then: a crash before that ends the jar too.
fn jar_listens(world: &World, a: &Spyc) {
    eventually(
        "the new jar listens",
        || {
            let socket = &restart_mark(world)["socket"];
            Path::new(socket.as_str().expect("the mark names a socket")).exists()
        },
        || a.tail(),
    );
}

/// The jar the mark `start` names.
fn marked_jar(start: &serde_json::Value) -> i32 {
    let pid = start["jar"]["pid"].as_i64().expect("the mark names a jar");
    pid.try_into().unwrap()
}

/// End the process `pid` as it stands, and wait for its end.
fn kill_now(pid: i32) {
    let p = rustix::process::Pid::from_raw(pid).expect("a pid");
    let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
    eventually(&format!("{pid} has ended"), || !alive(pid), String::new);
}

/// The start marked, its jar not started: nothing of it runs, so the tab
/// starts again.
#[test]
fn a_crash_before_a_restarts_jar_starts_the_tab_again() {
    a_restart_crashed_early_runs_once("jar-marked");
}

/// The jar started, and its program not yet known to the spyc.
#[test]
fn a_crash_before_a_restarts_jar_answers_runs_the_tab_once() {
    a_restart_crashed_early_runs_once("jar-spawned");
}

/// The jar goes before any spyc asks it for its program, as one does whose
/// terminal closes before it has left that terminal's session: nothing of it
/// ran, so the tab starts again.
#[test]
fn a_crash_in_a_restart_whose_jar_dies_unasked_starts_the_tab_again() {
    let _turn = Turn::take();
    let world = world_pausing_at("jar-spawned").jars_pausing_at("lock-taken");
    let mut a = one_tab(&world);
    saved_as(&world, "running", &a);
    let go = fifo(&world, "jar-spawned");
    let jars_stop = world.pause_fifo();
    restart(&a);
    let held = hold(&go, "the spyc stands in its restart");
    crash(&mut a);
    drop(held);
    kill_now(marked_jar(&restart_mark(&world)));
    std::fs::remove_file(jars_stop).unwrap();
    comes_back_running(&world);
}

/// The jar killed by its terminal's end, still in that terminal's session: it
/// wrote no record and holds no lock, and the tab starts again.
#[test]
fn chk_a_crash_in_a_restart_whose_jar_goes_with_its_terminal_starts_the_tab_again() {
    let _turn = Turn::take();
    let world = world_pausing_at("jar-spawned").jars_pausing_at("in-session");
    let mut a = one_tab(&world);
    saved_as(&world, "running", &a);
    let go = fifo(&world, "jar-spawned");
    let jars_stop = world.pause_fifo();
    restart(&a);
    let held = hold(&go, "the spyc stands in its restart");
    let stands = hold(&jars_stop, "the jar stands, in its spyc's session");
    let start = restart_mark(&world);
    let jar = marked_jar(&start);
    assert!(alive(jar), "premise: the jar runs");
    crash(&mut a);
    eventually(
        "the jar ends, let go by nobody",
        || !alive(jar),
        String::new,
    );
    drop((held, stands));
    let socket = start["socket"].as_str().expect("the mark names a socket");
    assert!(!Path::new(socket).exists(), "premise: it never listened");
    std::fs::remove_file(jars_stop).unwrap();
    comes_back_running(&world);
}

/// So for a jar no spyc asked in all the time it waits, which ends itself.
#[test]
fn a_crash_in_a_restart_whose_jar_gives_up_waiting_starts_the_tab_again() {
    let world = world_pausing_at("jar-spawned");
    let jar = {
        let _turn = Turn::take();
        let mut a = one_tab(&world);
        saved_as(&world, "running", &a);
        let go = fifo(&world, "jar-spawned");
        restart(&a);
        let held = hold(&go, "the spyc stands in its restart");
        jar_listens(&world, &a);
        crash(&mut a);
        drop(held);
        marked_jar(&restart_mark(&world))
    };
    eventually("the jar ends itself", || !alive(jar), String::new);
    let _turn = Turn::take();
    comes_back_running(&world);
}

/// A crash in a `^a R` leaves a mark that names its jar and no program. The
/// `-r` spyc that takes that jar back, and so runs the program, names it there,
/// and crashes before its save. The jar and the program gone since, the next
/// `spyc -r` knows what to look for, and leaves the tab ended, not refused.
#[test]
fn a_crash_of_the_spyc_that_took_a_restarts_jar_back_leaves_its_program_named() {
    let _turn = Turn::take();
    let world = world_pausing_at("jar-spawned");
    let mut a = one_tab(&world);
    saved_as(&world, "running", &a);
    let (name, before) = (session_name(&world), saved_tabs(&world));
    let go = fifo(&world, "jar-spawned");
    restart(&a);
    let held = hold(&go, "the spyc stands in its restart");
    jar_listens(&world, &a);
    crash(&mut a);
    drop(held);
    let left = restart_mark(&world);
    assert!(left["program"].is_null(), "premise: no program yet: {left}");
    // The take-back stands once it has the jar, and no save is made meanwhile.
    let (go, _no_save) = (fifo(&world, "tab.jar-started"), fifo(&world, "autosave"));
    let mut r = restored_pausing(&world, &name, "tab.jar-started,autosave");
    let held = hold(&go, "the -r spyc has taken the jar back");
    started(&world, 2, &r);
    assert_eq!(saved_tabs(&world), before, "premise: no save since");
    crash(&mut r);
    drop(held);
    kill_now(marked_jar(&left));
    kill_now(world.starts()[1].0);
    comes_back_ended(&world, &name, 2);
}

/// `^a R`, the spyc ended at `start.asked` in it, the second start it makes:
/// the new jar's mark no longer says that no owner asked it, and no hello has
/// gone, so the jar has run nothing. That jar.
fn crashed_as_it_asks(world: &mut World) -> i32 {
    let point = "start.asked:2";
    world.knobs.push(("SPYC_HANDOVER_FAULT", point.into()));
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let mut a = one_tab(world);
    saved_as(world, "running", &a);
    restart(&a);
    a.killed_at(world, point);
    let start = restart_mark(world);
    assert!(
        start["unasked"].is_null() && start["program"].is_null(),
        "premise: the mark says asked, and names no program: {start}"
    );
    assert_eq!(world.starts().len(), 1, "premise: the new jar ran nothing");
    marked_jar(&start)
}

/// Killed between the mark and the hello, the jar still holding the program:
/// `spyc -r` takes it back and the program runs, once.
#[test]
fn a_crash_as_a_restart_asks_its_jar_runs_the_tab_once() {
    let _turn = Turn::take();
    let mut world = World::new();
    crashed_as_it_asks(&mut world);
    comes_back_running(&world);
}

/// The same, and the jar gone since: the mark can't say that nothing ran, so
/// `spyc -r` refuses the tab rather than start what may run already.
#[test]
fn a_crash_as_a_restart_asks_a_jar_that_goes_starts_nothing() {
    let _turn = Turn::take();
    let mut world = World::new();
    kill_now(crashed_as_it_asks(&mut world));
    let r = restored(&world);
    let refused = || squeezed(&r.text()).contains("can'tberestarted");
    eventually(
        "the -r spyc refuses the tab, or starts its program",
        || refused() || world.starts().len() > 1,
        || format!("starts {:?}\n{}", world.starts(), r.tail()),
    );
    assert_eq!(
        (refused(), world.starts().len()),
        (true, 1),
        "(refused, started): {}",
        r.tail()
    );
    no_check_fired(&world, "after the -r");
}

/// An older spyc that takes such a jar as its owner starts its program and
/// says nothing of it in the start's mark. Both gone since, and the program
/// running on, `spyc -r` starts none beside it.
#[test]
fn a_crash_in_a_restart_whose_jar_an_older_spyc_asked_starts_no_second_program() {
    let _turn = Turn::take();
    let world = world_pausing_at("jar-spawned");
    let mut a = one_tab_in(&world, &home_running(&world, STUBBORN, true));
    saved_as(&world, "running", &a);
    let go = fifo(&world, "jar-spawned");
    restart(&a);
    let held = hold(&go, "the spyc stands in its restart");
    jar_listens(&world, &a);
    crash(&mut a);
    drop(held);
    let start = restart_mark(&world);
    let socket = PathBuf::from(start["socket"].as_str().expect("the mark names a socket"));
    let tokens = world.state().join("spyc/jar-tokens");
    let token = std::fs::read(tokens.join(socket.file_stem().unwrap())).unwrap();
    let older = connect_jar(&socket, Role::Owner, token.trim_ascii());
    started(&world, 2, &a);
    let second = world.starts()[1].0;
    kill_now(marked_jar(&start));
    drop(older);
    assert_eq!(
        restart_mark(&world)["unasked"],
        true,
        "premise: the mark still says no spyc asked the jar"
    );
    assert!(alive(second), "premise: the program outlives its jar");
    let r = restored(&world);
    let refused = || squeezed(&r.text()).contains("can'tberestarted");
    eventually(
        "the -r spyc refuses the tab, or starts another program",
        || refused() || world.starts().len() > 2,
        || format!("starts {:?}\n{}", world.starts(), r.tail()),
    );
    assert_eq!(
        (refused(), running_programs(&world)),
        (true, vec![second]),
        "(refused, running): {}",
        r.tail()
    );
    kill_now(second);
    no_check_fired(&world, "after the -r");
}

/// With jars off the program dies with its spyc, unless it ignores the
/// hangup: `spyc -r` finds the restarted one running, and starts none beside
/// it.
#[test]
fn a_crash_after_a_restart_with_jars_off_starts_no_second_program() {
    let _turn = Turn::take();
    let world = world_pausing_at("autosave");
    let home = home_running(&world, STUBBORN, false);
    let mut a = one_tab_in(&world, &home);
    saved_as(&world, "running", &a);
    let go = fifo(&world, "autosave");
    restart(&a);
    let held = hold(&go, "the spyc stands before its save");
    started(&world, 2, &a);
    let second = world.starts()[1].0;
    crash(&mut a);
    drop(held);
    let r = restored(&world);
    let refused = || squeezed(&r.text()).contains(&format!("kill{second}"));
    eventually(
        "the -r spyc names the program that runs, or starts another",
        || refused() || world.starts().len() > 2,
        || format!("starts {:?}\n{}", world.starts(), r.tail()),
    );
    let seen = (world.starts().len(), running_programs(&world));
    for pid in running_programs(&world) {
        let pid = rustix::process::Pid::from_raw(pid).unwrap();
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
    assert_eq!(seen, (2, vec![second]), "(started, running): {}", r.tail());
}

/// The jar whose program is `program`, as a process.
fn jar_of_program(world: &World, program: i32) -> i32 {
    let mut found = None;
    eventually(
        "the program's jar answers",
        || {
            found = (world.jars().iter())
                .find(|s| pid_of(s, "program_pid") == Some(program))
                .and_then(|s| pid_of(s, "pid"));
            found.is_some()
        },
        String::new,
    );
    found.expect("found above")
}

/// A session whose program and jar have ended is restored, its tab left ended.
/// `^a R` starts that, and spyc and the new jar are killed as spyc stands at
/// `point`, before a save names what it started; the program ignores the hangup.
/// The session still names the program that ended, and the next `spyc -r` starts
/// none beside the new one. Once that has ended too, the tab is left ended, and
/// `^a R` starts it. With `log_stays`, that next spyc is killed with its event
/// log still under the name it drew. With `told`, the save says that a quit told
/// the first program to end: the restore starts the tab itself, by the id it had.
fn a_restore_crashed_with_its_jar_starts_no_second_copy(point: &str, log_stays: bool, told: bool) {
    let _turn = Turn::take();
    let world = world_pausing_at(point);
    let home = home_running(&world, STUBBORN, true);
    let mut a = one_tab_in(&world, &home);
    saved_as(&world, "running", &a);
    // Now, while there is one log: a `-r` spyc killed before it moves its own
    // to this name leaves two.
    let name = session_name(&world);
    let first = world.starts()[0].0;
    let jar = jar_of_program(&world, first);
    crash(&mut a);
    kill_now(jar);
    kill_now(first);
    let named = || saved_tabs(&world)[0]["jar_program"]["pid"].clone();
    let (mut r, go) = if told {
        let file = super::two_restores::session_file(&world, &name);
        let text = std::fs::read_to_string(&file).unwrap();
        let mut saved: serde_json::Value = serde_json::from_str(&text).unwrap();
        saved["projects"][0]["tabs"][0]["program_state"] = "told_to_end".into();
        std::fs::write(&file, saved.to_string()).unwrap();
        let go = fifo(&world, point);
        (restored_pausing(&world, &name, point), go)
    } else {
        let r = restored_pausing(&world, &name, point);
        left_ended(&world, 1, &r);
        // That save made, the next is the start's.
        saved_as(&world, "ended", &r);
        assert_eq!(named(), first, "{}", r.tail());
        let go = fifo(&world, point);
        start_ended(&r);
        (r, go)
    };
    let held = hold(&go, "the restoring spyc stands before its save");
    started(&world, 2, &r);
    let second = world.starts()[1].0;
    let jar = jar_of_program(&world, second);
    marked_as_running(&world, second, &r);
    // One may be made as the start stands: it names no program.
    assert_ne!(named(), second, "premise: no save names the second");
    crash(&mut r);
    drop(held);
    kill_now(jar);
    std::fs::remove_file(&go).unwrap();
    assert!(alive(second), "premise: the program outlived its jar");
    let (mut r, _, number) = spyc_r_row_in(&world, &name, "hr");
    let held = log_stays.then(|| hold_drawn_log(&world, &r));
    r.type_keys(&[number]);
    eventually(
        "the next restore names what runs, or starts a program",
        || squeezed(&r.text()).contains("can'tberestarted") || world.starts().len() > 2,
        || r.tail(),
    );
    assert_eq!(running_programs(&world), vec![second], "{}", r.tail());
    crash(&mut r);
    if let Some((log, _lock)) = &held {
        assert!(log.exists(), "premise: its log is still under that name");
    }
    kill_now(second);
    let (r, _, number) = spyc_r_row_in(&world, &name, "hr2");
    assert!(!r.text().contains("[2]"), "listed twice: {}", r.tail());
    r.type_keys(&[number]);
    left_ended(&world, 2, &r);
    start_ended(&r);
    started(&world, 3, &r);
    assert_eq!(world.starts().len(), 3, "{}", r.tail());
    assert_eq!(running_programs(&world).len(), 1, "{}", r.tail());
}

/// Lock the event log the `-r` spyc `r` has under the name it drew: its lines
/// then never move to the log of the session it restores. That log, and its
/// lock.
fn hold_drawn_log(world: &World, r: &Spyc) -> (PathBuf, std::fs::File) {
    let said = format!("started, pid {}", r.pid());
    let mut held = None;
    eventually(
        "the -r spyc has a log under the name it drew",
        || {
            held = std::fs::read_dir(world.state().join("spyc/events"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .find(|p| std::fs::read_to_string(p).is_ok_and(|text| text.contains(&said)));
            held.is_some()
        },
        || r.tail(),
    );
    let path = held.expect("found above");
    let log = std::fs::File::open(&path).unwrap();
    rustix::fs::flock(&log, rustix::fs::FlockOperation::LockExclusive).unwrap();
    (path, log)
}

#[test]
fn a_restore_crashed_with_its_jar_before_its_save_starts_no_second_copy() {
    a_restore_crashed_with_its_jar_starts_no_second_copy("autosave", false, false);
}

#[test]
fn a_restore_crashed_with_its_jar_before_it_lands_starts_no_second_copy() {
    a_restore_crashed_with_its_jar_starts_no_second_copy("tab.jar-started", false, false);
}

#[test]
fn a_told_tabs_restore_crashed_with_its_jar_before_its_save_starts_no_second_copy() {
    a_restore_crashed_with_its_jar_starts_no_second_copy("autosave", false, true);
}

#[test]
fn a_told_tabs_restore_crashed_with_its_jar_before_it_lands_starts_no_second_copy() {
    a_restore_crashed_with_its_jar_starts_no_second_copy("tab.jar-started", false, true);
}

/// The last spyc but one is killed before its log goes by the session's name:
/// `spyc -r` lists the session by that name all the same.
#[test]
fn a_restore_crashed_before_its_log_moves_leaves_its_session_to_restore() {
    a_restore_crashed_with_its_jar_starts_no_second_copy("autosave", true, false);
}
