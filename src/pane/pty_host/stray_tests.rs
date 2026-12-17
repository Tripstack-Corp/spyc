//! A PTY spyc opens is close-on-exec from its open (#1844). A process another
//! thread starts while spyc opens one never inherits it, so nothing but the
//! program holds the program's terminal open.

use crate::fork_lock::Fork;

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};

use super::{PtySpec, spawn_native};

/// Names the case for the test run in a process of its own.
const ALONE: &str = "PTY_TEST_STRAYS";
/// The strays to start while PTYs open beside them.
const STRAYS: usize = 2000;
/// Threads opening PTYs.
const OPENERS: usize = 4;
/// The descriptors each `held` line in `report` names.
fn held(report: &std::path::Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(report)
        .expect("read a report")
        .lines()
        .map(|l| l.split_whitespace().skip(1).map(str::to_string).collect())
        .collect()
}

pub(super) fn spec() -> PtySpec<'static> {
    PtySpec {
        command: "echo x",
        rows: 24,
        cols: 80,
        cwd: std::path::Path::new("/tmp"),
        env: &[],
        project_env: &[],
        shell: None,
        term: "dumb",
        nudge_winch: false,
        debug_dump: false,
        exec_replace: false,
        capture_launch_env: false,
        jar: None,
        record: None,
        record_process: None,
        earlier: crate::pane::earlier::Earlier::None,
        forget: crate::pane::earlier::Forget::default(),
        keep_unfinished: false,
    }
}

/// One PTY start of `echo`, read to its end and reaped.
fn start_once() {
    let argv = ["echo".to_string(), "x".to_string()];
    let (master, mut reader, input, mut child) =
        spawn_native(&spec(), &argv, &[]).expect("start echo on a PTY");
    child.wait().expect("reap echo");
    let mut buf = [0u8; 256];
    while matches!(reader.read(&mut buf), Ok(n) if n > 0) {}
    drop((input, master));
}

/// Says the strays are done when dropped, however the thread starting them
/// ended, so no opener waits for strays that never come.
struct Done(Arc<AtomicBool>);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Run one stray (`test_programs::names_the_terminals_it_inherited`), told
/// to say `held` to `report`. Its standard streams aren't terminals: input
/// is `/dev/null`, output a file.
fn run_stray(report: &std::fs::File) {
    let stray = crate::test_programs::names_the_terminals_it_inherited();
    let status = Command::new("/bin/sh")
        .args(["-c", &stray])
        .stdin(Stdio::null())
        .stdout(report.try_clone().expect("a copy of the report"))
        .stderr(Stdio::null())
        .fork_status()
        .expect("run a stray");
    assert!(status.success(), "a stray failed: {status}");
}

/// Start [`STRAYS`] strays one after another: how many PTY starts had
/// ended, by `ended`, as the last one began.
fn start_strays(report: &std::fs::File, started: &AtomicUsize, ended: &AtomicUsize) -> usize {
    let mut ended_by_last = 0;
    for n in 0..STRAYS {
        if n + 1 == STRAYS {
            ended_by_last = ended.load(Ordering::Acquire);
        }
        run_stray(report);
        started.fetch_add(1, Ordering::AcqRel);
    }
    ended_by_last
}

/// Run by [`no_process_another_thread_starts_holds_a_pty_spyc_opens`] in a
/// process of its own, so its strays can hold nothing of another test's.
#[test]
#[ignore = "run in a process of its own: its strays would inherit other tests' pipes and PTYs"]
fn ptys_open_beside_a_thread_starting_strays() {
    if std::env::var_os(ALONE).is_none() {
        return;
    }
    let dir = tempfile::tempdir().expect("a directory for the report");
    let alone = dir.path().join("alone");
    run_stray(&std::fs::File::create(&alone).expect("the lone stray's report"));
    // Terminals this process inherited when another test's PTY opened as it
    // started: every stray holds them, so they say nothing of this case.
    let inherited: Vec<String> = held(&alone).concat();
    let path = dir.path().join("held");
    let report = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&path)
        .expect("the strays' report");
    let started = Arc::new(AtomicUsize::new(0));
    let ended = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicBool::new(false));
    // The first stray waits for every opener to be opening.
    let go = Arc::new(Barrier::new(OPENERS + 1));
    let strays = {
        let (started, ended, go) = (Arc::clone(&started), Arc::clone(&ended), Arc::clone(&go));
        let done = Done(Arc::clone(&done));
        std::thread::spawn(move || {
            let _done = done;
            go.wait();
            start_strays(&report, &started, &ended)
        })
    };
    let mut openers = Vec::with_capacity(OPENERS);
    for _ in 0..OPENERS {
        let (done, ended, go) = (Arc::clone(&done), Arc::clone(&ended), Arc::clone(&go));
        openers.push(std::thread::spawn(move || {
            go.wait();
            let mut starts = 0;
            while !done.load(Ordering::Acquire) {
                start_once();
                ended.fetch_add(1, Ordering::AcqRel);
                starts += 1;
            }
            starts
        }));
    }
    let each: Vec<usize> = openers
        .into_iter()
        .map(|t| t.join().expect("an opener"))
        .collect();
    let ended_by_last = strays.join().expect("the strays' thread");
    let starts: usize = each.iter().sum();
    let held = held(&path)
        .iter()
        .filter(|fds| fds.iter().any(|fd| !inherited.contains(fd)))
        .count();
    let started = started.load(Ordering::Acquire);
    println!(
        "{held} of {started} strays held a terminal; {starts} PTY starts beside them; \
         inherited {inherited:?}"
    );
    assert_eq!(started, STRAYS, "premise: every stray ran");
    assert!(
        each.iter().all(|n| *n > 0),
        "premise: every opener opened a PTY: {each:?}"
    );
    assert!(
        starts > ended_by_last,
        "premise: PTYs were still opening as the last stray started"
    );
    assert_eq!(
        held, 0,
        "a process another thread started inherited a PTY spyc opened"
    );
}

/// #1844: no process another thread starts inherits a PTY spyc opens. Before
/// the fix the PTY was marked close-on-exec only after it was opened, and a
/// process started in between held it, so spyc saw the program's output end
/// only when that process ended.
#[test]
fn no_process_another_thread_starts_holds_a_pty_spyc_opens() {
    let out = Command::new(std::env::current_exe().expect("the test binary"))
        .args([
            "--exact",
            "pane::pty_host::stray_tests::ptys_open_beside_a_thread_starting_strays",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(ALONE, "1")
        .fork_output()
        .expect("run the case in a process of its own");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains("1 passed"), "{said}");
}
