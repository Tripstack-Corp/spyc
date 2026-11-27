//! Several threads start a PTY at once in a spyc whose environment has no
//! `SHELL` (#1325): from a service manager, `env -i` or a container. A
//! start that looks the shell up in the password database with `getpwuid`,
//! from several threads at once, crashes on musl, whose `getpwuid` shares one
//! buffer between its callers. The starts run in a copy of the test binary
//! without `SHELL`, so no other test's environment changes.

/// Built only for musl, the one target whose `getpwuid` crashes this way.
#[cfg(target_env = "musl")]
mod musl {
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
    /// and a green run proves nothing about a broken tree.
    #[test]
    #[ignore = "red until #1325 (fix/pty-shell-1325)"]
    fn ptys_started_from_several_threads_without_a_shell_in_the_environment() {
        for round in 1..=ROUNDS {
            let out = std::process::Command::new(std::env::current_exe().expect("the test binary"))
                .args([
                    "--exact",
                    "pane::pty_start_tests::musl::ptys_started_together_without_shell",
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
