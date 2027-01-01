//! What a test's host leaves: nothing. A tab's jar and its program there run on
//! without their spyc, so they end as the scene goes.

use rustix::process::{Pid, Signal, kill_process};

use super::*;
use crate::test_jars::signal_program;

/// How the test leaves its scene.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Leaves {
    /// Its spyc gone as a crash goes.
    Crashed,
    /// The same, the jar standing still, so that it answers nobody.
    Stopped,
    /// The same, the test failing then.
    Failed,
}

/// Killed as the test ends, so that a red run leaves nothing.
struct Killed(Vec<Pid>);

impl Drop for Killed {
    fn drop(&mut self) {
        for &pid in &self.0 {
            signal_program(pid, Signal::KILL);
        }
    }
}

/// The jar of the scene's one tab, as its lock names it.
fn its_jar(host: &str) -> i32 {
    let (_, at) = crate::remote::ssh::hosts().connected(host).unwrap();
    let jars = std::fs::read_dir(&at.sockets)
        .expect("the far jars")
        .flatten();
    let sockets: Vec<PathBuf> = (jars.map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "sock"))
        .collect();
    let [socket] = &sockets[..] else {
        panic!("premise: one jar in the host's own folder: {sockets:?}");
    };
    match spyc_jar::lock::holder(socket) {
        spyc_jar::lock::Holder::Held(pid) => i32::try_from(pid).unwrap(),
        other => panic!("premise: the jar runs: {other:?}"),
    }
}

fn left_by(name: &'static str, leaves: Leaves) {
    let Some(scene) = Scene::new(name) else {
        return;
    };
    let mut ran = Vec::new();
    let mut killed = Killed(Vec::new());
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        scene.run(|scene| {
            let mut app = scene.app();
            let program = scene.tab(&mut app);
            ran.extend([its_jar(name), program]);
            killed
                .0
                .extend(ran.iter().filter_map(|&pid| Pid::from_raw(pid)));
            crate::remote::ssh::hosts().end(name);
            tabs(&mut app).active().host.sever_jar();
            std::mem::forget(app);
            assert_ne!(leaves, Leaves::Failed, "as a test that fails does");
            if leaves == Leaves::Stopped {
                kill_process(killed.0[0], Signal::STOP).unwrap();
            }
        });
    }));
    assert_eq!(ran.len(), 2, "premise: the tab ran");
    assert_eq!(ended.is_err(), leaves == Leaves::Failed, "premise");
    for (what, pid) in ["the jar", "its program"].into_iter().zip(ran) {
        eventually(&format!("{what} to end with its scene"), || !alive(pid));
    }
}

#[test]
fn a_far_jar_with_no_spyc_ends_with_its_scene() {
    left_by("rt-scene-crashed", Leaves::Crashed);
}

#[test]
fn a_far_jar_that_answers_nobody_ends_with_its_scene() {
    left_by("rt-scene-stopped", Leaves::Stopped);
}

#[test]
fn a_far_jar_ends_with_a_test_that_fails() {
    left_by("rt-scene-failed", Leaves::Failed);
}

/// A runtime folder that is somebody's is refused, and nothing in it is ended as
/// the refused host goes.
#[test]
fn a_host_refused_for_somebodys_folder_ends_none_of_its_jars() {
    use crate::fork_lock::Fork as _;
    use std::io::BufRead as _;
    let somebodys = short_dir();
    let jars = somebodys.path().join("spyc/jars");
    std::fs::create_dir_all(&jars).expect("their folder");
    // Their jar, as its lock names it.
    let mut jar = std::process::Command::new("python3")
        .args([
            "-I",
            "-c",
            "import fcntl, sys\nf = open(sys.argv[1], 'w')\nfcntl.lockf(f, fcntl.LOCK_EX)\n\
             print('held', flush=True)\nsys.stdin.read()",
        ])
        .arg(jars.join("a.sock.lock"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .fork_spawn()
        .expect("their jar starts");
    let mut held = String::new();
    std::io::BufReader::new(jar.stdout.take().expect("its output"))
        .read_line(&mut held)
        .expect("it says so");
    let set = [(
        "XDG_RUNTIME_DIR",
        somebodys.path().to_str().expect("a path"),
    )];
    let started = std::panic::catch_unwind(|| SshHost::start_far_env(&set).is_some());
    // It ends well at its input's end, unless it was ended before.
    drop(jar.stdin.take());
    let ended = jar.wait().expect("their jar is reaped");
    assert_eq!(held.trim(), "held", "premise: the lock is held");
    if matches!(started, Ok(false)) {
        return;
    }
    assert!(
        started.is_err(),
        "a host took somebody's folder for its own"
    );
    assert!(ended.success(), "somebody's jar was ended: {ended}");
}
