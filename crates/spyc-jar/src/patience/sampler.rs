//! The hang sampler (#1944): on a macOS CI runner, a hang guard's panic first
//! takes a stack sample of the test process and of every process under it,
//! into `$RUNNER_TEMP/hang-samples`, which `macos-test.yml` uploads. A
//! hang seen only on a macOS runner then leaves the stacks of what was stuck.
//!
//! It runs only on CI (`GITHUB_ACTIONS=true`) on macOS: anywhere else
//! [`install_hang_sampler`] installs nothing. And it samples only the test
//! process's own tree, never a process found by its name or its path: a
//! developer's Mac may run their real spyc and its jars, and a test has no
//! business reading those, let alone attaching to them. The cost is that a
//! jar that has left the tree (adopted by launchd) isn't sampled.
//!
//! It never changes a test's outcome. The panic goes on to the hook that was
//! there before, with the same message, so it fails the test as it would
//! have. A sampler that fails says so on standard error and is otherwise
//! ignored. A panic raised while a panic hook runs aborts the whole process,
//! `catch_unwind` or not, so the sampling runs on a thread of its own, whose
//! panic `join` hands back as an error; and each process it starts is waited
//! for at most [`SAMPLER_AT_MOST`], then killed. The table of processes
//! leaves out the `ps` that read it: that is the test's child as it reads,
//! and gone before anything is sampled.
//!
//! A panic hook, so a guard that fails through `expect` or `assert!` is
//! sampled too. Each hang guard installs it before its wait
//! (`hang_sampler_guard` checks that); the first install in a process
//! takes, the rest are no-ops.

use anyhow::Context as _;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::File;
use std::io::Write as _;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// What a hang guard's message says, and what the hook looks for.
const SAYS: &str = "hang guard, not a verdict";

/// How long `sample` watches each process, in seconds.
const SAMPLE_SECONDS: &str = "3";

/// The most processes one hang samples.
const AT_MOST: usize = 60;

/// The longest the sampler waits for any batch of processes it starts.
const SAMPLER_AT_MOST: Duration = Duration::from_secs(30);

/// How often the sampler looks whether the processes it started have ended.
const SAMPLER_POLL: Duration = Duration::from_millis(50);

thread_local! {
    /// Set on a thread whose next hang guard is the subject of a test of
    /// the guard itself, not a hang: the hook takes it and samples nothing.
    static SPARED: Cell<bool> = const { Cell::new(false) };
}

/// Installs the hang sampler's panic hook, once per process, on a macOS CI
/// runner; anywhere else it does nothing.
pub fn install_hang_sampler() {
    static ONCE: Once = Once::new();
    // `set_hook` panics on a thread that is already panicking.
    if std::thread::panicking() {
        return;
    }
    ONCE.call_once(|| {
        if !wanted(std::env::consts::OS, &|name| std::env::var_os(name)) {
            return;
        }
        INSTALLED.store(true, Ordering::Relaxed);
        std::panic::set_hook(hook(std::panic::take_hook(), sample_hang));
    });
}

/// Whether [`install_hang_sampler`] installed the hook in this process.
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// A panic hook, as `std::panic::set_hook` takes it.
type Hook = Box<dyn Fn(&PanicHookInfo<'_>) + Sync + Send + 'static>;

/// The hook: a hang guard's panic, unless its thread is spared, is first
/// handed to `sample` with its label and message, apart from the panicking
/// thread; then every panic goes on to `before`.
fn hook(before: Hook, sample: fn(&str, &str)) -> Hook {
    Box::new(move |info| {
        let spared = SPARED.try_with(Cell::take).unwrap_or(false);
        if let Some(message) = info.payload_as_str()
            && message.contains(SAYS)
            && !spared
        {
            sample_apart(sample, label(), message);
        }
        before(info);
    })
}

/// Runs `sample` on a thread of its own and waits for it: a panic there ends
/// that thread, where one in the hook's own would abort the process.
fn sample_apart(sample: fn(&str, &str), label: String, message: &str) {
    let message = message.to_owned();
    let sampler = std::thread::Builder::new()
        .name("hang-sampler".to_owned())
        .spawn(move || sample(&label, &message));
    let said = match sampler.map(std::thread::JoinHandle::join) {
        Ok(Ok(())) => return,
        Ok(Err(_)) => "the sampler panicked, ignored".to_owned(),
        Err(e) => format!("no thread to sample on, ignored: {e}"),
    };
    let _ = writeln!(std::io::stderr(), "hang sampler: {said}");
}

/// Spares this thread's next hang guard: a test of the guard panics on
/// purpose, and there is nothing to sample.
pub(super) fn spare_this_thread() {
    let _ = SPARED.try_with(|spared| spared.set(true));
}

/// Whether to sample, on the OS `os` (as `std::env::consts::OS` names it)
/// with the environment `env` reads: only on macOS, and only on CI.
fn wanted(os: &str, env: &dyn Fn(&str) -> Option<OsString>) -> bool {
    os == "macos" && env("GITHUB_ACTIONS").is_some_and(|v| v == "true")
}

/// Samples this process's tree, then says on standard error what it did.
fn sample_hang(label: &str, message: &str) {
    let dir = std::env::var_os("RUNNER_TEMP")
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join("hang-samples");
    let said = match sample_tree(&dir, label, message) {
        Ok(n) => format!("{n} sample(s) of {label} in {}", dir.display()),
        Err(e) => format!("no samples of {label}, ignored: {e:#}"),
    };
    let _ = writeln!(std::io::stderr(), "hang sampler: {said}");
}

/// A name for this hang's files: the process, the thread, and a count.
fn label() -> String {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let thread: String = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(100)
        .collect();
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    format!("{}-{thread}-{n}", std::process::id())
}

/// Writes the message, a listing of the tree, and a sample of each of its
/// processes into `dir`: how many samples were taken.
fn sample_tree(dir: &Path, label: &str, message: &str) -> anyhow::Result<usize> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let file = |what: &str| dir.join(format!("{label}.{what}"));
    std::fs::write(file("message.txt"), message).context("writing the message")?;
    let (table, _) = process_table(&file("table.tmp"))?;
    let tree = descendants(&table, std::process::id());
    let pids: Vec<String> = tree.iter().map(u32::to_string).collect();
    let listing = File::create(file("ps.txt")).context("creating the listing")?;
    let mut ps = Command::new("/bin/ps");
    ps.args(["-o", "pid=,ppid=,pgid=,stat=,lstart=,command=", "-p"])
        .arg(pids.join(","))
        .stdout(listing);
    wait_all(vec![(0, ps.spawn().context("listing the tree")?)]);
    let sample = |sudo: bool, pid: u32| {
        let mut c = Command::new(if sudo {
            "/usr/bin/sudo"
        } else {
            "/usr/bin/sample"
        });
        if sudo {
            c.args(["-n", "/usr/bin/sample"]);
        }
        c.arg(pid.to_string())
            .args([SAMPLE_SECONDS, "-mayDie", "-file"])
            .arg(file(&format!("sample-{pid}.txt")));
        c
    };
    let mut failed = run_each(&tree, |pid| sample(false, pid));
    // A runner may let only root attach to a process: `sudo -n` asks for no
    // password, and fails at once where one is needed.
    if !failed.is_empty() {
        let first: Vec<u32> = failed.iter().map(|(pid, _)| *pid).collect();
        failed = run_each(&first, |pid| sample(true, pid));
    }
    if !failed.is_empty() {
        let lines: Vec<String> = failed
            .iter()
            .map(|(pid, why)| format!("{pid}: {why}"))
            .collect();
        let _ = std::fs::write(file("errors.txt"), lines.join("\n"));
    }
    Ok(tree.len().saturating_sub(failed.len()))
}

/// Starts `command(pid)` for each pid and waits for them all: the pids it
/// failed for, and why.
fn run_each(pids: &[u32], command: impl Fn(u32) -> Command) -> Vec<(u32, String)> {
    let mut failed = Vec::new();
    let mut running = Vec::new();
    for &pid in pids {
        let mut c = command(pid);
        c.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match c.spawn() {
            Ok(child) => running.push((pid, child)),
            Err(e) => failed.push((pid, format!("not started: {e}"))),
        }
    }
    for (pid, ended) in wait_all(running) {
        match ended {
            Some(status) if status.success() => {}
            Some(status) => failed.push((pid, status.to_string())),
            None => failed.push((
                pid,
                format!("still running after {SAMPLER_AT_MOST:?}, killed"),
            )),
        }
    }
    failed
}

/// Waits for every child, killing any still running after [`SAMPLER_AT_MOST`]:
/// how each ended, `None` for one that was killed.
fn wait_all(mut running: Vec<(u32, Child)>) -> Vec<(u32, Option<ExitStatus>)> {
    let now = Instant::now();
    let until = now.checked_add(SAMPLER_AT_MOST).unwrap_or(now);
    let mut ended = Vec::new();
    while !running.is_empty() {
        let mut still = Vec::new();
        for (pid, mut child) in running {
            match child.try_wait() {
                Ok(Some(status)) => ended.push((pid, Some(status))),
                Ok(None) if Instant::now() < until => still.push((pid, child)),
                Ok(None) | Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    ended.push((pid, None));
                }
            }
        }
        running = still;
        if !running.is_empty() {
            std::thread::sleep(SAMPLER_POLL);
        }
    }
    ended
}

/// Every process's pid and parent, read through `ps` into `spill`, which
/// is removed after, and the pid of that `ps`, which the table leaves out.
fn process_table(spill: &Path) -> anyhow::Result<(Vec<(u32, u32)>, u32)> {
    let out = File::create(spill).context("creating the process table")?;
    let mut ps = Command::new("/bin/ps");
    ps.args(["-axo", "pid=,ppid="]).stdout(out);
    let reader = ps.spawn().context("reading the process table")?;
    let read_by = reader.id();
    let ended = wait_all(vec![(0, reader)]);
    let text = std::fs::read_to_string(spill);
    let _ = std::fs::remove_file(spill);
    if !ended
        .iter()
        .all(|(_, status)| status.is_some_and(|s| s.success()))
    {
        anyhow::bail!("ps failed: {ended:?}");
    }
    let table = parse_table(&text.context("reading the process table")?)
        .into_iter()
        .filter(|&(pid, _)| pid != read_by)
        .collect();
    Ok((table, read_by))
}

/// `ps -o pid=,ppid=`'s lines as pairs; a line that isn't two numbers is
/// skipped.
fn parse_table(text: &str) -> Vec<(u32, u32)> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace().map(str::parse::<u32>);
            match (fields.next(), fields.next(), fields.next()) {
                (Some(Ok(child)), Some(Ok(parent)), None) => Some((child, parent)),
                _ => None,
            }
        })
        .collect()
}

/// `root` and every process under it in `table`, at most [`AT_MOST`],
/// nearest first. Only parenthood counts: an orphan that a test once started
/// is no longer under it, and nothing is found by name.
fn descendants(table: &[(u32, u32)], root: u32) -> Vec<u32> {
    let mut found = vec![root];
    let mut seen = BTreeSet::from([root]);
    let mut at = 0;
    while let Some(&parent) = found.get(at)
        && found.len() < AT_MOST
    {
        for &(pid, ppid) in table {
            if ppid == parent && found.len() < AT_MOST && seen.insert(pid) {
                found.push(pid);
            }
        }
        at += 1;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An environment that holds `name` set to `value`, and nothing else.
    fn only(name: &'static str, value: &'static str) -> impl Fn(&str) -> Option<OsString> {
        move |asked| (asked == name).then(|| OsString::from(value))
    }

    #[test]
    fn it_samples_only_on_a_macos_ci_runner() {
        assert!(wanted("macos", &only("GITHUB_ACTIONS", "true")));
        assert!(
            !wanted("linux", &only("GITHUB_ACTIONS", "true")),
            "not off macOS"
        );
        assert!(!wanted("macos", &|_| None), "not on a Mac that isn't CI");
        assert!(!wanted("macos", &only("GITHUB_ACTIONS", "false")));
        assert!(!wanted("macos", &only("GITHUB_ACTIONS", "")));
        assert!(
            !wanted("macos", &only("CI", "true")),
            "GitHub's own variable, not any CI's"
        );
    }

    /// The install itself, not only the rule it asks: on this machine, with
    /// this environment, the hook is installed only on a macOS CI runner.
    #[test]
    fn the_install_decides_by_this_machine_and_its_environment() {
        install_hang_sampler();
        let macos_ci = std::env::consts::OS == "macos"
            && std::env::var_os("GITHUB_ACTIONS").is_some_and(|v| v == "true");
        assert_eq!(
            INSTALLED.load(Ordering::Relaxed),
            macos_ci,
            "installed on {} with GITHUB_ACTIONS {:?}",
            std::env::consts::OS,
            std::env::var_os("GITHUB_ACTIONS")
        );
    }

    #[test]
    fn the_table_leaves_out_the_ps_that_read_it() {
        let spill =
            std::env::temp_dir().join(format!("spyc-hang-sampler-{}.tmp", std::process::id()));
        let (table, read_by) = process_table(&spill).expect("this machine's process table");
        assert!(
            table.iter().any(|&(pid, _)| pid == std::process::id()),
            "premise: the table holds this test's process"
        );
        assert!(
            !table.iter().any(|&(pid, _)| pid == read_by),
            "the ps that read the table ({read_by}) is in it"
        );
        assert!(!spill.exists(), "the spill is removed");
    }

    /// The test below, by its name, for the test after it to run in a
    /// process of its own; and what tells it it is that process.
    const PANICKING_SAMPLER: &str =
        "patience::sampler::tests::a_panicking_sampler_in_a_process_of_its_own";
    const CHILD: &str = "SPYC_HANG_SAMPLER_CHILD";

    #[test]
    #[ignore = "run by a_sampler_that_panics_leaves_the_test_its_own_failure, in a process of its own"]
    fn a_panicking_sampler_in_a_process_of_its_own() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        std::panic::set_hook(hook(std::panic::take_hook(), |_, _| {
            panic!("a sampler that panics")
        }));
        panic!("hang guard, not a verdict: a test that hung");
    }

    /// A sampler that panics can't take the test binary down: the test fails
    /// with its own message, as a test fails, and the run goes on to report it.
    #[test]
    fn a_sampler_that_panics_leaves_the_test_its_own_failure() {
        let run = Command::new(std::env::current_exe().expect("this test's binary"))
            .args([
                PANICKING_SAMPLER,
                "--exact",
                "--ignored",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .stdin(Stdio::null())
            .output()
            .expect("running the test in a process of its own");
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(
            run.status.code(),
            Some(101),
            "the run ended as a failed test's does, not aborted ({}): {said}",
            run.status
        );
        for part in [
            "hang sampler: the sampler panicked, ignored",
            "hang guard, not a verdict: a test that hung",
            "test result: FAILED. 0 passed; 1 failed",
        ] {
            assert!(said.contains(part), "no {part:?} in: {said}");
        }
    }

    #[test]
    fn only_the_test_process_and_what_is_under_it_are_sampled() {
        // 100 is the test; 101 and 102 its children, 103 a grandchild;
        // 200 an orphan jar (adopted by launchd, 1) and 300 a stranger.
        let table = [
            (1, 0),
            (100, 50),
            (101, 100),
            (102, 100),
            (103, 101),
            (200, 1),
            (300, 299),
        ];
        assert_eq!(descendants(&table, 100), [100, 101, 102, 103]);
        assert_eq!(descendants(&table, 103), [103], "a leaf is only itself");
        assert_eq!(
            descendants(&[], 7),
            [7],
            "an empty table still names the root"
        );
    }

    #[test]
    fn a_tree_is_cut_at_the_most_it_samples() {
        let table: Vec<(u32, u32)> = (1..=200).map(|pid| (pid + 1000, 1000)).collect();
        assert_eq!(descendants(&table, 1000).len(), AT_MOST);
    }

    #[test]
    fn a_cycle_in_the_table_ends() {
        let table = [(2, 1), (1, 2)];
        assert_eq!(descendants(&table, 1), [1, 2]);
    }

    #[test]
    fn the_table_skips_what_isnt_a_pid_and_its_parent() {
        let text = "  100    50\n 101 100\nPID PPID\n\n 7\n 8 9 10\n";
        assert_eq!(parse_table(text), [(100, 50), (101, 100)]);
    }
}
