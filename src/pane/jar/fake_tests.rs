//! The fake jar stands for a real one: here, for a jar that is killed.

use std::time::Duration;

use spyc_jar::client::Client;
use spyc_jar::proto::{Msg, Role};

use super::fake::{WAIT, fake_jar_with};

/// How long the bare outbox waits with nothing to send before it pings:
/// past the test's run, so it writes only what the test sends.
const NO_PING: Duration = Duration::from_secs(3600);
/// How long a write, and the close, wait on the jar: past the test's run.
const STALL: Duration = Duration::from_secs(60);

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

/// #2207: nor does one that hung up. It fails on macOS alone, as #2187 did.
#[test]
fn a_hung_up_fake_jar_takes_no_frame_sent_after() {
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
    jar.hang_up();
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
