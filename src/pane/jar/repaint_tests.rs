//! R12c's repaint after a gap, judged on the jar's evidence (#1497): the
//! program gets its own size back only once the jar says its PTY took the
//! size a row off, so a stalled owner's two sizes never reach the program as
//! one `SIGWINCH`.

use std::time::Duration;

use spyc_jar::proto::{JarSignal, Msg};

use super::ReplayGate;
use super::tests::host_in_fake_jar_with;

/// With no hold at all, the size still goes back only on the jar's word:
/// until the jar says its PTY took the size a row off, nothing more is sent
/// however much else the reader handles; once it says so, the size goes back.
#[test]
fn the_size_goes_back_only_once_the_jar_says_it_took_the_size_a_row_off() {
    let (mut jar, host) =
        host_in_fake_jar_with(std::process::id(), ReplayGate::open(), Duration::ZERO);
    // A gap: output from past what was handed over.
    jar.send(&Msg::Output {
        offset: 100,
        bytes: b"x".to_vec(),
    });
    assert_eq!(
        jar.next(),
        Msg::Resize {
            rows: 23,
            cols: 80,
            px_w: 0,
            px_h: 0
        },
        "premise: a gap gives the program its size a row off"
    );
    assert_eq!(jar.next(), Msg::Ack { offset: 101 });

    // The jar hasn't applied it yet: more output gets its ack and no more.
    jar.send(&Msg::Output {
        offset: 101,
        bytes: b"y".to_vec(),
    });
    assert_eq!(
        jar.next(),
        Msg::Ack { offset: 102 },
        "the size went back before the jar said its PTY took the size a row off"
    );

    jar.send(&Msg::Resized {
        offset: 102,
        rows: 23,
        cols: 80,
    });
    assert_eq!(
        jar.next(),
        Msg::Resize {
            rows: 24,
            cols: 80,
            px_w: 0,
            px_h: 0
        },
        "the size goes back once the jar took the one a row off"
    );
    drop(host);
    assert_eq!(
        jar.next(),
        Msg::Signal {
            signal: JarSignal::Kill as i32
        }
    );
}

/// A jar dropping events can drop its word that the PTY took the size a row
/// off: another gap while spyc waits for it starts the hold, so the program is
/// never left a row off. A word replayed from before the size went out starts
/// nothing.
#[test]
fn a_word_lost_in_a_gap_or_replayed_from_before_still_ends_the_repaint() {
    let (mut jar, host) =
        host_in_fake_jar_with(std::process::id(), ReplayGate::open(), Duration::ZERO);
    let resize = |rows, cols| Msg::Resize {
        rows,
        cols,
        px_w: 0,
        px_h: 0,
    };
    jar.send(&Msg::Output {
        offset: 100,
        bytes: b"x".to_vec(),
    });
    assert_eq!(jar.next(), resize(23, 80), "premise: a row off at the gap");
    assert_eq!(jar.next(), Msg::Ack { offset: 101 });
    jar.send(&Msg::Resized {
        offset: 100,
        rows: 23,
        cols: 80,
    });
    jar.send(&Msg::Output {
        offset: 101,
        bytes: b"y".to_vec(),
    });
    assert_eq!(
        jar.next(),
        Msg::Ack { offset: 102 },
        "a word from before the size went out started the hold"
    );

    // The jar's word went with the events of a second gap.
    jar.send(&Msg::Output {
        offset: 500,
        bytes: b"z".to_vec(),
    });
    assert_eq!(jar.next(), Msg::Ack { offset: 501 });
    assert_eq!(
        jar.next(),
        resize(24, 80),
        "a second gap, which may have dropped the word, gives the size back"
    );
    drop(host);
    assert_eq!(
        jar.next(),
        Msg::Signal {
            signal: JarSignal::Kill as i32
        }
    );
}

/// On a take-back, a word replayed from before this spyc took over starts
/// nothing, though it came after the gap: the jar's word counts from its head
/// at the takeover.
#[test]
fn a_word_replayed_from_before_the_takeover_starts_nothing() {
    let (mut jar, host) =
        host_in_fake_jar_with(std::process::id(), ReplayGate::until(1000), Duration::ZERO);
    let resized = |offset| Msg::Resized {
        offset,
        rows: 23,
        cols: 80,
    };
    jar.send(&Msg::Output {
        offset: 100,
        bytes: b"x".to_vec(),
    });
    assert!(
        matches!(jar.next(), Msg::Resize { rows: 23, .. }),
        "premise: a row off at the gap"
    );
    assert_eq!(jar.next(), Msg::Ack { offset: 101 });
    jar.send(&resized(600));
    jar.send(&Msg::Output {
        offset: 101,
        bytes: b"y".to_vec(),
    });
    assert_eq!(
        jar.next(),
        Msg::Ack { offset: 102 },
        "a word replayed from before the takeover started the hold"
    );
    jar.send(&resized(1000));
    assert!(
        matches!(jar.next(), Msg::Resize { rows: 24, .. }),
        "the size goes back on the jar's word from after the takeover"
    );
    drop(host);
    assert_eq!(
        jar.next(),
        Msg::Signal {
            signal: JarSignal::Kill as i32
        }
    );
}
