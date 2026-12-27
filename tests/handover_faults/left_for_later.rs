//! #1882: a `spyc -r` that leaves something of a session for later, a
//! project whose directory has gone or a tab whose jar doesn't answer,
//! restores the rest as a copy and keeps no claim on the session. Once what
//! was missing is back, a second `spyc -r` started while the first runs
//! restores the session: it takes what the first left, and leaves what the
//! first runs to it.

use super::dead_owner::restore_noted;
use super::detach_window::{
    Stopped, crash, crashed_plain, hold, judged_row, listed, ownerless, signal, spyc_r_row_in,
};
use super::saved_since::{
    codex_home_saved, conversations_known, quit, running, started, starts_of, tabs_saved_by,
};
use super::two_restores::fifos;
use super::*;

/// The points these tests hold a restore at: its session read and its jars
/// not asked yet; both done, before it claims the session; and its copy
/// saved, before it gives its claim up.
const ASKING: &str = "restore.asking";
const READ: &str = "restore.read";
const SAVED: &str = "restore.saved";

/// How a session's spyc went.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Went {
    /// Killed: its jars run on, with no owner.
    Crashed,
    /// Quit: its programs and jars have ended.
    Quit,
    /// Quit, no spyc here running a tab in a jar.
    QuitNoJars,
}

/// A session of two projects, `alpha` and `beta`, each a program and a
/// codex, whose spyc has gone. `beta`'s directory is away.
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
    let jars = went != Went::QuitNoJars;
    let (mut owner, name, file) = running(world, jars);
    let beta = world.project("beta");
    owner.type_keys(b" n\x15");
    owner.type_keys(format!("{}\r", beta.display()).as_bytes());
    owner.wait_drawn("beta-files.txt");
    eventually(
        "premise: the session is saved with both projects, their programs running",
        || {
            let whole = |m: &Saved| {
                m.name == name
                    && m.held == 2 * TABS
                    && m.jars.len() == if jars { 2 * TABS } else { 0 }
                    && m.unnamed.is_empty()
            };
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
        Went::Quit | Went::QuitNoJars => {
            quit(world, &mut owner);
            conversations_known(&file);
        }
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

/// A `-r` spyc, its home `home`, held at each of `points` by the FIFO this
/// returns the directory of.
fn held_at(world: &World, away: &Away, home: &str, points: &[&str]) -> (Spyc, PathBuf) {
    let pauses = fifos(world, &format!("p{home}"), points);
    let home = world.home(home, 0);
    if away.went == Went::QuitNoJars {
        std::fs::write(home.join(".spycrc.toml"), "[pane]\njars = false\n").unwrap();
    }
    let spyc = Spyc::start_with(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.root),
        &["-r"],
        &[
            ("SPYC_PAUSE", points.join(",").as_str()),
            ("SPYC_PAUSE_DIR", pauses.to_str().unwrap()),
        ],
    );
    (spyc, pauses)
}

/// Pick the session in `r`'s picker, once its jars have answered.
fn pick(away: &Away, r: &Spyc) {
    let (_, number) = judged_row(r, &away.name);
    r.type_keys(&[number]);
}

/// X restored `alpha` alone, as a copy that is saved and runs its tabs.
fn x_has_alpha(world: &World, away: &Away, x: &Spyc) {
    let restored = restore_noted(world, x);
    assert!(
        restored.contains("restored 1 of 2 projects") && restored.contains("without beta"),
        "premise: X left beta for a later restore: {restored}"
    );
    wait_owned(world, &away.alphas, x.pid());
    assert_eq!(
        tabs_saved_by(world, x).len(),
        TABS,
        "X's copy isn't alpha's tabs"
    );
    let starts = if away.went == Went::Crashed { 2 } else { 3 };
    eventually(
        "X's tabs run",
        || world.starts().len() >= starts * TABS,
        || format!("started {:?}; {}", started(world), x.tail()),
    );
}

/// Y restored the session: `beta`'s tabs are Y's, taken back or started
/// again in their conversations, and `alpha`'s stay X's: Y opens none of
/// them, not even an agent of its own. With no jar to say that X has them, Y
/// starts them again, the agent in a conversation of its own, as any later
/// `spyc -r` does.
fn y_has_beta(world: &World, away: &Away, (x, y): (&Spyc, &Spyc)) {
    let restored = restore_noted(world, y);
    assert!(
        !restored.contains("a copy"),
        "beta's directory is back, and Y restored a copy of {}: {restored}",
        away.name
    );
    // Each tab Y opened is in its file, one still starting too.
    let tabs = tabs_saved_by(world, y);
    let again = if away.went == Went::QuitNoJars {
        TABS
    } else {
        0
    };
    let is_betas = |t: &serde_json::Value| {
        let socket = t["jar_socket"].as_str().map(Path::new);
        away.went == Went::QuitNoJars || away.betas.iter().any(|j| socket == Some(j))
    };
    assert!(
        tabs.len() == TABS + again && tabs.iter().all(is_betas),
        "Y opened other tabs than its own, started {:?}: {restored}: {tabs:#?}",
        started(world)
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
    let times = if away.went == Went::Crashed { 1 } else { 2 };
    eventually(
        "each program has started as often as it was restored",
        || world.starts().len() >= times * 2 * TABS + again,
        || format!("started {:?}; {}", started(world), y.tail()),
    );
    assert_eq!(
        (
            starts_of(world, "program", false),
            starts_of(world, "codex", true),
            starts_of(world, "codex", false)
        ),
        (times * 2 + again / 2, (times - 1) * 2, 2 + again / 2),
        "a program started twice, or an agent didn't resume: {:?}",
        started(world)
    );
    no_check_fired(world, "after both restores");
}

/// X had the session claimed as Y came to it: Y restored a copy, which holds
/// each program back, starts its agents fresh and takes no jar.
fn y_has_a_copy(world: &World, away: &Away, (x, y): (&Spyc, &Spyc)) {
    let restored = restore_noted(world, y);
    assert!(
        restored.contains("a copy") && restored.contains(&format!("pid {} ", x.pid())),
        "Y's restore isn't a copy that names X: {restored}"
    );
    let tabs = tabs_saved_by(world, y);
    assert!(
        (tabs.iter()).all(|t| t["agent_kind"] == "codex" || t["copy_of"].is_string()),
        "Y's copy opened more than its agents: {tabs:#?}"
    );
    for jar in away.alphas.iter().chain(&away.betas) {
        assert_ne!(answered_owner(jar), Some(y.pid()), "Y's copy took a jar");
    }
}

/// X and Y restore one session, their steps in `order`: R, Y reads the
/// record; A, Y asks the jars; C, Y claims the session; S, X saves its copy
/// of `alpha`; G, X gives its claim up. `beta` is back as Y claims. Y takes
/// what X left, or, X's claim standing, a copy.
fn two_restores_in(order: &str, went: Went) {
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let away = with_beta_away(&world, went);
    let (mut x, mut y) = (None, None);
    let (mut asking, mut read, mut saved) = (None, None, None);
    for step in order.chars() {
        eprintln!("{order}, {went:?}: {step}");
        match step {
            'R' => {
                let (spyc, pauses) = held_at(&world, &away, "hy", &[ASKING, READ]);
                asking = Some(hold(&pauses.join(ASKING), "Y stands with the record read"));
                y = Some((spyc, pauses));
            }
            'A' => {
                drop(asking.take());
                let (spyc, pauses) = y.as_ref().unwrap();
                pick(&away, spyc);
                read = Some(hold(&pauses.join(READ), "Y stands with its jars asked"));
            }
            'S' => {
                let (spyc, pauses) = held_at(&world, &away, "hx", &[SAVED]);
                pick(&away, &spyc);
                saved = Some(hold(&pauses.join(SAVED), "X stands with its copy saved"));
                x = Some(spyc);
            }
            'G' => {
                drop(saved.take());
                x_has_alpha(&world, &away, x.as_ref().unwrap());
            }
            'C' => {
                std::fs::rename(&away.moved_to, &away.beta).unwrap();
                drop(read.take());
                let both = (x.as_ref().unwrap(), &y.as_ref().unwrap().0);
                if saved.is_some() {
                    y_has_a_copy(&world, &away, both);
                } else {
                    y_has_beta(&world, &away, both);
                }
            }
            step => panic!("no step {step}"),
        }
    }
}

/// X gives its claim up before Y claims, whenever Y read the record and
/// asked its jars.
const X_FIRST: [&str; 5] = ["RASGC", "RSAGC", "SRAGC", "RSGAC", "SRGAC"];

/// X still has its claim as Y comes to the session.
const X_HOLDS: [&str; 3] = ["RASCG", "RSACG", "SRACG"];

#[test]
fn a_restore_leaves_an_earlier_copys_tabs_to_it_after_a_crash() {
    let _turn = Turn::take();
    for order in X_FIRST {
        two_restores_in(order, Went::Crashed);
    }
}

#[test]
fn a_restore_leaves_an_earlier_copys_tabs_to_it_after_a_quit() {
    let _turn = Turn::take();
    for order in X_FIRST {
        two_restores_in(order, Went::Quit);
    }
}

#[test]
fn without_jars_a_restore_beside_an_earlier_copy_goes_as_a_later_one() {
    let _turn = Turn::take();
    for order in X_FIRST {
        two_restores_in(order, Went::QuitNoJars);
    }
}

#[test]
fn a_restore_beside_a_copy_that_holds_its_claim_is_a_copy_too() {
    let _turn = Turn::take();
    for order in X_HOLDS {
        two_restores_in(order, Went::Crashed);
    }
    for order in X_HOLDS {
        two_restores_in(order, Went::Quit);
    }
}

/// X restores the session while `beta` is away; `beta` comes back, and Y, a
/// second `spyc -r` started then, restores the session beside X.
fn a_later_restore_takes_beta(went: Went) {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let away = with_beta_away(&world, went);
    let (x, _) = held_at(&world, &away, "hx", &[]);
    pick(&away, &x);
    x_has_alpha(&world, &away, &x);
    std::fs::rename(&away.moved_to, &away.beta).unwrap();
    let (y, _) = held_at(&world, &away, "hy", &[]);
    pick(&away, &y);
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

#[test]
fn a_project_away_when_a_session_without_jars_was_restored_comes_back_to_a_later_restore() {
    a_later_restore_takes_beta(Went::QuitNoJars);
}

/// X restores `alpha`, `beta` being away, and is killed with its own session
/// saved and the first session's record not yet cut down to what X left. Both
/// records then name `alpha`'s tabs, and a later restore of the session takes
/// every tab back, none started again (#2481).
#[test]
fn a_part_restore_killed_between_its_two_saves_loses_no_tab() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let away = with_beta_away(&world, Went::Crashed);
    let (mut x, pauses) = held_at(&world, &away, "hx", &[SAVED]);
    pick(&away, &x);
    let gate = hold(&pauses.join(SAVED), "X stands with its copy saved");
    wait_owned(&world, &away.alphas, x.pid());
    gone_from_its_jars(&mut x, &away.alphas);
    drop(gate);
    std::fs::rename(&away.moved_to, &away.beta).unwrap();
    let (y, _) = held_at(&world, &away, "hy", &[]);
    pick(&away, &y);
    let restored = restore_noted(&world, &y);
    assert!(
        !restored.contains("a copy"),
        "Y restored a copy: {restored}"
    );
    let jars = [away.alphas.clone(), away.betas.clone()].concat();
    wait_owned(&world, &jars, y.pid());
    for (socket, program) in &away.programs {
        if let Err(why) = program_held(socket, *program) {
            panic!("after the later restore: {why}");
        }
    }
    assert_eq!(
        (tabs_saved_by(&world, &y).len(), world.starts().len()),
        (2 * TABS, 2 * TABS),
        "Y lost a tab, or started a program again: {restored}"
    );
    no_check_fired(&world, "after the later restore");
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
    assert_eq!(
        (tabs_saved_by(&world, &y).len(), world.starts().len()),
        (silent.len(), TABS),
        "Y opened a tab X has, or a program started again"
    );
    no_check_fired(&world, "after both restores");
}

/// X restores a crashed session, one of its two jars silent, and takes the
/// other. That one's program ends, and `^a R` in X starts it again, in a
/// jar the session never named. A later `spyc -r` of the session takes the
/// silent jar's tab, answering again, and leaves X its own: the program of
/// X's tab doesn't start a second time (#2481).
#[test]
fn a_tab_restarted_after_a_part_restore_is_not_started_by_a_later_restore() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let programs: Vec<i32> = (jars.iter())
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    let (silent, taken) = jars.split_at(1);
    let stopped = Stopped::jars(silent);
    let (x, _, number) = spyc_r_row_in(&world, &name, "hx");
    x.type_keys(&[number]);
    let restored = restore_noted(&world, &x);
    assert!(
        restored.contains("as a copy") && restored.contains("didn't answer"),
        "premise: X left the silent jar for a later restore: {restored}"
    );
    wait_owned(&world, taken, x.pid());
    drop(stopped);
    signal(programs[1], rustix::process::Signal::KILL);
    eventually(
        "the jar whose program ended goes",
        || matches!(ask(&taken[0], "pid"), Said::Gone),
        || x.tail(),
    );
    x.type_keys(b"\x01R");
    eventually(
        "X's tab starts again, in another jar, and X's session names it",
        || {
            let named = |m: &Saved| {
                let new = |j: &PathBuf| !jars.contains(j);
                m.pid == Some(x.pid()) && m.jars.iter().any(new)
            };
            world.starts().len() == TABS + 1 && world.saved().iter().any(named)
        },
        || format!("{:?}; {}", world.saved(), x.tail()),
    );
    let (y, _, number) = spyc_r_row_in(&world, &name, "hy");
    y.type_keys(&[number]);
    let restored = restore_noted(&world, &y);
    let tabs: Vec<PathBuf> = (tabs_saved_by(&world, &y).iter())
        .map(|t| t["jar_socket"].as_str().unwrap_or("no jar").into())
        .collect();
    assert_eq!(
        tabs,
        silent,
        "Y opened a tab X runs already, started again since: {restored}; started {:?}",
        world.starts()
    );
    wait_owned(&world, silent, y.pid());
    if let Err(why) = program_held(&silent[0], programs[0]) {
        panic!("after both restores: {why}");
    }
    assert_eq!(world.starts().len(), TABS + 1, "a program started again");
    no_check_fired(&world, "after both restores");
}
