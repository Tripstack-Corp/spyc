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
