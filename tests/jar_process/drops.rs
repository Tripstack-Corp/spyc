//! A test's jar, dropped however the test ends, takes its program with it,
//! though the program ignores the hangup its terminal's end sends and the
//! test never learned its pid; and a jar whose test was killed, so dropped
//! nothing, ends itself and its program, as does one whose lifeline nothing held
//! when it looked, or isn't there.

use std::io::Read;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};

use super::*;
use crate::fork_lock::Fork;

/// The pid a program noted in `at`, once it has.
fn noted(at: &Path) -> u32 {
    let mut pid = None;
    eventually("the program to note its pid", || {
        pid = std::fs::read_to_string(at)
            .ok()
            .and_then(|s| s.trim().parse().ok());
        pid.is_some()
    });
    pid.expect("a pid noted")
}

#[test]
fn a_jar_dropped_mid_run_leaves_no_program_behind() {
    let marks = tempfile::tempdir().expect("tempdir");
    let at = marks.path().join("pid");
    let script = test_programs::outlives_its_terminal_noting_pid(&at, marks.path());
    let jar = Jar::start(&[], &sh(&script));
    let program = noted(&at);
    assert!(
        jar.program.is_none(),
        "premise: the test never learned the program's pid"
    );
    drop(jar);
    eventually("the program's end, its jar dropped", || !running(program));
}

#[test]
fn a_jar_dropped_by_a_panic_leaves_no_program_behind() {
    let marks = tempfile::tempdir().expect("tempdir");
    let at = marks.path().join("pid");
    let script = test_programs::outlives_its_terminal_noting_pid(&at, marks.path());
    let mut program = None;
    let failed = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let _jar = Jar::start(&[], &sh(&script));
        program = Some(noted(&at));
        panic!("a test failing while its jar runs");
    }));
    assert!(failed.is_err(), "premise: the test failed");
    let program = program.expect("the program's pid");
    eventually("the program's end, its jar dropped by a panic", || {
        !running(program)
    });
}

/// #2201: a jar dropped while its program has started but leads no group
/// of its own yet (held before its `setsid`, at `program-start`) takes the
/// program with it. A kill of the group the program's pid names reaches
/// nothing then.
#[test]
fn a_jar_dropped_before_its_program_leads_a_group_leaves_no_program_behind() {
    dropped_before_the_programs_setsid(true);
}

/// #2201, a test that never learned the program's pid: the same.
#[test]
fn a_jar_dropped_before_its_unlearned_program_leads_a_group_leaves_no_program_behind() {
    dropped_before_the_programs_setsid(false);
}

/// Drop a jar while its program is held before its `setsid`, the test
/// having learned the program's pid from its welcome when `learned`, and
/// wait for the program's end.
fn dropped_before_the_programs_setsid(learned: bool) {
    let marks = tempfile::tempdir().expect("tempdir");
    // A program that outlives its terminal, and ends once `marks` goes.
    let script =
        test_programs::outlives_its_terminal_noting_pid(&marks.path().join("pid"), marks.path());
    let pause = Pause::new(&["program-start"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &sh(&format!("exec {script}")));
    if learned {
        jar.connect(Role::Owner);
    }
    let at = pause.reached("program-start");
    let program = if learned {
        jar.program.expect("premise: the welcome named the program")
    } else {
        assert!(jar.program.is_none(), "premise: the test never learned it");
        let children = test_jars::children_of(jar.process.id());
        assert_eq!(
            children.len(),
            1,
            "premise: the jar's one child: {children:?}"
        );
        children[0]
    };
    drop(jar);
    // Still held before its `setsid`: a program the drop missed waits there,
    // alive, until the test lets it go.
    eventually(
        &format!("the program's end, its jar dropped (pid learned: {learned})"),
        || !running(program),
    );
    drop(at);
}

/// The variable that makes [`a_killed_tests_helper`] do its part: the
/// directory it notes the pids in.
const HELPER_DIR: &str = "SPYC_TEST_HELPER_DIR";

/// Run by [`a_jar_ends_once_the_test_that_started_it_is_killed`] in a
/// process of its own: it starts a jar whose program ignores the hangup,
/// notes the jar's pid, and waits to be killed. Run alone, it does nothing.
#[test]
#[ignore = "a helper another test runs"]
fn a_killed_tests_helper() {
    let Some(dir) = std::env::var_os(HELPER_DIR).map(PathBuf::from) else {
        return;
    };
    let script = test_programs::outlives_its_terminal_noting_pid(&dir.join("pid"), &dir);
    // The shell execs the program, so the program is the jar's own child on
    // every `/bin/sh`. Ubuntu's dash keeps a `sh -c` running above its last
    // command, and a program below the jar's child is one its end may leave.
    let jar = Jar::start(&[], &sh(&format!("exec {script}")));
    std::fs::write(dir.join("jar"), jar.process.id().to_string()).expect("note the jar's pid");
    // Until killed: nothing writes to its input, nor closes it while it runs.
    let _ = std::io::stdin().read(&mut [0u8]);
    drop(jar);
}

/// The jar and the program a killed helper left, ended however the test
/// ends.
struct Left(u32, u32);

impl Drop for Left {
    fn drop(&mut self) {
        use rustix::process::{Pid, Signal, kill_process, kill_process_group};
        for pid in [self.0, self.1] {
            if let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
                let _ = kill_process_group(pid, Signal::KILL);
                let _ = kill_process(pid, Signal::KILL);
            }
        }
    }
}

/// A test killed (`SIGKILL`, so no drop runs) while its jar runs: the jar
/// ends, and its program, which ignores the hangup, with it.
#[test]
fn a_jar_ends_once_the_test_that_started_it_is_killed() {
    let marks = tempfile::tempdir().expect("tempdir");
    let mut helper = test_jars::in_this_slot(&mut Command::new(
        std::env::current_exe().expect("this test binary"),
    ))
    .args([
        "--exact",
        "drops::a_killed_tests_helper",
        "--ignored",
        "--nocapture",
    ])
    .env(HELPER_DIR, marks.path())
    .stdin(Stdio::piped())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .fork_spawn()
    .expect("start the helper");
    let jar = noted(&marks.path().join("jar"));
    let program = noted(&marks.path().join("pid"));
    let _left = Left(jar, program);
    helper.kill().expect("kill the helper");
    helper.wait().expect("reap the helper");
    eventually("the jar's end, its test killed", || !running(jar));
    eventually("the program's end, its test killed", || !running(program));
}

/// A jar given a lifeline that nothing held when it looked, its test gone
/// before the jar began to watch, ends.
#[test]
fn a_jar_whose_lifeline_nothing_holds_ends() {
    let marks = tempfile::tempdir().expect("tempdir");
    let fifo = marks.path().join("lifeline");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .expect("run mkfifo");
    assert!(made.success(), "premise: the FIFO is made");
    let mut jar = Jar::start_env(&[(test_jars::LIFELINE, &fifo)], &[], &sh("cat"));
    assert!(jar.ended(), "the jar ends, its lifeline held by nothing");
}

/// A jar given a lifeline that isn't there ends.
#[test]
fn a_jar_whose_lifeline_is_missing_ends() {
    let marks = tempfile::tempdir().expect("tempdir");
    let missing = marks.path().join("gone");
    let mut jar = Jar::start_env(&[(test_jars::LIFELINE, &missing)], &[], &sh("cat"));
    assert!(jar.ended(), "the jar ends, its lifeline missing");
}

/// Every jar waiting on one lifeline ends once it goes, as a test run's do
/// when it is killed: macOS wakes about one of the reads that wait on a FIFO
/// when its last writer goes.
#[test]
fn every_jar_waiting_on_one_lifeline_ends_once_it_goes() {
    const JARS: usize = 20;
    let marks = tempfile::tempdir().expect("tempdir");
    let fifo = marks.path().join("lifeline");
    let made = Command::new("/usr/bin/mkfifo")
        .arg(&fifo)
        .fork_status()
        .expect("run mkfifo");
    assert!(made.success(), "premise: the FIFO is made");
    let holder = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&fifo)
        .expect("hold the FIFO");
    let mut jars: Vec<_> = (0..JARS)
        .map(|_| {
            let mut jar = Jar::start_env(&[(test_jars::LIFELINE, &fifo)], &[], &sh("cat"));
            let owner = jar.connect(Role::Owner);
            (jar, owner)
        })
        .collect();
    let mut running = || {
        jars.iter_mut()
            .filter_map(|(jar, _)| {
                jar.process
                    .try_wait()
                    .expect("look at the jar")
                    .is_none()
                    .then_some(())
            })
            .count()
    };
    assert_eq!(running(), JARS, "a jar ended while its lifeline was held");
    drop(holder);
    let mut patience = Patience::new("every jar to end, their lifeline gone");
    loop {
        let left = running();
        if left == 0 {
            break;
        }
        patience.tick(|| format!("{left} of {JARS} jars run on"));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A jar holds its lifeline open by the time it welcomes anyone (#2097): a
/// test it has welcomed may take every descriptor it has to spare, and a
/// lifeline it opened only after that would find none, and the jar would end.
#[cfg(target_os = "linux")]
#[test]
fn a_jar_holds_its_lifeline_once_it_has_welcomed_its_owner() {
    let lifeline = test_jars::lifeline();
    assert!(
        !lifeline.as_os_str().is_empty(),
        "premise: this test process holds a lifeline"
    );
    let lifeline = std::fs::canonicalize(lifeline).expect("the lifeline's path");
    let mut jar = Jar::start(&[], &sh("cat"));
    let _owner = jar.connect(Role::Owner);
    let held = std::fs::read_dir(format!("/proc/{}/fd", jar.process.id()))
        .expect("the jar's descriptors")
        .filter_map(Result::ok)
        .any(|e| std::fs::read_link(e.path()).is_ok_and(|p| p == lifeline));
    assert!(
        held,
        "the jar holds its lifeline {} once it has welcomed its owner",
        lifeline.display()
    );
}

/// Jars started at once, each tied to one FIFO this test holds (#2097): each
/// holds it by the time it has welcomed its owner, outlives the FIFO's
/// unlinking, and ends once the test lets it go. Many jars starting together
/// make a lifeline opened late far likelier to show than one jar does.
#[cfg(target_os = "linux")]
#[test]
fn jars_started_at_once_each_hold_their_lifeline_and_end_once_it_goes() {
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    const N: usize = 16;
    let marks = tempfile::tempdir().expect("tempdir");
    let fifo = marks.path().join("lifeline");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .expect("run mkfifo");
    assert!(made.success(), "premise: the FIFO is made");
    let fifo = std::fs::canonicalize(&fifo).expect("the FIFO's path");
    // Read and write: opens at once on Linux, and counts as a writer.
    let writer = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&fifo)
        .expect("hold the FIFO");
    let welcomed = Barrier::new(N + 1);
    let unlinked = Barrier::new(N + 1);
    let survived = Barrier::new(N + 1);
    let released = Barrier::new(N + 1);
    let started = AtomicUsize::new(0);
    let held = AtomicUsize::new(0);
    let lived = AtomicUsize::new(0);
    let ended = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..N {
            s.spawn(|| {
                // A jar that fails to start still meets every barrier, so
                // the count says so instead of a hang.
                let mut got = std::panic::catch_unwind(AssertUnwindSafe(|| {
                    let mut jar = Jar::start_env(&[(test_jars::LIFELINE, &fifo)], &[], &sh("cat"));
                    let owner = jar.connect(Role::Owner);
                    (jar, owner)
                }));
                if let Ok((jar, _)) = &got {
                    started.fetch_add(1, SeqCst);
                    let has = std::fs::read_dir(format!("/proc/{}/fd", jar.process.id()))
                        .is_ok_and(|d| {
                            d.filter_map(Result::ok)
                                .any(|e| std::fs::read_link(e.path()).is_ok_and(|p| p == fifo))
                        });
                    if has {
                        held.fetch_add(1, SeqCst);
                    }
                }
                welcomed.wait();
                unlinked.wait();
                if let Ok((jar, _)) = got.as_mut()
                    && !jar.ended_within(std::time::Duration::from_millis(500))
                {
                    lived.fetch_add(1, SeqCst);
                }
                survived.wait();
                released.wait();
                if let Ok((mut jar, owner)) = got {
                    drop(owner);
                    if jar.ended() {
                        ended.fetch_add(1, SeqCst);
                    }
                }
            });
        }
        welcomed.wait();
        std::fs::remove_file(&fifo).expect("unlink the FIFO");
        unlinked.wait();
        survived.wait();
        drop(writer);
        released.wait();
    });
    assert_eq!(
        (
            started.load(SeqCst),
            held.load(SeqCst),
            lived.load(SeqCst),
            ended.load(SeqCst)
        ),
        (N, N, N, N),
        "of {N} jars: started, held their lifeline once welcomed, outlived its unlinking, ended once it went"
    );
}
