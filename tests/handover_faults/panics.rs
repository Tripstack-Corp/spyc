//! #1875: a panic of spyc's is a crash, not a quit. One that ends spyc,
//! its UI thread's or its input reader's, leaves every jar running, its
//! programs for `spyc -r` to take back; an attached session's says so.
//! One spyc outlives, a worker's, ends what that worker started. A quit
//! still ends every tab's program.

use super::*;

/// `:q` in `a`, answered yes when it asks for the programs still running,
/// and its exit, a success.
pub fn quit(a: &mut Spyc) {
    a.type_keys(b":q\r");
    // It asks first while programs run; a key typed once it has gone meets a
    // closed PTY.
    let seen = Arc::clone(&a.seen);
    eventually(
        "spyc asks whether to quit, or quits",
        || {
            squeezed(&String::from_utf8_lossy(&seen.lock().unwrap())).contains("quitanyway?[y/N]")
                || a.child.try_wait().unwrap().is_some()
        },
        || {
            let shown = squeezed(&String::from_utf8_lossy(&seen.lock().unwrap()));
            let tail: String = shown.chars().rev().take(400).collect();
            format!(
                "it last showed, words run together: {:?}",
                tail.chars().rev().collect::<String>()
            )
        },
    );
    a.type_keys(b"y");
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
}

/// A plain spyc in a world of its own running [`TABS`] tabs, and a task with
/// `task`, with `vars` set: it, and what runs before the test acts.
pub fn plain_with(world: &World, task: bool, vars: &[(&str, &str)]) -> (Spyc, Before) {
    plain_in(world, &world.home("ha", TABS), task, vars)
}

/// [`plain_with`], its tabs those `home` opens.
pub fn plain_in(world: &World, home: &Path, task: bool, vars: &[(&str, &str)]) -> (Spyc, Before) {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let dir = world.project("alpha");
    let a = Spyc::start_with(world, spyc, (home, &dir), &[], vars);
    a.wait_drawn("alpha-files.txt");
    if task {
        start_task(world, &a);
    }
    let before = running(world, &[(a.pid(), TABS + usize::from(task))]);
    (a, before)
}

/// #1875: a panic is a crash, not a quit. It leaves the tabs' jars running,
/// as a `kill -9` of spyc does: spyc's links to its jars end and no jar is
/// told to end its program, so every tab's and task's program runs on in its
/// jar, and `spyc -r` takes each back. `SPYC_PANIC_AT=tui.command` panics the
/// UI thread as it runs the first `:` command.
#[test]
fn a_panic_is_a_crash_not_a_quit_and_leaves_every_jar_running() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, before) = plain_with(&world, true, &[("SPYC_PANIC_AT", "tui.command")]);
    a.type_keys(b":panic-here\r");
    let status = a.exit();
    let reported = std::fs::read_dir(world.state().join("spyc/crash"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .any(|r| r.contains("a panic at tui.command"));
    assert!(
        status.exit_code() == 101 && (reported || a.text().contains("a panic at tui.command")),
        "spyc didn't panic at tui.command: {status:?}; {}",
        a.tail()
    );
    // A jar hears its owner go after every frame its owner sent it: once each
    // names no owner, any word to end its program has reached it.
    eventually(
        "every jar hears its crashed spyc go",
        || before.jars.keys().all(|s| answered_owner(s).is_none()),
        || {
            format!(
                "owners {:?}",
                before
                    .jars
                    .keys()
                    .map(|s| described(s, "owner_pid"))
                    .collect::<Vec<_>>()
            )
        },
    );
    nothing_lost(
        &world,
        &before,
        "a panic is a crash, not a quit, and leaves the tabs' jars running",
    );
    let _back = bring_back(&world, &before, Back::Restore);
    nothing_lost(&world, &before, "back after the panic");
}

/// The control for #1875: a quit, unlike a panic, ends every tab's program. A
/// jar may keep its program's exit a while for an owner to hear, so only the
/// programs are looked for. The tasks' and the capture's: `quit_tasks`.
#[test]
fn a_quit_ends_every_tabs_program() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, before) = plain_with(&world, false, &[]);
    quit(&mut a);
    eventually(
        "every program ends",
        || before.jars.values().all(|p| !alive(*p)),
        || {
            let left: Vec<_> = before.jars.iter().filter(|(_, p)| alive(**p)).collect();
            format!("still running: {left:?}")
        },
    );
}

/// F12, the key `tui.input` panics the input reader at.
pub const F12: &[u8] = b"\x1b[24~";

/// #1875: a panic is a crash, not a quit. A panic of spyc's input reader ends
/// spyc, and leaves the tabs' jars running as a panic on its UI thread does:
/// no jar is told to end its program, and `spyc -r` takes each back.
/// `SPYC_PANIC_AT=tui.input` panics the reader at the first F12 it reads.
#[test]
fn an_input_reader_panic_is_a_crash_not_a_quit() {
    reader_panic(false);
}

/// [`an_input_reader_panic_is_a_crash_not_a_quit`] with a background task
/// running: its jar is left running too, and `spyc -r` takes it back.
#[test]
fn an_input_reader_panic_leaves_a_tasks_jar_running() {
    reader_panic(true);
}

/// The input reader's panic in a plain spyc running [`TABS`] tabs, and a task
/// with `task`: every jar runs on, and `spyc -r` takes each back.
fn reader_panic(task: bool) {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, before) = plain_with(&world, task, &[("SPYC_PANIC_AT", "tui.input")]);
    a.type_keys(F12);
    reader_panicked(&mut a);
    eventually(
        "every jar hears its crashed spyc go",
        || before.jars.keys().all(|s| answered_owner(s).is_none()),
        || format!("jars {:?}", before.jars.keys().collect::<Vec<_>>()),
    );
    nothing_lost(
        &world,
        &before,
        "a panic is a crash, not a quit, and leaves the tabs' jars running",
    );
    let _back = bring_back(&world, &before, Back::Restore);
    nothing_lost(&world, &before, "back after the input reader's panic");
}

/// Wait for `a` to end on its input reader's panic, saying so.
fn reader_panicked(a: &mut Spyc) {
    let status = a.exit();
    assert!(
        !status.success() && a.text().contains("the input reader panicked"),
        "spyc didn't end on its input reader's panic: {status:?}; {}",
        a.tail()
    );
}

/// [`an_input_reader_panic_is_a_crash_not_a_quit`] with a `!` capture
/// running in the foreground: its jar is left running too. A saved session
/// names no capture, so `spyc -r` takes back the tabs, and the capture's jar
/// is among the jars no spyc owns it then offers, named by its command, and
/// taken back as a background task. #2230: the panic comes while the
/// capture's start, its jar owned and its program running, stands on its
/// worker before it lands on the loop (`capture.jar-started`): the jar knows
/// what it holds from its start, never only once the loop tells it.
#[test]
fn an_input_reader_panic_leaves_a_captures_jar_running() {
    let _turn = Turn::take();
    let (world, landing) = World::pausing_spyc_at("capture.jar-started");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, tabs) = plain_with(&world, false, &[("SPYC_PANIC_AT", "tui.input")]);
    let pid = a.pid();
    let started = world.starts().len();
    a.type_keys(
        format!(
            "!echo $$ $(pwd -P) >> {}; exec cat\r",
            world.starts_file().display()
        )
        .as_bytes(),
    );
    eventually(
        "the capture's program starts in a jar spyc owns",
        || {
            world.starts().len() > started
                && world.jars().len() == TABS + 1
                && world
                    .jars()
                    .iter()
                    .all(|s| pid_of(s, "owner_pid") == Some(pid))
        },
        || a.tail(),
    );
    let capture = world
        .jars()
        .into_iter()
        .find(|s| !tabs.jars.contains_key(s))
        .expect("the capture's jar");
    let program = answered_pid(&capture, "program_pid");
    let mut starts = world.starts();
    starts.sort();
    let mut every = Before {
        jars: tabs.jars.clone(),
        starts,
        owners: Vec::new(),
    };
    every.jars.insert(capture.clone(), program);
    let mut held = None;
    eventually(
        "the capture's start stands on its worker, not yet landed",
        || {
            held = held.take().or_else(|| opened_to_write(&landing));
            held.is_some()
        },
        || a.tail(),
    );
    a.type_keys(F12);
    reader_panicked(&mut a);
    eventually(
        "every jar hears its crashed spyc go",
        || every.jars.keys().all(|s| answered_owner(s).is_none()),
        || format!("jars {:?}", every.jars.keys().collect::<Vec<_>>()),
    );
    nothing_lost(
        &world,
        &every,
        "a panic is a crash, not a quit, and leaves the capture's jar running",
    );
    let tabs = Before {
        jars: tabs.jars,
        starts: every.starts.clone(),
        owners: Vec::new(),
    };
    let back = bring_back(&world, &tabs, Back::Restore);
    let r = &back[0];
    // The offer, words run together, from its count to its question, which
    // follows the names: once drawn so far, it names every jar it offers.
    let offer = || {
        let shown = squeezed(&r.text()).replace('\u{2502}', "");
        let from = shown.find("jar(s)nospycowns")?;
        let to = from + shown[from..].find("Restorethemhere")?;
        Some(shown[from..to].to_string())
    };
    let mut offered = None;
    eventually(
        "the -r spyc offers the jars no spyc owns",
        || {
            offered = offer();
            offered.is_some()
        },
        || r.tail(),
    );
    let offered = offered.unwrap();
    assert!(
        offered.contains("!echo$$$(pwd-P)"),
        "the -r spyc's offer doesn't name the capture's jar by its command, words run together: \
         {offered:?}"
    );
    r.type_keys(b"r");
    wait_owned(&world, &[capture], r.pid());
    nothing_lost(
        &world,
        &every,
        "the capture back after the input reader's panic",
    );
}

/// #1875 in an attached session: a panic on the UI thread of the spyc in the
/// session's own jar is a crash, not a quit. It leaves the tabs' jars
/// running, and `spyc -r` takes each back. The session starts from a plain
/// spyc's `^d`, its spyc inheriting `SPYC_PANIC_AT=tui.command`, and panics as
/// a terminal attached to the session's jar runs the first `:` command.
#[test]
fn a_panic_in_the_sessions_own_jar_is_a_crash_not_a_quit() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, before) = plain_with(&world, false, &[("SPYC_PANIC_AT", "tui.command")]);
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || format!("{:?}", world.sessions()),
    );
    let socket = world.sessions().remove(0);
    let spyc = answered_pid(&socket, "program_pid");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &jars, spyc);
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "the session's spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || format!("{:?}", squeezed(&terminal.text())),
    );
    terminal.type_keys(b":panic-here\r");
    eventually(
        "every jar hears the session's crashed spyc go",
        || jars.iter().all(|s| answered_owner(s).is_none()),
        || format!("{:?}", squeezed(&terminal.text())),
    );
    // `spyc -r` comes once the crashed spyc has ended, as it does for a user
    // whose terminal the crash gives back: the session of a spyc not yet
    // ended is one a spyc runs, and its restore a copy (#2225).
    eventually(
        "the session's crashed spyc ends",
        || !alive(spyc),
        || format!("{:?}", squeezed(&terminal.text())),
    );
    nothing_lost(
        &world,
        &before,
        "a panic is a crash, not a quit, and leaves the tabs' jars running",
    );
    let _back = bring_back(&world, &before, Back::Restore);
    nothing_lost(&world, &before, "back after the session's spyc panicked");
}

/// #2225: `spyc -r` after the spyc in a session's own jar panicked, on a
/// machine so loaded that the session's jars miss a describe's wait as the
/// `-r` picker asks them. Each tab's jar is stopped past that wait, as a
/// starved jar is, and let on while the picker may still be asking. The
/// restore takes back every tab's jar and starts nothing fresh: a jar slow to
/// answer is asked again, never left out while it may answer. A session jar
/// slow to answer is the unit test's
/// (`a_session_jar_holding_only_its_programs_exit_has_taken_nothing`): this
/// one's has ended with its spyc's exit read.
#[test]
fn a_restore_on_a_loaded_machine_takes_back_jars_slow_to_answer() {
    use rustix::process::{Pid, Signal, kill_process};
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, before) = plain_with(&world, false, &[("SPYC_PANIC_AT", "tui.command")]);
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || format!("{:?}", world.sessions()),
    );
    let socket = world.sessions().remove(0);
    let spyc = answered_pid(&socket, "program_pid");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &jars, spyc);
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "the session's spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || format!("{:?}", squeezed(&terminal.text())),
    );
    terminal.type_keys(b":panic-here\r");
    eventually(
        "every jar hears the session's crashed spyc go",
        || jars.iter().all(|s| answered_owner(s).is_none()),
        || format!("{:?}", squeezed(&terminal.text())),
    );
    // `spyc -r` comes once the crashed spyc has ended, as it does for a user
    // whose terminal the crash gives back: the session of a spyc not yet
    // ended is one a spyc runs, and its restore a copy (#2225).
    eventually(
        "the session's crashed spyc ends",
        || !alive(spyc),
        || format!("{:?}", squeezed(&terminal.text())),
    );
    nothing_lost(&world, &before, "the session's spyc panicked");
    let saved = world.saved();
    let pick = saved
        .iter()
        .filter(|m| !m.running() && jars.iter().all(|j| m.jars.contains(j)))
        .max_by_key(|m| m.epoch)
        .unwrap_or_else(|| panic!("no saved session names {jars:?}: {saved:?}"));
    let slow: Vec<i32> = jars.iter().map(|j| answered_pid(j, "pid")).collect();
    for &p in &slow {
        kill_process(Pid::from_raw(p).unwrap(), Signal::STOP).unwrap();
    }
    let let_on = std::thread::spawn(move || {
        std::thread::sleep(SLOW_JAR);
        for p in slow {
            let _ = kill_process(Pid::from_raw(p).unwrap(), Signal::CONT);
        }
    });
    let home = world.home("restore-slow", TABS);
    let r = Spyc::start(
        &world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.root),
        &["-r"],
        None,
    );
    let mut number = None;
    eventually(
        &format!("the -r picker lists {}", pick.name),
        || {
            number = picker_number(&r.text(), &pick.name);
            number.is_some()
        },
        || r.tail(),
    );
    r.type_keys(&[number.unwrap()]);
    let_on.join().unwrap();
    wait_owned(&world, &jars, r.pid());
    settled(&world, r.pid(), &jars, &before);
    nothing_lost(
        &world,
        &before,
        "back after a restore whose jars were slow to answer",
    );
}

/// Every program a jar under `world` holds, with whether spyc `owner` owns
/// that jar.
fn held_programs(world: &World, owner: i32) -> Vec<(i32, bool)> {
    world
        .jars()
        .iter()
        .filter_map(|s| {
            Some((
                pid_of(s, "program_pid")?,
                pid_of(s, "owner_pid") == Some(owner),
            ))
        })
        .collect()
}

/// A home like [`World::home`]'s whose `tabs` programs each answer a poke
/// (`test_programs::answers_pokes_at`): each marks its start as
/// `World::home`'s do, and adds each line written to its FIFO,
/// `pokes/<pid>`, to `pokes/<pid>.heard`.
pub fn answering_home(world: &World, tabs: usize) -> PathBuf {
    let pokes = world.root.join("pokes");
    std::fs::create_dir(&pokes).unwrap();
    let tab = format!(
        "\"{}\"",
        test_programs::answers_pokes_at(&pokes, &world.starts_file())
    );
    let home = world.root.join("ha");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(
        home.join(".spycrc.toml"),
        format!("[pane]\ntabs = [{}]\n", vec![tab; tabs].join(", ")),
    )
    .unwrap();
    home
}

/// Write a line to the FIFO of program `pid` of an [`answering_home`], if
/// the program has it open to read: whether the line went.
fn poke(world: &World, pid: i32) -> bool {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
        .open(world.root.join("pokes").join(pid.to_string()))
        .and_then(|mut fifo| fifo.write_all(b"poked\n"))
        .is_ok()
}

/// A program of an [`answering_home`] whose jar has let its owner go, and
/// which answered a poke written after that: it ran on with no Kill. A jar
/// acts on each message its owner sent before it lets the owner go, and a
/// program sent a Kill runs nothing more, so the answer is the verdict, never
/// a clock. Each such program is poked until a line goes, its pid then in
/// `poked`.
pub fn ran_on_unowned(world: &World, poked: &mut Vec<i32>) -> Option<String> {
    for socket in world.jars() {
        let Ok(fields) = spyc_jar::client::describe(&socket) else {
            continue;
        };
        let field = |key: &str| {
            fields
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };
        let Some(pid) = field("program_pid").and_then(|p| p.parse::<i32>().ok()) else {
            continue;
        };
        let left = field(spyc_jar::state::OWNER_LEFT);
        let let_go = field("owner_pid").is_some_and(str::is_empty) && left.is_some();
        if let_go && !poked.contains(&pid) && poke(world, pid) {
            poked.push(pid);
        }
        let heard = world.root.join("pokes").join(format!("{pid}.heard"));
        if poked.contains(&pid) && std::fs::read(&heard).is_ok_and(|h| !h.is_empty()) {
            return Some(format!(
                "program {pid} answered a poke written after its jar at {} let its owner go \
                 (owner_left {left:?}): no Kill reached it, and it runs owned by no spyc",
                socket.display()
            ));
        }
    }
    None
}

/// Wait for spyc `owner` to run `tabs` programs in jars it owns and none to
/// run in a jar it doesn't, adding each program seen to `seen`. A program
/// of an [`answering_home`] that runs on after its jar let its owner go
/// fails it at once ([`ran_on_unowned`]).
pub fn runs_only_its_own(world: &World, owner: i32, tabs: usize, seen: &mut Vec<i32>) {
    let mut poked = Vec::new();
    eventually(
        &format!("spyc {owner} runs {tabs} programs, and no other runs"),
        || {
            if let Some(fact) = ran_on_unowned(world, &mut poked) {
                panic!("{fact}");
            }
            let held = held_programs(world, owner);
            seen.extend(held.iter().map(|(p, _)| *p));
            let live: Vec<_> = held.iter().filter(|(p, _)| alive(*p)).collect();
            live.len() == tabs && live.iter().all(|(_, owned)| *owned)
        },
        || {
            let held: Vec<_> = held_programs(world, owner)
                .into_iter()
                .map(|(p, owned)| (p, owned, alive(p)))
                .collect();
            format!("(program, owned, runs): {held:?}")
        },
    );
}

/// Quit `a`, and wait for every program in `seen` or ever started to end.
fn quit_ends_all(world: &World, a: &mut Spyc, seen: &[i32]) {
    quit(a);
    let ever: Vec<i32> = world
        .starts()
        .into_iter()
        .map(|(p, _)| p)
        .chain(seen.iter().copied())
        .collect();
    eventually(
        "no program outlives the quit",
        || ever.iter().all(|p| !alive(*p)),
        || {
            format!(
                "still running: {:?}",
                ever.iter().filter(|p| alive(**p)).collect::<Vec<_>>()
            )
        },
    );
}

/// Whether spyc `pid` has noted that a tab's start stopped at `tui.start`.
pub fn start_stopped(world: &World, pid: i32) -> bool {
    noted_by(world, pid)
        .iter()
        .any(|l| l.contains("didn't start") && l.contains("a panic at tui.start"))
}

/// `^a R` in `a`, answered yes when it asks, until `done`.
pub fn restart_tab(a: &Spyc, mut done: impl FnMut() -> bool) {
    let from = a.text().len();
    a.type_keys(b"\x01R");
    let mut answered = false;
    eventually(
        "the restart is asked about, or made",
        || {
            if !answered && squeezed(&a.text()[from..]).contains("[y/N]") {
                a.type_keys(b"y");
                answered = true;
            }
            done()
        },
        || a.tail(),
    );
}

/// #1875: only a panic that ends spyc is a crash. A tab's start that panics
/// on its worker, which catches it, is a bug spyc outlives: the program the
/// start began in its jar ends, as one whose start failed any other way, and
/// none outlives a quit. `SPYC_PANIC_AT=tui.start` panics the first tab's
/// start once its program runs in its jar.
#[test]
fn a_start_that_panics_on_its_worker_leaves_no_program_running() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = answering_home(&world, TABS);
    let dir = world.project("alpha");
    let mut a = Spyc::start_with(
        &world,
        spyc,
        (&home, &dir),
        &[],
        &[("SPYC_PANIC_AT", "tui.start")],
    );
    a.wait_drawn("alpha-files.txt");
    eventually(
        "spyc notes the start that stopped at tui.start",
        || start_stopped(&world, a.pid()),
        || format!("{:?}; {}", noted_by(&world, a.pid()), a.tail()),
    );
    let mut seen = Vec::new();
    runs_only_its_own(&world, a.pid(), TABS - 1, &mut seen);
    quit_ends_all(&world, &mut a, &seen);
}

/// What `world`'s jars say of themselves, and the lines of its spycs' debug
/// logs (`SPYC_DEBUG`) about jars, for a wait that runs out.
fn jars_and_log(world: &World) -> String {
    let jars: Vec<_> = world
        .jars()
        .iter()
        .map(|s| {
            let said: Vec<_> = ["owner", "program_pid", "exit", "exit_linger"]
                .into_iter()
                .map(|k| (k, described(s, k)))
                .collect();
            (
                s.file_name().map(|n| n.to_string_lossy().into_owned()),
                said,
            )
        })
        .collect();
    let log: Vec<String> = std::fs::read_dir(world.state().join("spyc"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("spyc-debug-"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .flat_map(|text| {
            text.lines()
                .filter(|l| !l.starts_with(' ') && (l.contains("jar") || l.contains("orphan")))
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect();
    let last = &log[log.len().saturating_sub(40)..];
    format!("jars: {jars:?}\ndebug log, its last lines about jars: {last:#?}")
}

/// The jar tokens and start marks in `world`'s state, by name, but those of
/// its sessions' own jars.
pub fn tokens_not_of_sessions(world: &World) -> Vec<String> {
    let sessions: Vec<String> = world
        .sessions()
        .iter()
        .filter_map(|s| Some(s.file_stem()?.to_string_lossy().into_owned()))
        .collect();
    std::fs::read_dir(world.state().join("spyc/jar-tokens"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            let stem = name.trim_start_matches('.').trim_end_matches(".starting");
            !sessions.iter().any(|s| s == stem)
        })
        .collect()
}

/// The jar tokens in `world`'s state but those of its sessions' own jars. A
/// tab's start mark, left for a save to take, offers its jar to no look.
pub fn tokens_alone(world: &World) -> Vec<String> {
    let mut left = tokens_not_of_sessions(world);
    left.retain(|name| !name.ends_with(".starting"));
    left
}

/// [`tokens_alone`], less those of the jars a failed start told to end, as the
/// start's mark says: no look offers one of these.
fn tokens_to_offer(world: &World) -> Vec<String> {
    let dir = world.state().join("spyc/jar-tokens");
    let told = |name: &String| {
        std::fs::read_to_string(dir.join(format!(".{name}.starting")))
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .is_some_and(|mark| mark["start"]["told"] == true)
    };
    let mut left = tokens_alone(world);
    left.retain(|name| !told(name));
    left
}

/// #2050: a tab's start that panics on its worker once its jar runs tells
/// that jar to end, and its mark says so beside the token it keeps, so the look
/// for jars no spyc owns offers it to no one. Under load the look could ask
/// the jar after it had let its owner go, its program killed and its exit
/// not taken, and offer it as one whose program still ran. Here the look
/// waits (`orphans-before-reads`) while the test reads what is left of the
/// jar.
#[test]
fn a_start_that_panics_on_its_worker_offers_its_jar_to_no_one() {
    use super::detach_window::{LOOKED, looked};
    assert!(
        include_str!("../../src/app/orphan_jars.rs")
            .contains(&format!("spyc_debug!(\"{LOOKED}{{offered}}\")")),
        "src/app/orphan_jars.rs no longer logs {LOOKED:?}, which this test reads"
    );
    let _turn = Turn::take();
    let (world, before_reads) = World::pausing_spyc_at("orphans-before-reads");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", 1);
    let dir = world.project("alpha");
    let mut a = Spyc::start_with(
        &world,
        spyc,
        (&home, &dir),
        &[],
        &[("SPYC_PANIC_AT", "tui.start"), ("SPYC_DEBUG", "1")],
    );
    let seen = || format!("{}\n{}", jars_and_log(&world), a.tail());
    let mut look = None;
    eventually(
        "the look for jars no spyc owns stands before its reads",
        || {
            look = look.take().or_else(|| opened_to_write(&before_reads));
            look.is_some()
        },
        seen,
    );
    eventually(
        "premise: spyc notes the start that stopped at tui.start",
        || start_stopped(&world, a.pid()),
        seen,
    );
    // The start has landed: the look starts only after.
    let left = tokens_to_offer(&world);
    assert!(
        left.is_empty(),
        "a look could offer the jar the start that panicked had told to end: \
         {left:?}; {}",
        seen()
    );
    drop(look);
    let mut said = None;
    eventually(
        "the look lands",
        || {
            said = looked(&world);
            said.is_some()
        },
        seen,
    );
    assert_eq!(
        said.as_deref(),
        Some(format!("{LOOKED}0").as_str()),
        "spyc offered the jar of its own start, which it had told to end, as one no spyc owns: {}",
        seen()
    );
    quit(&mut a);
}

/// #1875: a `^a R` whose start panics on its worker leaves no program of
/// the tab's running. That start had run, and its jar's welcome named what it
/// ran, told to end (#2050): the next `^a R` starts the tab once that has
/// ended. No second copy ever runs, and none outlives a quit.
/// `SPYC_PANIC_AT=tui.start:3` panics the start after the [`TABS`] startup
/// tabs'.
#[test]
fn a_restart_that_panics_on_its_worker_leaves_no_second_copy() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let home = answering_home(&world, TABS);
    let (mut a, before) = plain_in(&world, &home, false, &[("SPYC_PANIC_AT", "tui.start:3")]);
    let mut seen: Vec<i32> = before.jars.values().copied().collect();
    restart_tab(&a, || start_stopped(&world, a.pid()));
    runs_only_its_own(&world, a.pid(), TABS - 1, &mut seen);
    let running = |of: &World| of.starts().iter().filter(|(p, _)| alive(*p)).count();
    assert_eq!(running(&world), TABS - 1, "the failed start's program runs");
    let started = world.starts().len();
    let from = a.text().len();
    restart_tab(&a, || {
        let said = squeezed(&a.text()[from..]);
        world.starts().len() > started
            || said.contains("restart:nothingwasstarted")
            || said.contains("can'trestart:")
    });
    assert_eq!(world.starts().len(), started + 1, "{}", a.tail());
    runs_only_its_own(&world, a.pid(), TABS, &mut seen);
    assert_eq!(world.starts().len(), started + 1, "{}", a.tail());
    assert_eq!(running(&world), TABS, "{}", a.tail());
    // `^a R` leaves the pane focused, where `:q` would go to the program:
    // `^a k` takes focus back up to the files.
    a.type_keys(b"\x01k");
    quit_ends_all(&world, &mut a, &seen);
}

/// A session in its own jar, from a plain spyc's `^d`, its spyc inheriting
/// `vars`, and `spyc attach` attached to it, drawing it: the client, the
/// session's spyc's pid, and what ran before.
fn attached_session(world: &World, vars: &[(&str, &str)]) -> (Spyc, i32, Before) {
    let (mut a, before) = plain_with(world, false, vars);
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || format!("{:?}", world.sessions()),
    );
    let socket = world.sessions().remove(0);
    let spyc = answered_pid(&socket, "program_pid");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(world, &jars, spyc);
    let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
    let home = world.home("attach-home", 0);
    let client = Spyc::start(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.root),
        &["attach", &name],
        None,
    );
    client.wait_drawn("alpha-files.txt");
    (client, spyc, before)
}

/// How many times a spyc has said it started, in every session's event log.
fn spyc_starts(world: &World) -> usize {
    std::fs::read_dir(world.state().join("spyc/events"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .map(|text| text.matches(" started, pid ").count())
        .sum()
}

/// #1875, for an attached session: its jar may end with its spyc's panic, but
/// `spyc attach` gives the terminal back as it found it (raw mode off, the
/// alternate screen left, the keyboard flags spyc pushed popped) and says
/// that `spyc -r` brings the session back.
#[test]
fn a_panic_in_an_attached_session_gives_the_terminal_back_and_names_spyc_r() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut client, _, _) = attached_session(&world, &[("SPYC_PANIC_AT", "tui.command")]);
    assert!(
        client.raw(),
        "premise: spyc attach puts its terminal in raw mode"
    );
    client.type_keys(b":panic-here\r");
    client.exit();
    let text = client.text();
    let last = |pattern: &str| {
        regex::Regex::new(pattern)
            .unwrap()
            .find_iter(&text)
            .last()
            .map(|m| m.start())
    };
    let left = last(r"\x1b\[\?1049l");
    assert!(
        left > last(r"\x1b\[\?1049h"),
        "the alternate screen wasn't left: {}",
        client.tail()
    );
    assert!(
        last(r"\x1b\[<1u") > last(r"\x1b\[>[0-9]+u"),
        "the keyboard flags spyc pushed weren't popped: {}",
        client.tail()
    );
    assert!(!client.raw(), "the terminal was left in raw mode");
    assert!(
        squeezed(&text[left.unwrap()..]).contains("`spyc-r`"),
        "spyc attach didn't say spyc -r brings the session back: {}",
        client.tail()
    );
}

/// #2209: a panic while a slow terminal has yet to take a frame puts the
/// screen back once it has: nothing is drawn after.
#[test]
fn a_panic_puts_the_screen_back_after_the_frame_a_slow_terminal_takes() {
    let _turn = Turn::take();
    let (world, _) = World::pausing_spyc_later("terminal.writes,app.gone");
    let [writes, gone] = ["terminal.writes", "app.gone"].map(|p| world.root.join("sp").join(p));
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let home = world.home("ha", 0);
    let vars = [("SPYC_PANIC_AT", "tui.command")];
    let mut a = Spyc::start_with(&world, spyc, (&home, &world.project("alpha")), &[], &vars);
    a.wait_drawn("alpha-files.txt");
    make_fifo(&writes);
    make_fifo(&gone);
    a.type_keys(b":");
    let writer = super::detach_window::hold(&writes, "a frame waits to be written");
    a.type_keys(b"q\r");
    let drawn_over = |a: &Spyc| {
        let text = a.text();
        let left = text.rfind("\x1b[?1049l");
        left.is_some() && text.rfind("\x1b[?2026h") > left
    };
    // The looks bound only how surely a wrong build is caught: one that waits
    // for no frame comes to its end here, and draws the frame then.
    let mut looks = (0..100).inspect(|_| std::thread::sleep(Duration::from_millis(20)));
    let early = looks.find_map(|_| opened_to_write(&gone));
    drop(writer);
    let ending =
        early.unwrap_or_else(|| super::detach_window::hold(&gone, "spyc comes to its end"));
    let mut looks = (0..50).inspect(|_| std::thread::sleep(Duration::from_millis(20)));
    let over = looks.any(|_| drawn_over(&a));
    drop(ending);
    assert_eq!(a.exit().exit_code(), 101, "premise: it panicked");
    let restored = a.text().contains("\x1b[?1049l");
    assert!(restored, "the screen wasn't put back: {}", a.tail());
    assert!(
        !over && !drawn_over(&a),
        "a frame was drawn after the screen was put back: {}",
        a.tail()
    );
}

/// #1875, for an attached session: after its spyc's panic nothing restarts
/// spyc by itself. Decided by facts: the client has gone, then the session's
/// spyc, then its jar, which started that spyc, so nothing that could start a
/// spyc of this session runs. Then no process of this world runs but the tabs'
/// programs and their jars, no spyc has said it started, no session jar runs,
/// and no jar is taken back: every tab's program runs on, in a jar no spyc
/// owns, for `spyc -r`.
#[test]
fn a_panic_in_an_attached_session_restarts_nothing() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut client, spyc, before) = attached_session(&world, &[("SPYC_PANIC_AT", "tui.command")]);
    let session = world.sessions().remove(0);
    let jar = answered_pid(&session, "pid");
    let tabs: Vec<i32> = before
        .jars
        .iter()
        .flat_map(|(socket, program)| [*program, answered_pid(socket, "pid")])
        .collect();
    assert!(
        processes_of(&world.state(), &tabs).contains(&spyc),
        "premise: the look at every process sees the session's spyc {spyc}"
    );
    let started = spyc_starts(&world);
    client.type_keys(b":panic-here\r");
    client.exit();
    eventually(
        "the session's spyc ends",
        || !alive(spyc),
        || format!("spyc {spyc}"),
    );
    eventually(
        "the session's jar ends",
        || !alive(jar),
        || format!("jar {jar}"),
    );
    let others = processes_of(&world.state(), &tabs);
    let owners: Vec<_> = before.jars.keys().map(|s| answered_owner(s)).collect();
    assert!(
        others.is_empty()
            && spyc_starts(&world) == started
            && world.sessions().is_empty()
            && owners.iter().all(Option::is_none),
        "something started after the panic: processes of this world {others:?}, {} spyc \
         starts were {started}, sessions {:?}, jar owners {owners:?}",
        spyc_starts(&world),
        world.sessions()
    );
    nothing_lost(&world, &before, "after the attached session's panic");
}

/// Every live process but `known` whose environment names `state` as its
/// state home: on Linux read from `/proc`, elsewhere from `ps -E`, which
/// shows no environment for a platform binary (macOS's `/bin/sh`, say).
fn processes_of(state: &Path, known: &[i32]) -> Vec<i32> {
    let want = format!("XDG_STATE_HOME={}", state.display());
    let found: Vec<i32> = if cfg!(target_os = "linux") {
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
            .filter(|pid| {
                let env = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
                env.split(|b| *b == 0).any(|kv| kv == want.as_bytes())
            })
            .collect()
    } else {
        let listed = std::process::Command::new(crate::fork_lock::tool("ps"))
            .args(["-E", "-ww", "-o", "pid=,command="])
            .fork_output()
            .expect("ps lists every process");
        String::from_utf8_lossy(&listed.stdout)
            .lines()
            .filter(|line| line.split(' ').any(|word| word == want))
            .filter_map(|line| line.split_whitespace().next()?.parse().ok())
            .collect()
    };
    found
        .into_iter()
        .filter(|pid| !known.contains(pid))
        .collect()
}

/// #2050: a tab's start that fails or panics once the jar it started runs tells
/// that jar to end, and no look offers it. Here the start fails (`point`,
/// `tui.jar-parts.err`) or panics (`tui.jar-parts`) as its host takes the jar's
/// parts, or fails as spyc connects to that jar (`tui.connect.err`), before the
/// pane is made. Each fact is read once, at the point that settles it, never
/// waited for: once spyc has noted the failure, the jar's mark says that it was
/// told; the look for jars no spyc owns, held (`orphans-before-reads`) until
/// then, offers none; and once spyc has quit and every jar has read its
/// connection to the end, so has acted on any Kill spyc sent it, every program
/// the start began has ended or has a SIGKILL pending (read from `/proc`, on
/// Linux only).
fn a_start_that_fails_taking_its_jar(point: &str) {
    use super::detach_window::{LOOKED, looked};
    let _turn = Turn::take();
    let (world, before_reads) = World::pausing_spyc_at("orphans-before-reads");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", 1);
    let dir = world.project("alpha");
    let mut a = Spyc::start_with(
        &world,
        spyc,
        (&home, &dir),
        &[],
        &[("SPYC_PANIC_AT", point), ("SPYC_DEBUG", "1")],
    );
    let seen = || format!("{}\n{}", jars_and_log(&world), a.tail());
    let mut look = None;
    eventually(
        "the look for jars no spyc owns stands before its reads",
        || {
            look = look.take().or_else(|| opened_to_write(&before_reads));
            look.is_some()
        },
        seen,
    );
    eventually(
        &format!("premise: spyc notes the start that failed at {point}"),
        || stopped_at(&world, a.pid(), point),
        || format!("{:?}; {}", noted_by(&world, a.pid()), seen()),
    );
    // Noted, the failure has dropped the start's guard: its mark says so now,
    // with no wait for the programs.
    let left = tokens_to_offer(&world);
    assert!(
        left.is_empty(),
        "[{point}] a look could offer the failed start's jar: {left:?}; {}",
        seen()
    );
    let mut programs: Vec<i32> = world.starts().into_iter().map(|(p, _)| p).collect();
    programs.extend(world.jars().iter().filter_map(|s| pid_of(s, "program_pid")));
    programs.sort_unstable();
    programs.dedup();
    drop(look);
    let mut said = None;
    eventually(
        "the look lands",
        || {
            said = looked(&world);
            said.is_some()
        },
        seen,
    );
    assert_eq!(
        said.as_deref(),
        Some(format!("{LOOKED}0").as_str()),
        "[{point}] {}",
        seen()
    );
    quit(&mut a);
    // A jar reads its owner's frames in order and acts on a Kill as it reads
    // it: once it has read the connection to its end, any Kill spyc sent has
    // reached the program.
    eventually(
        "every jar has read its owner's connection to its end, or has gone",
        || {
            world
                .jars()
                .iter()
                .all(|s| described(s, "owner").is_none_or(|o| o.starts_with("none")))
        },
        || jars_and_log(&world),
    );
    #[cfg(target_os = "linux")]
    {
        let untold: Vec<i32> = programs
            .iter()
            .copied()
            .filter(|p| !ended_or_killed(*p))
            .collect();
        assert!(
            untold.is_empty(),
            "[{point}] programs the failed start began neither ended nor were told to end: \
             {untold:?}; {}",
            jars_and_log(&world)
        );
    }
    eventually(
        &format!("[{point}] every program the failed start began ends"),
        || programs.iter().all(|p| !alive(*p)),
        || jars_and_log(&world),
    );
}

/// Whether process `pid` has ended, is ending, or has a SIGKILL pending,
/// read once from `/proc`.
#[cfg(target_os = "linux")]
fn ended_or_killed(pid: i32) -> bool {
    const PF_EXITING: u64 = 0x4;
    const SIGKILL: u64 = 1 << (9 - 1);
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return true;
    };
    // The fields after the command's closing parenthesis: the state, then
    // six on, the task's flags.
    let Some(after) = stat.rfind(')').map(|i| &stat[i + 1..]) else {
        return true;
    };
    let fields: Vec<&str> = after.split_whitespace().collect();
    if crate::running::stat_has_ended(&stat) {
        return true;
    }
    let flags: u64 = fields.get(6).and_then(|s| s.parse().ok()).unwrap_or(0);
    if flags & PF_EXITING != 0 {
        return true;
    }
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .unwrap_or_default()
        .lines()
        .filter(|l| l.starts_with("SigPnd:") || l.starts_with("ShdPnd:"))
        .any(|l| {
            u64::from_str_radix(l.split_whitespace().nth(1).unwrap_or("0"), 16)
                .is_ok_and(|mask| mask & SIGKILL != 0)
        })
}

/// Whether spyc `pid` has noted that a tab's start stopped at `point`.
fn stopped_at(world: &World, pid: i32, point: &str) -> bool {
    noted_by(world, pid)
        .iter()
        .any(|l| l.contains("didn't start") && l.contains(&format!(" at {point},")))
}

/// [`a_start_that_fails_taking_its_jar`], failing there.
#[test]
fn a_start_that_fails_taking_its_jar_ends_it_and_offers_it_to_no_one() {
    a_start_that_fails_taking_its_jar("tui.jar-parts.err");
}

/// [`a_start_that_fails_taking_its_jar`], panicking there.
#[test]
fn a_start_that_panics_taking_its_jar_ends_it_and_offers_it_to_no_one() {
    a_start_that_fails_taking_its_jar("tui.jar-parts");
}

/// [`a_start_that_fails_taking_its_jar`], its connection failing just after the
/// jar's welcome: the jar is told over another.
#[test]
fn a_start_whose_connection_fails_ends_its_jar_and_offers_it_to_no_one() {
    a_start_that_fails_taking_its_jar("tui.connect.err");
}

/// #2050: a start that fails ends only a jar it started itself. A `spyc -r`
/// whose take-back of a tab's program fails (`point`, `tui.jar-parts.err`) or
/// panics (`tui.jar-parts`) as its host takes the jar's parts, or panics once
/// its host is made (`tui.start`, #2134), leaves that program running in its
/// jar and keeps the jar's token, so a spyc can still offer it or take it
/// back.
fn a_take_back_that_fails(point: &str) {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    failed_take_back(&world, point, TABS);
}

/// [`a_take_back_that_fails`], in `world`, of a spyc with `tabs` tabs: the
/// `-r` spyc, one tab's take-back failed, and what ran before.
fn failed_take_back(world: &World, point: &str, tabs: usize) -> (Spyc, Before) {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (home, dir) = (world.home("ha", tabs), world.project("alpha"));
    let mut a = Spyc::start_with(
        world,
        spyc,
        (&home, &dir),
        &[],
        &[("SPYC_PANIC_AT", "tui.command")],
    );
    a.wait_drawn("alpha-files.txt");
    let before = running(world, &[(a.pid(), tabs)]);
    a.type_keys(b":panic-here\r");
    let _ = a.exit();
    eventually(
        "every jar hears its crashed spyc go",
        || before.jars.keys().all(|s| answered_owner(s).is_none()),
        || format!("jars {:?}", before.jars.keys().collect::<Vec<_>>()),
    );
    let tokens = tokens_alone(world);
    assert_eq!(
        tokens.len(),
        tabs,
        "premise: a token for each tab's jar: {tokens:?}"
    );
    let saved = world.saved();
    let pick = saved
        .iter()
        .filter(|m| !m.running())
        .max_by_key(|m| m.epoch)
        .unwrap_or_else(|| panic!("no saved session to restore: {saved:?}"));
    let home = world.home("restore", 0);
    let r = Spyc::start_with(
        world,
        spyc,
        (&home, &world.root),
        &["-r"],
        &[("SPYC_PANIC_AT", point), ("SPYC_DEBUG", "1")],
    );
    let mut number = None;
    eventually(
        &format!("the -r picker lists {}", pick.name),
        || {
            number = picker_number(&r.text(), &pick.name);
            number.is_some()
        },
        || r.tail(),
    );
    r.type_keys(&[number.unwrap()]);
    eventually(
        &format!("premise: the -r spyc notes the take-back that failed at {point}"),
        || stopped_at(world, r.pid(), point),
        || format!("{:?}; {}", noted_by(world, r.pid()), r.tail()),
    );
    // The failed take-back's connection can stay up with no pane, so its jar
    // may name the -r spyc as its owner too.
    eventually(
        "the -r spyc takes back the jar whose take-back didn't fail",
        || {
            before
                .jars
                .keys()
                .filter(|s| answered_owner(s) == Some(r.pid()))
                .count()
                >= tabs - 1
        },
        || format!("{}\n{}", jars_and_log(world), r.tail()),
    );
    // Once a jar no longer has the -r spyc for its owner, any Kill that spyc
    // sent it has reached the program.
    if point == "tui.start" {
        eventually(
            "the failed take-back lets its jar go, or has ended its program",
            || (before.jars.iter()).any(|(s, p)| !alive(*p) || answered_owner(s) != Some(r.pid())),
            || format!("{}\n{}", jars_and_log(world), r.tail()),
        );
    }
    nothing_lost(
        world,
        &before,
        &format!("[{point}] a take-back that failed left its program running"),
    );
    let now = tokens_not_of_sessions(world);
    let gone: Vec<&String> = tokens.iter().filter(|t| !now.contains(t)).collect();
    assert!(
        gone.is_empty(),
        "[{point}] a take-back that failed forgot its jar's token: {gone:?}; {}",
        jars_and_log(world)
    );
    eprintln!(
        "#2050 [{point}] the -r spyc's look: {:?}; {}",
        super::detach_window::looked(world),
        jars_and_log(world)
    );
    (r, before)
}

/// [`a_take_back_that_fails`], failing there.
#[test]
fn a_take_back_that_fails_taking_its_jar_leaves_the_program_running() {
    a_take_back_that_fails("tui.jar-parts.err");
}

/// [`a_take_back_that_fails`], panicking there.
#[test]
fn a_take_back_that_panics_taking_its_jar_leaves_the_program_running() {
    a_take_back_that_fails("tui.jar-parts");
}

/// #2134: a take-back that panics once its host is made, before its pane,
/// kills nothing: the program the user detached and came back for runs on in
/// its jar, its tab says so, that spyc's quit leaves it, and the next
/// `spyc -r` takes it back.
#[test]
fn a_take_back_that_panics_at_its_start_leaves_its_program_running() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut r, before) = failed_take_back(&world, "tui.start", 1);
    eventually(
        "the tab whose take-back panicked says its program runs on",
        || {
            let (divider, _) = ended_tab::divider_and_rest(&r.text());
            divider.contains("[1]?") && divider.contains("── detached ")
        },
        || r.tail(),
    );
    quit(&mut r);
    nothing_lost(
        &world,
        &before,
        "after the quit of a spyc that never had it",
    );
    let mut back = bring_back(&world, &before, Back::Restore);
    nothing_lost(&world, &before, "back after the panic");
    let programs: Vec<i32> = before.jars.values().copied().collect();
    quit_ends_all(&world, &mut back[0], &programs);
}

/// [`a_take_back_that_fails`], panicking once its host is made, with a tab
/// beside it that comes back.
#[test]
fn a_take_back_that_panics_before_its_pane_keeps_its_jars_token() {
    a_take_back_that_fails("tui.start");
}

/// #2137: a `!` capture whose start panics on its worker once its jar runs
/// (`tui.capture-start`) ends that jar, as a tab's does (#2050): once the
/// capture says its start stopped, no look offers that jar, and neither its
/// program nor its jar runs on.
#[test]
fn a_capture_start_that_panics_leaves_no_program() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (home, dir) = (world.home("ha", 0), world.project("alpha"));
    let a = Spyc::start_with(
        &world,
        spyc,
        (&home, &dir),
        &[],
        &[("SPYC_PANIC_AT", "tui.capture-start"), ("SPYC_DEBUG", "1")],
    );
    a.wait_drawn("alpha-files.txt");
    a.type_keys(
        format!(
            "!echo $$ $(pwd -P) >> {}; exec cat\r",
            world.starts_file().display()
        )
        .as_bytes(),
    );
    let seen = || format!("{}\n{}", jars_and_log(&world), a.tail());
    eventually(
        "the capture says its start stopped at tui.capture-start",
        || squeezed(&a.text()).contains("thestartstopped:apanicattui.capture-start"),
        seen,
    );
    // Said, the failure has dropped the start's guard.
    let left = tokens_to_offer(&world);
    assert!(
        left.is_empty(),
        "a look could offer the jar of the capture's start that panicked: {left:?}; {}",
        seen()
    );
    eventually(
        "neither the capture's program nor its jar runs on",
        || world.jars().is_empty() && world.starts().iter().all(|(p, _)| !alive(*p)),
        seen,
    );
}
