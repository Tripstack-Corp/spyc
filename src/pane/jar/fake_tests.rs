//! The fake jar stands for a real one: here, for a jar that is killed.

use std::time::Duration;

use spyc_jar::client::Client;
use spyc_jar::proto::{JarSignal, Msg, Role};

use super::fake::{WAIT, fake_jar_with, host_in_fake_jar};

/// How long the bare outbox waits with nothing to send before it pings:
/// past the test's run, so it writes only what the test sends.
const NO_PING: Duration = Duration::from_secs(3600);
/// How long a write, and the close, wait on the jar: past the test's run.
const STALL: Duration = Duration::from_secs(60);
/// How often a test looks for the connection's end, under the hang guard.
const LOOK_AGAIN: Duration = Duration::from_millis(10);

/// #2187: a fake jar that vanished takes no frame its owner sends after, as
/// a killed jar takes none: its connection is closed at every end, and the
/// write fails. macOS takes every write on a connection whose other end
/// only shut it down, without a word, so the owner of a fake jar that did
/// that read each frame sent after as taken.
#[test]
fn a_vanished_fake_jar_takes_no_frame_sent_after() {
    let (jar, (_rx, out)) = fake_jar_with(std::process::id(), 0, |socket| {
        let (client, _welcome) =
            Client::connect(socket, Role::Owner, WAIT, b"token").expect("the fake jar answers");
        let (rx, out) = client
            .split_queued(NO_PING, STALL)
            .expect("the connection's outbox");
        out.send(&Msg::Replay { from: 0 })
            .expect("the replay asked for");
        (rx, out)
    });
    jar.vanish();
    out.send(&Msg::SetInfo {
        key: "spyc-test-after".into(),
        value: "sent after the jar went".into(),
    })
    .expect("queued: nothing was written since the jar went");
    let unsent = out.close_and_wait(STALL);
    assert!(
        !unsent.is_empty(),
        "a frame sent after the jar went was taken"
    );
}

/// How many `kind` frames `signals`' jar hasn't taken.
fn untaken(signals: &super::Signals, msg: &Msg) -> usize {
    let kind = spyc_jar::proto::encode(msg)[4];
    let mut kinds = signals.queued_kinds();
    kinds.retain(|&k| k == kind);
    kinds.len()
}

/// #2206: the loop tells each jar what its tab holds on every pass, and a
/// connection that has ended takes nothing any more: what the jar never took
/// names each thing it wasn't told once, not once a pass.
#[test]
fn a_jar_that_went_is_told_each_thing_once() {
    let (jar, host) = host_in_fake_jar(std::process::id());
    let signals = host.jar_signals().expect("premise: a jar");
    jar.vanish();
    crate::patience::until("the connection's writer to end", LOOK_AGAIN, || {
        signals.send(JarSignal::Interrupt).is_err()
    });
    for _ in 0..100 {
        host.tell_jar(&[("label", "renamed")]);
    }
    let set_info = Msg::SetInfo {
        key: String::new(),
        value: String::new(),
    };
    assert_eq!(
        untaken(&signals, &set_info),
        1,
        "the label the jar was never told"
    );
}

/// #2206: a tab whose program has ended is resized with the others, and
/// that is nothing its jar should have taken: a quit has nothing to say of
/// it.
#[test]
fn a_resize_after_the_program_ended_is_not_said_as_never_taken() {
    let (mut jar, mut host) = host_in_fake_jar(std::process::id());
    let signals = host.jar_signals().expect("premise: a jar");
    jar.send(&Msg::Exited {
        code: 0,
        signaled: false,
    });
    while !matches!(jar.next(), Msg::AckExit) {}
    jar.vanish();
    for cols in [81, 82, 83] {
        let _ = host.resize(24, cols);
    }
    let size = Msg::Resize {
        rows: 24,
        cols: 83,
        px_w: 0,
        px_h: 0,
    };
    assert_eq!(
        untaken(&signals, &size),
        0,
        "a size waits for a jar whose program had ended"
    );
}
