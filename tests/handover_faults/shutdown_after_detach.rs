//! #2583: `spyc shutdown` as soon as a `^d` has freed its terminal: the spyc
//! in the session's jar is still taking its tabs back. Once the shutdown says
//! the session has shut down, none of its programs runs on (owner ruling 93).

use super::*;

/// `spyc shutdown -y`, run from outside every session.
fn shutdown(world: &World) -> (bool, String) {
    let home = world.root.join("ha");
    let vars = world.env(&home);
    shutdown_as(&home, vars)
}

fn shutdown_as(
    home: &Path,
    vars: impl IntoIterator<Item = (impl AsRef<std::ffi::OsStr>, impl AsRef<std::ffi::OsStr>)>,
) -> (bool, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_spyc"))
        .args(["shutdown", "-y"])
        .current_dir(home)
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .envs(vars)
        // Its own pause points are the spycs' here, and it passes none.
        .env_remove("SPYC_PAUSE")
        .fork_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    (out.status.success(), said)
}

#[test]
fn a_shutdown_right_after_a_detach_ends_every_tabs_program() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (mut a, jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(&world, &[(a.pid(), jars)]);
    a.type_keys(b"\x04");
    // Asked from the `^d` on, until the session's spyc can be reached: the
    // spyc that detached may still be on its way out.
    let mut said = String::new();
    eventually(
        "spyc shutdown says the session has shut down",
        || {
            let (ok, text) = shutdown(&world);
            said = text;
            ok
        },
        String::new,
    );
    assert!(said.contains("has shut down"), "{said}");
    let on: Vec<i32> = (before.jars.values().copied())
        .filter(|p| alive(*p))
        .collect();
    assert!(
        on.is_empty(),
        "programs {on:?} run on after the shutdown said: {said}; the logs: {:?}",
        logs(&world)
    );
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    assert_eq!(world.starts().len(), TABS, "a program started again");
    comes_back_whole(&world, "a shutdown right after a detach");
}

/// `spyc -r` of a session that was shut down has every tab running again:
/// each program once, whether it was left running or starts anew (#2605).
fn comes_back_whole(world: &World, after: &str) {
    let (name, saved) = (session_name(world), states(world));
    let (r, _, number) = detach_window::spyc_r_row_in(world, &name, "hr");
    r.type_keys(&[number]);
    let running = || {
        let pids = world.starts().into_iter().map(|(pid, _)| pid);
        pids.filter(|pid| alive(*pid)).count()
    };
    eventually(
        "every tab runs a program again",
        || running() == TABS,
        || {
            format!(
                "after {after}, {} of {TABS} run; saved as {saved:?}; {}",
                running(),
                r.tail()
            )
        },
    );
    no_check_fired(world, after);
}

/// What the saved sessions say of each tab's program.
fn states(world: &World) -> Vec<String> {
    std::fs::read_dir(world.state().join("spyc/sessions"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .flat_map(|text| {
            text.lines()
                .filter(|l| l.contains("\"program_state\""))
                .map(|l| l.trim().to_string())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// `spyc shutdown -y` until it says how the session ended, on a thread. It
/// exits with an error where a program of it runs on, and only there.
fn shutting_down(world: &World) -> std::sync::mpsc::Receiver<String> {
    let (tx, said) = std::sync::mpsc::channel();
    let (home, vars) = (world.root.join("ha"), world.env(&world.root.join("ha")));
    std::thread::spawn(move || {
        let mut patience = patience::Patience::new("spyc shutdown says so");
        loop {
            let (ok, text) = shutdown_as(&home, vars.clone());
            let runs_on = text.contains("still has programs running");
            if ok || runs_on {
                assert_ne!(ok, runs_on, "its exit status: {text}");
                let _ = tx.send(text);
                return;
            }
            patience.tick(|| text.clone());
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    said
}

/// A `^d` with one spyc held at `point` as the shutdown is asked for: every
/// tab's program ends once it goes on, or the shutdown says that some run on.
fn shut_down_with_a_spyc_held_at(point: &str, held: fn(&World, i32) -> bool) {
    let _turn = Turn::take();
    let (world, before, said) = shut_down_past(point, held, |_, gate| drop(gate));
    eventually(
        "every program ends, where the shutdown didn't say that some run on",
        || said.contains("still has programs running") || !before.jars.values().any(|p| alive(*p)),
        || format!("the shutdown said: {said}; the logs: {:?}", logs(&world)),
    );
    comes_back_whole(&world, "a shutdown with a spyc held");
}

/// A `^d`, and a shutdown asked for with one spyc standing at `point`, until
/// the session's spyc is `held`; `then` lets it go on, or ends it (its pid).
/// What ran before, and what the shutdown said.
fn shut_down_past(
    point: &str,
    held: fn(&World, i32) -> bool,
    then: fn(i32, spyc_jar::pause::Gate),
) -> (World, Before, String) {
    let (world, go) = World::pausing_spyc_at(point);
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (mut a, jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    if point == "tab.jar-started" {
        // The first spyc's own tab passes; the session's stands there.
        drop(detach_window::hold(
            &go,
            "a tab's start stands in the first spyc",
        ));
    }
    let before = running(&world, &[(a.pid(), jars)]);
    a.type_keys(b"\x04");
    let gate = detach_window::hold(&go, "a spyc stands at the point");
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let own = answered_pid(&world.sessions()[0], "program_pid");
    // Gone, so no other spyc stops there.
    std::fs::remove_file(&go).unwrap();
    let said = shutting_down(&world);
    eventually(
        "the session's spyc is ending",
        || held(&world, own),
        || format!("{:?}", logs(&world)),
    );
    then(own, gate);
    let mut answer = None;
    eventually(
        "spyc shutdown says the session has shut down",
        || {
            answer = answer.take().or_else(|| said.try_recv().ok());
            answer.is_some()
        },
        || format!("{:?}", logs(&world)),
    );
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    (world, before, answer.unwrap())
}

/// The session's spyc is killed while it ends its tabs: the shutdown doesn't
/// say that the session has shut down, a program of it running on, and
/// `spyc -r` brings it back whole (#2605).
#[test]
fn a_shutdown_whose_spyc_is_killed_doesnt_say_the_session_has_shut_down() {
    let _turn = Turn::take();
    let waits = |world: &World, own| {
        let said = "quit: waiting for";
        noted_by(world, own).iter().any(|l| l.contains(said))
    };
    let (world, before, said) = shut_down_past("tab.jar-started", waits, |own, gate| {
        let own = rustix::process::Pid::from_raw(own).unwrap();
        rustix::process::kill_process(own, rustix::process::Signal::KILL).unwrap();
        drop(gate);
    });
    assert!(
        before.jars.values().any(|p| alive(*p)),
        "premise: a program of the session runs on"
    );
    assert!(
        !said.contains("has shut down") && said.contains("still has programs running"),
        "{said}"
    );
    comes_back_whole(&world, "a shutdown whose spyc was killed");
}

/// The session's spyc is asked while a tab it took back hasn't landed on its
/// loop: it waits for the start, and ends the program it brings.
#[test]
fn a_shutdown_ends_the_program_of_a_tab_still_being_taken_back() {
    shut_down_with_a_spyc_held_at("tab.jar-started", |world, own| {
        noted_by(world, own)
            .iter()
            .any(|l| l.contains("quit: waiting for"))
    });
}

/// The session's spyc is asked while the spyc that detached still holds
/// every jar, and has gone before that one lets them go.
#[test]
fn a_shutdown_before_the_detaching_spyc_lets_its_jars_go_says_what_runs_on() {
    shut_down_with_a_spyc_held_at("upgrade.left-loop", |_, own| !alive(own));
}

/// #2496: asked while the session's spyc is between its images, the shutdown
/// says it may be restarting and what to do, not that a file isn't there.
#[test]
fn a_shutdown_while_the_spyc_restarts_says_so() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("upgrade.exec");
    let (installed, socket, jars) = upgrade::moved_into_its_jar(&world);
    let own = answered_pid(&socket, "program_pid");
    wait_owned(&world, &jars, own);
    upgrade::newer_install(&installed);
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    terminal.type_keys(b":upgrade\r");
    let gate = detach_window::hold(&go, "the upgrade stands before its new spyc runs");
    let (ended, said) = shutdown(&world);
    assert!(!ended, "{said}");
    assert!(
        said.contains("may be restarting") && said.contains("spyc shutdown "),
        "the shutdown doesn't say the session's spyc may be restarting: {said}"
    );
    assert!(!said.contains("No such file"), "{said}");
    drop(gate);
    upgrade::upgraded_there(&world, &socket, own, &terminal);
}

/// Every session's event log.
fn logs(world: &World) -> Vec<String> {
    std::fs::read_dir(world.state().join("spyc/events"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .collect()
}
