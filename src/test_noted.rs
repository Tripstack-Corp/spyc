//! Each program the library's tests start in a tab, noted for the run: once the
//! test binary has ended, `scripts/test-runner.sh` looks for those that still run
//! and fails the run, naming the test that started each. A program is known by its
//! pid and its start, so no other program is ever taken for a test's, and what it
//! started by the group it leads. A test that starts a program another way, as a
//! job of a shell's, notes it too.

use crate::proc_group::{Start, start_of};
use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::{Mutex, PoisonError};

/// The variable that names the run's file, set by `scripts/test-runner.sh`.
const NOTED: &str = "SPYC_TEST_NOTED";

/// The programs noted that ran at the last look, each with its start.
static RUNNING: Mutex<Vec<(u32, u64)>> = Mutex::new(Vec::new());

/// Note `pid`, a program this test started: a line of its pid, the second it
/// started in and the test's name. Each one noted before that has gone since gets
/// a line that says so, with the second it was seen: its pid, and the number of
/// its group, may be another program's from then on.
pub fn note(pid: u32) {
    let Some(file) = std::env::var_os(NOTED) else {
        return;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let mut lines = String::new();
    let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    running.retain(|&(pid, started)| {
        let gone = match start_of(pid) {
            Start::Gone => true,
            Start::At(secs) => secs != started,
            Start::Unreadable => false,
        };
        if gone {
            let _ = writeln!(lines, "{pid} gone {now}");
        }
        !gone
    });
    let started = match start_of(pid) {
        Start::At(secs) => secs,
        Start::Gone | Start::Unreadable => now,
    };
    running.push((pid, started));
    drop(running);
    let test = crate::fork_lock::no_agents::name().unwrap_or_else(|| "a test".into());
    let _ = writeln!(lines, "{pid} {started} {test}");
    // Whole lines, however many test processes write at once.
    let _ = std::fs::OpenOptions::new()
        .append(true)
        .open(file)
        .and_then(|mut file| file.write_all(lines.as_bytes()));
}

#[cfg(test)]
mod tests {
    use crate::fork_lock::Fork as _;
    use rustix::process::{Pid, Signal, kill_process};

    /// What the runner makes of a test binary that is the script `body`: whether
    /// it passed, and what was said.
    fn run(body: &str) -> (bool, String) {
        let dir = tempfile::tempdir().expect("a directory");
        let binary = dir.path().join("spyc-0123456789abcdef");
        crate::fork_lock::write_program(&binary, format!("#!/bin/sh\n{body}")).expect("a program");
        let runner = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let out = std::process::Command::new(runner.join("scripts/test-runner.sh"))
            .arg(binary)
            .fork_output()
            .expect("run it");
        let said = [out.stdout, out.stderr].map(|s| String::from_utf8_lossy(&s).into_owned());
        (out.status.success(), said.concat())
    }

    /// A program that has ended, in a group of its own, and the job it left there:
    /// their pids. A shell with no terminal can't make the group: Alpine's has no
    /// job control then.
    fn left_a_job() -> (u32, Pid) {
        use std::os::unix::process::CommandExt as _;
        let leader = std::process::Command::new("sh")
            .args(["-c", "sleep 600 </dev/null >/dev/null 2>&1 & echo $!"])
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .fork_spawn()
            .expect("sh starts");
        let pid = leader.id();
        let said = leader.wait_with_output().expect("it ends").stdout;
        let job = String::from_utf8_lossy(&said).trim().parse().ok();
        (pid, job.and_then(Pid::from_raw).expect("a job's pid"))
    }

    /// End each program the script says it left.
    fn end_left(said: &str) {
        for pid in said.lines().filter_map(|l| l.strip_prefix("left ")) {
            let pid = pid.parse().ok().and_then(Pid::from_raw).expect("a pid");
            let _ = kill_process(pid, Signal::KILL);
        }
    }

    /// A program a test leaves fails the run, a stopped one too, and so does a job
    /// left in the group of one that has gone.
    #[test]
    fn a_program_a_test_leaves_fails_the_run() {
        use std::os::unix::process::CommandExt as _;
        // This test's own child: a stopped job of the script's would be continued
        // and hung up on as its shell ended.
        let mut still = std::process::Command::new("sleep")
            .arg("600")
            .process_group(0)
            .fork_spawn()
            .expect("sleep starts");
        let stopped = Pid::from_raw(i32::try_from(still.id()).expect("a pid")).expect("a pid");
        kill_process(stopped, Signal::STOP).expect("it takes the stop");
        let super::Start::At(started) = super::start_of(still.id()) else {
            panic!("premise: its start can be read");
        };
        let (leader, job) = left_a_job();
        let (passed, said) = run(&format!(
            "leave() {{ \"$@\" </dev/null >/dev/null 2>&1 & echo \"$! $(date +%s) $test\" >> \"$SPYC_TEST_NOTED\"; echo \"left $!\"; }}\n\
             test=runs_on; leave sleep 600\n\
             echo \"{} {started} stands_still\" >> \"$SPYC_TEST_NOTED\"\n\
             echo \"{leader} $(date +%s) left_a_job\" >> \"$SPYC_TEST_NOTED\"\n",
            still.id()
        ));
        let _ = kill_process(job, Signal::KILL);
        let _ = still.kill();
        let _ = still.wait();
        end_left(&said);
        assert!(!passed, "it passed: {said}");
        for test in ["runs_on", "stands_still", "left_a_job"] {
            assert!(said.contains(&format!("{test}: ")), "no {test}: {said}");
        }
    }

    /// One that ends as the test binary does, a moment later, fails nothing, and
    /// nor does another's process with a noted pid.
    #[test]
    fn a_program_that_has_ended_or_is_anothers_fails_nothing() {
        let (passed, said) = run(&format!(
            "set -m\nsleep 1 </dev/null >/dev/null 2>&1 &\n\
             echo \"$! $(date +%s) ends\" >> \"$SPYC_TEST_NOTED\"\n\
             echo '{} 1 anothers' >> \"$SPYC_TEST_NOTED\"\n",
            std::process::id()
        ));
        assert!(passed, "{said}");
    }

    /// A group whose number was a test's program's, and is another's since that
    /// one went, fails nothing: a pid comes round again in a long run.
    #[test]
    fn a_group_with_the_number_of_one_that_has_gone_fails_nothing() {
        let (leader, job) = left_a_job();
        let (passed, said) = run(&format!(
            "echo \"{leader} $(($(date +%s) - 100)) went_before\" >> \"$SPYC_TEST_NOTED\"\n\
             echo \"{leader} gone $(($(date +%s) - 50))\" >> \"$SPYC_TEST_NOTED\"\n"
        ));
        let ran = kill_process(job, Signal::KILL);
        assert!(passed, "{said}");
        assert!(ran.is_ok(), "premise: the job ran on: {ran:?}");
    }
}
