//! The signals an owner sends the program (R3), whenever they come.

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

/// Round 7 of slice J's refuter, a later note: an owner's signal never goes
/// to a program that ended after the jar looked. `deliver_for` looked at the
/// exit, then took the state's lock to send; an exit recorded between the
/// two sent the signal to the reaped program's pid, which another process
/// may have taken by then. The jar stands between the look and the lock
/// (`signal-looked`) while the program ends; let go, the signal must be
/// refused as for an ended program, and sent nowhere.
#[test]
fn a_signal_for_a_program_that_ended_meanwhile_goes_nowhere() {
    use spyc_jar::proto::reason;
    let marks = tempfile::tempdir().expect("tempdir");
    let go = marks.path().join("go");
    let program = format!(
        "trap '' TERM; while [ ! -e {go} ]; do sleep 0.05; done; echo bye",
        go = go.display()
    );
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
