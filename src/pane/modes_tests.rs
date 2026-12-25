//! What a program asked of its terminal is read without the engine's lock,
//! which the parser worker holds for as long as it parses: a wake looks at
//! every tab of every project, and one busy tab must not hold up the rest.
//! Counted in locks taken by the pane, never timed.

use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use spyc_jar::proto::Msg;

use super::engine::Engine as _;
use super::jar::fake::{FakeJar, Heard, host_in_fake_jar};
use super::{Pane, PaneEngine};

/// A pane whose program is `fg`'s group, in front.
fn pane(fg: u32) -> (FakeJar, Pane) {
    let (mut jar, host) = host_in_fake_jar(fg);
    let pane = Pane::adopt(host, PaneEngine::new(24, 80, 100), Arc::new(|| {}));
    jar.send(&Msg::Foreground { pgid: fg });
    crate::patience::until("the group in front", Duration::from_millis(1), || {
        pane.foreground_pgrp() == Some(fg)
    });
    (jar, pane)
}

/// The program prints `bytes`, and the worker has published them.
fn prints(jar: &mut FakeJar, pane: &Pane, offset: &mut u64, bytes: &[u8]) {
    let seen = pane.parser_gen.load(std::sync::atomic::Ordering::Acquire);
    jar.send(&Msg::Output {
        offset: *offset,
        bytes: bytes.to_vec(),
    });
    *offset += bytes.len() as u64;
    crate::patience::until("the output parsed", Duration::from_millis(1), || {
        pane.parser_gen.load(std::sync::atomic::Ordering::Acquire) > seen
    });
}

fn sent(jar: &FakeJar) -> Vec<u8> {
    loop {
        match jar.heard_for("what the program is sent") {
            Heard::Frame(Msg::Input { bytes }) => return bytes,
            Heard::Frame(_) => {}
            Heard::Closed => panic!("the connection closed before it sent any input"),
        }
    }
}

/// How many times `f` had the pane lock its parser.
fn locks<R>(pane: &mut Pane, f: impl FnOnce(&mut Pane) -> R) -> (usize, R) {
    let before = pane.parser_locks.get();
    let out = f(pane);
    (pane.parser_locks.get() - before, out)
}

/// A drain takes no lock, with output to see or without, and nor does what the
/// loop asks of a pane on every wake.
#[test]
fn a_drain_and_a_look_at_the_modes_take_no_lock() {
    let (mut jar, mut pane) = pane(std::process::id());
    let mut offset = 0;
    prints(&mut jar, &pane, &mut offset, b"hello");
    assert_eq!(locks(&mut pane, Pane::drain_output), (0, true), "output");
    assert_eq!(locks(&mut pane, Pane::drain_output), (0, false), "quiet");
    assert_eq!(
        locks(&mut pane, Pane::catch_up),
        (0, true),
        "a frame's look"
    );
    let (taken, events) = locks(&mut pane, |p| p.take_program_events());
    assert_eq!((taken, events.len()), (0, 0), "no reports to take");
    let (taken, ()) = locks(&mut pane, |p| {
        assert_eq!(p.kitty_keyboard_flags(), 0);
        assert!(!p.application_cursor());
        assert!(!p.bracketed_paste_enabled());
        assert!(!p.is_alternate_screen());
        assert!(!p.wants_mouse());
    });
    assert_eq!(taken, 0, "the modes");
}

/// A key a program reads the legacy way takes no lock, and is encoded by the
/// mode the output before it set.
#[test]
fn a_legacy_key_takes_no_lock_and_follows_the_output_before_it() {
    let (mut jar, mut pane) = pane(std::process::id());
    let mut offset = 0;
    let up = KeyEvent::new(KeyCode::Up, KeyModifiers::NONE);
    for (printed, key) in [
        (&b"plain"[..], &b"\x1b[A"[..]),
        (b"\x1b[?1hon", b"\x1bOA"),
        (b"\x1b[?1loff", b"\x1b[A"),
        (b"\x1b[?1hon again", b"\x1bOA"),
        (b"\x1bcreset", b"\x1b[A"),
    ] {
        prints(&mut jar, &pane, &mut offset, printed);
        let (taken, result) = locks(&mut pane, |p| p.send_key(up));
        result.unwrap();
        assert_eq!(sent(&jar), key, "after {printed:?}");
        assert_eq!(taken, 0, "after {printed:?}");
    }
}
