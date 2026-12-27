//! #1936: closing a pane ends its program, however the pane is closed, in a
//! jar and without, and one that has let go of its terminal too. A program
//! that ignores the hangup is killed, and spyc's own is reaped.
//!
//! Each spyc runs two tabs (or two projects) of the same program, so each
//! close is seen to end one tab's program and what it started, and to leave
//! the other's running.
//!
//! A detach closes no tab, and would end such a program all the same: it
//! refuses instead, as for any tab outside a jar.

use rustix::process::{Pid, Signal, kill_process_group};

use super::*;

/// What each tab runs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Runs {
    /// Closes its terminal and ignores the hangup, as does a child it
    /// started in its group (`test_programs::drops_its_terminal`).
    LetsGo,
    /// Closes its terminal, and ends at the hangup, its child with it.
    LetsGoHears,
    /// Closes its terminal, deaf to the ask to end too, in a session that opened
    /// `/dev/tty`: on macOS its terminal stays open while it runs
    /// (`test_programs::drops_a_terminal_that_stays_open`).
    LetsGoStillOpen,
    /// Prints without end, ignoring the hangup and the ask to end.
    Loud,
    /// Stopped, as `^z` stops it, ignoring both too.
    Stopped,
}

/// A tab's program and, when it has one, its child.
pub type Family = (u32, Option<u32>);

/// Where each program notes itself.
pub fn notes(world: &World) -> PathBuf {
    world.root.join("let-go")
}

/// The programs that have started, in order.
pub fn families(world: &World) -> Vec<Family> {
    std::fs::read_to_string(notes(world))
        .unwrap_or_default()
        .split_inclusive('\n')
        .filter(|l| l.ends_with('\n'))
        .map(|l| {
            let mut pids = l.split_whitespace().map(|p| p.parse().unwrap());
            (pids.next().unwrap(), pids.next())
        })
        .collect()
}

/// A spyc whose every project opens `tabs` tabs that each run `runs`, once
/// they do and it has seen what it will of each terminal's close.
pub fn with_tabs(world: &World, runs: Runs, jars: bool, tabs: usize) -> Spyc {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    with_tabs_of(world, spyc, runs, jars, tabs)
}

/// [`with_tabs`] of the spyc installed at `spyc`.
fn with_tabs_of(world: &World, spyc: &Path, runs: Runs, jars: bool, tabs: usize) -> Spyc {
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let command = match runs {
        Runs::LetsGo => test_programs::drops_its_terminal(&world.root, true),
        Runs::LetsGoHears => test_programs::drops_its_terminal(&world.root, false),
        Runs::LetsGoStillOpen => test_programs::drops_a_terminal_that_stays_open(&world.root, true),
        Runs::Loud | Runs::Stopped => format!(
            "sh -c 'trap \"\" TERM HUP; echo $$ >> {} || exit 1; exec {}'",
            notes(world).display(),
            if runs == Runs::Loud {
                "yes loud"
            } else {
                "cat"
            }
        ),
    };
    let home = world.home("ha", 0);
    let config = format!("[pane]\njars = {jars}\ntabs = {:?}\n", vec![command; tabs]);
    std::fs::write(home.join(".spycrc.toml"), config).unwrap();
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let vars = [("SHELL", test_programs::LETS_GO_SHELL), ("SPYC_DEBUG", "1")];
    let project = world.project("alpha");
    let a = Spyc::start_with(world, spyc, (&home, &project), &[], &vars);
    a.wait_drawn("alpha-files.txt");
    ready(world, &a, runs, jars, tabs);
    a
}

/// Wait for `count` programs to run as `runs` says, spyc told of each.
fn ready(world: &World, a: &Spyc, runs: Runs, jars: bool, count: usize) {
    eventually(
        "every tab's program runs",
        || {
            let landed = world.jars().len() == if jars { count } else { 0 };
            landed && families(world).len() == count
        },
        || a.tail(),
    );
    if runs == Runs::Stopped {
        for (pid, _) in families(world) {
            signal_group(pid, Signal::STOP).expect("stop a tab's program");
        }
    }
    // Without a jar the tab learns of the terminal's close; a jar tells
    // spyc nothing until its program ends.
    if matches!(runs, Runs::LetsGo | Runs::LetsGoHears) && !jars {
        eventually(
            "spyc hears each tab's terminal close",
            || {
                (noted_by(world, a.pid()).iter())
                    .filter(|l| l.contains("tab ended: ") && l.contains("[exited ?]"))
                    .count()
                    == count
            },
            || format!("{:?}\n{}", noted_by(world, a.pid()), a.tail()),
        );
    }
}

fn signal_group(pid: u32, signal: Signal) -> rustix::io::Result<()> {
    let pid = i32::try_from(pid).ok().and_then(Pid::from_raw);
    kill_process_group(pid.expect("a program's pid"), signal)
}

/// Kills the stopped programs a test leaves as it ends. Linux's hangup
/// continues one, whose `cat` then reads its terminal's end; macOS's doesn't,
/// and it would stay stopped for good.
struct EndsStopped<'a>(&'a World);

impl Drop for EndsStopped<'_> {
    fn drop(&mut self) {
        for left in families(self.0).into_iter().filter(|f| !gone(*f)) {
            let _ = signal_group(left.0, Signal::KILL);
        }
    }
}

/// Whether every process of `family` has gone: the program reaped, not left
/// a zombie of the running spyc's.
pub fn gone((program, child): Family) -> bool {
    !alive(i32::try_from(program).unwrap())
        && child.is_none_or(|c| test_jars::started_at(c).is_none())
}

/// What a close asks of a tab whose program still runs.
const RUNNING: &str = "closerunningtab";

/// What it asks of one whose program let go of its terminal, its end unseen.
const UNSEEN: &str = "maystillrun";

/// Answer the question a close must ask, one of `asks`, until `done`. A
/// question about a program that may still run drops, by design, a key read
/// before the frame that first drew it was written, a moment the test can't
/// see: spyc logs each key it drops so (`SPYC_DEBUG`), and it is typed again
/// once per drop, so one is in flight at a time.
fn answering(world: &World, a: &Spyc, asks: &[&str], from: usize, mut done: impl FnMut() -> bool) {
    let mut answered = 0;
    eventually(
        "the closed tab's program and what it started to end",
        || {
            if answered == 0 {
                let shown = squeezed(&a.text()[from..]);
                if asks.iter().any(|ask| shown.contains(ask)) {
                    a.type_keys(b"y");
                    answered = 1;
                }
            } else if dropped(world) >= answered {
                a.type_keys(b"y");
                answered += 1;
            }
            done()
        },
        || a.tail(),
    );
    assert!(answered > 0, "it closed without asking: {}", a.tail());
}

/// How many keys the spycs here dropped as read before their question was
/// drawn.
fn dropped(world: &World) -> usize {
    (std::fs::read_dir(world.state().join("spyc")).into_iter())
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("spyc-debug-"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .map(|log| log.matches(DROPPED).count())
        .sum()
}

/// The line `handle_confirm_key` logs for a key it drops so.
const DROPPED: &str = "question: key dropped: read before it was drawn";

/// Close one of two tabs that run `runs` with `keys`: one program ends, with
/// all it started, and the other runs on.
fn closes_one(runs: Runs, jars: bool, keys: &[u8]) {
    closes_one_by(runs, jars, |a| a.type_keys(keys));
}

fn closes_one_by(runs: Runs, jars: bool, close: impl FnOnce(&Spyc)) {
    let _turn = Turn::take();
    let world = World::new();
    let _ends = (runs == Runs::Stopped).then(|| EndsStopped(&world));
    let a = with_tabs(&world, runs, jars, 2);
    let every = families(&world);
    let from = a.text().len();
    close(&a);
    let asks: &[&str] = match runs {
        // A jar tells spyc nothing of its program's terminal: the tab runs.
        Runs::LetsGo if !jars => &[UNSEEN],
        // Linux closes the terminal, maybe after the keys are read.
        Runs::LetsGoStillOpen if !cfg!(target_os = "macos") => &[UNSEEN, RUNNING],
        _ => &[RUNNING],
    };
    answering(&world, &a, asks, from, || every.iter().any(|f| gone(*f)));
    let left: Vec<_> = every.iter().filter(|f| !gone(**f)).collect();
    assert_eq!(left.len(), 1, "one tab closed, of {every:?}");
    assert!(
        left[0].1.is_none_or(|c| test_jars::started_at(c).is_some()),
        "the other tab's program's child ended: {every:?}"
    );
    assert!(families(&world) == every, "a program started again");
    no_check_fired(&world, "a pane closed");
}

const CLOSE: &[u8] = b"\x01x";

#[test]
fn a_closed_tab_ends_a_program_that_let_go_of_its_terminal() {
    closes_one(Runs::LetsGo, false, CLOSE);
}

#[test]
fn a_closed_tab_in_a_jar_ends_a_program_that_let_go_of_its_terminal() {
    closes_one(Runs::LetsGo, true, CLOSE);
}

#[test]
fn a_closed_tab_ends_a_program_that_let_go_of_a_terminal_still_open() {
    closes_one(Runs::LetsGoStillOpen, false, CLOSE);
}

#[test]
fn a_closed_tab_ends_a_program_that_prints_without_end() {
    closes_one(Runs::Loud, false, CLOSE);
}

#[test]
fn a_closed_tab_in_a_jar_ends_a_program_that_prints_without_end() {
    closes_one(Runs::Loud, true, CLOSE);
}

#[test]
fn a_closed_tab_ends_a_stopped_program() {
    closes_one(Runs::Stopped, false, CLOSE);
}

#[test]
fn a_closed_tab_in_a_jar_ends_a_stopped_program() {
    closes_one(Runs::Stopped, true, CLOSE);
}

/// The tab's menu (`^a .`), its close row picked with the arrows: the fourth
/// of a shell tab that reads as exited, after restart, fork and rename.
#[test]
fn a_tab_closed_from_its_menu_ends_a_program_that_let_go_of_its_terminal() {
    closes_one_by(Runs::LetsGo, false, |a| {
        let from = a.text().len();
        a.type_keys(b"\x01.");
        eventually(
            "the tab's menu",
            || squeezed(&a.text()[from..]).contains("allkeys"),
            || a.tail(),
        );
        // Shifted: of plain arrows typed at once spyc takes one, as it takes
        // a trackpad's.
        a.type_keys(b"\x1b[1;2B\x1b[1;2B\x1b[1;2B\x1b[1;2B\r");
    });
}

/// `:pane-to-task` of a tab that reads as exited closes it.
#[test]
fn a_tab_closed_as_it_goes_to_the_background_ends_its_program() {
    closes_one(Runs::LetsGo, false, b":pane-to-task\r");
}

/// Open a second project, `beta`, its one tab running `runs`: its program.
fn open_beta(world: &World, a: &Spyc, runs: Runs, jars: bool) -> Family {
    let beta = world.project("beta");
    a.type_keys(b"\x01 n");
    eventually(
        "the open-project prompt",
        || squeezed(&a.text()).contains("openproject:"),
        || a.tail(),
    );
    a.type_keys(format!("\x15{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    ready(world, a, runs, jars, 2);
    families(world)[1]
}

/// `Space x`, typed as `^a Space x` since the pane may have the keys: the
/// second project's program ends, and the first's runs on.
fn closing_a_project(jars: bool) {
    let _turn = Turn::take();
    let world = World::new();
    let a = with_tabs(&world, Runs::LetsGo, jars, 1);
    let first = families(&world)[0];
    let second = open_beta(&world, &a, Runs::LetsGo, jars);
    let from = a.text().len();
    a.type_keys(b"\x01 x");
    // Its first word is drawn over the leader's hint in pieces.
    let asks = if jars {
        "project'beta'(1running)?"
    } else {
        UNSEEN
    };
    answering(&world, &a, &[asks], from, || gone(second));
    assert!(!gone(first), "the other project's program ended");
    no_check_fired(&world, "a project closed");
}

#[test]
fn a_closed_project_ends_a_program_that_let_go_of_its_terminal() {
    closing_a_project(false);
}

#[test]
fn a_closed_project_ends_a_jarred_program_that_let_go_of_its_terminal() {
    closing_a_project(true);
}

/// `:q` ends every tab's, before spyc has gone.
#[test]
fn a_quit_ends_programs_that_let_go_of_their_terminals() {
    quits(Runs::LetsGo);
}

#[test]
fn a_quit_ends_programs_that_let_go_of_terminals_still_open() {
    quits(Runs::LetsGoStillOpen);
}

fn quits(runs: Runs) {
    let _turn = Turn::take();
    let world = World::new();
    let mut a = with_tabs(&world, runs, false, 2);
    let every = families(&world);
    let from = a.text().len();
    a.type_keys(b":q\r");
    let asks = match runs {
        Runs::LetsGo => UNSEEN,
        _ => "quitanyway?",
    };
    answering(&world, &a, &[asks], from, || every.iter().all(|f| gone(*f)));
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
    no_check_fired(&world, "a quit");
}

/// `keys` ask for a detach that would end `program`, a tab's of `a` whose
/// terminal has closed: it's refused, naming the tab and what to do, the
/// program left running and no session started. `named` is what the refusal
/// starts with, words run together, as everything drawn is read.
fn refuses(world: &World, a: &mut Spyc, program: Family, keys: &[u8], named: &str) {
    let from = a.text().len();
    let seen = Arc::clone(&a.seen);
    let drawn = || squeezed(&String::from_utf8_lossy(&seen.lock().unwrap())[from..]);
    a.type_keys(keys);
    let mut went = false;
    eventually(
        "spyc answers the detach",
        || {
            went = a.child.try_wait().unwrap().is_some() || !world.sessions().is_empty();
            went || drawn().contains("can'tdetach")
        },
        drawn,
    );
    if went {
        eventually("the detach to end it", || gone(program), drawn);
        panic!(
            "the detach went, and ended the tab's program unsaid: {}",
            drawn()
        );
    }
    let said = drawn();
    let named = format!("can'tdetach{named}:closethetab");
    assert!(
        said.contains(&named) && said.contains("first,asitmaystillrunandwouldend"),
        "the refusal doesn't name the tab and what to do: {said}"
    );
    assert!(!gone(program), "refused, and its program ended: {said}");
    assert!(a.child.try_wait().unwrap().is_none(), "spyc left: {said}");
    assert!(world.sessions().is_empty(), "a session started: {said}");
    no_check_fired(world, "a refused detach");
}

#[test]
fn a_detach_is_refused_for_a_program_that_let_go_of_its_terminal() {
    let _turn = Turn::take();
    let world = World::new();
    let mut a = with_tabs(&world, Runs::LetsGoHears, false, 1);
    let program = families(&world)[0];
    // The start warns that jars are off, and only the cells that differ from
    // that would be drawn of the refusal: a key clears it first.
    let from = a.text().len();
    a.type_keys(b"G");
    let blank = " ".repeat(10);
    eventually(
        "the start's warning to go",
        || a.text()[from..].contains(&blank),
        || a.tail(),
    );
    refuses(&world, &mut a, program, b"\x04", "");
}

#[test]
fn a_projects_detach_is_refused_for_a_program_that_let_go_of_its_terminal() {
    let _turn = Turn::take();
    let world = World::new();
    let mut a = with_tabs(&world, Runs::LetsGoHears, false, 1);
    let beta = open_beta(&world, &a, Runs::LetsGoHears, false);
    refuses(&world, &mut a, beta, b":detach project\r", "beta");
}

/// In a plain spyc `:upgrade` is a `^d` whose jar runs the new binary.
#[test]
fn an_upgrade_is_refused_for_a_program_that_let_go_of_its_terminal() {
    let _turn = Turn::take();
    let world = World::new();
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let mut a = with_tabs_of(&world, &installed, Runs::LetsGoHears, false, 1);
    let program = families(&world)[0];
    let new = bin.join("spyc.new");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &new).unwrap();
    std::fs::rename(&new, &installed).unwrap();
    refuses(&world, &mut a, program, b":upgrade\r", "");
}

/// A tab whose program was seen to end holds nothing: `^d` detaches.
#[test]
fn a_detach_goes_on_once_the_program_was_seen_to_end() {
    let _turn = Turn::take();
    let world = World::new();
    let mut a = with_tabs(&world, Runs::LetsGoHears, false, 1);
    let program = families(&world)[0];
    signal_group(program.0, Signal::HUP).expect("hang up on the program");
    eventually("the program ends", || gone(program), || a.tail());
    a.type_keys(b"\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    no_check_fired(&world, "a detach");
}
