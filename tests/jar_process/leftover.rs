//! A program that ends while a process it started still holds its terminal,
//! on Linux: macOS revokes a terminal whose session leader has gone.

use super::*;

/// The pid a program printed as `bg=PID`, killed when the test is done.
struct Leftover(u32);

impl Drop for Leftover {
    fn drop(&mut self) {
        if let Some(pid) = i32::try_from(self.0)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
    }
}

/// The pid the program prints as `bg=PID`, read by its `owner`.
fn job_of(owner: &mut Client) -> u32 {
    let seen = read_until(owner, true, |s| {
        s.contains("bg=") && s.text.ends_with(b"\n")
    });
    let text = String::from_utf8_lossy(&seen.text).into_owned();
    text.split("bg=")
        .nth(1)
        .and_then(|r| r.split_whitespace().next())
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("no pid in {text:?}"))
}

/// The program's exit, as its `owner` is sent it. It pings as it waits, as
/// spyc's does, so its lease holds.
fn exit_of(owner: &mut Client) -> Msg {
    let mut patience = Patience::new("the program's exit while the leftover holds the terminal");
    let mut n = 0;
    loop {
        patience.tick(String::new);
        n += 1;
        owner.send(&Msg::Ping { n }).expect("ping");
        match owner.recv(Duration::from_millis(200)).expect("recv") {
            Some(m @ Msg::Exited { .. }) => return m,
            Some(Msg::Output { offset, bytes }) => owner
                .send(&Msg::Ack {
                    offset: offset + bytes.len() as u64,
                })
                .expect("ack"),
            _ => {}
        }
    }
}

/// A program that exits while a process it started in a group of its own still
/// holds the PTY's slave is reported ended to its owner at once, the leftover
/// can be signalled through the jar, and a capture's jar, which keeps its exit
/// until read, ends once it is read. On Linux nothing revokes the terminal, so
/// a jar that waits for end-of-file waits for the leftover (#1443).
#[test]
fn a_program_that_leaves_a_process_on_its_terminal_is_reported_ended() {
    let mut jar = Jar::keeping_its_exit(&[], &sh(&test_programs::leaves_a_job_on_its_terminal()));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let bg = job_of(&mut owner);
    let _leftover = Leftover(bg);
    let exited = exit_of(&mut owner);
    assert!(
        matches!(
            exited,
            Msg::Exited {
                code: 3,
                signaled: false
            }
        ),
        "{exited:?}"
    );
    assert!(running(bg), "premise: the leftover still runs");
    owner.send(&Msg::Signal { signal: 3 }).expect("kill");
    eventually("the leftover's end, by a kill sent through the jar", || {
        !running(bg)
    });
    owner.send(&Msg::AckExit).expect("collect the exit");
    assert!(jar.ended(), "a capture's jar outlived its collected exit");
}

/// A shell hung up on ends its own jobs, and leaves those the user disowned or
/// began with `nohup`. The kill a close sends behind the hangup can reach the
/// jar once the shell has ended: it is for the shell, so it ends nothing.
#[cfg(target_os = "linux")]
#[test]
fn a_kill_behind_a_hangup_ends_nothing_that_the_program_left() {
    a_kill_ends_nothing_left_behind(spyc_jar::proto::JarSignal::Hangup);
}

/// Nor behind a terminate, which is what a close asks any other program with: one
/// that takes about its quarter of a second to clean up ends as the kill comes.
#[cfg(target_os = "linux")]
#[test]
fn a_kill_behind_a_terminate_ends_nothing_that_the_program_left() {
    a_kill_ends_nothing_left_behind(spyc_jar::proto::JarSignal::Terminate);
}

/// A program that `ask` ends leaves a job, which the kill sent then doesn't reach.
#[cfg(target_os = "linux")]
fn a_kill_ends_nothing_left_behind(ask: spyc_jar::proto::JarSignal) {
    use spyc_jar::proto::{JarSignal, reason};
    let program = test_programs::leaves_a_job_when_told_to_end();
    let mut jar = Jar::keeping_its_exit(&[], &sh(&program));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let bg = job_of(&mut owner);
    let _leftover = Leftover(bg);
    let signal = ask as i32;
    owner.send(&Msg::Signal { signal }).expect("ask it to end");
    let exited = exit_of(&mut owner);
    assert!(
        matches!(exited, Msg::Exited { code: 3, .. }),
        "premise: {ask:?} ended it: {exited:?}"
    );
    assert!(running(bg), "premise: its job runs on");

    let signal = JarSignal::Kill as i32;
    owner.send(&Msg::Signal { signal }).expect("kill");
    owner.send(&Msg::Ping { n: u64::MAX }).expect("ping");
    let mut refused = false;
    let mut patience = Patience::new("the pong");
    loop {
        patience.tick(String::new);
        match owner.recv(Duration::from_millis(200)).expect("recv") {
            Some(Msg::Refused { reason: r, .. }) => refused |= r == reason::PROGRAM_EXITED,
            Some(Msg::Pong { n: u64::MAX }) => break,
            _ => {}
        }
    }
    assert!(refused, "the kill was sent to what the program left");
    assert!(running(bg), "the job its program left was killed");
    owner.send(&Msg::AckExit).expect("collect the exit");
    assert!(jar.ended(), "the jar outlived its collected exit");
}

/// Nor does the kill over the next connection, which may be for the same end: a close
/// or a restart whose connection failed ends the program over another.
#[cfg(target_os = "linux")]
#[test]
fn an_end_over_another_connection_ends_nothing_that_the_program_left() {
    use spyc_jar::proto::JarSignal::{Hangup, Kill, Terminate};
    for ask in [Hangup, Terminate] {
        let program = test_programs::leaves_a_job_when_told_to_end();
        let mut jar = Jar::keeping_its_exit(&[], &sh(&program));
        let bg = asked_and_let_go(&mut jar, ask);
        let _leftover = Leftover(bg);
        let mut next = jar.connect(Role::Owner);
        let signal = Kill as i32;
        next.send(&Msg::Signal { signal }).expect("signal");
        recv_matching(&mut next, |m| matches!(m, Msg::Refused { .. }));
        assert!(running(bg), "a kill behind {ask:?} ended its job");
    }
}

/// The job of `jar`'s program, which its first owner asked to end with `ask` and saw
/// end, and then went without collecting the exit.
#[cfg(target_os = "linux")]
fn asked_and_let_go(jar: &mut Jar, ask: spyc_jar::proto::JarSignal) -> u32 {
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let bg = job_of(&mut owner);
    let signal = ask as i32;
    owner.send(&Msg::Signal { signal }).expect("ask it to end");
    exit_of(&mut owner);
    owner.drop_connection();
    eventually("the first connection's lease to end", || {
        described(jar, "owner") != "connected"
    });
    bg
}

/// But a hangup sent then is another end, meant for what is left: the one that asks
/// what to do with a jar no tab has hangs up on it.
#[cfg(target_os = "linux")]
#[test]
fn a_hangup_of_a_later_owner_reaches_what_the_program_left() {
    use spyc_jar::proto::JarSignal::{Hangup, Terminate};
    for ask in [Hangup, Terminate] {
        let program = test_programs::leaves_a_job_when_told_to_end();
        let mut jar = Jar::keeping_its_exit(&[], &sh(&program));
        let bg = asked_and_let_go(&mut jar, ask);
        let _leftover = Leftover(bg);
        assert!(running(bg), "premise: its job runs on");
        let next = jar.connect(Role::Owner);
        let signal = Hangup as i32;
        next.send(&Msg::Signal { signal }).expect("signal");
        eventually("what it left to end", || !running(bg));
    }
}

/// And a program that outlived the ask, and ended by itself long after, has what it
/// left killed as one that nobody asked does.
#[cfg(target_os = "linux")]
#[test]
fn a_kill_long_after_the_ask_ends_what_the_program_left() {
    use spyc_jar::proto::JarSignal::{Hangup, Kill, Terminate};
    for ask in [Hangup, Terminate] {
        let dir = tempfile::tempdir().expect("tempdir");
        let program = test_programs::leaves_a_job_deaf_to_asks(dir.path());
        let long = std::path::Path::new("0");
        let mut jar = Jar::spawn_with(
            None,
            &[("SPYC_JAR_ASK_HOLDS_MS", long)],
            None,
            &[],
            &sh(&program),
            Some(spyc_jar::cli::UNTIL_READ),
        );
        let mut owner = jar.connect(Role::Owner);
        owner.send(&Msg::Replay { from: 0 }).expect("replay");
        let bg = job_of(&mut owner);
        let _leftover = Leftover(bg);
        let signal = ask as i32;
        owner.send(&Msg::Signal { signal }).expect("ask it to end");
        owner.send(&Msg::Ping { n: u64::MAX }).expect("ping");
        recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: u64::MAX }));
        dir.close().expect("have it end");
        exit_of(&mut owner);
        assert!(running(bg), "premise: its job runs on");
        for signal in [Terminate, Kill] {
            let signal = signal as i32;
            owner.send(&Msg::Signal { signal }).expect("signal");
        }
        eventually("what it left to end", || !running(bg));
    }
}

/// A program that ended by itself was asked nothing: a terminate sent then goes to
/// what it left, and so does the kill behind it.
#[cfg(target_os = "linux")]
#[test]
fn a_kill_behind_a_terminate_that_came_after_the_end_ends_what_is_left() {
    let program = "set -m; (trap '' TERM; exec tail -f /dev/null) & echo \"bg=$!\"; exit 3";
    let mut jar = Jar::keeping_its_exit(&[], &sh(program));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let bg = job_of(&mut owner);
    let _leftover = Leftover(bg);
    exit_of(&mut owner);
    for signal in [2, 3] {
        owner.send(&Msg::Signal { signal }).expect("signal");
    }
    eventually("what it left to end", || !running(bg));
}

/// One who takes the program back and types to it has it as their own: a program
/// that outlived the first owner's hangup and ended by itself since has what it left
/// ended, as any other's is.
#[cfg(target_os = "linux")]
#[test]
fn a_kill_of_a_later_owner_ends_what_the_program_left() {
    let program = "trap '' HUP; set -m; tail -f /dev/null & echo \"bg=$!\"; read -r line; exit 3";
    let mut jar = Jar::keeping_its_exit(&[], &sh(program));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let bg = job_of(&mut owner);
    let _leftover = Leftover(bg);
    let signal = spyc_jar::proto::JarSignal::Hangup as i32;
    owner.send(&Msg::Signal { signal }).expect("hang up");
    owner.send(&Msg::Ping { n: u64::MAX }).expect("ping");
    recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: u64::MAX }));
    owner.drop_connection();
    eventually("the first owner's lease to end", || {
        described(&jar, "owner") != "connected"
    });

    let mut next = jar.connect(Role::Owner);
    next.send(&Msg::Replay { from: 0 }).expect("replay");
    let bytes = b"go\n".to_vec();
    next.send(&Msg::Input { bytes }).expect("type a line");
    exit_of(&mut next);
    assert!(running(bg), "premise: its job runs on");
    let signal = spyc_jar::proto::JarSignal::Kill as i32;
    next.send(&Msg::Signal { signal }).expect("kill");
    eventually("what it left to end", || !running(bg));
}
