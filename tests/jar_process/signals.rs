//! The signals an owner sends the program (R3), whenever they come.

use super::*;

/// Issue #1343: a signal for the program sent after it started, but before it
/// leads a process group of its own, reaches it. The program's start pauses
/// there (`program-start`) while the owner sends `terminate`, and a ping's
/// answer says the jar has acted on it; let go, the program would print
/// `started` if the signal had been lost.
#[test]
#[ignore = "red until #1343 (fix/jar-signal-gap-1343)"]
fn a_signal_sent_before_the_program_has_its_own_group_reaches_it() {
    let pause = Pause::new(&["program-start"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &sh("echo started; exec sleep 100"));
    let mut owner = jar.connect(Role::Owner);
    let at = pause.reached("program-start");
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    owner.send(&Msg::Signal { signal: 2 }).expect("terminate");
    owner.send(&Msg::Ping { n: 1343 }).expect("ping");
    recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: 1343 }));
    drop(at);
    let seen = read_until(&mut owner, true, |s| {
        s.contains("started") || s.frames.iter().any(|f| matches!(f, Msg::Exited { .. }))
    });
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
