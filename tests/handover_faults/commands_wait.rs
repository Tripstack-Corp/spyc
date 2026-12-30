//! #2788, the rule with every kind of tab at once: after a crash or a restart of
//! the machine a command waits for the user, a shell and an agent start again, and
//! whatever moment spyc is killed at, no program is started beside one that runs.

use super::super::detach_window;
use super::super::saved_since::tabs_saved_by;
use super::super::two_restores::start_held;
use super::*;

/// A program that notes its pid in `root/NAME`, or in `root/NAME.beside` where the
/// one before it still runs, then does `then`.
fn noting(world: &World, name: &str, then: &str) -> String {
    let at = world.root.join(name).display().to_string();
    format!(
        "#!/bin/sh\nlast=$(tail -n 1 {at}.ran 2>/dev/null)\n\
         [ -n \"$last\" ] && kill -0 $last 2>/dev/null && echo $$ >> {at}.beside\n\
         echo $$ >> {at}.ran\necho $$ $(pwd -P) >> {}\n{then}\n",
        world.starts_file().display()
    )
}

fn runs(world: &World, name: &str) -> Vec<i32> {
    let ran = world.root.join(format!("{name}.ran"));
    let text = std::fs::read_to_string(ran).unwrap_or_default();
    text.lines().filter_map(|l| l.trim().parse().ok()).collect()
}

fn running_of(world: &World, name: &str) -> usize {
    runs(world, name).into_iter().filter(|p| alive(*p)).count()
}

fn none_beside(world: &World, names: &[&str], when: &str) {
    for name in names {
        let beside = world.root.join(format!("{name}.beside"));
        assert!(!beside.exists(), "{when}: {name} was started beside itself");
        assert!(running_of(world, name) <= 1, "{when}: {name} runs twice");
    }
}

/// Every program noted under `names` is ended.
fn end_every(world: &World, names: &[&str]) {
    for pid in names.iter().flat_map(|name| runs(world, name)) {
        if alive(pid) {
            kill_now(pid);
        }
    }
}

/// The user has said no to every agent's wiring, so nothing asks.
fn wires_nothing(world: &World) {
    let state = world.state().join("spyc");
    std::fs::create_dir_all(&state).unwrap();
    let no = r#"{"claude": false, "codex": false, "agy": false, "zot": false}"#;
    std::fs::write(state.join("wiring.json"), no).unwrap();
}

/// A home whose startup tabs are `tabs`, each a table's lines.
fn home_with(world: &World, tabs: &[String]) -> PathBuf {
    let home = world.root.join("hs");
    std::fs::create_dir(&home).unwrap();
    let tabs: String = tabs
        .iter()
        .map(|t| format!("[[pane.tab]]\n{t}\n"))
        .collect();
    std::fs::write(home.join(".spycrc.toml"), tabs).unwrap();
    home
}

/// `name`, a stand-in in a directory of its own, noting itself as `noted`.
fn stand_in(world: &World, noted: &str, name: &str) -> String {
    let dir = world.root.join(format!("bin-{noted}"));
    std::fs::create_dir(&dir).unwrap();
    let program = dir.join(name);
    write_program(&program, noting(world, noted, "exec cat")).unwrap();
    program.display().to_string()
}

fn all_saved(world: &World, a: &Spyc, n: usize) {
    eventually(
        "a save names every program",
        || {
            let tabs = tabs_saved_by(world, a);
            let named = |t: &&serde_json::Value| {
                t["program_state"] == "running" && t["jar_program"].is_object()
            };
            tabs.iter().filter(named).count() == n
        },
        || a.tail(),
    );
}

const KINDS: [&str; 5] = ["shell", "agent", "hinted", "cd", "dev"];

/// spyc, every jar and every program go at once, and the runtime directory with
/// them. `spyc -r` starts the shell, the agent, the one a wrapper starts by its
/// `agent` and the one behind a `cd`, once each. The dev server waits, its tab says
/// which keys start it, and `:start-held` does, once.
#[test]
fn after_the_machine_went_down_only_the_command_waits() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    wires_nothing(&world);
    let command = |c: &str| format!("command = \"{c}\"\n");
    let hinted = stand_in(&world, "hinted", "start-it");
    let behind = stand_in(&world, "cd", "claude");
    let tabs = [
        command(&stand_in(&world, "dev", "serve")),
        command(&stand_in(&world, "shell", "bash")),
        command(&stand_in(&world, "agent", "claude")),
        format!("{}agent = \"claude\"\n", command(&hinted)),
        command(&format!("cd / && {behind}")),
    ];
    let home = home_with(&world, &tabs);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let mut a = Spyc::start(&world, spyc, (&home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    all_saved(&world, &a, KINDS.len());
    let name = session_name(&world);
    let jars: Vec<i32> = (world.jars().iter())
        .filter_map(|s| pid_of(s, "pid"))
        .collect();
    assert_eq!(jars.len(), KINDS.len(), "premise: each in a jar");
    crash(&mut a);
    jars.into_iter().for_each(kill_now);
    end_every(&world, &KINDS);
    for socket in std::fs::read_dir(world.runtime().join("spyc/jars"))
        .unwrap()
        .flatten()
    {
        let _ = std::fs::remove_file(socket.path());
    }

    let r = restored(&world);
    println!("restored {name}");
    let count = |name: &str| runs(&world, name).len();
    eventually(
        "every tab but the command's starts again, or comes back ended",
        || {
            let tabs = tabs_saved_by(&world, &r);
            let settled = |t: &serde_json::Value| {
                t["program_state"] == "ended"
                    || (t["program_state"] == "running" && t["jar_program"].is_object())
            };
            tabs.len() == KINDS.len() && tabs.iter().all(settled)
        },
        || r.tail(),
    );
    let counts = KINDS.map(count);
    assert_eq!(counts, [2, 2, 2, 2, 1], "{KINDS:?}: {}", r.tail());
    none_beside(&world, &KINDS, "after the restore");

    // What its user reads: the tab in front.
    let screen = squeezed(&r.text());
    for says in ["[exit unknown]", "^a R runs it again", ":start-held"] {
        assert!(screen.contains(&squeezed(says)), "{says:?}: {}", r.tail());
    }
    start_held(&world, &r, 1);
    eventually("the command runs", || count("dev") == 2, || r.tail());
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(KINDS.map(count), [2; 5], "{}", r.tail());
    none_beside(&world, &KINDS, "after :start-held");
    end_every(&world, &KINDS);
}

/// A program that takes a while to end once told to.
const SLOW_TO_END: &str = "trap 'sleep 0.2; exit 0' TERM HUP\nwhile :; do sleep 0.02; done";
const TWO: [&str; 2] = ["dev", "shell"];

/// spyc with a dev server and a shell, both slow to end, saved as they run.
fn slow_pair(world: &World) -> Spyc {
    wires_nothing(world);
    let mut tabs = Vec::new();
    for (noted, name) in [("dev", "serve"), ("shell", "bash")] {
        let program = world.root.join(name);
        write_program(&program, noting(world, noted, SLOW_TO_END)).unwrap();
        tabs.push(format!("command = \"{}\"\n", program.display()));
    }
    let home = home_with(world, &tabs);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let a = Spyc::start(world, spyc, (&home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    all_saved(world, &a, 2);
    a
}

/// `SIGKILL`, spyc having gone by itself or not.
fn kill_wherever_it_is(s: &mut Spyc) {
    let pid = rustix::process::Pid::from_raw(s.pid()).expect("a pid");
    let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    let _ = s.exit();
}

/// `spyc -r` after spyc was killed `when`: the shell runs, one copy, and the
/// command runs, one copy, or its tab says that it doesn't. `:start-held` or
/// `^a R` is all that starts it.
fn comes_back_right(world: &World, name: &str, when: &str) {
    let before = runs(world, "dev").len();
    let (r, _, number) = spyc_r_row_in(world, name, "hr");
    r.type_keys(&[number]);
    let mut states = Vec::new();
    eventually(
        &format!("{when}: each tab runs or has ended"),
        || {
            let tabs = tabs_saved_by(world, &r);
            states = (tabs.iter())
                .map(|t| t["program_state"].as_str().unwrap_or("none").to_owned())
                .collect();
            let runs = |name: &str| usize::from(running_of(world, name) == 1);
            let running = states.iter().filter(|s| *s == "running").count();
            let ended = states.iter().filter(|s| *s == "ended").count();
            states.len() == 2 && running + ended == 2 && running == runs("dev") + runs("shell")
        },
        || format!("{when}: {:?}\n{}", world.root, r.tail()),
    );
    none_beside(world, &TWO, when);
    let (dev, shell) = (running_of(world, "dev"), running_of(world, "shell"));
    println!(
        "{when}: {states:?}, dev {before} -> {} runs, {dev} on; shell {} runs, {shell} on",
        runs(world, "dev").len(),
        runs(world, "shell").len()
    );
    assert_eq!(shell, 1, "{when}: the shell didn't come back: {}", r.tail());
    if dev == 0 {
        assert_eq!(
            runs(world, "dev").len(),
            before,
            "{when}: run, and not kept"
        );
        start_held(world, &r, 1);
        eventually(
            &format!("{when}: :start-held starts it"),
            || running_of(world, "dev") == 1,
            || r.tail(),
        );
        none_beside(world, &TWO, when);
    }
    end_every(world, &TWO);
}

/// spyc is killed so many ms into a quit, while its programs are still ending.
#[test]
fn a_quit_killed_at_any_moment_starts_nothing_twice() {
    let _turn = Turn::take();
    for ms in [0, 10, 40, 80, 150, 250, 350, 500, 800] {
        let world = World::new();
        let mut a = slow_pair(&world);
        let name = session_name(&world);
        a.type_keys(b"\x01k:q\r");
        std::thread::sleep(Duration::from_millis(ms));
        kill_wherever_it_is(&mut a);
        // What the quit told ends by itself; what it hadn't runs on.
        std::thread::sleep(Duration::from_millis(400));
        comes_back_right(&world, &name, &format!("{ms} ms into the quit"));
    }
}

/// spyc is killed so many ms after the `y` of a `^a R` on the command's tab.
#[test]
fn a_restart_killed_at_any_moment_starts_nothing_twice() {
    let _turn = Turn::take();
    for ms in [0, 10, 40, 80, 150, 220, 260, 300, 350, 450, 700] {
        let world = World::new();
        let mut a = slow_pair(&world);
        let name = session_name(&world);
        // The first tab is in front, the command's.
        restart(&a);
        std::thread::sleep(Duration::from_millis(ms));
        kill_wherever_it_is(&mut a);
        std::thread::sleep(Duration::from_millis(400));
        comes_back_right(&world, &name, &format!("{ms} ms into the ^a R"));
    }
}

/// The spyc that restores is killed so many ms after the pick, both programs and
/// their jars having gone with the first. The next one starts nothing twice.
#[test]
fn a_restore_killed_at_any_moment_starts_nothing_twice() {
    let _turn = Turn::take();
    for ms in [0, 20, 60, 120, 200, 400, 900, 2500] {
        let world = World::new();
        let mut a = slow_pair(&world);
        let jars: Vec<i32> = (world.jars().iter())
            .filter_map(|s| pid_of(s, "pid"))
            .collect();
        crash(&mut a);
        jars.into_iter().for_each(kill_now);
        end_every(&world, &TWO);
        let name = session_name(&world);
        let (mut r, _, number) = detach_window::spyc_r_row_in(&world, &name, "hq");
        r.type_keys(&[number]);
        std::thread::sleep(Duration::from_millis(ms));
        kill_wherever_it_is(&mut r);
        let sessions = world.saved();
        println!("{ms} ms: {} sessions", sessions.len());
        comes_back_right(&world, &name, &format!("{ms} ms into the restore"));
        assert_eq!(
            runs(&world, "dev").len(),
            2,
            "{ms} ms: only :start-held ran it again"
        );
    }
}
