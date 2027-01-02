//! A stopped program, as `^z` leaves a tab's (`SIGSTOP`), hasn't ended: its
//! jar waits on, as quietly as for a running one, and sees its end when it
//! comes. macOS's `waitid`, asked for an end alone, answers for the stop too.

use super::upgrade::{jar_script, upgrade_answer};
use super::*;

/// `ps`'s word for process `pid`'s state, empty once it has gone.
fn stat(pid: u32) -> String {
    let out = Command::new(crate::fork_lock::tool("ps"))
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .fork_output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A jar whose program its owner has stopped, once the system says so. The
/// owner may be silent for as long as a test looks on. The program is known
/// to run first: macOS can lose a stop sent as a program starts.
fn stopped() -> (Jar, Client) {
    let program = sh("echo ready; read -r line");
    let mut jar = Jar::start(&["--deadline-ms", "600000"], &program);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, true, |s| s.contains("ready"));
    let pid = jar.program.expect("the program's pid");
    owner.send(&Msg::Signal { signal: 4 }).expect("stop");
    eventually("the program to stop", || stat(pid).starts_with('T'));
    (jar, owner)
}

/// A stopped program's jar spends next to no CPU: its wait for the end isn't
/// answered at once, again and again, for as long as the program is stopped.
#[test]
fn a_stopped_programs_jar_sits_idle() {
    let (jar, owner) = stopped();
    let before = cpu_seconds(jar.process.id());
    std::thread::sleep(Duration::from_secs(5));
    let spent = cpu_seconds(jar.process.id()) - before;
    let state = stat(jar.program.expect("the program's pid"));
    assert!(state.starts_with('T'), "premise: still stopped: {state:?}");
    assert!(
        running(jar.process.id()),
        "premise: the jar of a stopped program still runs"
    );
    assert!(
        spent < 0.5,
        "the jar of a stopped program spent {spent} s of CPU in 5 s"
    );
    assert_eq!(
        described(&jar, "exit"),
        "",
        "a stopped program was taken for one that has ended"
    );
    drop(owner);
}

/// A program that was stopped has its end seen, and told as it was: ended
/// once it goes on, and killed while it is stopped.
#[test]
fn a_program_that_was_stopped_has_its_end_seen() {
    // Continued then told to terminate, and killed as it is.
    for (signals, code) in [(&[5, 2][..], 15), (&[3][..], 9)] {
        let (_jar, mut owner) = stopped();
        for signal in signals {
            owner
                .send(&Msg::Signal { signal: *signal })
                .expect("signal");
        }
        let exited = recv_matching(&mut owner, |m| matches!(m, Msg::Exited { .. }));
        assert_eq!(
            exited,
            Msg::Exited {
                code,
                signaled: true
            },
            "after the signals {signals:?}"
        );
    }
}

/// A new binary's check that is stopped for a moment hasn't ended either:
/// the binary is good, and takes over once its check has gone on.
#[test]
fn a_check_of_a_new_binary_stopped_for_a_moment_rejects_nothing() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let pausing = jar_script(
        jar.dir.path(),
        "jar-pausing",
        "validate-handover) (sleep 1; kill -CONT $$) & kill -STOP $$;;",
    );
    let mut seen = Seen::default();
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &pausing, UPGRADE_AT_MOST);
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "a good binary whose check was stopped for a moment takes over: {answer:?}"
    );
}

/// `ps`'s pid and state for each live member of group `group`.
fn members(group: u32) -> Vec<String> {
    let out = Command::new(crate::fork_lock::tool("ps"))
        .args(["-A", "-o", "pid=,pgid=,stat="])
        .fork_output()
        .expect("ps");
    let said = String::from_utf8_lossy(&out.stdout);
    test_jars::live_in_group(&said, group, std::process::id()).expect("a listing")
}

/// Group `.0`, ended however the test ends.
struct Group(u32);

impl Drop for Group {
    fn drop(&mut self) {
        use rustix::process::{Pid, Signal, kill_process_group};
        if let Some(group) = i32::try_from(self.0).ok().and_then(Pid::from_raw) {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }
}

/// A stopped program whose test has gone leaves nothing of its group. Its cap
/// job ignores the hangup and can't reach its cap standing still, so a jar that
/// only hung up the program would leave the job there for good.
#[test]
fn a_stopped_program_whose_test_has_gone_leaves_none_of_its_group() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fifo = dir.path().join("lifeline");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .expect("run mkfifo");
    assert!(made.success(), "premise: the FIFO is made");
    let test = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&fifo)
        .expect("hold the FIFO");
    let script = test_programs::echoes_lines();
    let env = [(test_jars::LIFELINE, fifo.as_path())];
    let mut jar = Jar::start_env(&env, &["--deadline-ms", "600000"], &sh(&script));
    let owner = jar.connect(Role::Owner);
    let program = jar.program.expect("the program's pid");
    let _left = Group(program);
    // The job past its trap: it sleeps between its looks.
    eventually("the program, its cap job and the job's sleep", || {
        members(program).len() == 3
    });
    owner.send(&Msg::Signal { signal: 4 }).expect("stop");
    eventually("all three to stop", || {
        let all = members(program);
        all.len() == 3 && all.iter().all(|m| m.contains(", T"))
    });
    drop(test);
    assert!(jar.ended(), "the jar ends, its test gone");
    eventually("the program's group to end", || members(program).is_empty());
}

/// A shell with job control whose line runs `a`, then `b`, stopped and then told
/// to end as a closed tab's is (#2843), once its jar has acted on both. `a` notes
/// in `asked` that it was, and `b` in `went-on` that it ran.
fn line_told_to_end(dir: &std::path::Path, env: &[(&str, &std::path::Path)]) -> (Jar, Client) {
    let [asked, went_on] = ["asked", "went-on"].map(|f| dir.join(f).display().to_string());
    let a = dir.join("a");
    let body = format!(
        "trap 'echo yes >\"{asked}\"; exit 0' TERM\necho ready\ntail -f /dev/null &\nwait\n"
    );
    crate::fork_lock::write_file(&a, body).expect("write a");
    let line = format!("/bin/sh '{}'; echo yes >'{went_on}'", a.display());
    let shell = ["/bin/bash", "--noprofile", "--norc", "-ic", &line];
    let mut jar = Jar::start_env(env, &["--deadline-ms", "600000"], &shell);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, true, |s| s.contains("ready"));
    told(&mut owner, &[4, 2]);
    (jar, owner)
}

/// Send `signals`, and wait until the jar has acted on them.
fn told(owner: &mut Client, signals: &[i32]) {
    for signal in signals {
        owner
            .send(&Msg::Signal { signal: *signal })
            .expect("signal");
    }
    owner.send(&Msg::Ping { n: 2843 }).expect("ping");
    recv_matching(owner, |m| matches!(m, Msg::Pong { n: 2843 }));
}

/// An owner that stopped a line's shell, told it to end and went before its kill,
/// as a spyc that is killed or a link that drops, leaves no shell stopped for
/// good: the jar ends it, and nothing after `a` runs.
#[test]
fn a_stopped_shell_told_to_end_ends_once_its_owner_has_gone() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut jar, owner) = line_told_to_end(dir.path(), &[]);
    owner.drop_connection();
    let program = jar.program.expect("the program's pid");
    eventually("the stopped shell to end", || !running(program));
    eventually("its jar to go", || {
        jar.process.try_wait().expect("try_wait").is_some()
    });
    assert!(dir.path().join("asked").exists(), "`a` was only killed");
    assert!(!dir.path().join("went-on").exists(), "it went past `a`");
}

/// So it does when its jar is upgraded before the kill, asked by the owner that told
/// the shell or, as the jar is about to send that kill itself, by the next one: the new
/// image wouldn't know that a kill is owed.
#[test]
fn a_stopped_shell_told_to_end_ends_though_its_jar_is_upgraded_first() {
    for by_the_next_owner in [false, true] {
        let dir = tempfile::tempdir().expect("tempdir");
        let next = next_binary(dir.path());
        let pause = Pause::new(&["end-kills"]);
        let (mut jar, mut owner) = line_told_to_end(dir.path(), &pause.env());
        let mut at_its_kill = None;
        if by_the_next_owner {
            owner.drop_connection();
            at_its_kill = Some(pause.reached("end-kills"));
            owner = jar.connect(Role::Owner);
        }
        upgrade_answer(&mut owner, &mut Seen::default(), &next, UPGRADE_AT_MOST);
        owner.drop_connection();
        drop(at_its_kill.unwrap_or_else(|| pause.reached("end-kills")));
        let program = jar.program.expect("the program's pid");
        eventually("the stopped shell to end", || !running(program));
        assert!(dir.path().join("asked").exists(), "`a` was only killed");
        assert!(!dir.path().join("went-on").exists(), "it went past `a`");
    }
}

/// Only a stop and a terminate together mean that: a program that is stopped
/// alone, as `^z` leaves it, or that went on after both, waits for an owner.
#[test]
fn a_program_only_stopped_or_gone_on_since_waits_for_an_owner() {
    for signals in [&[4][..], &[4, 2, 5][..]] {
        let program = sh("trap '' TERM HUP; echo ready; read -r line");
        let mut jar = Jar::start(&[], &program);
        let mut owner = jar.connect(Role::Owner);
        owner.send(&Msg::Replay { from: 0 }).expect("replay");
        read_until(&mut owner, true, |s| s.contains("ready"));
        told(&mut owner, signals);
        owner.drop_connection();
        // One left later, which its jar does end: this one would have by then.
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut ends, owner) = line_told_to_end(dir.path(), &[]);
        owner.drop_connection();
        eventually("the other jar to go", || {
            ends.process.try_wait().expect("try_wait").is_some()
        });
        let program = jar.program.expect("the program's pid");
        assert!(running(program), "it was ended after {signals:?}");
    }
}
