//! Programs start on PTYs from several threads at once in a spyc whose
//! environment has no `SHELL` (#1325), as from a service manager, `env -i` or
//! a container. A start then gives its program the shell the password database
//! has for the user. `getpwuid` answers in a buffer every caller shares, and
//! on musl, the release build's libc, two callers at once free and read it
//! together, so spyc crashed.

use std::process::{Command, Output};
use std::sync::Barrier;

use super::spawn_native;
use super::stray_tests::spec;
use crate::fork_lock::{Fork, pty_command, spawn_on};
use crate::guard_support::{code_only, production_half, repo_files};
use crate::test_jars::{LIFELINE, lifeline};

/// Set in the copy of the test binary that runs a case without `SHELL`.
const ALONE: &str = "PTY_TEST_WITHOUT_SHELL";
/// Threads starting programs together, and how many each starts. Few on
/// macOS, where no count shows the crash and 1,600 run the system out of
/// terminals, every other program's among them (#2570).
const THREADS: usize = if cfg!(target_os = "macos") { 4 } else { 16 };
const STARTS: usize = if cfg!(target_os = "macos") { 2 } else { 100 };

/// Run `case`, an ignored test of this module, in a copy of the test binary
/// with no `SHELL`, so no other test's environment changes.
fn without_shell(case: &str) -> (Output, String) {
    with_shell(case, None)
}

/// [`without_shell`], with `SHELL` set to `shell` where there is one.
fn with_shell(case: &str, shell: Option<&str>) -> (Output, String) {
    let out = Command::new(std::env::current_exe().expect("the test binary"))
        .args([
            "--exact",
            &format!("pane::pty_host::shell_tests::{case}"),
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env_remove("SHELL")
        .envs(shell.map(|shell| ("SHELL", shell)))
        .env(ALONE, "1")
        .fork_output()
        .expect("run the case in a process of its own");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out, said)
}

/// Whether this process is [`without_shell`]'s copy.
fn alone() -> bool {
    if std::env::var_os(ALONE).is_none() {
        return false;
    }
    assert!(
        std::env::var_os("SHELL").is_none(),
        "premise: the case runs without SHELL"
    );
    true
}

/// Run by [`programs_started_together_without_shell_all_start`].
#[test]
#[ignore = "run in a process of its own, without SHELL"]
fn starts_together() {
    if !alone() {
        return;
    }
    let together = Barrier::new(THREADS);
    std::thread::scope(|s| {
        for _ in 0..THREADS {
            s.spawn(|| {
                together.wait();
                for _ in 0..STARTS {
                    let (master, _reader, input, mut child) =
                        spawn_native(&spec(), &["true".to_string()], &[])
                            .expect("start true on a PTY");
                    assert!(child.wait().expect("reap true").success());
                    drop((input, master));
                }
            });
        }
    });
}

/// #1325: programs started from several threads at once, with no `SHELL` in
/// spyc's environment, all start, and spyc lives. On musl it crashed; glibc
/// and macOS answer each thread in a buffer of its own, so there this passes
/// either way, and
/// [`no_code_of_spycs_looks_the_user_up_in_a_shared_buffer`] holds the fix.
#[test]
fn programs_started_together_without_shell_all_start() {
    let (out, said) = without_shell("starts_together");
    assert!(
        out.status.success() && said.contains("1 passed"),
        "{THREADS} threads starting {STARTS} programs each without SHELL: {}\n{said}",
        out.status
    );
}

/// Run by [`the_tests_own_commands_look_the_user_up_one_at_a_time`].
#[test]
#[ignore = "run in a process of its own, without SHELL"]
fn commands_together() {
    if !alone() {
        return;
    }
    let together = Barrier::new(THREADS);
    std::thread::scope(|s| {
        for _ in 0..THREADS {
            s.spawn(|| {
                together.wait();
                for _ in 0..STARTS {
                    let pair = portable_pty::native_pty_system()
                        .openpty(portable_pty::PtySize::default())
                        .expect("open a PTY");
                    let mut cmd = pty_command("/bin/sh");
                    cmd.args(["-c", ":"]);
                    // With no SHELL of its own, its start looks one up too.
                    cmd.env_clear();
                    cmd.env(LIFELINE, lifeline());
                    let mut child = spawn_on(&*pair.slave, cmd).expect("start sh");
                    assert!(child.wait().expect("reap sh").success());
                }
            });
        }
    });
}

/// A test's own portable-pty commands, made and started from several threads
/// at once with no `SHELL`, don't crash the test binary: `pty_command` and
/// `spawn_on` let one at a time look the user up.
#[test]
fn the_tests_own_commands_look_the_user_up_one_at_a_time() {
    let (out, said) = without_shell("commands_together");
    assert!(
        out.status.success() && said.contains("1 passed"),
        "{THREADS} threads making {STARTS} commands each without SHELL: {}\n{said}",
        out.status
    );
}

/// Run by [`a_program_started_without_shell_gets_the_password_databases`] and
/// [`a_program_started_with_shell_set_keeps_it`].
#[test]
#[ignore = "run in a process of its own, for the SHELL it is given"]
fn says_the_shell_it_got() {
    use std::io::Read;
    if std::env::var_os(ALONE).is_none() {
        return;
    }
    let argv = ["/bin/sh", "-c", "echo \"got=$SHELL=\""].map(str::to_string);
    let (master, mut reader, input, mut child) =
        spawn_native(&spec(), &argv, &[]).expect("start sh on a PTY");
    let mut said = String::new();
    reader.read_to_string(&mut said).expect("read what sh says");
    child.wait().expect("reap sh");
    drop((input, master));
    print!("{said}");
}

/// A program started without `SHELL` gets the shell `/etc/passwd` has for
/// this user, or `/bin/sh` when that one can't run. macOS keeps users in
/// Directory Services, so there the expected shell isn't in the file.
#[cfg(target_os = "linux")]
#[test]
fn a_program_started_without_shell_gets_the_password_databases() {
    let uid = rustix::process::getuid().as_raw().to_string();
    let passwd = std::fs::read_to_string("/etc/passwd").expect("read /etc/passwd");
    let listed = passwd
        .lines()
        .map(|l| l.split(':').collect::<Vec<_>>())
        .find(|f| f.get(2) == Some(&uid.as_str()))
        .and_then(|f| f.get(6).copied())
        .filter(|shell| rustix::fs::access(*shell, rustix::fs::Access::EXEC_OK).is_ok())
        .unwrap_or("/bin/sh");
    let (_, said) = without_shell("says_the_shell_it_got");
    assert!(said.contains(&format!("got={listed}=")), "{listed}: {said}");
}

/// A `SHELL` spyc has is its programs' too, one that can't run included.
#[test]
fn a_program_started_with_shell_set_keeps_it() {
    let (_, said) = with_shell("says_the_shell_it_got", Some("/a/shell/of/mine"));
    assert!(said.contains("got=/a/shell/of/mine="), "{said}");
}

/// #1325's sites, all of them: no code of spyc's calls a user or group lookup
/// that answers in a buffer every caller shares, nor builds portable-pty's
/// `CommandBuilder`, which calls `getpwuid` for a missing `SHELL` or `HOME`.
/// `uzers` and std look users up with the `_r` calls, each in a buffer of its
/// own. Read in each file's production half, as code. Fails closed: the scan
/// must read the code, and see the names in a file that has them.
#[test]
fn no_code_of_spycs_looks_the_user_up_in_a_shared_buffer() {
    const SHARED: [&str; 8] = [
        "CommandBuilder",
        "getpwuid(",
        "getpwnam(",
        "getpwent(",
        "getgrgid(",
        "getgrnam(",
        "getgrent(",
        "all_users(",
    ];
    let named = |src: &str| -> Vec<&str> {
        let code = code_only(&production_half(src));
        SHARED.into_iter().filter(|n| code.contains(n)).collect()
    };
    assert_eq!(
        named("fn f() { libc::getpwuid(0); }\n// getpwnam(\n"),
        ["getpwuid("],
        "premise: a call is seen and a comment isn't"
    );
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let (mut read, mut found) = (0, Vec::new());
    for path in repo_files(root, &["rs"]) {
        let ours =
            path.starts_with("src/") || (path.starts_with("crates/") && path.contains("/src/"));
        if !ours || crate::size_guard::is_test_module(&path) || path == "src/fork_lock.rs" {
            continue;
        }
        read += 1;
        let src = std::fs::read_to_string(root.join(&path)).expect("read a source file");
        let names = named(&src);
        if !names.is_empty() {
            found.push(format!("{path}: {names:?}"));
        }
    }
    assert!(
        read > 300,
        "premise: the scan reads the code ({read} files)"
    );
    assert!(
        found.is_empty(),
        "a user lookup every thread shares the answer of: {found:?}"
    );
}
