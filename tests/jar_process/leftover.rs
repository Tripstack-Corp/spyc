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

/// Review finding B5 (issue #1443), Linux: a program that exits while a
/// process it started in a group of its own still holds the PTY's slave is
/// reported ended to its owner at once, the leftover can be signalled through
/// the jar, and a capture's jar, which keeps its exit until read, ends once
/// it is read. On Linux nothing revokes the terminal, so a jar that waits for
/// end-of-file waits for the leftover.
#[test]
#[ignore = "red until #1443 B5 (fix/jar-leftover-1443)"]
fn a_program_that_leaves_a_process_on_its_terminal_is_reported_ended() {
    let mut jar = Jar::keeping_its_exit(&[], &sh("set -m; sleep 300 & echo \"bg=$!\"; exit 3"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_until(&mut owner, true, |s| {
        s.contains("bg=") && s.text.ends_with(b"\n")
    });
    let text = String::from_utf8_lossy(&seen.text).into_owned();
    let bg: u32 = text
        .split("bg=")
        .nth(1)
        .and_then(|r| r.split_whitespace().next())
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("no pid in {text:?}"));
    let _leftover = Leftover(bg);
    // Pinging as it waits, as spyc's owner does, so its lease holds.
    let until = Instant::now() + WAIT;
    let (mut exited, mut n) = (None, 0);
    while exited.is_none() {
        assert!(
            Instant::now() < until,
            "no exited within {WAIT:?} while the leftover holds the terminal"
        );
        n += 1;
        owner.send(&Msg::Ping { n }).expect("ping");
        match owner.recv(Duration::from_millis(200)).expect("recv") {
            Some(m @ Msg::Exited { .. }) => exited = Some(m),
            Some(Msg::Output { offset, bytes }) => owner
                .send(&Msg::Ack {
                    offset: offset + bytes.len() as u64,
                })
                .expect("ack"),
            _ => {}
        }
    }
    let exited = exited.as_ref();
    assert!(
        matches!(
            exited,
            Some(Msg::Exited {
                code: 3,
                signaled: false
            })
        ),
        "{exited:?}"
    );
    assert!(running(bg), "premise: the leftover still runs");
    owner.send(&Msg::Signal { signal: 3 }).expect("kill");
    eventually("the leftover's end, by a kill sent through the jar", || {
        !running(bg)
    });
    owner.send(&Msg::AckExit).expect("collect the exit");
    assert!(
        jar.ended_within(WAIT),
        "a capture's jar outlived its collected exit"
    );
}
