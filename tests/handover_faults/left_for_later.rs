//! #1882: a `spyc -r` that leaves something of a session for later, a
//! project whose directory has gone or a tab whose jar doesn't answer,
//! restores the rest as a copy and keeps no claim on the session. Once what
//! was missing is back, a second `spyc -r` started while the first runs
//! restores the session: it takes what the first left, and leaves what the
//! first runs to it.

use super::dead_owner::restore_noted;
use super::detach_window::{Stopped, crash, hold, judged_row, listed, ownerless, spyc_r_row_in};
use super::saved_since::{codex_home_saved, quit, running, started, starts_of};
use super::two_restores::{read_fifo, spyc_r_held_at_read};
use super::*;

/// How a session's spyc went.
#[derive(Clone, Copy, PartialEq)]
enum Went {
    /// Killed: its jars run on, with no owner.
    Crashed,
    /// Quit: its programs and jars have ended.
    Quit,
}

/// A session of two projects, `alpha` and `beta`, each a program and a
/// codex in jars, whose spyc has gone. `beta`'s directory is away.
struct Away {
    name: String,
    beta: PathBuf,
    /// Where `beta`'s directory is meanwhile.
    moved_to: PathBuf,
    /// The jars of each project's tabs.
    alphas: Vec<PathBuf>,
    betas: Vec<PathBuf>,
    /// Every jar, with the program it holds.
    programs: Vec<(PathBuf, i32)>,
    went: Went,
}

/// The jars project `n` of the session in `file` names as its tabs'.
fn jars_of_project(file: &Path, n: usize) -> Vec<PathBuf> {
    let record: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let tabs = record["projects"][n]["tabs"].as_array().unwrap();
    (tabs.iter().filter_map(|t| t["jar_socket"].as_str()))
        .map(PathBuf::from)
        .collect()
}

fn with_beta_away(world: &World, went: Went) -> Away {
    let (mut owner, name, file) = running(world, true);
    let beta = world.project("beta");
    owner.type_keys(b" n\x15");
    owner.type_keys(format!("{}\r", beta.display()).as_bytes());
    owner.wait_drawn("beta-files.txt");
    eventually(
        "premise: the session is saved with both projects, their programs running",
        || {
            let whole = |m: &Saved| m.name == name && m.jars.len() == 2 * TABS;
            world.saved().iter().any(whole)
                && codex_home_saved(&file)
                && world.starts().len() == 2 * TABS
        },
        || format!("{:?}; {}", world.saved(), owner.tail()),
    );
    let (alphas, betas) = (jars_of_project(&file, 0), jars_of_project(&file, 1));
    let programs = (alphas.iter().chain(&betas))
        .map(|j| (j.clone(), answered_pid(j, "program_pid")))
        .collect();
    match went {
        Went::Crashed => gone_from_its_jars(&mut owner, &[alphas.clone(), betas.clone()].concat()),
        Went::Quit => quit(world, &mut owner),
    }
    let moved_to = world.root.join("beta-away");
    std::fs::rename(&beta, &moved_to).unwrap();
    Away {
        name,
        beta,
        moved_to,
        alphas,
        betas,
        programs,
        went,
    }
}

/// Kill `owner`, and wait until each of `jars` says it has no owner.
fn gone_from_its_jars(owner: &mut Spyc, jars: &[PathBuf]) {
    crash(owner);
    eventually(
        "the jars say their owner has gone",
        || jars.iter().all(|j| ownerless(j)),
        String::new,
    );
}

/// X restored `alpha` alone, as a copy that is saved and has its jars.
fn x_has_alpha(world: &World, away: &Away, x: &Spyc) {
    let restored = restore_noted(world, x);
    assert!(
        restored.contains("restored 1 of 2 projects") && restored.contains("without beta"),
        "premise: X left beta for a later restore: {restored}"
    );
    wait_owned(world, &away.alphas, x.pid());
    eventually(
        "X's copy is saved, naming alpha's jars",
        || {
            let mine = |m: &Saved| m.pid == Some(x.pid()) && m.jars.len() == TABS;
            world.saved().iter().any(mine)
        },
        || format!("{:?}; {}", world.saved(), x.tail()),
    );
}

/// Y restored the session: `beta`'s tabs are Y's, taken back or started
/// again in their conversations, and `alpha`'s stay X's.
fn y_has_beta(world: &World, away: &Away, (x, y): (&Spyc, &Spyc)) {
    let restored = restore_noted(world, y);
    assert!(
        !restored.contains("a copy"),
        "beta's directory is back, and Y restored a copy of {}: {restored}",
        away.name
    );
    wait_owned(world, &away.betas, y.pid());
    wait_owned(world, &away.alphas, x.pid());
    if away.went == Went::Crashed {
        for (socket, program) in &away.programs {
            if let Err(why) = program_held(socket, *program) {
                panic!("after both restores: {why}");
            }
        }
    }
    // A quit's programs start again: alpha's in X, beta's in Y.
    let times = if away.went == Went::Quit { 2 } else { 1 };
    eventually(
        "each program has started as often as it was restored",
        || world.starts().len() >= times * 2 * TABS,
        || format!("started {:?}; {}", started(world), y.tail()),
    );
    assert_eq!(
        (
            starts_of(world, "program", false),
            starts_of(world, "codex", true)
        ),
        (times * 2, (times - 1) * 2),
        "a program started twice, or an agent didn't resume: {:?}",
        started(world)
    );
    no_check_fired(world, "after both restores");
}

/// X restores the session while `beta` is away; `beta` comes back, and Y, a
/// second `spyc -r` started then, restores the session beside X.
fn a_later_restore_takes_beta(went: Went) {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let away = with_beta_away(&world, went);
    let (x, _, number) = spyc_r_row_in(&world, &away.name, "hx");
    x.type_keys(&[number]);
    x_has_alpha(&world, &away, &x);
    std::fs::rename(&away.moved_to, &away.beta).unwrap();
    let (y, _, number) = spyc_r_row_in(&world, &away.name, "hy");
    y.type_keys(&[number]);
    y_has_beta(&world, &away, (&x, &y));
}

#[test]
fn a_project_away_when_a_crashed_session_was_restored_comes_back_to_a_later_restore() {
    a_later_restore_takes_beta(Went::Crashed);
}

#[test]
fn a_project_away_when_a_quit_session_was_restored_comes_back_to_a_later_restore() {
    a_later_restore_takes_beta(Went::Quit);
}

/// Y reads the session, its jars asked, and stands there while X restores
/// `alpha` as a copy and gives its claim up. `beta` back and Y let go, what Y
/// read is older than X's copy: Y takes `beta` alone all the same.
fn a_restore_that_read_before_the_copy_takes_beta(went: Went) {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let away = with_beta_away(&world, went);
    let (pauses, fifo) = read_fifo(&world);
    let y = spyc_r_held_at_read(&world, &pauses);
    let (_, number) = judged_row(&y, &away.name);
    y.type_keys(&[number]);
    let gate = hold(&fifo, "Y's restore stands with the session read");
    let (x, _, number) = spyc_r_row_in(&world, &away.name, "hy");
    x.type_keys(&[number]);
    x_has_alpha(&world, &away, &x);
    std::fs::rename(&away.moved_to, &away.beta).unwrap();
    drop(gate);
    y_has_beta(&world, &away, (&x, &y));
}

#[test]
fn a_restore_that_read_a_crashed_session_before_the_copy_leaves_the_copys_tabs() {
    a_restore_that_read_before_the_copy_takes_beta(Went::Crashed);
}

#[test]
fn a_restore_that_read_a_quit_session_before_the_copy_leaves_the_copys_tabs() {
    a_restore_that_read_before_the_copy_takes_beta(Went::Quit);
}

/// A jar that doesn't answer X's restore is left to a later one: answering
/// again, it is Y's, with the program it held, while X keeps the tab it took.
#[test]
fn a_jar_silent_when_a_session_was_restored_is_taken_back_by_a_later_restore() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut owner, name, file) = running(&world, true);
    let jars = jars_of_project(&file, 0);
    let programs: Vec<i32> = (jars.iter())
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    gone_from_its_jars(&mut owner, &jars);
    let (silent, answering) = jars.split_at(1);
    let stopped = Stopped::jars(silent);
    let home = world.home("hx", 0);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let x = Spyc::start_with(&world, spyc, (&home, &world.root), &["-r"], &[]);
    x.type_keys(&[listed(&x, &name)]);
    let restored = restore_noted(&world, &x);
    assert!(
        restored.contains("as a copy") && restored.contains("didn't answer"),
        "premise: X left the silent jar for a later restore: {restored}"
    );
    wait_owned(&world, answering, x.pid());
    eventually(
        "X's copy is saved",
        || world.saved().iter().any(|m| m.pid == Some(x.pid())),
        || x.tail(),
    );
    drop(stopped);
    let (y, _, number) = spyc_r_row_in(&world, &name, "hy");
    y.type_keys(&[number]);
    let restored = restore_noted(&world, &y);
    assert!(
        !restored.contains("a copy"),
        "the jar answers again, and Y restored a copy of {name}: {restored}"
    );
    wait_owned(&world, silent, y.pid());
    wait_owned(&world, answering, x.pid());
    for (socket, program) in jars.iter().zip(programs) {
        if let Err(why) = program_held(socket, program) {
            panic!("after both restores: {why}");
        }
    }
    assert_eq!(world.starts().len(), TABS, "a program started again");
    no_check_fired(&world, "after both restores");
}
