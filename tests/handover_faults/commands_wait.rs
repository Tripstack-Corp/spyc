//! #2788, the rule with every kind of tab at once: after a crash or a restart of
//! the machine a command waits for the user, a shell and an agent start again, and
//! whatever moment spyc is killed at, no program is started beside one that runs.

use super::super::detach_window;
use super::super::saved_since::tabs_saved_by;
use super::super::two_restores::start_held;
use super::*;

#[path = "ended_stays.rs"]
mod ended_stays;

/// A script that notes its pid in `root/NAME.ran`, and in `root/NAME.beside` where
/// the one before it still runs, then does `then`.
fn noting(world: &World, name: &str, then: &str) -> String {
    let at = world.root.join(name).display().to_string();
    format!(
        "last=$(tail -n 1 {at}.ran 2>/dev/null)\n\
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

fn end_every_jar(world: &World) {
    let pids = world.jars();
    (pids.iter().filter_map(|jar| pid_of(jar, "pid"))).for_each(kill_now);
}

/// What `s` shows now.
fn drawn(s: &Spyc) -> String {
    screen::shown(&s.text(), (30, 120))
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
    let tabs = format!("[[pane.tab]]\n{}", tabs.join("\n[[pane.tab]]\n"));
    std::fs::write(home.join(".spycrc.toml"), tabs).unwrap();
    home
}

/// `name`, a stand-in in a directory of its own, noting itself as `noted`.
fn stand_in(world: &World, noted: &str, name: &str) -> String {
    let dir = world.root.join(format!("bin-{noted}"));
    std::fs::create_dir(&dir).unwrap();
    let program = dir.join(name);
    write_program(
        &program,
        format!("#!/bin/sh\n{}", noting(world, noted, "exec cat")),
    )
    .unwrap();
    program.display().to_string()
}

/// The tabs of the session's finished save, none before there is one: the file
/// a save is still writing, beside it, is lost when its spyc is killed.
fn tabs_in_the_save(world: &World) -> Vec<serde_json::Value> {
    let files = std::fs::read_dir(world.state().join("spyc/sessions"));
    (files.into_iter().flatten().flatten())
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok())
        .flat_map(|v: serde_json::Value| v["projects"].as_array().cloned().unwrap_or_default())
        .flat_map(|p| p["tabs"].as_array().cloned().unwrap_or_default())
        .collect()
}

/// Until every program has noted that it runs, and a save names each.
fn all_saved(world: &World, a: &Spyc, n: usize) {
    eventually(
        "every program notes its run",
        || world.starts().len() >= n,
        || a.tail(),
    );
    eventually(
        "a save names every program",
        || {
            let tabs = tabs_in_the_save(world);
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
        command(&format!("sh -c 'cd / && {behind}'")),
    ];
    let home = home_with(&world, &tabs);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let mut a = Spyc::start(&world, spyc, (&home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    all_saved(&world, &a, KINDS.len());
    let name = session_name(&world);
    assert_eq!(world.jars().len(), KINDS.len(), "premise: each in a jar");
    crash(&mut a);
    end_every_jar(&world);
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
            // A jar names its program before that has noted its run.
            let running = |t: &&serde_json::Value| t["program_state"] == "running";
            let noted: usize = KINDS.iter().map(|name| count(name) - 1).sum();
            tabs.len() == KINDS.len()
                && tabs.iter().all(settled)
                && noted == tabs.iter().filter(running).count()
        },
        || r.tail(),
    );
    let counts = KINDS.map(count);
    assert_eq!(counts, [2, 2, 2, 2, 1], "{KINDS:?}: {}", r.tail());
    none_beside(&world, &KINDS, "after the restore");

    // What its user reads: the tab in front.
    println!("{}", drawn(&r));
    let screen = squeezed(&drawn(&r));
    for says in [
        "this tab's program ended while spyc was away",
        "^a R runs it again",
        ":start-held",
    ] {
        assert!(screen.contains(&squeezed(says)), "{says:?}: {}", drawn(&r));
    }
    start_held(&world, &r, 1);
    eventually("the command runs", || count("dev") == 2, || r.tail());
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(KINDS.map(count), [2; 5], "{}", r.tail());
    none_beside(&world, &KINDS, "after :start-held");
    end_every(&world, &KINDS);
}

/// A program that takes a while to end once told to, by itself.
const SLOW_TO_END: &str = "trap 'kill $!; sleep 0.2; exit 0' TERM HUP\nsleep 600 &\nwait";
/// One that only a kill ends, as an interactive shell does.
const IGNORES_ITS_END: &str = "trap '' TERM\nexec cat";
const TWO: [&str; 2] = ["dev", "shell"];

/// spyc with a dev server and a shell, both a while to end, saved as they run. The
/// dev server's tab is the first, in front.
fn slow_pair(world: &World) -> Spyc {
    slow(world, [SERVE, BASH])
}

const SERVE: (&str, &str, &str) = ("dev", "serve", SLOW_TO_END);
const BASH: (&str, &str, &str) = ("shell", "bash", IGNORES_ITS_END);

fn slow(world: &World, pair: [(&str, &str, &str); 2]) -> Spyc {
    wires_nothing(world);
    let mut tabs = Vec::new();
    for (noted, name, then) in pair {
        let program = world.root.join(name);
        write_program(
            &program,
            format!("#!/bin/sh\n{}", noting(world, noted, then)),
        )
        .unwrap();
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

/// spyc is killed so many ms after the `y` of a quit, its programs still ending.
#[test]
fn a_quit_killed_at_any_moment_starts_nothing_twice() {
    let _turn = Turn::take();
    for ms in [0, 10, 40, 80, 150, 250, 350, 500, 800] {
        let world = World::new();
        let mut a = slow_pair(&world);
        let name = session_name(&world);
        a.type_keys(b"\x01k:q\r");
        let asks = || squeezed(&a.text()).contains("quitanyway?[y/N]");
        eventually("spyc asks to quit", asks, || a.tail());
        a.type_keys(b"y");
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

/// spyc is killed so many ms after the `y` of a `^a R` on the shell's tab, and
/// every jar and program by a signal after it, the new ones too. A save made as the
/// restart was on its way names the old program or the new: neither runs, so the
/// shell starts, once. Or it names a jar that went before it said what it ran:
/// nothing can tell, so the tab starts nothing and says so.
#[test]
fn a_shells_restart_killed_with_its_new_jar_starts_it_once_or_says_why_not() {
    let _turn = Turn::take();
    let mut started = 0;
    for ms in [0, 20, 60, 120, 200, 300, 450, 700, 1500, 2500] {
        let world = World::new();
        let mut a = slow(&world, [BASH, SERVE]);
        let name = session_name(&world);
        restart(&a);
        std::thread::sleep(Duration::from_millis(ms));
        kill_wherever_it_is(&mut a);
        end_every_jar(&world);
        std::thread::sleep(Duration::from_millis(400));
        end_every_jar(&world);
        end_every(&world, &TWO);
        let before = runs(&world, "shell").len();
        let (r, _, number) = spyc_r_row_in(&world, &name, "hr");
        r.type_keys(&[number]);
        let refused = squeezed("spyc doesn't know this tab's program");
        eventually(
            &format!("{ms} ms into the shell's ^a R: it runs, or says why not"),
            || running_of(&world, "shell") == 1 || squeezed(&drawn(&r)).contains(&refused),
            || format!("{:?}\n{}", tabs_saved_by(&world, &r), drawn(&r)),
        );
        std::thread::sleep(Duration::from_secs(1));
        let (on, all) = (running_of(&world, "shell"), runs(&world, "shell").len());
        println!("{ms} ms into the shell's ^a R: {before} -> {all} runs, {on} on");
        assert_eq!(all, before + on, "{ms} ms: {}", drawn(&r));
        assert_eq!(runs(&world, "dev").len(), 1, "{ms} ms: the command waits");
        none_beside(&world, &TWO, "after the shell's ^a R");
        started += on;
        end_every(&world, &TWO);
    }
    assert!(started >= 5, "the shell came back {started} times of 10");
}

/// The spyc that restores is killed so many ms after the pick, both programs and
/// their jars having gone with the first. The next one starts nothing twice.
#[test]
fn a_restore_killed_at_any_moment_starts_nothing_twice() {
    let _turn = Turn::take();
    for ms in [0, 20, 60, 120, 200, 400, 900, 2500] {
        let world = World::new();
        let mut a = slow_pair(&world);
        crash(&mut a);
        end_every_jar(&world);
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

/// A shell and an agent, each killed while something that it started runs on in
/// its group. `spyc -r` starts neither beside that and says why, its jar gone too
/// or not; `^a R`, once it has ended, starts the tab.
fn what_it_left_holds_the_tab(name: &str, jar_too: bool) {
    let _turn = Turn::take();
    let world = World::new();
    wires_nothing(&world);
    let program = world.root.join(name);
    let at = world.root.join("left.ran");
    let left = format!(
        "trap '' HUP TERM; echo $$ >> {}; exec sleep 600",
        at.display()
    );
    let text = noting(
        &world,
        "it",
        &format!("sh -c \"{}\" &\nexec cat", left.replace('$', "\\$")),
    );
    write_program(&program, format!("#!/bin/sh\n{text}")).unwrap();
    let home = home_with(&world, &[format!("command = \"{}\"\n", program.display())]);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let mut a = Spyc::start(&world, spyc, (&home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    all_saved(&world, &a, 1);
    eventually(
        "what it leaves runs",
        || running_of(&world, "left") == 1,
        || a.tail(),
    );
    let session = session_name(&world);
    let jar = pid_of(&world.jars()[0], "pid").expect("premise: its jar answers");
    crash(&mut a);
    if jar_too {
        kill_now(jar);
    }
    kill_now(runs(&world, "it")[0]);
    let r = restored_as(&world, &session);
    std::thread::sleep(Duration::from_secs(5));
    println!("{name}, jar gone {jar_too}:\n{}", drawn(&r));
    assert_eq!(running_of(&world, "left"), 1, "premise: it runs on");
    assert_eq!(
        runs(&world, "it").len(),
        1,
        "started beside it: {}",
        r.tail()
    );
    let said = squeezed(&drawn(&r)).to_lowercase();
    assert!(
        said.contains("notstarted:") || said.contains("can'trestart:"),
        "it doesn't say that nothing started: {}",
        drawn(&r)
    );
    let why = "somethingmaystillberunningfromthistab";
    assert!(said.contains(why), "{why:?} unsaid: {}", drawn(&r));
    end_every(&world, &["left"]);
    if jar_too {
        // The tab is `detached`: until spyc has seen that end, `^a R` asks about
        // a tab that runs. With its jar there it reads `jar lost`: it asks nothing.
        let free = squeezed("What this tab's program left running has ended");
        eventually(
            "the tab says that what its program left has ended",
            || squeezed(&drawn(&r)).contains(&free),
            || drawn(&r),
        );
    }
    start_ended(&r);
    eventually(
        "^a R starts it",
        || runs(&world, "it").len() == 2,
        || r.tail(),
    );
    none_beside(&world, &["it"], name);
    end_every(&world, &["it", "left"]);
}

#[test]
fn a_shell_isnt_started_beside_what_it_left() {
    what_it_left_holds_the_tab("bash", true);
    what_it_left_holds_the_tab("bash", false);
}

#[test]
fn an_agent_isnt_started_beside_what_it_left() {
    what_it_left_holds_the_tab("claude", true);
    what_it_left_holds_the_tab("claude", false);
}

/// Two `spyc -r` pick a session at the same time, its shell and its command
/// killed: one shell starts, and no command.
#[test]
fn two_restores_at_once_start_one_shell_and_no_command() {
    let _turn = Turn::take();
    for ms in [0, 5, 20, 60, 150, 400] {
        for jars_too in [true, false] {
            let world = World::new();
            let mut a = slow_pair(&world);
            let name = session_name(&world);
            crash(&mut a);
            if jars_too {
                end_every_jar(&world);
            }
            end_every(&world, &TWO);
            let (x, _, first) = spyc_r_row_in(&world, &name, "hx");
            let (y, _, second) = spyc_r_row_in(&world, &name, "hy");
            x.type_keys(&[first]);
            std::thread::sleep(Duration::from_millis(ms));
            y.type_keys(&[second]);
            let when = format!("{ms} ms apart, jars gone {jars_too}");
            let tails = || {
                let saved = tabs_in_the_save(&world);
                let (x, y) = (drawn(&x), drawn(&y));
                format!("{when}: {saved:#?}\n{x}\n---\n{y}")
            };
            eventually("a shell runs", || runs(&world, "shell").len() > 1, tails);
            std::thread::sleep(Duration::from_secs(2));
            assert_eq!(runs(&world, "shell").len(), 2, "{}", tails());
            assert_eq!(runs(&world, "dev").len(), 1, "{}", tails());
            none_beside(&world, &TWO, &when);
            end_every(&world, &TWO);
        }
    }
}

/// Of two tabs left ended, the one that `^a R` started isn't started again by
/// `:start-held`, nor is either by the next one.
#[test]
fn start_held_leaves_what_was_started_by_hand() {
    let _turn = Turn::take();
    let world = World::new();
    wires_nothing(&world);
    let mut tabs = Vec::new();
    for noted in ["dev", "web"] {
        tabs.push(format!(
            "command = \"{}\"\n",
            stand_in(&world, noted, "serve")
        ));
    }
    let home = home_with(&world, &tabs);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let mut a = Spyc::start(&world, spyc, (&home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    all_saved(&world, &a, 2);
    let name = session_name(&world);
    crash(&mut a);
    end_every_jar(&world);
    end_every(&world, &["dev", "web"]);
    let r = restored_as(&world, &name);
    left_ended_of(&world, &r, 2);
    start_ended(&r);
    let all = || runs(&world, "dev").len() + runs(&world, "web").len();
    eventually("^a R starts one", || all() == 3, || r.tail());
    start_held(&world, &r, 1);
    eventually("the other starts", || all() == 4, || r.tail());
    r.type_keys(b":start-held\r");
    std::thread::sleep(Duration::from_secs(2));
    r.type_keys(b"y");
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(all(), 4, "{}", r.tail());
    none_beside(&world, &["dev", "web"], "after both");
    end_every(&world, &["dev", "web"]);
}

fn left_ended_of(world: &World, r: &Spyc, n: usize) {
    eventually(
        "the tabs come back ended",
        || {
            let tabs = tabs_saved_by(world, r);
            tabs.len() == n && tabs.iter().all(|t| t["program_state"] == "ended")
        },
        || r.tail(),
    );
}
