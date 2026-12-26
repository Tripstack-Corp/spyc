//! A draw reads the pane's screen as it was at one moment, while the worker
//! goes on parsing: the engine's lock is held to copy what changed, not for
//! the reading.

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use spyc_jar::proto::Msg;

use super::engine::{Engine as _, TerminalScreen};
use super::jar::fake::{FakeJar, host_in_fake_jar};
use super::{Pane, PaneEngine};

const ROWS: u16 = 24;

fn pane() -> (FakeJar, Pane) {
    let (jar, host) = host_in_fake_jar(1);
    let engine = PaneEngine::new(ROWS, 80, 100);
    (jar, Pane::adopt(host, engine, Arc::new(|| {})))
}

/// Every row reads `word`, and the cursor ends on the last.
fn screenful(word: &str) -> String {
    let mut out = String::new();
    for row in 1..=ROWS {
        let _ = write!(out, "\x1b[{row};1H\x1b[K{word}");
    }
    out
}

/// The program prints `text`, and the worker has parsed it.
fn prints(jar: &mut FakeJar, pane: &Pane, offset: &mut u64, text: &str) {
    let seen = pane.parser_gen.load(Ordering::Acquire);
    jar.send(&Msg::Output {
        offset: *offset,
        bytes: text.as_bytes().to_vec(),
    });
    *offset += text.len() as u64;
    crate::patience::until("the output parsed", Duration::from_millis(1), || {
        pane.parser_gen.load(Ordering::Acquire) > seen
    });
}

fn row(screen: &impl TerminalScreen, row: u16) -> String {
    let mut out = String::new();
    screen.read_row(row, |_, _, text| out.push_str(text));
    out
}

/// Whoever reads a frame doesn't hold the engine: it can be had, once the
/// worker's own short looks at it are over.
fn engine_is_free(pane: &Pane) {
    crate::patience::until(
        "the engine let go while a frame is read",
        Duration::from_millis(1),
        || pane.parser.try_lock().is_ok(),
    );
}

#[test]
fn output_parsed_while_a_frame_is_read_is_not_in_it() {
    let (mut jar, pane) = pane();
    let mut offset = 0;
    prints(&mut jar, &pane, &mut offset, &screenful("old"));
    pane.with_frame(|frame| {
        assert_eq!(row(frame, 0), "old");
        engine_is_free(&pane);
        let new = format!("{}\x1b[?25l\x1b[?1049h\x1b[2;2H", screenful("new"));
        prints(&mut jar, &pane, &mut offset, &new);
        for r in 0..ROWS {
            assert_eq!(row(frame, r), "old", "row {r}");
        }
        assert_eq!(frame.cursor_position(), (ROWS - 1, 3));
        assert!(!frame.hide_cursor() && !frame.alternate_screen());
    });
    pane.with_frame(|frame| {
        assert_eq!(row(frame, 0), "", "the alternate screen");
        assert_eq!(frame.cursor_position(), (1, 1));
        assert!(frame.hide_cursor() && frame.alternate_screen());
    });
    prints(&mut jar, &pane, &mut offset, "\x1b[?1049l");
    pane.with_frame(|frame| {
        for r in 0..ROWS {
            assert_eq!(row(frame, r), "new", "row {r}");
        }
    });
}

/// The grid may change shape under a frame being read, and the frame keeps
/// its own.
#[test]
fn a_resize_while_a_frame_is_read_leaves_it_whole() {
    let (mut jar, pane) = pane();
    let mut offset = 0;
    prints(&mut jar, &pane, &mut offset, &screenful("old"));
    for size in [(6, 20), (40, 120), (ROWS, 80)] {
        let before = pane.with_frame(TerminalScreen::size);
        pane.with_frame(|frame| {
            engine_is_free(&pane);
            pane.lock_parser().screen_mut().set_size(size.0, size.1);
            assert_eq!(frame.size(), before);
            for r in 0..before.0 {
                let mut cells = 0;
                frame.read_row(r, |_, _, _| cells += 1);
                assert_eq!(cells, before.1, "row {r}");
            }
        });
        pane.with_frame(|frame| {
            assert_eq!(frame.size(), size);
        });
    }
}
