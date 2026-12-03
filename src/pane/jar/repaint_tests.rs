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
