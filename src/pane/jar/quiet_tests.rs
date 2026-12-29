//! What spyc sends a jar for output that comes in small pieces (#2834).

use spyc_jar::proto::Msg;

use super::fake::host_in_fake_jar;
use crate::pane::pty_host::PtyEvent;

/// How often a test looks at how far the reader is.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_millis(5);

/// A program with a spinner prints a few bytes at a time. Each answer goes
/// over the link when the jar is on another host, and the jar needs one only
/// well before its window is full: pieces that come close together share it.
#[test]
fn pieces_that_come_together_share_an_answer() {
    const PIECES: u64 = 64;
    let (mut jar, mut host) = host_in_fake_jar(std::process::id());
    for offset in 0..PIECES {
        jar.send(&Msg::Output {
            offset,
            bytes: b"x".to_vec(),
        });
    }
    let rx = host.event_rx.take().expect("the host's output");
    let mut read = 0;
    while read < PIECES {
        match rx.recv().expect("the host's output goes on") {
            PtyEvent::Bytes(b) => read += b.len() as u64,
            PtyEvent::Closed => panic!("the output ended at {read}"),
        }
    }
    let mut answers = 0;
    loop {
        if let Msg::Ack { offset } = jar.next() {
            answers += 1;
            if offset == PIECES {
                break;
            }
        }
    }
    assert!(
        answers <= PIECES / 8,
        "{answers} answers to {PIECES} pieces of one byte"
    );
}

/// A jar told of output late would hold it for whoever takes the tab next:
/// what is unanswered as the program ends is answered before the exit is.
#[test]
fn an_exit_is_answered_after_all_the_output_is() {
    let (mut jar, host) = host_in_fake_jar(std::process::id());
    for offset in 0..2 {
        jar.send(&Msg::Output {
            offset,
            bytes: b"x".to_vec(),
        });
    }
    jar.send(&Msg::Exited {
        code: 0,
        signaled: false,
    });
    let mut through = 0;
    loop {
        match jar.next() {
            Msg::Ack { offset } => through = offset,
            Msg::AckExit => break,
            _ => {}
        }
    }
    assert_eq!(through, 2);
    drop(host);
}

/// spyc lets a tab go with a piece unanswered: the jar hears of it first.
#[test]
fn a_connection_let_go_answers_what_it_read() {
    let (mut jar, mut host) = host_in_fake_jar(std::process::id());
    let rx = host.event_rx.take().expect("the host's output");
    for offset in 0..2 {
        jar.send(&Msg::Output {
            offset,
            bytes: b"x".to_vec(),
        });
        match rx.recv().expect("the host's output goes on") {
            PtyEvent::Bytes(b) => assert_eq!(b, b"x"),
            PtyEvent::Closed => panic!("the output ended"),
        }
    }
    // The reader is past the second piece once it has the foreground after it.
    jar.send(&Msg::Foreground { pgid: 77 });
    crate::patience::until(
        "the reader to pass the second piece",
        LOOK_EVERY,
        || {
            host.jar_signals()
                .is_some_and(|s| s.0.fg.load(std::sync::atomic::Ordering::Relaxed) == 77)
        },
    );
    host.jar_signals()
        .expect("a tab in a jar")
        .0
        .close_and_wait(super::fake::WAIT);
    let through = jar
        .rest()
        .into_iter()
        .filter_map(|m| match m {
            Msg::Ack { offset } => Some(offset),
            _ => None,
        })
        .max();
    assert_eq!(through, Some(2));
}
