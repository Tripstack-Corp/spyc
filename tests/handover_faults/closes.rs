//! #2468, #2492: spyc goes just after a tab closed, by `:q`, `:upgrade` or
//! `^d`. The closed tab's program ends all the same, asked and then killed;
//! one whose jar doesn't answer is named, and no other tab is lost.
//!
//! Each program ignores the ask to end and the hangup, so only the kill ends
//! it, 250 ms after the close or later: the keys that close the tab and those
//! that leave are typed in one write, well inside that.

use rustix::process::{Pid, Signal, kill_process};

use super::closed_pane::{Family, Runs, families, gone, with_tabs};
use super::closes_starting::noted;
use super::panics::ran_on_unowned;
use super::*;

/// Stopped jars, continued when this drops, so the test's end can end them.
pub struct Stopped(i32);

impl Stopped {
    pub fn stop(pid: i32) -> Self {
        kill_process(Pid::from_raw(pid).unwrap(), Signal::STOP).unwrap();
        Self(pid)
    }
}

impl Drop for Stopped {
    fn drop(&mut self) {
        if let Some(pid) = Pid::from_raw(self.0) {
            let _ = kill_process(pid, Signal::CONT);
        }
    }
}

/// The only tab, running `runs`, is closed and spyc quit, the close's answer
/// and the quit in one write: once spyc has gone its program has too, and then
/// its jar and what the program started.
fn quits_right_after_a_close(runs: Runs, jars: bool) {
    let _turn = Turn::take();
    let world = World::new();
    let mut a = with_tabs(&world, runs, jars, 1);
    let tab: Family = families(&world)[0];
    let jar = (world.jars().first()).map(|s| answered_pid(s, "pid"));
    if jars {
        a.type_keys(b"\x01xy:q\r");
    } else {
        // A tab that reads as exited takes no answer typed ahead of its question.
        a.type_keys(b"\x01x");
        eventually(
            "spyc asks whether to close the tab",
            || squeezed(&a.text()).contains("itsprogrammaystillrun"),
            || a.tail(),
        );
        a.type_keys(b"y:q\r");
    }
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
    assert!(
        !alive(i32::try_from(tab.0).unwrap()),
        "the closed tab's program {} runs on after the quit: {}",
        tab.0,
        a.tail()
    );
    eventually(
        "the closed tab's jar and what its program started to end",
        || gone(tab) && jar.is_none_or(|j| !alive(j)),
        || format!("{tab:?}, its jar {jar:?}"),
    );
    no_check_fired(&world, "a quit right after a close");
}

#[test]
fn a_quit_right_after_a_close_ends_the_closed_tabs_program() {
    quits_right_after_a_close(Runs::Loud, true);
}

#[test]
fn a_quit_right_after_a_close_ends_a_jarred_program_that_let_go_of_its_terminal() {
    quits_right_after_a_close(Runs::LetsGo, true);
}

/// Its tab reads as exited. It has two seconds to end on the hangup, as in a
/// jar.
#[test]
fn a_quit_right_after_a_close_ends_a_program_that_let_go_of_its_terminal() {
    quits_right_after_a_close(Runs::LetsGo, false);
}

/// A plain spyc whose two tabs answer pokes and ignore the ask to end, run
/// from `exe`: it, and its tabs' jars in their order.
fn two_deaf_tabs(world: &World, exe: &Path) -> (Spyc, Before, Vec<PathBuf>) {
    let home = deaf_home(world, TABS);
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(exe)
        .arg("--version")
        .fork_output();
    let a = Spyc::start(world, exe, (&home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    let before = running(world, &[(a.pid(), TABS)]);
    let tabs = (world.saved().into_iter())
        .find(|s| s.pid == Some(a.pid()))
        .expect("the session saved")
        .tabs;
    (a, before, tabs)
}

/// A home whose `count` tabs answer pokes and ignore the ask to end.
pub fn deaf_home(world: &World, count: usize) -> PathBuf {
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let pokes = world.root.join("pokes");
    std::fs::create_dir(&pokes).unwrap();
    let answers = test_programs::answers_pokes_at(&pokes, &world.starts_file());
    let tab = answers.replacen("sh -c '", "sh -c 'trap \"\" TERM HUP; ", 1);
    assert_ne!(tab, answers, "premise: the program is a `sh -c`");
    let home = world.home("ha", 0);
    let config = format!("[pane]\njars = true\ntabs = {:?}\n", vec![tab; count]);
    std::fs::write(home.join(".spycrc.toml"), config).unwrap();
    home
}

/// The `n`th tab brought forward and its close asked about, by `type_keys`.
pub fn asks_to_close(n: u8, type_keys: impl Fn(&[u8]), text: impl Fn() -> String) {
    let from = text().len();
    type_keys(&[1, b'0' + n, 1, b'x']);
    eventually(
        "spyc asks whether to close the tab",
        || squeezed(&text()[from..]).contains("closerunningtab"),
        || text()[from..].to_string(),
    );
}

/// Once the closed tab's jar, `closed`, runs again its program ends, and the
/// other tab's program runs on in the jar it had, spyc `owner`'s.
fn only_the_closed_one_ends(world: &World, before: &Before, closed: &Path, owner: i32) {
    let other = (before.jars.keys())
        .find(|s| *s != closed)
        .expect("the other tab's jar")
        .clone();
    let mut poked = Vec::new();
    eventually(
        "the closed tab's program ends",
        || {
            if let Some(fact) = ran_on_unowned(world, &mut poked) {
                // The other tab's jar is between two spycs as it is handed on.
                let named = format!("program {} ", before.jars[closed]);
                assert!(!fact.starts_with(&named), "{fact}");
            }
            !alive(before.jars[closed])
        },
        || format!("{:?}", described(closed, "owner_left")),
    );
    wait_owned(world, std::slice::from_ref(&other), owner);
    if let Err(why) = program_held(&other, before.jars[&other]) {
        panic!("the other tab was lost: {why}");
    }
    assert_eq!(world.starts().len(), TABS, "a program started again");
}

/// What spyc says of a closed tab whose program it saw no end of.
pub const NOT_SEEN_TO_END: &str = "closed, wasn't seen to end";

/// `:upgrade` in place right after a close, the closed tab's jar stopped:
/// the kill is there for the jar to read once it runs, the session's log
/// names the tab, and the new spyc has the other tab.
#[test]
fn an_upgrade_right_after_a_close_ends_the_closed_tabs_program_and_names_it() {
    let _turn = Turn::take();
    let world = World::new();
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let (mut a, before, tabs) = two_deaf_tabs(&world, &installed);
    a.type_keys(b"\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let socket = world.sessions().remove(0);
    let own = answered_pid(&socket, "program_pid");
    wait_owned(&world, &tabs, own);
    // A newer install: another file at the path spyc runs from.
    let file = std::fs::File::open(&installed).unwrap();
    file.set_modified(std::time::SystemTime::now() + Duration::from_secs(3600))
        .unwrap();
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    asks_to_close(1, |k| terminal.type_keys(k), || terminal.text());
    let stopped = Stopped::stop(answered_pid(&tabs[0], "pid"));
    terminal.type_keys(b"y\x01k:upgrade\r");
    let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
    let log = world.state().join(format!("spyc/events/{name}.log"));
    let noted = || std::fs::read_to_string(&log).unwrap_or_default();
    let started = format!("started, pid {own}");
    eventually(
        "the upgraded spyc starts in the session's jar",
        || noted().matches(started.as_str()).count() >= 2,
        || terminal.text(),
    );
    drop(stopped);
    only_the_closed_one_ends(&world, &before, &tabs[0], own);
    assert!(
        noted().contains(NOT_SEEN_TO_END),
        "the upgrade didn't say that a closed tab's jar didn't answer: {}",
        noted()
    );
    drop(terminal);
    no_check_fired(&world, "an upgrade right after a close");
}

/// A session whose spyc has two deaf tabs to take back, and a `spyc-jar`
/// beside it that says nothing of its build until `go` is there (#1926): a
/// terminal attached to it, a newer spyc installed at its path.
pub struct Waiting {
    pub before: Before,
    /// The tabs' jars, in their order.
    pub tabs: Vec<PathBuf>,
    pub go: PathBuf,
    pub own: i32,
    pub terminal: Terminal,
    log: PathBuf,
    _first: Spyc,
}

impl Waiting {
    pub fn on_a_slow_spyc_jar(world: &World) -> Self {
        Self::after(world, |_| {})
    }

    /// The same, once `first` has done what it does in the first spyc.
    pub fn after(world: &World, first: impl FnOnce(&Spyc)) -> Self {
        let bin = world.root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let installed = bin.join("spyc");
        let jar = Path::new(env!("CARGO_BIN_EXE_spyc-jar"));
        copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
        copy_program(jar, bin.join("spyc-jar")).unwrap();
        let (mut a, before, tabs) = two_deaf_tabs(world, &installed);
        first(&a);
        let (asked, go) = (world.root.join("jar-asked"), world.root.join("jar-go"));
        let slow = bin.join("spyc-jar.new");
        write_program(&slow, test_programs::gated_jar(Some(&asked), &go, jar)).unwrap();
        std::fs::rename(&slow, bin.join("spyc-jar")).unwrap();
        a.type_keys(b"\x04");
        assert!(a.exit().success(), "the ^d failed: {}", a.tail());
        eventually(
            "the session's spyc asks the slow spyc-jar its build",
            || world.sessions().len() == 1 && asked.exists(),
            || format!("{:?}", world.sessions()),
        );
        let socket = world.sessions().remove(0);
        let own = answered_pid(&socket, "program_pid");
        // A newer install: another file at the path spyc runs from.
        let file = std::fs::File::open(&installed).unwrap();
        file.set_modified(std::time::SystemTime::now() + Duration::from_secs(3600))
            .unwrap();
        let terminal = Terminal::attach(world, &socket);
        eventually(
            "spyc draws on the attached terminal",
            || terminal.text().contains("alpha-files.txt"),
            || terminal.text(),
        );
        let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
        Self {
            before,
            tabs,
            go,
            own,
            terminal,
            log: world.state().join(format!("spyc/events/{name}.log")),
            _first: a,
        }
    }

    /// What the session's log says.
    pub fn noted(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// Whether the program of the `n`th tab, from 0, runs.
    pub fn runs(&self, n: usize) -> bool {
        alive(self.before.jars[&self.tabs[n]])
    }

    /// Whether the session's spyc has upgraded.
    pub fn upgraded(&self) -> bool {
        let started = format!("started, pid {}", self.own);
        self.noted().matches(started.as_str()).count() >= 2
    }
}

/// `:upgrade` in place, the session's spyc still waiting for a `spyc-jar`
/// that hasn't said its build (#1926), and a tab closed meanwhile: that tab's
/// start waits for the binary too, and the upgrade waits for neither. The
/// upgraded spyc takes the other tab back once the binary answers.
#[test]
fn an_upgrade_isnt_held_by_a_closed_tab_that_waits_for_a_slow_spyc_jar() {
    let _turn = Turn::take();
    let world = World::new();
    let w = Waiting::on_a_slow_spyc_jar(&world);
    asks_to_close(1, |k| w.terminal.type_keys(k), || w.terminal.text());
    w.terminal.type_keys(b"y\x01k:upgrade\r");
    eventually(
        "the upgraded spyc starts, the spyc-jar still silent",
        || w.upgraded(),
        || w.noted(),
    );
    std::fs::write(&w.go, "").unwrap();
    let kept = &w.tabs[1];
    wait_owned(&world, std::slice::from_ref(kept), w.own);
    assert_eq!(program_held(kept, w.before.jars[kept]), Ok(()));
    assert_eq!(world.starts().len(), TABS, "a program started again");
    drop(w);
    no_check_fired(&world, "an upgrade past a slow spyc-jar");
}

/// `^d` in a plain spyc right after a close, the closed tab's jar stopped:
/// the terminal names the tab, and the session's own spyc has the other.
#[test]
fn a_detach_right_after_a_close_ends_the_closed_tabs_program_and_names_it() {
    let _turn = Turn::take();
    let world = World::new();
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (mut a, before, tabs) = two_deaf_tabs(&world, spyc);
    asks_to_close(1, |k| a.type_keys(k), || a.text());
    let stopped = Stopped::stop(answered_pid(&tabs[0], "pid"));
    a.type_keys(b"y\x01k\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    drop(stopped);
    eventually(
        "the session's jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || format!("{:?}", world.sessions()),
    );
    let own = answered_pid(&world.sessions()[0], "program_pid");
    only_the_closed_one_ends(&world, &before, &tabs[0], own);
    a.read_to_end();
    assert!(
        a.text().contains(NOT_SEEN_TO_END),
        "the ^d didn't say that a closed tab's jar didn't answer: {}",
        a.tail()
    );
    no_check_fired(&world, "a ^d right after a close");
}

/// `^\` on a `!` capture whose start stands on its worker, its jar owned and
/// its program running (`capture.jar-started`), then `^d`: spyc ends the
/// program once the start lands, before it goes.
#[test]
fn a_detach_ends_a_capture_killed_while_its_jar_started() {
    let _turn = Turn::take();
    let (world, landing) = World::pausing_spyc_at("capture.jar-started");
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (mut a, _, tabs) = two_deaf_tabs(&world, spyc);
    a.type_keys(
        format!(
            "!echo $$ $(pwd -P) >> {}; exec cat\r",
            world.starts_file().display()
        )
        .as_bytes(),
    );
    let mut held = None;
    eventually(
        "the capture's start stands on its worker, not yet landed",
        || {
            held = held.take().or_else(|| opened_to_write(&landing));
            held.is_some() && world.starts().len() > TABS
        },
        || a.tail(),
    );
    let program = world.starts()[TABS].0;
    let jar = (world.jars().into_iter())
        .find(|s| !tabs.contains(s))
        .expect("the capture's jar");
    // `q` closes the pager, where `^d` scrolls.
    a.type_keys(b"\x1b[92;5uq\x04");
    eventually(
        "spyc leaves, or says that it waits for the capture",
        || !alive(a.pid()) || noted(&world).contains("a closed capture's start to end"),
        || a.tail(),
    );
    drop(held);
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the killed capture's program ends, or its jar lets spyc go",
        || !alive(program) || answered_owner(&jar).is_none(),
        String::new,
    );
    assert!(!alive(program), "the killed capture's program runs on");
    no_check_fired(&world, "a ^d with a killed capture's start in flight");
}
