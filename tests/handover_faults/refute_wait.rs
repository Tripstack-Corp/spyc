//! What the user does while a `^d` waits for a starting tab (#2414), and what is
//! let go when the wait ends: an editor runs on, and what is typed reaches the
//! program it was typed to, never the shell spyc would leave.

use super::attach_window::yes_take_it;
use super::detach_window::hold;
use super::starting_tab::{WAITS, drawn_since, landed, one_tab_starting};
use super::*;

/// `$EDITOR`: notes its pid and holds what is typed.
fn editor(world: &World) -> PathBuf {
    let at = world.root.join("ed");
    let root = world.root.display();
    write_program(
        &at,
        format!("#!/bin/sh\necho $$ > '{root}/ed-pid'\nexec cat > '{root}/draft'\n"),
    )
    .unwrap();
    at
}

fn editor_pid(world: &World) -> Option<i32> {
    let text = std::fs::read_to_string(world.root.join("ed-pid")).ok()?;
    text.trim().parse().ok()
}

fn waits(a: &Spyc) {
    let at = a.seen.lock().unwrap().len();
    a.type_keys(b"\x04\x04");
    eventually(
        "the ^d waits",
        || drawn_since(&a.seen, at).contains(WAITS),
        || a.tail(),
    );
}

/// What `V`'s editor shows of `typed`, once it runs: its pid.
fn editor_showing(world: &World, a: &Spyc, typed: &str) -> i32 {
    eventually(
        "the editor runs",
        || editor_pid(world).is_some(),
        || a.tail(),
    );
    a.type_keys(typed.as_bytes());
    eventually(
        "the editor shows what was typed",
        // The screen, not the bytes: another part of it is drawn between two
        // of the letters when they come in two frames.
        || squeezed(&screen::shown(&a.text(), (30, 120))).contains(&squeezed(typed)),
        || a.tail(),
    );
    editor_pid(world).unwrap()
}

/// Every jar and program, a tab's start held among them, once the [`TABS`]
/// startup tabs' programs have each written their start, and `silent` more,
/// which write none, run.
fn as_it_stands(world: &World, silent: usize) -> Before {
    eventually(
        "every jar runs its program, and each startup tab's has written its start",
        || {
            let jars = world.jars();
            jars.len() == TABS + silent
                && world.starts().len() == TABS
                && (jars.iter()).all(|s| pid_of(s, "program_pid").is_some_and(|pid| pid != 0))
        },
        || format!("jars {:?}, starts {:?}", world.jars(), world.starts()),
    );
    let jars = (world.jars().into_iter())
        .map(|s| {
            let program = answered_pid(&s, "program_pid");
            (s, program)
        })
        .collect();
    let mut starts = world.starts();
    starts.sort();
    Before {
        jars,
        starts,
        owners: Vec::new(),
    }
}

/// Whether a session's own jar runs. One killed as it starts may leave its
/// socket, its lock free: no jar's.
fn a_session_jar_runs(world: &World) -> bool {
    (world.sessions().iter()).any(|s| spyc_jar::lock::state(s) != spyc_jar::lock::LockState::Free)
}

/// spyc draws `what`, words run together, after its first `at` bytes.
fn says(a: &Spyc, at: usize, what: &str) {
    eventually(
        &format!("spyc says {what:?}"),
        || drawn_since(&a.seen, at).contains(what),
        || drawn_since(&a.seen, at),
    );
}

/// An editor opened with `V` after the `^d`, words typed into it: spyc stays
/// once the tab has landed, says so, and the editor runs on. Closed, a `^d`
/// goes, losing nothing.
#[test]
fn an_editor_opened_during_the_wait_is_not_ended_by_the_handover() {
    let _turn = Turn::take();
    let (mut world, landing) = World::pausing_spyc_at("tab.jar-started");
    let ed = editor(&world);
    world.knobs.push(("EDITOR", ed.into_os_string()));
    let (mut a, held, before) = one_tab_starting(&world, &landing);
    waits(&a);
    a.type_keys(b"V");
    let ed = editor_showing(&world, &a, "words not saved");
    let at = a.seen.lock().unwrap().len();
    drop(held);
    says(&a, at, "hasstarted");
    assert!(
        a.child.try_wait().unwrap().is_none() && alive(ed),
        "the editor went, its words unsaved: {}",
        a.tail()
    );
    a.type_keys(b"\r\x04");
    eventually("the editor ends", || !alive(ed), || a.tail());
    assert_eq!(
        std::fs::read_to_string(world.root.join("draft")).unwrap(),
        "words not saved\n"
    );
    std::thread::sleep(Duration::from_millis(300));
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    nothing_lost(&world, &before, "an editor open as the wait ended");
}

/// With every tab landed and the editor opened first, `^a Space d` names the
/// file, says to close it, and ends nothing.
#[test]
fn a_detach_over_an_open_editor_names_its_file_and_ends_nothing() {
    let _turn = Turn::take();
    let mut world = World::new();
    let ed = editor(&world);
    world.knobs.push(("EDITOR", ed.into_os_string()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (mut a, jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(&world, &[(a.pid(), jars)]);
    a.type_keys(b"V");
    let ed = editor_showing(&world, &a, "words not saved");
    let at = a.seen.lock().unwrap().len();
    a.type_keys(b"\x01 d");
    says(&a, at, "can'tdetach:closealpha-files.txtfirst");
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        a.child.try_wait().unwrap().is_none() && alive(ed),
        "the editor went, its words unsaved: {}",
        a.tail()
    );
    assert!(world.sessions().is_empty(), "a session's own jar started");
    nothing_lost(&world, &before, "a ^d over an open editor");
}

/// A tab stuck starting and closed, then `^d`: spyc says it waits for that
/// start, `^c` and `Esc` stop the wait, and the `^d` goes once the start has
/// ended, its program with it.
#[test]
fn a_detach_after_closing_the_stuck_tab_waits_and_stops() {
    let _turn = Turn::take();
    let (world, point) = World::pausing_spyc_later("tab.jar-started");
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (mut a, jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(&world, &[(a.pid(), jars)]);
    landed(&world, &a, a.pid(), jars);
    make_fifo(&point);
    a.type_keys(b"\x01c\x15cat\r");
    let held = hold(&point, "the new tab's start stands");
    let stuck: Vec<i32> = (as_it_stands(&world, 1).jars.into_iter())
        .filter(|(s, _)| !before.jars.contains_key(s))
        .map(|(_, program)| program)
        .collect();
    assert_eq!(stuck.len(), 1, "premise: its program runs");
    a.type_keys(b"\x01x");
    eventually(
        "spyc asks whether to close the tab",
        || squeezed(&a.text()).contains("closerunningtab"),
        || a.tail(),
    );
    a.type_keys(b"y");
    std::thread::sleep(Duration::from_millis(500));
    a.type_keys(b"\x01k");
    for stop in [b"\x03", b"\x1b"] {
        let at = a.seen.lock().unwrap().len();
        a.type_keys(b"\x04\x04");
        says(&a, at, "detach(Escstops):waitingforaclosedtab");
        let at = a.seen.lock().unwrap().len();
        a.type_keys(stop);
        says(&a, at, "stoppedwaiting");
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(world.sessions().is_empty(), "it moved the session");
    let at = a.seen.lock().unwrap().len();
    a.type_keys(b"\x04\x04");
    says(&a, at, "detach(Escstops)");
    drop(held);
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the closed tab's program ends",
        || !alive(stuck[0]),
        || format!("{stuck:?}"),
    );
    nothing_lost(&world, &before, "a ^d after a stuck tab was closed");
}

/// A session of two projects in its own jar; a tab starting in one, another
/// spyc's `:attach project` held for it, and its user's `:detach project` of
/// the other under way as the tab lands. No project may end in two sessions.
#[test]
fn a_held_release_is_refused_while_a_project_moves_out() {
    let _turn = Turn::take();
    let (mut world, points) = World::pausing_spyc_later("tab.jar-started,move.jar-started");
    world.release_loop_wait_ms = Some("120000");
    let dir = points.parent().unwrap().to_path_buf();
    let (tab_point, move_point) = (dir.join("tab.jar-started"), dir.join("move.jar-started"));
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (mut a, mut jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let beta = world.project("beta");
    a.type_keys(b" n\x15");
    a.type_keys(format!("{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    jars += TABS;
    let before = running(&world, &[(a.pid(), jars)]);
    let alphas: Vec<PathBuf> = (before.jars.iter())
        .filter(|(_, p)| (before.starts.iter()).any(|(pid, at)| pid == *p && at.ends_with("alpha")))
        .map(|(s, _)| s.clone())
        .collect();
    assert_eq!(alphas.len(), TABS, "premise: {:?}", before.starts);
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        String::new,
    );
    let socket = world.sessions().remove(0);
    let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
    let own = answered_pid(&socket, "program_pid");
    let every: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &every, own);
    eventually(
        "every tab landed there",
        || {
            (noted_by(&world, own).iter())
                .filter(|l| l.contains(": taken back from its jar"))
                .count()
                >= jars
        },
        || format!("{:?}", noted_by(&world, own)),
    );
    let c = Spyc::start(
        &world,
        spyc,
        (&world.home("hc", 0), &world.project("gamma")),
        &[],
        None,
    );
    c.wait_drawn("gamma-files.txt");
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "the session draws",
        || terminal.text().contains("-files.txt"),
        || terminal.text(),
    );
    make_fifo(&tab_point);
    make_fifo(&move_point);
    let in_view = if terminal.text().contains("beta-files.txt") {
        "beta"
    } else {
        "alpha"
    };
    let other = if in_view == "beta" { "alpha" } else { "beta" };
    let moving: Vec<PathBuf> = if other == "alpha" {
        alphas
    } else {
        every
            .iter()
            .filter(|s| !alphas.contains(s))
            .cloned()
            .collect()
    };
    let tab = format!(
        "sh -c 'echo $$ $(pwd -P) >> {}; exec cat'",
        world.starts_file().display()
    );
    terminal.type_keys(format!("\x01c\x15{tab}\r").as_bytes());
    let tab_gate = hold(&tab_point, "the new tab's start stands");
    // A save that comes between the question and the yes ends that yes.
    eventually(
        "the session's save names the new tab",
        || (world.saved().iter()).any(|m| m.pid == Some(own) && m.held > jars),
        || format!("{:?}", noted_by(&world, own)),
    );
    c.type_keys(format!(":attach project {name}\r").as_bytes());
    yes_take_it(&c);
    eventually(
        "the session's spyc holds the release",
        || (noted_by(&world, own).iter()).any(|l| l.contains("another spyc's :attach: waiting")),
        || format!("{:?}\n{}", noted_by(&world, own), c.tail()),
    );
    terminal.type_keys(format!("\x01k:detach project {other}\r").as_bytes());
    let move_gate = hold(&move_point, "the moved session's jar runs, nothing let go");
    drop(tab_gate);
    // The release is answered: the session's spyc goes, or says why not.
    eventually(
        "the held release is answered",
        || {
            !alive(own)
                || squeezed(&c.text()).contains("attachproject")
                    && c.text().contains("someone is using it")
                || c.text().contains("handover")
                || c.text().contains("a detach is under way")
        },
        || format!("{:?}\n{}", noted_by(&world, own), c.tail()),
    );
    let gone = !alive(own);
    std::thread::sleep(Duration::from_secs(1));
    drop(move_gate);
    std::thread::sleep(Duration::from_secs(12));
    let sessions: Vec<_> = (world.sessions().iter())
        .map(|s| (s.clone(), pid_of(s, "program_pid")))
        .collect();
    let owners: Vec<_> = (moving.iter())
        .map(|s| (s.clone(), pid_of(s, "owner_pid"), alive(before.jars[s])))
        .collect();
    let naming: Vec<_> = (world.saved().iter())
        .filter(|m| moving.iter().any(|j| m.jars.contains(j)))
        .map(|m| (m.name.clone(), m.pid, m.running()))
        .collect();
    eprintln!(
        "PROBE move: the giver {own} gone {gone}; the taker {}; sessions {sessions:?}; {other}'s jars \
         {owners:?}; saved sessions naming them {naming:?}; starts {:?}; giver noted {:#?}; taker {}",
        c.pid(),
        world.starts(),
        noted_by(&world, own),
        c.tail()
    );
    assert!(
        !gone && naming.len() == 1,
        "{other} is in two sessions, or the spyc moving it went: {naming:?}"
    );
}

/// A spyc ended at any moment of the wait, or just as it is over, loses no
/// tab and starts none twice.
#[test]
fn a_spyc_killed_at_any_moment_of_the_wait_loses_nothing() {
    let mut seed = std::process::id() ^ 0x9e37_79b9;
    let mut rand = |n: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        u64::from((seed >> 8) % n)
    };
    for round in 0..16 {
        let _turn = Turn::take();
        let (world, landing) = World::pausing_spyc_at("tab.jar-started");
        let (mut a, held, before) = one_tab_starting(&world, &landing);
        let signal = [
            rustix::process::Signal::KILL,
            rustix::process::Signal::HUP,
            rustix::process::Signal::KILL,
            rustix::process::Signal::TERM,
        ][round % 4];
        let after = round % 8 >= 4;
        // Saved as it runs, as a spyc a few seconds old is.
        let mut looks = 0;
        let named = || {
            let saved = world.saved();
            (saved.iter())
                .map(|m| before.jars.keys().filter(|j| m.jars.contains(j)).count())
                .max()
                .unwrap_or(0)
        };
        while named() < TABS && looks < 300 {
            looks += 1;
            std::thread::sleep(Duration::from_millis(100));
        }
        let named = named();
        if after {
            waits(&a);
        } else {
            a.type_keys(b"\x04\x04");
        }
        let ms = rand(if after { 500 } else { 700 });
        let mut held = Some(held);
        if after {
            drop(held.take());
        }
        std::thread::sleep(Duration::from_millis(ms));
        let pid = rustix::process::Pid::from_raw(a.pid()).unwrap();
        let _ = rustix::process::kill_process(pid, signal);
        std::thread::sleep(Duration::from_millis(100));
        drop(held);
        let status = a.exit();
        std::thread::sleep(Duration::from_millis(700));
        let run_on = before.jars.values().filter(|p| alive(**p)).count();
        let sessions = world.sessions().len();
        eprintln!(
            "PROBE kill {round}: saved naming {named}; {signal:?} {ms} ms {} -> {status:?}; {run_on} of {TABS} programs run; \
             session jars {sessions}; starts {}",
            if after {
                "after the start was let go"
            } else {
                "after the ^d"
            },
            world.starts().len()
        );
        assert_eq!(world.starts().len(), TABS, "a program started twice");
        if run_on < TABS {
            assert!(
                signal == rustix::process::Signal::TERM && run_on == 0,
                "a kill ended a tab's program: {run_on} of {TABS} run"
            );
            continue;
        }
        if named < TABS && sessions == 0 {
            continue;
        }
        let back = if sessions == 1 {
            Back::Attach
        } else {
            Back::Restore
        };
        let _back = bring_back(&world, &before, back);
        nothing_lost(&world, &before, &format!("round {round}"));
    }
}

/// The terminal's window closed during the wait: as with none, spyc goes and
/// leaves every program running. The tab opened just before is saved too, though
/// it was still starting (#2534), and comes back with the others.
#[test]
fn a_window_closed_during_the_wait_leaves_every_program() {
    let _turn = Turn::take();
    let (world, point) = World::pausing_spyc_later("tab.jar-started");
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", TABS);
    let mut a = Spyc::start_closable(&world, spyc, (&home, &world.project("alpha")));
    a.wait_drawn("alpha-files.txt");
    let pid = a.spyc_pid();
    let before = running(&world, &[(pid, TABS)]);
    landed(&world, &a, pid, TABS);
    make_fifo(&point);
    a.type_keys(b"\x01c\x15cat\r");
    let held = hold(&point, "the new tab's start stands");
    a.type_keys(b"\x01k\x04\x04");
    eventually(
        "the ^d waits",
        || a.text().contains("detach (Esc stops)"),
        || a.tail(),
    );
    a.close_terminal();
    std::thread::sleep(Duration::from_secs(3));
    let left_held = !alive(pid);
    drop(held);
    eventually("spyc ends", || !alive(pid), || a.tail());
    std::thread::sleep(Duration::from_secs(1));
    eprintln!(
        "PROBE window: spyc gone with the start still held {left_held}; session jars {}; jars {}",
        world.sessions().len(),
        world.jars().len()
    );
    nothing_lost(&world, &before, "a window closed during the wait");
    let back = if world.sessions().is_empty() {
        Back::Restore
    } else {
        Back::Attach
    };
    let saved = world.saved();
    let named: Vec<PathBuf> = saved.iter().flat_map(|m| m.jars.clone()).collect();
    let opened: Vec<&PathBuf> = (named.iter())
        .filter(|jar| !before.jars.contains_key(*jar))
        .collect();
    assert_eq!(
        opened.len(),
        1,
        "the tab opened last isn't saved: {saved:?}"
    );
    // No program of it ran: its start stood before its jar was asked for one.
    let jars = (before.jars.clone().into_iter()).chain([(opened[0].clone(), 0)]);
    let with_it = Before {
        jars: jars.collect(),
        starts: before.starts.clone(),
        owners: before.owners.clone(),
    };
    let _back = bring_back(&world, &with_it, back);
    nothing_lost(&world, &before, "brought back after the window closed");
}

/// An `:upgrade` refused while a `^d` waits leaves the wait. Its keys are work:
/// once the tab has landed spyc stays, and a `^d` goes.
#[test]
fn an_upgrade_refused_during_the_wait_leaves_it() {
    let _turn = Turn::take();
    let (world, landing) = World::pausing_spyc_at("tab.jar-started");
    let (mut a, held, before) = one_tab_starting(&world, &landing);
    waits(&a);
    a.type_keys(b":upgrade\r");
    eventually(
        "the upgrade is refused",
        || a.text().contains("no newer spyc is installed"),
        || a.tail(),
    );
    let at = a.seen.lock().unwrap().len();
    drop(held);
    says(&a, at, "hasstarted");
    a.type_keys(b"\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    nothing_lost(&world, &before, "an :upgrade refused during the wait");
}

/// Two projects in a plain spyc: a `^d` waits for a tab starting in one, its
/// user moves the other out meanwhile, and the tab lands before the move is
/// over. Each project ends in one session, each program the one that ran.
#[test]
fn a_project_moved_out_during_the_wait_ends_in_one_session() {
    let _turn = Turn::take();
    let (world, points) = World::pausing_spyc_later("tab.jar-started,move.jar-started");
    let dir = points.parent().unwrap().to_path_buf();
    let (tab_point, move_point) = (dir.join("tab.jar-started"), dir.join("move.jar-started"));
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (mut a, jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    a.type_keys(b" n\x15");
    a.type_keys(format!("{}\r", world.project("beta").display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    let before = running(&world, &[(a.pid(), jars + TABS)]);
    landed(&world, &a, a.pid(), jars + TABS);
    make_fifo(&tab_point);
    make_fifo(&move_point);
    a.type_keys(b"\x01c\x15cat\r");
    let tab_gate = hold(&tab_point, "the new tab's start stands");
    a.type_keys(b"\x01k\x04\x04");
    eventually(
        "the ^d waits",
        || a.text().contains("detach (Esc stops)"),
        || a.tail(),
    );
    a.type_keys(b":detach project alpha\r");
    let move_gate = hold(&move_point, "the moved session's jar runs");
    drop(tab_gate);
    std::thread::sleep(Duration::from_secs(2));
    let went_early = a.child.try_wait().unwrap().is_some();
    let at = a.seen.lock().unwrap().len();
    drop(move_gate);
    // Its keys were work, so the `^d` is asked again.
    says(&a, at, "hasstarted");
    a.type_keys(b"\x04");
    let mut looks = 0;
    while a.child.try_wait().unwrap().is_none() && looks < 400 {
        looks += 1;
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_secs(4));
    let naming: Vec<_> = (before.jars.keys())
        .map(|j| world.saved().iter().filter(|m| m.jars.contains(j)).count())
        .collect();
    let tail = a.tail();
    eprintln!(
        "PROBE two projects: went before the move was over {went_early}; left {}; session jars {}; \
         sessions naming each jar {naming:?}; tail {}",
        a.child.try_wait().unwrap().is_some(),
        world.sessions().len(),
        &tail[tail.len().saturating_sub(500)..]
    );
    nothing_lost(&world, &before, "a project moved out during the wait");
    assert!(!went_early, "the ^d went on in the middle of a move");
    assert!(
        naming.iter().all(|n| *n == 1),
        "a project in two sessions, or none: {naming:?}"
    );
}

/// A tab that writes what it reads to `got`, and a second one stuck starting
/// with the `^d` waiting for it, the first in view: the gate that holds it.
fn typing_while_it_waits(world: &World, a: &Spyc, point: &Path, got: &Path) -> Gate {
    a.type_keys(format!("\x01c\x15sh -c 'exec cat > {}'\r", got.display()).as_bytes());
    landed(world, a, a.pid(), TABS + 1);
    make_fifo(point);
    a.type_keys(b"\x01c\x15cat\r");
    let held = hold(point, "the new tab's start stands");
    std::fs::remove_file(point).unwrap();
    a.type_keys(b"\x01k\x04\x04");
    let waits = "detach: waiting for the tab cat's jar to start";
    eventually(
        "the ^d waits for the second tab",
        || (noted_by(world, a.pid()).iter()).any(|l| l.ends_with(waits)),
        || format!("{:?}\n{}", noted_by(world, a.pid()), a.tail()),
    );
    a.type_keys(format!("\x01{}\x01j", TABS + 1).as_bytes());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(world.sessions().len(), 0);
    held
}

/// `got` holds the lines `w000` to the `typed`th, each once, in order.
fn every_line_read(a: &Spyc, got: &Path, typed: usize) {
    let want = (0..typed).fold(String::new(), |all, n| all + &format!("w{n:03}\n"));
    let read = || std::fs::read_to_string(got).unwrap_or_default();
    eventually(
        "the program reads every line typed to it",
        || read() == want,
        || format!("{:?}\n{}", read(), a.tail()),
    );
}

/// Lines typed into the pane as the wait ends all reach the program, in order,
/// and spyc stays.
#[test]
fn what_is_typed_into_the_pane_as_the_wait_ends_reaches_its_program() {
    let _turn = Turn::take();
    let (world, point) = World::pausing_spyc_later("tab.jar-started");
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (mut a, _jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let got = world.root.join("typed");
    let mut held = Some(typing_while_it_waits(&world, &a, &point, &got));
    for n in 0..40 {
        if n == 10 {
            drop(held.take());
        }
        a.type_keys(format!("w{n:03}\r").as_bytes());
        std::thread::sleep(Duration::from_millis(40));
    }
    every_line_read(&a, &got, 40);
    assert!(a.child.try_wait().unwrap().is_none(), "spyc went");
    assert!(world.sessions().is_empty(), "it moved the session");
}

/// Lines typed into the starting tab itself, and nothing after, reach its
/// program once it has landed: with no key and no output to wake it, spyc
/// sends them by itself.
#[test]
fn what_is_typed_into_a_starting_tab_reaches_its_program_with_no_key_after() {
    let _turn = Turn::take();
    let (world, point) = World::pausing_spyc_later("tab.jar-started");
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (mut a, _jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    landed(&world, &a, a.pid(), TABS);
    let got = world.root.join("typed");
    make_fifo(&point);
    a.type_keys(format!("\x01c\x15sh -c 'exec cat > {}'\r", got.display()).as_bytes());
    let held = hold(&point, "the new tab's start stands");
    std::fs::remove_file(&point).unwrap();
    for n in 0..5 {
        a.type_keys(format!("w{n:03}\r").as_bytes());
    }
    let shown = "[inputheld]";
    eventually(
        "the tab says that it holds what is typed",
        || squeezed(&a.text()).contains(shown),
        || a.tail(),
    );
    drop(held);
    every_line_read(&a, &got, 5);
    assert!(a.child.try_wait().unwrap().is_none(), "spyc went");
}

/// Nothing typed before the tab lands, so the `^d` goes on: what is typed
/// while the session's own jar starts stops it, that jar and its spyc ended,
/// and reaches the program. `^d` then goes, losing nothing.
#[test]
fn what_is_typed_as_the_sessions_jar_starts_stops_it_and_reaches_its_program() {
    let _turn = Turn::take();
    let (world, points) = World::pausing_spyc_later("tab.jar-started,detach.jar-starting");
    let dir = points.parent().unwrap().to_path_buf();
    let (tab, jar) = (dir.join("tab.jar-started"), dir.join("detach.jar-starting"));
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (mut a, _jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let got = world.root.join("typed");
    let held = typing_while_it_waits(&world, &a, &tab, &got);
    let before = as_it_stands(&world, 2);
    // Asked again: what was typed before it counts no more.
    a.type_keys(b"\x01k\x04");
    std::thread::sleep(Duration::from_millis(300));
    make_fifo(&jar);
    drop(held);
    let starting = hold(&jar, "the session's own jar is about to start");
    std::fs::remove_file(&jar).unwrap();
    a.type_keys(b"\x01j");
    for n in 0..5 {
        a.type_keys(format!("w{n:03}\r").as_bytes());
    }
    std::thread::sleep(Duration::from_millis(300));
    drop(starting);
    every_line_read(&a, &got, 5);
    assert!(a.child.try_wait().unwrap().is_none(), "spyc went");
    eventually(
        "no session's jar is left",
        || !a_session_jar_runs(&world),
        || format!("{:?}", world.sessions()),
    );
    nothing_lost(&world, &before, "typed as the session's jar started");
    a.type_keys(b"\x01k\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    nothing_lost(&world, &before, "a ^d after one that was stopped");
    no_check_fired(&world, "a ^d stopped by typing");
}

/// `Esc` stops that start as it stops the wait.
#[test]
fn esc_as_the_sessions_jar_starts_stops_it() {
    let _turn = Turn::take();
    let (world, points) = World::pausing_spyc_later("tab.jar-started,detach.jar-starting");
    let dir = points.parent().unwrap().to_path_buf();
    let (tab, jar) = (dir.join("tab.jar-started"), dir.join("detach.jar-starting"));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (mut a, jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    landed(&world, &a, a.pid(), jars);
    make_fifo(&tab);
    a.type_keys(b"\x01c\x15cat\r");
    let held = hold(&tab, "the new tab's start stands");
    std::fs::remove_file(&tab).unwrap();
    let before = as_it_stands(&world, 1);
    a.type_keys(b"\x01k\x04\x04");
    eventually(
        "the ^d waits",
        || a.text().contains("detach (Esc stops)"),
        || a.tail(),
    );
    make_fifo(&jar);
    drop(held);
    let starting = hold(&jar, "the session's own jar is about to start");
    a.type_keys(b"\x1b");
    std::thread::sleep(Duration::from_millis(300));
    let at = a.seen.lock().unwrap().len();
    drop(starting);
    // Drawn over "stopping; the session's jar is ended", cell by cell.
    says(&a, at, "ed;spyc");
    assert!(a.child.try_wait().unwrap().is_none(), "spyc went");
    assert!(!a_session_jar_runs(&world), "it moved the session");
    nothing_lost(&world, &before, "a start stopped with Esc");
}

/// The wheel, over the list and the pane, and a button let go of say nothing of
/// the user being at work: the `^d` goes by itself once the tab has landed.
#[test]
fn the_wheel_during_the_wait_leaves_it() {
    let _turn = Turn::take();
    let (world, landing) = World::pausing_spyc_at("tab.jar-started");
    let (mut a, held, before) = one_tab_starting(&world, &landing);
    eventually(
        "spyc has the mouse",
        || a.text().contains("\x1b[?1000h"),
        || a.tail(),
    );
    waits(&a);
    a.type_keys(b"\x1b[<64;10;5M\x1b[<65;10;25M\x1b[<0;10;5m");
    std::thread::sleep(Duration::from_millis(300));
    drop(held);
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    nothing_lost(&world, &before, "the wheel turned during the wait");
}
