//! A test's directory for its jars. A pane's jar waits for an owner for
//! ever, so a test that leaves one, by cutting it off from its owner as a
//! crash would or by failing first, would leave it and its program running
//! after the test, each holding a pty. Whatever jar still answers in the
//! directory when it goes is ended with its program, however the test ended.

use std::path::{Path, PathBuf};

pub use spyc_jar::dead_socket::dead_socket;

/// A jar's process that runs no more: its pid is another process's now,
/// this test's.
pub fn gone_jar() -> crate::state::sessions::JarProcess {
    crate::state::sessions::JarProcess {
        pid: std::process::id(),
        started: 1,
        exact: crate::proc_group::Exact::NONE,
    }
}

/// The pid a held jar in `dir` wrote to `dir/jar-pid`, once it has: its
/// `sh` may not have run that far when the start says it hasn't answered
/// (#2322), and the file is there before its line is.
pub fn written_pid(dir: &Path) -> u32 {
    let file = dir.join("jar-pid");
    let read = || std::fs::read_to_string(&file).ok()?.trim().parse().ok();
    let mut pid = None;
    crate::patience::until(
        "the held jar to write its pid",
        std::time::Duration::from_millis(20),
        || {
            pid = read();
            pid.is_some()
        },
    );
    pid.unwrap()
}

/// The `spyc-jar` this build made, in the profile's directory, which holds
/// the test binary at some depth.
pub fn built_jar() -> PathBuf {
    let exe = std::env::current_exe().expect("the test binary's path");
    let found = exe
        .ancestors()
        .skip(1)
        .map(|d| d.join("spyc-jar"))
        .find(|j| j.is_file())
        .unwrap_or_else(|| {
            panic!(
                "no spyc-jar above {}: `cargo build --bin spyc-jar` (make test builds it)",
                exe.display()
            )
        });
    super::warmed(this_builds(found).unwrap_or_else(|why| panic!("{why}")))
}

/// `binary`, when it is this build's `spyc-jar`: its `build-info` names this
/// build's commit (`store::OURS`), and it is no older than the jar's sources.
/// Its build time can't be compared: a test built apart from it has its own
/// (`cargo test --lib`, or a worktree, where `build.rs` runs every time).
/// Anything else is refused, saying what it is and how to build this one's
/// (#1477).
pub fn this_builds(binary: PathBuf) -> Result<PathBuf, String> {
    let build = "`cargo build --bin spyc-jar` (make test builds it)";
    let (said, _) = super::store::build_info(&binary).map_err(|e| format!("{e:#}"))?;
    let commit = super::store::OURS.commit;
    if said != commit {
        return Err(format!(
            "{} is another commit's spyc-jar (it says {said:?}; this build is {commit:?}): {build}",
            binary.display()
        ));
    }
    let built = modified(&binary)?;
    let sources = jar_sources();
    if !sources.iter().any(|s| s.ends_with("spyc-jar.rs")) {
        return Err(format!(
            "found none of the jar's sources to compare {} with",
            binary.display()
        ));
    }
    for source in sources {
        if modified(&source)? > built {
            return Err(format!(
                "{} is older than {}: {build}",
                binary.display(),
                source.display()
            ));
        }
    }
    Ok(binary)
}

/// When `path` was last written.
fn modified(path: &Path) -> Result<std::time::SystemTime, String> {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The files a `spyc-jar` is built from: the jar's crate and its binary's
/// `main`.
fn jar_sources() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = vec![
        root.join("crates/spyc-jar/Cargo.toml"),
        root.join("src/bin/spyc-jar.rs"),
    ];
    let mut dirs = vec![root.join("crates/spyc-jar/src")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found
}

/// A process that holds a pause point's FIFO open to write until dropped, as
/// one another test forks holds a copy of a test's end until it execs (#2246).
pub struct HeldElsewhere(std::process::Child);

impl HeldElsewhere {
    /// Hold `fifo`, at whose point a process stands.
    pub fn hold(fifo: &Path) -> Self {
        use crate::fork_lock::Fork as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let end = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(fifo)
            .expect("premise: a process stands at the pause point");
        let holder = std::process::Command::new("sleep")
            .arg("600")
            .stdin(std::process::Stdio::null())
            .stdout(end)
            .fork_spawn()
            .expect("the holder starts");
        Self(holder)
    }
}

impl Drop for HeldElsewhere {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A directory under `/tmp`, short enough for a socket's path on macOS.
pub struct TestDir(tempfile::TempDir);

impl TestDir {
    /// The test slot is taken first: a test starts its jars, often on a thread
    /// it then waits for, only once it has a directory for them, so no guarded
    /// wait holds the wait for another run's slot (#2255).
    pub fn new(prefix: &str) -> Self {
        crate::test_jars::take_slot();
        Self(
            tempfile::Builder::new()
                .prefix(prefix)
                .tempdir_in("/tmp")
                .expect("a directory under /tmp"),
        )
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

impl std::ops::Deref for TestDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        self.path()
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        use crate::test_jars::{ended_or_gone, signal_program};
        use rustix::process::{Pid, Signal, kill_process, kill_process_group};
        for socket in sockets(self.path()) {
            let Ok(said) = spyc_jar::client::describe(&socket) else {
                continue;
            };
            let pid = |key: &str| {
                said.iter()
                    .find(|(k, _)| k == key)
                    .and_then(|(_, v)| v.parse().ok())
                    .and_then(Pid::from_raw)
            };
            // The program first: a jar ended first would leave it a moment
            // to outlive its terminal. By its pid as well as its group, and
            // the jar's group with the jar: a program its `pty-child` hasn't
            // yet made lead a group is in the jar's (#2201).
            if let Some(program) = pid("program_pid") {
                signal_program(program, Signal::CONT);
                signal_program(program, Signal::KILL);
            }
            if let Some(jar) = pid("pid") {
                ended_or_gone(kill_process(jar, Signal::CONT), "the jar", jar);
                ended_or_gone(
                    kill_process_group(jar, Signal::KILL),
                    "the jar's group",
                    jar,
                );
                ended_or_gone(kill_process(jar, Signal::KILL), "the jar", jar);
            }
        }
    }
}

/// Every socket under `dir`, however deep.
fn sockets(dir: &Path) -> Vec<PathBuf> {
    use std::os::unix::fs::FileTypeExt;
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            found.extend(sockets(&entry.path()));
        } else if kind.is_socket() {
            found.push(entry.path());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::jar::place::Place;
    use crate::pane::pty_host::{PtyHost, PtySpec};
    use std::time::{Duration, Instant};

    fn running(pid: u32) -> bool {
        crate::running::runs(pid)
    }

    fn field(socket: &Path, key: &str) -> u32 {
        spyc_jar::client::describe(socket)
            .unwrap()
            .into_iter()
            .find(|(k, _)| k == key)
            .unwrap()
            .1
            .parse()
            .unwrap()
    }

    /// A jar cut off from its owner, as a crash leaves it, is ended with its
    /// program once the test's directory goes.
    #[test]
    fn a_jar_left_in_a_tests_directory_ends_with_it() {
        let dir = TestDir::new("jd");
        let exe = std::env::current_exe().unwrap();
        let binary = crate::pane::jar::warmed(
            exe.ancestors()
                .skip(1)
                .map(|d| d.join("spyc-jar"))
                .find(|j| j.is_file())
                .expect("a built spyc-jar: make test builds it"),
        );
        let place = Place {
            binary,
            dirs: vec![
                dir.path().join("spyc"),
                dir.path().join("spyc").join("jars"),
            ],
            tokens: dir.path().join("tokens"),
            hold: crate::pane::jar::place::HOLD,
            repaint_hold: Duration::from_secs(2),
        };
        let host = PtyHost::spawn(PtySpec {
            project_env: &[],
            shell: None,
            command: "exec cat",
            rows: 24,
            cols: 80,
            cwd: dir.path(),
            env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: Some(crate::pane::jar::Spec {
                place,
                name: "left-behind".into(),
                adopt: None,
                adopt_process: None,
                retake: false,
                only_back: false,
                after_quit: None,
                replay_from: None,
                exit_linger: None,
                watch: None,
                info: Vec::new(),
            }),
            record: None,
            record_process: None,
            earlier: crate::pane::earlier::Earlier::None,
            forget: crate::pane::earlier::Forget::default(),
            keep_unfinished: false,
        })
        .unwrap();
        let socket = host.jar_socket().unwrap().to_path_buf();
        let (jar, program) = (field(&socket, "pid"), field(&socket, "program_pid"));
        host.sever_jar();
        std::mem::forget(host);
        drop(dir);
        let until = Instant::now() + Duration::from_secs(5);
        while running(jar) || running(program) {
            assert!(
                Instant::now() < until,
                "the jar ran on: {}, its program: {}",
                running(jar),
                running(program)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// A stand-in for this build's `spyc-jar` at `path`: a script that runs
/// it with `env` set (`NAME=value …`).
pub fn jar_stand_in(path: &Path, env: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    crate::fork_lock::write_file(
        path,
        format!("#!/bin/sh\n{env} exec '{}' \"$@\"\n", built_jar().display()),
    )
    .expect("write a stand-in jar");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .expect("make the stand-in jar runnable");
    path.to_path_buf()
}

/// This test binary as a program and its arguments, which runs until its input
/// ends. macOS hides the environment of its own programs (`sh`, `cat`), so a
/// test of what a program's environment says runs this one.
pub fn waits_for_its_input() -> Vec<String> {
    let exe = std::env::current_exe().expect("the test binary's path");
    let mut words = vec![exe.to_str().expect("a path in UTF-8").to_owned()];
    words.extend(
        [
            "--exact",
            "pane::jar::test_dir::checks::waits_until_its_input_ends",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ]
        .map(String::from),
    );
    words
}

#[cfg(test)]
mod checks {
    use std::os::unix::fs::PermissionsExt;

    /// The tests' dead socket refuses while something holds its descriptor,
    /// as a child another test forked does, and once nothing does (#1959).
    #[test]
    fn a_dead_socket_refuses_whoever_holds_it() {
        let dir = super::TestDir::new("ds");
        let path = dir.path().join("d.sock");
        let connected = || {
            let answer = std::os::unix::net::UnixStream::connect(&path);
            answer.map(drop).map_err(|e| e.kind())
        };
        let held = spyc_jar::dead_socket::bound(&path);
        assert_eq!(connected(), Err(std::io::ErrorKind::ConnectionRefused));
        drop(held);
        assert_eq!(connected(), Err(std::io::ErrorKind::ConnectionRefused));
    }

    /// The program of [`super::waits_for_its_input`].
    #[test]
    #[ignore = "run in a process of its own, as a program another test starts"]
    fn waits_until_its_input_ends() {
        // Not in a run of every ignored test, where the input may be a terminal.
        if std::env::args().any(|arg| arg == "--exact") {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        }
    }

    /// A `spyc-jar` left by another build is refused, saying how to build
    /// this one's: the jar tests would otherwise drive an old jar and fail for
    /// a reason that isn't in the tree (#1477). Another build is another
    /// commit's, or one older than the jar's sources.
    #[test]
    fn a_spyc_jar_another_build_left_is_refused() {
        let dir = super::TestDir::new("bj");
        let stand_in = |name: &str, commit: &str| {
            let path = dir.path().join(name);
            crate::fork_lock::write_file(
                &path,
                format!("#!/bin/sh\necho '{commit}'\necho '1970-01-01 00:00:00 UTC'\n"),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let why = super::this_builds(stand_in("other", "0000000"))
            .expect_err("another commit's spyc-jar was taken");
        assert!(why.contains("cargo build --bin spyc-jar"), "{why}");
        let old = stand_in("old", super::super::store::OURS.commit);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        let why = super::this_builds(old).expect_err("a spyc-jar older than its sources was taken");
        assert!(why.contains("cargo build --bin spyc-jar"), "{why}");
        // This build's own passes (`built_jar` panics on one that doesn't).
        super::built_jar();
    }
}
