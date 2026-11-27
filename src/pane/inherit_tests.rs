//! A child that another thread starts while spyc opens a pane's PTY doesn't
//! inherit the PTY (#1334). A descriptor made without close-on-exec, and
//! marked a moment later, goes to any child started in that moment, and a
//! child holding the PTY's slave keeps the pane from ever seeing its program
//! end. The test does by construction what that race does: at every
//! allocation a PTY start makes, it starts a child, which reports the
//! terminals it was given. An allocator is the one place to stop code that
//! isn't spyc's, such as portable-pty's `openpty`, between its steps.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

thread_local! {
    /// This thread starts a child at each allocation.
    static ARMED: Cell<bool> = const { Cell::new(false) };
    /// This thread is starting one, so its own allocations go straight
    /// through.
    static PROBING: Cell<bool> = const { Cell::new(false) };
}

/// Where the children started at allocations write the terminals they got.
static REPORT: OnceLock<PathBuf> = OnceLock::new();

/// Set in the copy of the test binary that runs the start.
const CHILD: &str = "SPYC_TEST_PTY_INHERIT";

/// The system's allocator, which starts a child first on an armed thread.
struct Probing;

// SAFETY: every block comes from `System`, with the caller's layout, and
// goes back to it; the child started first allocates through this allocator
// only with `PROBING` set, so it never recurses into a probe, and it never
// touches the block being made.
unsafe impl GlobalAlloc for Probing {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        probe();
        // SAFETY: the caller's contract for `alloc`, passed on unchanged.
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        probe();
        // SAFETY: the caller's contract for `alloc_zeroed`, passed on.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        probe();
        // SAFETY: `ptr` came from `System` with `layout` (every block
        // here does), per the caller's contract for `realloc`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from `System` with `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Probing = Probing;

/// On an armed thread, start a child that writes to [`REPORT`] the name of
/// each terminal it was given past its standard streams, and wait for it.
fn probe() {
    if !ARMED.get() || PROBING.get() {
        return;
    }
    PROBING.set(true);
    if let Some(report) = REPORT.get() {
        let _ = report_terminals(report);
    }
    PROBING.set(false);
}

/// Start a child that appends to `report` a line `probe`, then the terminal
/// behind each of its descriptors from 3 up, and wait for it.
fn report_terminals(report: &Path) -> std::io::Result<std::process::ExitStatus> {
    std::process::Command::new("/bin/sh")
        .args([
            "-c",
            "{ echo probe; f=3; while [ $f -le 255 ]; do if [ -t $f ]; then tty <&$f; fi; f=$((f+1)); done; } >> \"$1\"",
            "probe",
        ])
        .arg(report)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
}

/// Run in a process of its own by
/// [`a_child_started_while_a_pty_opens_gets_none_of_it`]: start a PTY with a
/// child started at each of its allocations, and print the terminals they
/// got that a child started before it didn't.
#[test]
#[ignore = "run in a process of its own: it starts a child at each allocation"]
fn children_started_at_each_allocation_of_a_pty_start() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let before = dir.path().join("before");
    let during = dir.path().join("during");
    report_terminals(&before).unwrap();
    REPORT.set(during.clone()).unwrap();
    ARMED.set(true);
    let started = super::pty_host::PtyHost::spawn(super::pty_host::PtySpec {
        command: "exec cat",
        rows: 24,
        cols: 80,
        cwd: Path::new("/"),
        env: &[],
        project_env: &[],
        term: "dumb",
        nudge_winch: false,
        debug_dump: false,
        exec_replace: false,
        capture_launch_env: false,
        jar: None,
        record: None,
        record_process: None,
    });
    ARMED.set(false);
    let mut host = started.expect("a PTY start");
    host.shutdown(std::time::Duration::from_millis(500));
    let before = std::fs::read_to_string(&before).unwrap_or_default();
    let during = std::fs::read_to_string(&during).unwrap_or_default();
    let probes = during.lines().filter(|l| *l == "probe").count();
    let got: Vec<&str> = during
        .lines()
        .filter(|tty| !before.lines().any(|b| b == *tty))
        .collect();
    assert!(
        probes > 0,
        "premise: the PTY start allocates, and each allocation started a child"
    );
    println!("inherited: {got:?} ({probes} children started)");
}

/// #1334: a child started at any moment of a pane's PTY start, by another
/// thread in spyc, gets no descriptor of that PTY.
#[test]
fn a_child_started_while_a_pty_opens_gets_none_of_it() {
    let out = std::process::Command::new(std::env::current_exe().expect("the test binary"))
        .args([
            "--exact",
            "pane::inherit_tests::children_started_at_each_allocation_of_a_pty_start",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .output()
        .expect("run the copy of the test binary");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains("1 passed"), "{said}");
    assert!(
        said.contains("inherited: []"),
        "a child started during the PTY start got its terminal: {said}"
    );
}

/// #1334, at the start's own pipe: no production code gives a `Command` a
/// `pre_exec`. One makes std fork, and on macOS std then makes a pipe for the
/// exec's status with `pipe`, marking it close-on-exec a moment later, and
/// waits for its end: a child another thread of spyc starts in that moment
/// keeps the pipe, and the start waits as long as that child lives.
/// Without one, std starts the program with `posix_spawn`, which makes no
/// such pipe. No allocation falls between `pipe` and the mark, so the probe
/// above can't reach that moment; this reads the code instead. Found by
/// `rg -n 'pre_exec' src crates`, production halves only. Fails closed: the
/// scan must read the code.
#[test]
#[ignore = "red until #1334 (fix/pty-status-pipe-1334)"]
fn no_start_makes_a_status_pipe_another_spawn_can_hold() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut dirs = vec![root.join("src"), root.join("crates")];
    let (mut scanned, mut found) = (0, Vec::new());
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if !matches!(name.as_str(), "tests" | "harness_tests" | "target" | "fuzz") {
                    dirs.push(path);
                }
                continue;
            }
            if path.extension().is_none_or(|x| x != "rs")
                || name.ends_with("tests.rs")
                || name == "test_support.rs"
            {
                continue;
            }
            scanned += 1;
            let src =
                crate::guard_support::production_half(&std::fs::read_to_string(&path).unwrap());
            if src
                .lines()
                .any(|l| !l.trim_start().starts_with("//") && l.contains("pre_exec"))
            {
                found.push(path.strip_prefix(root).unwrap().display().to_string());
            }
        }
    }
    assert!(
        scanned > 100,
        "premise: the scan reads the code ({scanned} files)"
    );
    assert!(
        found.is_empty(),
        "a start that forks, with a status pipe another spawn can hold: {found:?}"
    );
}
