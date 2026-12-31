//! What a program spyc starts on a PTY of its own inherits: no descriptor
//! above 2, however spyc held it, and the signals spyc's start resets back at
//! their defaults, however spyc had them. Each case runs in a process of its
//! own, so it changes nothing another test's processes see.

use crate::fork_lock::Fork;

use std::io::Read;
use std::os::fd::AsRawFd;
use std::process::Command;

use rustix::io::FdFlags;

use super::spawn_native;
use super::stray_tests::spec;

/// Names the case for the test run in a process of its own.
const ALONE: &str = "PTY_TEST_INHERIT";

/// Run `case` in a process of its own, started by bash after `prelude`: bash
/// because some shells' `trap '' CHLD` leaves `SIGCHLD` as it was.
fn run_alone(case: &str, prelude: &str) {
    let out = Command::new("bash")
        .arg("-c")
        .arg(format!("{prelude}; exec \"$0\" \"$@\""))
        .arg(std::env::current_exe().expect("the test binary"))
        .args([
            "--exact",
            case,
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

/// What `argv`, started through `spawn_native`, writes to its terminal.
fn output_on_a_pty(argv: &[String]) -> String {
    let (master, mut reader, input, mut child) =
        spawn_native(&spec(), argv, &[]).expect("start a program on a PTY");
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    while let Ok(n @ 1..) = reader.read(&mut buf) {
        out.extend_from_slice(&buf[..n]);
    }
    child.wait().expect("reap the program");
    drop((input, master));
    String::from_utf8_lossy(&out).into_owned()
}

/// Run by [`a_program_on_a_pty_holds_no_descriptor_spyc_held`] in a process
/// of its own: the descriptors it leaves inheritable would reach every
/// process another test starts.
#[test]
#[ignore = "run in a process of its own: it leaves descriptors inheritable"]
fn descriptors_spyc_left_inheritable() {
    if std::env::var_os(ALONE).is_none() {
        return;
    }
    let null = std::fs::File::open("/dev/null").expect("open /dev/null");
    // `dup` never sets close-on-exec: the lowest free descriptor.
    let low = rustix::io::dup(&null).expect("a low inheritable descriptor");
    let limit = rustix::process::getrlimit(rustix::process::Resource::Nofile)
        .current
        .unwrap_or(u64::MAX);
    let at = i32::try_from(limit.min(901) - 1).expect("a descriptor number");
    let high = rustix::io::fcntl_dupfd_cloexec(&null, at).expect("a high descriptor");
    rustix::io::fcntl_setfd(&high, FdFlags::empty()).expect("make it inheritable");
    let fds = [low.as_raw_fd(), high.as_raw_fd()];
    let check = crate::test_programs::says_which_it_holds(fds);
    let plain = Command::new("/bin/sh")
        .args(["-c", &check])
        .fork_output()
        .expect("run the check without a PTY");
    let plain = String::from_utf8_lossy(&plain.stdout);
    for fd in fds {
        assert!(
            plain.contains(&format!("held {fd}")),
            "premise: a process std starts holds descriptor {fd}: {plain}"
        );
    }
    let argv = ["/bin/sh".to_string(), "-c".to_string(), check];
    let seen = output_on_a_pty(&argv);
    println!("descriptors {fds:?}: {seen:?}");
    assert!(seen.contains("checked"), "premise: the check ran: {seen:?}");
    assert!(
        !seen.contains("held"),
        "a program on a PTY holds a descriptor spyc left inheritable: {seen:?}"
    );
    drop((low, high));
}

/// A program spyc starts on a PTY holds no descriptor above 2 that spyc held,
/// close-on-exec or not (#1844): one it held would keep a pipe or another PTY
/// open for as long as it runs.
#[test]
fn a_program_on_a_pty_holds_no_descriptor_spyc_held() {
    run_alone(
        "pane::pty_host::inherit_tests::descriptors_spyc_left_inheritable",
        ":",
    );
}

/// Run by [`marking_each_descriptor_reaches_low_and_high_ones`] in a process
/// of its own: it marks every descriptor the process holds.
#[test]
#[ignore = "run in a process of its own: it marks every descriptor"]
fn each_descriptor_marked() {
    if std::env::var_os(ALONE).is_none() {
        return;
    }
    let null = std::fs::File::open("/dev/null").expect("open /dev/null");
    let low = rustix::io::dup(&null).expect("a low inheritable descriptor");
    let max = super::native::open_max();
    let high = rustix::io::fcntl_dupfd_cloexec(&null, max.min(901) - 1).expect("a high descriptor");
    rustix::io::fcntl_setfd(&high, FdFlags::empty()).expect("make it inheritable");
    super::native::mark_each_close_on_exec(max);
    for (which, fd) in [("low", &low), ("high", &high)] {
        let flags = rustix::io::fcntl_getfd(fd).expect("it is still open");
        assert!(flags.contains(FdFlags::CLOEXEC), "the {which} one is kept");
    }
}

/// Where `close_range` can't mark the descriptors, on macOS and on Linux
/// before 5.11, marking each one leaves none for the program and closes none
/// (#1889).
#[test]
fn marking_each_descriptor_reaches_low_and_high_ones() {
    run_alone("pane::pty_host::inherit_tests::each_descriptor_marked", ":");
}

/// The signals spyc's PTY start puts back at their defaults.
#[cfg(target_os = "linux")]
const RESET: [i32; 6] = [
    libc::SIGCHLD,
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGALRM,
];

/// The ignored signals `/proc/<pid>/status` lists for `pid`, as a mask.
#[cfg(target_os = "linux")]
fn ignored(pid: &str) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).expect("read the status");
    let line = status
        .lines()
        .find_map(|l| l.strip_prefix("SigIgn:"))
        .expect("a SigIgn line");
    u64::from_str_radix(line.trim(), 16).expect("a SigIgn mask")
}

/// [`RESET`] as a `SigIgn` mask.
#[cfg(target_os = "linux")]
fn reset_mask() -> u64 {
    RESET.iter().map(|s| 1u64 << (s - 1)).fold(0, |m, b| m | b)
}

/// Run by [`a_program_on_a_pty_starts_with_six_signals_at_their_defaults`]
/// in a process started with the six ignored.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "run in a process of its own, started with six signals ignored"]
fn signals_spyc_ignored() {
    if std::env::var_os(ALONE).is_none() {
        return;
    }
    let mask = reset_mask();
    assert_eq!(
        ignored("self") & mask,
        mask,
        "premise: this process started with the six ignored"
    );
    let argv = ["cat".to_string()];
    let (master, _reader, input, child) =
        spawn_native(&spec(), &argv, &[]).expect("start cat on a PTY");
    // The start returns once `cat`'s `exec` has succeeded, after the six
    // signals were reset.
    let pid = child.process_id().expect("cat's pid").to_string();
    let seen = ignored(&pid);
    // `SIGCHLD` is ignored here: the kernel reaps `cat` once it ends.
    drop((input, master, child));
    println!("cat ignores {seen:#x}");
    assert_eq!(
        seen & mask,
        0,
        "a program on a PTY started with signals spyc ignored still ignored"
    );
}

/// A program spyc starts on a PTY has `SIGCHLD`, `SIGHUP`, `SIGINT`,
/// `SIGQUIT`, `SIGTERM` and `SIGALRM` at their defaults, even when spyc
/// ignores them (#1844).
#[cfg(target_os = "linux")]
#[test]
fn a_program_on_a_pty_starts_with_six_signals_at_their_defaults() {
    run_alone(
        "pane::pty_host::inherit_tests::signals_spyc_ignored",
        "trap '' CHLD HUP INT QUIT TERM ALRM",
    );
}

/// What spyc may be started with that isn't its tabs' programs': a service
/// manager's word to the service it started, the size of the terminal spyc is
/// in, and Claude Code's mark on what it starts.
const NOT_THEIRS: [&str; 8] = [
    "NOTIFY_SOCKET",
    "LISTEN_FDS",
    "LISTEN_PID",
    "LISTEN_FDNAMES",
    "INVOCATION_ID",
    "COLUMNS",
    "LINES",
    "CLAUDECODE",
];

/// Run by [`a_program_on_a_pty_sees_no_service_manager_variable`] in a
/// process started with [`NOT_THEIRS`] and `A_USERS_OWN` set.
#[test]
#[ignore = "run in a process of its own, started with a service manager's variables"]
fn variables_spyc_was_started_with() {
    if std::env::var_os(ALONE).is_none() {
        return;
    }
    for name in NOT_THEIRS {
        assert!(std::env::var_os(name).is_some(), "premise: {name} is set");
    }
    let on_a_pty = output_on_a_pty(&["env".to_string()]);
    let said = tempfile::NamedTempFile::new().expect("a file for a jar's output");
    let jar = spyc_jar::spawn::Spawn::new("env").stdout(said.reopen().expect("open it"));
    let mut jar = crate::fork_lock::spawn_as_a_jar(jar).expect("start env as a jar is");
    jar.wait().expect("reap it");
    let as_a_jar = std::fs::read_to_string(said.path()).expect("its output");
    for (how, seen) in [("on a PTY", on_a_pty), ("as a jar", as_a_jar)] {
        assert!(seen.contains("A_USERS_OWN=1"), "premise, {how}: {seen}");
        for name in NOT_THEIRS {
            let set = format!("{name}=");
            assert!(
                !seen.lines().any(|l| l.starts_with(&set)),
                "a program started {how} sees {name}"
            );
        }
    }
}

/// #1850: a program spyc starts, on a PTY of its own or as a jar, sees no
/// variable a service manager set for spyc, nor the size of spyc's own
/// terminal (#1849), nor that Claude Code started spyc (#1815).
#[test]
fn a_program_on_a_pty_sees_no_service_manager_variable() {
    let set = NOT_THEIRS.map(|name| format!("{name}=1")).join(" ");
    run_alone(
        "pane::pty_host::inherit_tests::variables_spyc_was_started_with",
        &format!("export A_USERS_OWN=1 {set}"),
    );
}
