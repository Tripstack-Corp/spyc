//! #1936: closing a pane ends its program, however the pane is closed, and
//! one that has let go of its terminal too. A program
//! that ignores the hangup is killed.
//!
//! Each spyc runs two tabs (or two projects) of the same program, so each
//! close is seen to end one tab's program and what it started, and to leave
//! the other's running.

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
/// they do.
pub fn with_tabs(world: &World, runs: Runs, tabs: usize) -> Spyc {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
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
    let config = format!("[pane]\ntabs = {:?}\n", vec![command; tabs]);
    std::fs::write(home.join(".spycrc.toml"), config).unwrap();
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let vars = [("SHELL", test_programs::LETS_GO_SHELL), ("SPYC_DEBUG", "1")];
    let project = world.project("alpha");
    let a = Spyc::start_with(world, spyc, (&home, &project), &[], &vars);
    a.wait_drawn("alpha-files.txt");
    ready(world, &a, runs, tabs);
    a
}

/// Wait for `count` programs to run as `runs` says, spyc told of each.
fn ready(world: &World, a: &Spyc, runs: Runs, count: usize) {
    eventually(
        "every tab's program runs",
        || world.jars().len() == count && families(world).len() == count,
        || a.tail(),
    );
    if runs == Runs::Stopped {
        for (pid, _) in families(world) {
            signal_group(pid, Signal::STOP).expect("stop a tab's program");
        }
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

/// Answer the question a close must ask, `asks`, until `done`. A
/// question about a program that may still run drops, by design, a key read
/// before the frame that first drew it was written, a moment the test can't
/// see: spyc logs each key it drops so (`SPYC_DEBUG`), and it is typed again
/// once per drop, so one is in flight at a time.
fn answering(world: &World, a: &Spyc, asks: &str, from: usize, mut done: impl FnMut() -> bool) {
    let mut answered = 0;
    eventually(
        "the closed tab's program and what it started to end",
        || {
            if answered == 0 {
                let shown = squeezed(&a.text()[from..]);
                if shown.contains(asks) {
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
fn closes_one(runs: Runs, keys: &[u8]) {
    closes_one_by(runs, |a| a.type_keys(keys));
}

fn closes_one_by(runs: Runs, close: impl FnOnce(&Spyc)) {
    let _turn = Turn::take();
    let world = World::new();
    let _ends = (runs == Runs::Stopped).then(|| EndsStopped(&world));
    let a = with_tabs(&world, runs, 2);
    let every = families(&world);
    let from = a.text().len();
    close(&a);
    answering(&world, &a, RUNNING, from, || every.iter().any(|f| gone(*f)));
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
    closes_one(Runs::LetsGo, CLOSE);
}

#[test]
fn a_closed_tab_ends_a_program_that_let_go_of_a_terminal_still_open() {
    closes_one(Runs::LetsGoStillOpen, CLOSE);
}

#[test]
fn a_closed_tab_ends_a_program_that_prints_without_end() {
    closes_one(Runs::Loud, CLOSE);
}

#[test]
fn a_closed_tab_ends_a_stopped_program() {
    closes_one(Runs::Stopped, CLOSE);
}

/// The tab's menu (`^a .`), its close row picked with the arrows: the fourth
/// of a shell tab that reads as exited, after restart, fork and rename.
#[test]
fn a_tab_closed_from_its_menu_ends_a_program_that_let_go_of_its_terminal() {
    closes_one_by(Runs::LetsGo, |a| {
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

/// Open a second project, `beta`, its one tab running `runs`: its program.
fn open_beta(world: &World, a: &Spyc, runs: Runs) -> Family {
    let beta = world.project("beta");
    a.type_keys(b"\x01 n");
    eventually(
        "the open-project prompt",
        || squeezed(&a.text()).contains("openproject:"),
        || a.tail(),
    );
    a.type_keys(format!("\x15{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    ready(world, a, runs, 2);
    families(world)[1]
}

/// `Space x`, typed as `^a Space x` since the pane may have the keys: the
/// second project's program ends, and the first's runs on.
fn closing_a_project() {
    let _turn = Turn::take();
    let world = World::new();
    let a = with_tabs(&world, Runs::LetsGo, 1);
    let first = families(&world)[0];
    let second = open_beta(&world, &a, Runs::LetsGo);
    let from = a.text().len();
    a.type_keys(b"\x01 x");
    // Its first word is drawn over the leader's hint in pieces.
    answering(&world, &a, "project'beta'(1running)?", from, || {
        gone(second)
    });
    assert!(!gone(first), "the other project's program ended");
    no_check_fired(&world, "a project closed");
}

#[test]
fn a_closed_project_ends_a_program_that_let_go_of_its_terminal() {
    closing_a_project();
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
    let mut a = with_tabs(&world, runs, 2);
    let every = families(&world);
    let from = a.text().len();
    a.type_keys(b":q\r");
    answering(&world, &a, "quitanyway?", from, || {
        every.iter().all(|f| gone(*f))
    });
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
    no_check_fired(&world, "a quit");
}

/// A tab whose program was seen to end holds nothing: `^d` detaches.
#[test]
fn a_detach_goes_on_once_the_program_was_seen_to_end() {
    let _turn = Turn::take();
    let world = World::new();
    let mut a = with_tabs(&world, Runs::LetsGoHears, 1);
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
