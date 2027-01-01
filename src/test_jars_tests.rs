//! When a test's clean-up counts a refused signal as its target gone
//! (`crate::test_jars::ended_or_gone`): only when nothing the signal was
//! for still runs, as `ps` says, and never when `ps` can't say.

use crate::fork_lock::Fork;
use crate::test_jars::{end_jars_in, ended_or_gone, live_in_group};
use rustix::process::{Pid, Signal, kill_process_group};
use std::os::unix::process::CommandExt;

/// The process asking `ps` in the listings below.
const ASKER: u32 = 100;

#[test]
fn a_group_whose_every_member_is_exiting_or_a_zombie_has_none_live() {
    // As macOS lists a group that refused a kill under load: the leader
    // exiting in an unknown state (`?Es+`), a member a zombie, another
    // exiting while in an uninterruptible wait.
    let said = "  100   100 Ss\n  501   501 ?Es+\n  502   501 Z\n  503   501 UE\n";
    assert_eq!(live_in_group(said, 501, ASKER), Ok(Vec::new()));
}

#[test]
fn a_member_running_or_sleeping_is_live() {
    let said = "  100   100 Ss\n  501   501 ?Es\n  502   501 S+\n  600   600 R\n";
    assert_eq!(
        live_in_group(said, 501, ASKER),
        Ok(vec!["502 in group 501, S+".to_string()])
    );
    let said = "  100   100 Ss\n  501   501 Rs\n";
    assert_eq!(
        live_in_group(said, 501, ASKER),
        Ok(vec!["501 in group 501, Rs".to_string()])
    );
}

#[test]
fn a_listing_without_its_asker_is_no_listing() {
    // What a `ps` that couldn't be spawned leaves, and one that listed
    // nothing true: neither shows the group gone.
    assert!(live_in_group("", 501, ASKER).is_err());
    assert!(live_in_group("  501   501 ?Es\n", 501, ASKER).is_err());
}

/// A sleeper of the test's own, leading a process group of its own.
fn sleeper() -> (std::process::Child, Pid) {
    let child = std::process::Command::new("sleep")
        .arg("600")
        .process_group(0)
        .fork_spawn()
        .expect("sleep starts");
    let pid = Pid::from_raw(i32::try_from(child.id()).expect("a pid")).expect("a pid");
    (child, pid)
}

#[test]
fn a_refusal_for_a_group_with_a_live_member_fails_the_test() {
    let (mut child, pid) = sleeper();
    let refused = std::panic::catch_unwind(|| {
        ended_or_gone(Err(rustix::io::Errno::PERM), "a test's sleeper", pid);
    });
    let _ = kill_process_group(pid, Signal::KILL);
    child.wait().expect("the sleeper is reaped");
    assert!(
        refused.is_err(),
        "a refused kill of a live group counted as the group gone"
    );
}

/// A jar in `dir` that says its program, `pid`, has ended, and names no process
/// of its own: it answers one lookup.
fn a_jar_whose_program_has_ended(dir: &std::path::Path, pid: u32) -> std::thread::JoinHandle<()> {
    use spyc_jar::proto::{Msg, VERSION, read_msg, write_msg};
    let listener = std::os::unix::net::UnixListener::bind(dir.join("a.sock")).expect("a socket");
    std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().expect("a lookup");
        assert!(matches!(read_msg(&mut conn), Ok(Some(Msg::Hello { .. }))));
        let welcome = Msg::Welcome {
            version: VERSION,
            child_pid: pid,
            head: 0,
            base: 0,
            rows: 24,
            cols: 80,
        };
        write_msg(&mut conn, &welcome).expect("the welcome");
        assert!(matches!(read_msg(&mut conn), Ok(Some(Msg::Describe))));
        let fields = [("program_pid", pid.to_string()), ("exit", "0".into())]
            .map(|(key, value)| (key.to_string(), value))
            .to_vec();
        write_msg(&mut conn, &Msg::Description { fields }).expect("the description");
    })
}

/// A jar keeps the pid of a program that has ended, which is anyone's from then
/// on: a process that has it now isn't the test's to end.
#[test]
fn a_process_with_the_pid_of_a_program_that_ended_is_left_alone() {
    let dir = tempfile::tempdir().expect("a folder");
    let (mut anothers, pid) = sleeper();
    let jar = a_jar_whose_program_has_ended(dir.path(), anothers.id());
    end_jars_in(dir.path());
    // The first signal to reach it is the one it ends by.
    let _ = kill_process_group(pid, Signal::TERM);
    let ended = anothers.wait().expect("the sleeper is reaped");
    jar.join().expect("premise: the jar was asked");
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&ended),
        Some(Signal::TERM.as_raw()),
        "another's process was ended for a program that had gone"
    );
}

/// What an ended program left in its group goes with its jar all the same.
#[test]
fn what_an_ended_program_left_goes_with_its_jar() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut program = std::process::Command::new("sh")
        .args(["-c", "sleep 600 </dev/null >/dev/null 2>&1 &"])
        .process_group(0)
        .fork_spawn()
        .expect("sh starts");
    let pid = program.id();
    program.wait().expect("it ends");
    let left = crate::proc_group::group_pids(pid);
    assert!(
        left.iter().any(|p| crate::running::runs(*p)),
        "premise: it left a job: {left:?}"
    );
    let jar = a_jar_whose_program_has_ended(dir.path(), pid);
    end_jars_in(dir.path());
    jar.join().expect("premise: the jar was asked");
    crate::patience::until(
        "the job to end",
        std::time::Duration::from_millis(10),
        crate::proc_group::zombie_tests::killed_group_gone(pid),
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_kill_macos_refuses_for_a_group_left_only_a_zombie_counts_as_gone() {
    use rustix::process::{WaitId, WaitIdOptions, kill_process, waitid};
    let (mut child, pid) = sleeper();
    kill_process(pid, Signal::KILL).expect("the sleeper takes the kill");
    // Until reaped, the sleeper is a zombie in its group.
    waitid(
        WaitId::Pid(pid),
        WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
    )
    .expect("the sleeper's end is seen");
    let sent = kill_process_group(pid, Signal::KILL);
    let refused = sent == Err(rustix::io::Errno::PERM);
    let counted = std::panic::catch_unwind(|| ended_or_gone(sent, "a test's sleeper", pid));
    child.wait().expect("the sleeper is reaped");
    assert!(refused, "macOS answered {sent:?} for a group of a zombie");
    assert!(counted.is_ok(), "a group of a zombie wasn't counted gone");
}

#[cfg(target_os = "linux")]
#[test]
fn a_started_at_is_ticks_since_boot_not_a_wall_clock_time() {
    // `ps`'s `lstart` is boot time plus those ticks, so a clock step moves it
    // while the process is the same (#2266). Ticks are all digits.
    let pid = std::process::id();
    let started = crate::test_jars::started_at(pid).expect("this process runs");
    assert!(
        started.bytes().all(|b| b.is_ascii_digit()),
        "started_at {started:?} is not ticks since boot, so a clock step moves it"
    );
    // Read field 22 of this process's stat again, here, so a constant digit
    // string can't pass: the value must be the kernel's own `starttime`.
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("/proc has this pid");
    let kernel = stat
        .rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().nth(19))
        .expect("stat has a field 22");
    assert_eq!(
        started, kernel,
        "started_at {started:?} is not the kernel's starttime {kernel:?}"
    );
}
