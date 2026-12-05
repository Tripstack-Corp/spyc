//! No production code makes a `Pid` of a pid the kernel may answer as 0.
//! rustix's `getsid`, `getpgid` and `tcgetsid`, and its `socket_peercred`,
//! build a `Pid` without checking for 0, which no `Pid` holds: a debug
//! build panics (the jar did, on a CI runner's kernel thread, #1517) and a
//! release build's behaviour is undefined. Linux answers 0 for a kernel
//! thread, and for a session or a peer outside the caller's pid namespace.
//! `spyc_jar::process::session_of`, `session_of_terminal` and nix's
//! `PeerCredentials` read them as plain numbers; a call through nix
//! (`nix::unistd::`, `nix::sys::termios::`) is allowed.
//!
//! Scans the production half of every `.rs` file under `src/` and
//! `crates/spyc-jar/src/`, and fails if it scanned neither crate's
//! `session_of`.

use std::path::{Path, PathBuf};

/// The calls that make an unchecked `Pid`, each ending in its `(`.
const UNCHECKED: &[&str] = &[
    "getsid(",
    "getpgid(",
    "tcgetsid(",
    "socket_peercred(",
    "from_raw_unchecked(",
];

/// The paths a call may come by: nix's, whose `Pid` is a plain number.
const CHECKED_PATHS: &[&str] = &["nix::unistd::", "nix::sys::termios::"];

/// The unchecked calls on `line`.
fn offenders(line: &str) -> Vec<&'static str> {
    UNCHECKED
        .iter()
        .filter(|call| {
            line.match_indices(**call).any(|(at, _)| {
                let before = &line[..at];
                // `tcgetsid(` holds `getsid(`: the longer name is its own entry.
                let part_of_longer = before
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_');
                !part_of_longer && !CHECKED_PATHS.iter().any(|p| before.ends_with(p))
            })
        })
        .copied()
        .collect()
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read a source directory") {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// A file only tests compile: `tests.rs`, `*_tests.rs`, `test_support.rs`,
/// or one under a `tests` or `*_tests` directory.
fn test_only(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let in_tests_dir = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == "tests" || n.ends_with("_tests"));
    name == "tests.rs" || name == "test_support.rs" || name.ends_with("_tests.rs") || in_tests_dir
}

#[test]
fn production_code_makes_no_unchecked_pid() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    rust_files(&root.join("crates/spyc-jar/src"), &mut files);
    let mut found = Vec::new();
    let mut saw_session_of = false;
    // This file names the calls it looks for.
    let this = root.join("src/pid_guard.rs");
    for path in files.iter().filter(|p| !test_only(p) && **p != this) {
        let src = std::fs::read_to_string(path).expect("read a .rs file");
        let production = crate::guard_support::production_half(&src);
        saw_session_of |= production.contains("pub fn session_of(");
        for (n, line) in production.lines().enumerate() {
            for call in offenders(line) {
                found.push(format!("{}:{}: {call}", path.display(), n + 1));
            }
        }
    }
    assert!(
        saw_session_of,
        "the scan never read spyc_jar::process::session_of, so it read nothing it should"
    );
    assert!(
        found.is_empty(),
        "an unchecked Pid in production (use spyc_jar::process::session_of, \
         /proc/PID/stat, or nix): {found:#?}"
    );
}

/// What [`offenders`] finds on a line with none.
const NONE: [&str; 0] = [];

#[test]
fn the_scan_tells_a_checked_call_from_an_unchecked_one() {
    assert_eq!(offenders("rustix::process::getsid(Some(p))"), ["getsid("]);
    assert_eq!(offenders("let g = getpgid(Some(pid))?;"), ["getpgid("]);
    assert_eq!(offenders("rustix::termios::tcgetsid(&tty)"), ["tcgetsid("]);
    assert_eq!(
        offenders("rustix::net::sockopt::socket_peercred(stream)?.uid"),
        ["socket_peercred("]
    );
    assert_eq!(
        offenders("Pid::from_raw_unchecked(n)"),
        ["from_raw_unchecked("]
    );
    assert_eq!(offenders("nix::unistd::getsid(Some(p))"), NONE);
    assert_eq!(offenders("// `getsid` answers 0 for a kernel thread"), NONE);
    assert_eq!(offenders("Pid::from_raw(n)"), NONE);
}
