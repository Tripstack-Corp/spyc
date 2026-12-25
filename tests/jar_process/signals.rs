//! The signals an owner sends the program, whenever they come.

use super::*;

/// Issue #1343: a signal for the program sent after it started, but before it
/// leads a process group of its own, reaches it. The program's start pauses
/// there (`program-start`) while the owner sends `terminate`, and a ping's
/// answer says the jar has acted on it; let go, the program would print
/// `started` if the signal had been lost.
#[test]
fn a_signal_sent_before_the_program_has_its_own_group_reaches_it() {
    let pause = Pause::new(&["program-start"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &sh("echo started; exec sleep 100"));
    let mut owner = jar.connect(Role::Owner);
    let at = pause.reached("program-start");
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    owner.send(&Msg::Signal { signal: 2 }).expect("terminate");
    owner.send(&Msg::Ping { n: 1343 }).expect("ping");
    // The program's end may come before the pong: what comes first is kept,
    // not passed over.
    let exited = |s: &Seen| s.frames.iter().any(|f| matches!(f, Msg::Exited { .. }));
    let first = read_until(&mut owner, true, |s| {
        s.frames.contains(&Msg::Pong { n: 1343 })
    });
    drop(at);
    let seen = if exited(&first) {
        first
    } else {
        read_until(&mut owner, true, |s| s.contains("started") || exited(s))
    };
    assert!(
        !seen.contains("started"),
        "the program started after a terminate sent before it had its own group: the signal was lost"
    );
    let exited = seen.frames.iter().find(|f| matches!(f, Msg::Exited { .. }));
    assert!(
        matches!(
            exited,
            Some(Msg::Exited {
                code: 15,
                signaled: true
            })
        ),
        "the program ended by the terminate: {exited:?}"
    );
}

/// An owner's signal never goes to a program that ended after the jar looked.
/// `deliver_for` looks at the exit, then takes the state's lock to send, and
/// looks again: an exit recorded between the two would otherwise send the
/// signal to the reaped program's pid, which another process may have taken by
/// then. The jar stands between the look and the lock (`signal-looked`) while
/// the program ends; let go, the signal must be refused as for an ended
/// program, and sent nowhere.
#[test]
fn a_signal_for_a_program_that_ended_meanwhile_goes_nowhere() {
    use spyc_jar::proto::reason;
    let marks = tempfile::tempdir().expect("tempdir");
    let go = marks.path().join("go");
    let program = test_programs::ignores_terminate_until(&go);
    let pause = Pause::new(&["signal-looked"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &sh(&program));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    owner.send(&Msg::Signal { signal: 2 }).expect("terminate");
    let at = pause.reached("signal-looked");
    std::fs::write(&go, "").expect("let the program end");
    read_until(&mut owner, true, |s| {
        s.frames.iter().any(|f| matches!(f, Msg::Exited { .. }))
    });
    drop(at);
    owner.send(&Msg::Ping { n: 1474 }).expect("ping");
    let mut refused = false;
    let mut patience = Patience::new("the pong");
    loop {
        patience.tick(String::new);
        match owner.recv(Duration::from_millis(200)).expect("recv") {
            Some(Msg::Refused { reason: r, .. }) if r == reason::PROGRAM_EXITED => refused = true,
            Some(Msg::Pong { n: 1474 }) => break,
            _ => {}
        }
    }
    assert!(
        refused,
        "a signal for a program that ended after the jar looked was sent, not refused"
    );
}

/// Whether `pid` is still taken, by a process that runs or by one that ended
/// and isn't reaped: `running` says no of the second.
fn held(pid: u32) -> bool {
    let pid = nix::unistd::Pid::from_raw(i32::try_from(pid).expect("a pid"));
    nix::sys::signal::kill(pid, None).is_ok()
}

/// Issue #2083: a jar holds its program's pid, unreaped, until it has kept
/// the program's exit. A signal goes to that pid, or to the group of that
/// number, while no exit is kept, so a pid let go first could be another
/// process's by then. The jar stands between the exit's line in its record
/// and the exit it keeps (`program-noted`): the pid must still be the
/// program's. Once an owner is told the exit, the program is reaped.
#[test]
fn a_programs_pid_stays_held_until_its_exit_is_kept() {
    let pause = Pause::new(&["program-noted"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &sh("exit 3"));
    let at = pause.reached("program-noted");
    let said = spyc_jar::client::describe(&jar.socket).expect("describe");
    let record = std::fs::read_to_string(field(&said, "record")).unwrap_or_default();
    assert!(
        record.contains("exited with code 3"),
        "premise: the record says how the program ended: {record:?}"
    );
    assert!(
        said.iter().all(|(k, _)| k != "exit"),
        "premise: the exit isn't kept yet: {said:?}"
    );
    let program: u32 = field(&said, "program_pid").parse().expect("a pid");
    assert!(
        held(program),
        "the program's pid was let go before the jar kept its exit: a signal sent now goes to whoever has the pid"
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    drop(at);
    let seen = read_until(&mut owner, true, |s| {
        s.frames.iter().any(|f| matches!(f, Msg::Exited { .. }))
    });
    assert!(
        seen.frames.contains(&Msg::Exited {
            code: 3,
            signaled: false
        }),
        "the owner is told the program's exit: {:?}",
        seen.frames
    );
    assert!(
        !held(program),
        "the program's exit was told and the program never reaped"
    );
}

/// A jar at `point` of ending its program, its owner gone and its linger
/// run out, whose program ([`test_programs::leaves_a_job_in_its_group`])
/// ends while it stands there, its exit kept, and leaves a job in its
/// process group: a signal the jar sends that group once it goes on shows in
/// the job.
struct EndedMeanwhile {
    dir: tempfile::TempDir,
    jar: Jar,
    job: nix::unistd::Pid,
}

impl EndedMeanwhile {
    /// The jar let go on from `point` and ended, with how many hangups the
    /// job had taken before it was.
    fn at(point: &str) -> (Self, usize) {
        let dir = tempfile::tempdir().expect("tempdir");
        let program = test_programs::leaves_a_job_in_its_group(dir.path());
        let pause = Pause::new(&[point]);
        let mut jar = Jar::start_env(
            &pause.env(),
            &["--linger-ownerless-ms", "300"],
            &sh(&program),
        );
        let owner = jar.connect(Role::Owner);
        let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap_or_default();
        eventually("the job to listen", || {
            read("said").contains("ready") && read("job").ends_with('\n')
        });
        let job = nix::unistd::Pid::from_raw(read("job").trim().parse().expect("the job's pid"));
        owner.drop_connection();
        let at = pause.reached(point);
        std::fs::write(dir.path().join("go"), "").expect("let the program end");
        eventually("the jar to keep its program's exit", || {
            spyc_jar::client::describe(&jar.socket)
                .is_ok_and(|f| f.iter().any(|(k, _)| k == "exit"))
        });
        let mut ended = Self { dir, jar, job };
        // The terminal's own hangup, as its session's leader went, is in.
        assert!(
            ended.job_answers(1),
            "premise: the job outlives its program: it noted {:?}",
            ended.said()
        );
        let hangups = ended.hangups();
        drop(at);
        assert!(ended.jar.ended(), "the jar ends, its program gone");
        (ended, hangups)
    }

    fn said(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("said")).unwrap_or_default()
    }

    fn hangups(&self) -> usize {
        self.said().lines().filter(|l| *l == "hup").count()
    }

    /// Whether the job takes its `nth` `SIGUSR1`, or has gone. A shell
    /// takes the signals it has waiting lowest first, so a hangup sent before
    /// is noted before.
    fn job_answers(&self, nth: usize) -> bool {
        let sent = nix::sys::signal::kill(self.job, nix::sys::signal::Signal::SIGUSR1);
        let mut patience = Patience::new("the job's answer");
        while sent.is_ok() && nix::sys::signal::kill(self.job, None).is_ok() {
            if self.said().lines().filter(|l| *l == "usr1").count() >= nth {
                return true;
            }
            patience.tick(|| self.said());
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

/// The job above goes on when a second signal comes while it notes the
/// first: busybox's `sh` can take the note for failed then, and the job
/// ended itself. Its notes go to a full pipe here, so it stands in the
/// hangup's until the second signal is in. The hangup goes to its group, as a
/// terminal's does, and ends its `sleep` with it; one that comes between two
/// sleeps shows nothing, so there are three.
#[cfg(target_os = "linux")]
#[test]
fn a_job_signalled_while_it_notes_a_hangup_goes_on() {
    use nix::sys::signal::{Signal, kill, killpg};
    use std::io::{Read as _, Write as _};
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::os::unix::process::CommandExt as _;

    let dir = tempfile::tempdir().expect("tempdir");
    let fifo = dir.path().join("said");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo");
    // Open both ways, so neither end waits for the other.
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).expect("the flag"))
        .open(&fifo)
        .expect("open the pipe");
    let mut program = Command::new("/bin/sh")
        .args(["-c", &test_programs::leaves_a_job_in_its_group(dir.path())])
        .stdin(Stdio::null())
        .process_group(0)
        .fork_spawn()
        .expect("the program starts");
    let group = nix::unistd::Pid::from_raw(i32::try_from(program.id()).expect("a pid"));

    let mut said = String::new();
    let mut heard = |pipe: &mut std::fs::File, line: &str| {
        let mut buf = [0; 4096];
        while let Ok(n) = pipe.read(&mut buf) {
            said.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        said.lines().filter(|l| l.trim_start() == line).count()
    };
    eventually("the job to listen", || heard(&mut pipe, "ready") == 1);
    let noted = dir.path().join("job");
    eventually("the job's pid", || {
        std::fs::read_to_string(&noted).is_ok_and(|p| p.ends_with('\n'))
    });
    let pid: u32 = std::fs::read_to_string(&noted)
        .ok()
        .and_then(|p| p.trim().parse().ok())
        .expect("the job's pid");
    let job = nix::unistd::Pid::from_raw(i32::try_from(pid).expect("a pid"));

    for nth in 1..=3 {
        for blanks in [[b' '; 4096].as_slice(), b" "] {
            while pipe.write(blanks).is_ok() {}
        }
        killpg(group, Signal::SIGHUP).expect("the hangup");
        eventually("the job to note the hangup", || {
            std::fs::read_link(format!("/proc/{pid}/fd/1")).is_ok_and(|to| to == fifo)
        });
        kill(job, Signal::SIGUSR1).expect("the second signal");
        eventually("the second signal to be in", || !usr1_waits(pid));
        eventually("the job's answer, or its end", || {
            heard(&mut pipe, "usr1") >= nth || !running(pid)
        });
        assert!(
            running(pid),
            "the job ended itself on signal {nth} sent as it noted a hangup"
        );
    }
    std::fs::write(dir.path().join("go"), "").expect("let the program end");
    program.wait().expect("the program ends");
}

/// Whether a `SIGUSR1` sent to `pid` is still to be delivered.
#[cfg(target_os = "linux")]
fn usr1_waits(pid: u32) -> bool {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    status
        .lines()
        .filter_map(|l| l.strip_prefix("SigPnd:").or(l.strip_prefix("ShdPnd:")))
        .filter_map(|set| u64::from_str_radix(set.trim(), 16).ok())
        .any(|set| set & (1 << (nix::sys::signal::Signal::SIGUSR1 as u32 - 1)) != 0)
}

/// Issue #2083: a jar that ends its program once its linger has run out
/// sends the hangup only while it holds the program's pid. The program ends
/// just before (`end-begins`), its exit kept and its pid let go, so the
/// hangup must go nowhere.
#[test]
fn a_program_that_ended_as_its_linger_ran_out_is_sent_no_hangup() {
    let (ended, before) = EndedMeanwhile::at("end-begins");
    assert!(ended.job_answers(2), "the job a program left was killed");
    assert_eq!(
        ended.hangups(),
        before,
        "a hangup went to the group of a program that had ended and been reaped"
    );
}

/// Issue #2083: nor is the kill sent, that a program gets two seconds after
/// the hangup, when it ended between the jar's last look and the kill
/// (`end-kills`).
#[test]
fn a_program_that_ended_in_its_grace_is_sent_no_kill() {
    let (ended, _) = EndedMeanwhile::at("end-kills");
    assert!(
        ended.job_answers(2),
        "a kill went to the group of a program that had ended and been reaped"
    );
}
