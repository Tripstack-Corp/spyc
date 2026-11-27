//! The terminal's answers to a jarred program's queries after an adoption
//! (the 3.0 review, C7): a query the replay holds is never answered a second
//! time, however long the parser takes to reach it, and a query the program
//! asks at once, with nothing to replay, is answered.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::sync::Arc;
    use std::time::Duration;

    use spyc_jar::proto::Msg;

    use super::super::link::ReplayGate;
    use super::super::tests::{FakeJar, host_in_fake_jar_gated};
    use crate::pane::engine::Engine;
    use crate::pane::{Pane, PaneEngine};

    /// A query the terminal answers with a line ending `c`.
    const DEVICE: &[u8] = b"\x1b[c";
    /// A query the terminal answers with a line ending `R`.
    const CURSOR: &[u8] = b"\x1b[6n";

    /// A pane around `host`, its engine parsing on its own worker.
    fn pane_around(host: crate::pane::pty_host::PtyHost) -> Pane {
        Pane::adopt(
            host,
            <PaneEngine as Engine>::new(24, 80, 1000),
            Arc::new(|| {}),
        )
    }

    /// The next answer the program is sent.
    fn next_reply(jar: &FakeJar) -> Vec<u8> {
        loop {
            if let Msg::Reply { bytes } = jar.next() {
                return bytes;
            }
        }
    }

    /// C7: a replayed query still in the parser's queue when any grace a
    /// clock could give has passed is not answered again. The test holds the
    /// parser while the replay is handed over (acknowledged) and two seconds
    /// beyond, as a loaded machine would; then a live query follows it. The
    /// parser answers in order, so the first answer the program gets must
    /// be the live query's.
    #[test]
    #[ignore = "red until #1432: fix/jar-reply-gate-1432"]
    fn a_replayed_query_still_in_the_parser_is_not_answered_again() {
        let head = DEVICE.len() as u64;
        let (mut jar, host) = host_in_fake_jar_gated(std::process::id(), ReplayGate::until(head));
        let pane = pane_around(host);
        pane.with_screen(|_| {
            jar.send(&Msg::Output {
                offset: 0,
                bytes: DEVICE.to_vec(),
            });
            while !matches!(jar.next(), Msg::Ack { offset } if offset >= head) {}
            std::thread::sleep(Duration::from_secs(2));
        });
        jar.send(&Msg::Output {
            offset: head,
            bytes: CURSOR.to_vec(),
        });
        let first = next_reply(&jar);
        assert!(
            first.ends_with(b"R") && !String::from_utf8_lossy(&first).contains('c'),
            "the replayed query was answered again: {:?}",
            String::from_utf8_lossy(&first)
        );
    }

    /// C7: after an adoption with nothing to replay (the jar's head at the
    /// snapshot's offset), a query the program asks at once is answered.
    #[test]
    #[ignore = "red until #1432: fix/jar-reply-gate-1432"]
    fn a_query_asked_at_once_with_nothing_to_replay_is_answered() {
        let (mut jar, host) = host_in_fake_jar_gated(std::process::id(), ReplayGate::until(0));
        let _pane = pane_around(host);
        jar.send(&Msg::Output {
            offset: 0,
            bytes: CURSOR.to_vec(),
        });
        let reply = next_reply(&jar);
        assert!(
            reply.ends_with(b"R"),
            "{:?}",
            String::from_utf8_lossy(&reply)
        );
    }

    /// C7: the jar coalesces adjacent output into one frame, so the replay's
    /// last bytes and what the program printed during the takeover can come
    /// in one frame. The replayed query in it is not answered again; the
    /// live one is.
    #[test]
    #[ignore = "red until #1432: fix/jar-reply-gate-1432"]
    fn a_frame_spanning_the_takeover_answers_only_the_live_query() {
        let head = DEVICE.len() as u64;
        let (mut jar, host) = host_in_fake_jar_gated(std::process::id(), ReplayGate::until(head));
        let _pane = pane_around(host);
        jar.send(&Msg::Output {
            offset: 0,
            bytes: [DEVICE, CURSOR].concat(),
        });
        let first = next_reply(&jar);
        assert!(
            first.ends_with(b"R") && !String::from_utf8_lossy(&first).contains('c'),
            "the replayed query was answered again: {:?}",
            String::from_utf8_lossy(&first)
        );
    }
}
