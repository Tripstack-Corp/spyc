//! Several threads start a PTY at once in a spyc whose environment has no
//! `SHELL` (#1325): from a service manager, `env -i` or a container. A
//! start that looks the shell up in the password database with `getpwuid`,
//! from several threads at once, crashes on musl, whose `getpwuid` shares one
//! buffer between its callers; glibc's returns one shared record too. The
//! starts run in a copy of the test binary without `SHELL`, so no other
//! test's environment changes.

/// Built for Linux, musl and glibc alike: CI runs glibc, the release musl.
#[cfg(target_os = "linux")]
mod linux {
    use std::path::Path;
    use std::sync::{Arc, Barrier};
    use std::time::Duration;

    use crate::pane::pty_host::{PtyHost, PtySpec};

    /// Set in the copy of the test binary that runs the starts.
    const CHILD: &str = "SPYC_TEST_PTY_STARTS_WITHOUT_SHELL";

    /// How many threads start PTYs together, and how many each starts.
    const THREADS: usize = 16;
    const STARTS: usize = 100;

    /// A start of `true` on a PTY of spyc's own.
    fn start() -> PtyHost {
        PtyHost::spawn(PtySpec {
            command: "true",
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
        })
        .expect("a PTY start")
    }

    /// Run by [`ptys_started_from_several_threads_without_a_shell_in_the_environment`]
    /// in a copy of the test binary with no `SHELL`: every thread waits at one
    /// barrier, then starts its PTYs.
    #[test]
    #[ignore = "run in a process of its own, without SHELL"]
    fn ptys_started_together_without_shell() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        assert!(
            std::env::var_os("SHELL").is_none(),
            "premise: the starts run without SHELL"
        );
        let together = Arc::new(Barrier::new(THREADS));
        let threads: Vec<_> = (0..THREADS)
            .map(|_| {
                let together = Arc::clone(&together);
                std::thread::spawn(move || {
                    together.wait();
                    for _ in 0..STARTS {
                        start().shutdown(Duration::from_millis(500));
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().expect("a thread of starts");
        }
    }

    /// How many copies of the test binary run the starts. Two starts reach
    /// `getpwuid` together in most copies, not all, so the test runs several.
    const ROUNDS: usize = 6;

    /// #1325: PTYs started from several threads at once, with no `SHELL` in
    /// spyc's environment, all start, and spyc lives.
    ///
    /// The evidence, not the protection: a pass is probabilistic. Without the
    /// fix, about 7 copies in 10 crash, so all 6 surviving is about 1 in 1,400,
    /// and a green run proves nothing about a broken tree. The guard
    /// [`super::no_pty_start_looks_the_user_up_with_getpwuid`] is what holds
    /// the fix in place.
    #[test]
    fn ptys_started_from_several_threads_without_a_shell_in_the_environment() {
        for round in 1..=ROUNDS {
            let out = std::process::Command::new(std::env::current_exe().expect("the test binary"))
                .args([
                    "--exact",
                    "pane::pty_start_tests::linux::ptys_started_together_without_shell",
                    "--ignored",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env_remove("SHELL")
                .env(CHILD, "1")
                .output()
                .expect("run the copy of the test binary");
            let said = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                out.status.success() && said.contains("1 passed"),
                "round {round}: {THREADS} threads starting {STARTS} PTYs each without SHELL: {:?}\n{said}",
                out.status
            );
        }
    }
}

/// The lines of `src`'s production half that are code, not comments.
fn code(src: &str) -> String {
    crate::guard_support::production_half(src)
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether `src` names portable-pty's command or its spawn: `CommandBuilder`,
/// or a `spawn_command` call on anything but `self` (`App::spawn_command` is
/// a tab's command line, not a spawn).
fn names_a_pty_spawn(src: &str) -> bool {
    src.contains("CommandBuilder")
        || src.matches(".spawn_command(").count() > src.matches("self.spawn_command(").count()
}

/// #1325's sites, all of them: no production code calls `getpwuid` or
/// `getpwnam`, whose buffer every caller shares, nor builds portable-pty's
/// `CommandBuilder` or calls its `spawn_command`, which call `getpwuid` for a
/// missing `SHELL` or `HOME`. A pane's PTY starts in `native_pty`, which
/// reads the password database with `getpwuid_r`. Found by
/// `rg -n 'getpwuid\(|getpwnam\(|CommandBuilder|\.spawn_command\(' src crates`,
/// production halves only. Fails closed: the scan must read the code.
#[test]
fn no_pty_start_looks_the_user_up_with_getpwuid() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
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
            let src = code(&std::fs::read_to_string(&path).unwrap());
            if names_a_pty_spawn(&src) || src.contains("getpwuid(") || src.contains("getpwnam(") {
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
        "a user lookup through a buffer every caller shares, in production: {found:?}"
    );
    let native = code(&std::fs::read_to_string(root.join("src/pane/native_pty.rs")).unwrap());
    assert!(
        native.contains("uzers::get_user_by_uid"),
        "premise: native_pty reads the password database through uzers (getpwuid_r)"
    );
}
