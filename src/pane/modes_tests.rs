//! What a program asked of its terminal is read without the engine's lock,
//! which the parser worker holds for as long as it parses: a wake looks at
//! every tab of every project, and one busy tab must not hold up the rest.
//! Counted in locks taken by the pane, never timed.

use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use spyc_jar::proto::Msg;

use super::engine::{Engine as _, MouseEncoding, MouseMode, ProgramEvent, TerminalScreen as _};
use super::jar::fake::{FakeJar, Heard, host_in_fake_jar};
use super::modes::Modes;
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

/// The modes the engine holds, asked of it one by one. Whether a report
/// waits is taken as published: only taking it would tell.
fn held(engine: &PaneEngine) -> Modes {
    let screen = engine.screen();
    Modes {
        kitty_flags: engine.kitty_keyboard_flags(),
        application_cursor: screen.application_cursor(),
        bracketed_paste: screen.bracketed_paste(),
        alternate_screen: screen.alternate_screen(),
        mouse: screen.mouse_protocol(),
        program_events: engine.modes().get().program_events,
    }
}

/// Every way an engine's modes change publishes them before it returns, so
/// before the lock its caller holds is let go: nobody sees a screen drawn
/// after a mode change and the mode from before it.
#[test]
fn a_change_of_mode_is_published_by_what_made_it() {
    let mut engine = PaneEngine::new(24, 80, 100);
    let modes = engine.modes().clone();
    for (printed, changed) in [
        (&b"\x1b[?1h"[..], true),
        (b"\x1b[?2004h", true),
        (b"\x1b[?1002h\x1b[?1006h", true),
        (b"\x1b[>3u", true),
        (b"text", false),
        (b"\x1b[?1049h", true),
        (b"\x1b[?1049l", true),
        (b"\x1b[?2026h\x1b[?1l", true),
        (b"\x1bc", true),
    ] {
        let before = modes.get();
        engine.process(printed);
        assert_eq!(modes.get(), held(&engine), "after {printed:?}");
        assert_eq!(modes.get() != before, changed, "after {printed:?}");
    }
    engine.process(b"\x1b[>1u");
    assert_eq!(modes.get().kitty_flags, 1);
    engine.end_kitty_keyboard();
    assert_eq!(modes.get().kitty_flags, 0, "popped");
}

/// A snapshot put in an engine brings its modes with it.
#[test]
fn a_restored_snapshot_publishes_its_modes() {
    let mut from = PaneEngine::new(24, 80, 100);
    from.process(b"\x1b[?1h\x1b[?1003h\x1b[?1006h");
    let blob = from.encode_snapshot().expect("a snapshot");
    let mut to = PaneEngine::new(24, 80, 100);
    let modes = to.modes().clone();
    assert!(to.restore_snapshot(&blob));
    assert_eq!(modes.get(), held(&to));
    assert!(modes.get().application_cursor);
    assert_eq!(
        modes.get().mouse,
        (MouseMode::AnyMotion, MouseEncoding::Sgr)
    );
}

/// An engine rebuilt after a panic answers the pane that read the one before
/// it: its modes off, and what the program asks from then on.
#[test]
fn a_rebuilt_engine_publishes_where_the_pane_reads() {
    let mut engine = PaneEngine::new(24, 80, 100);
    let modes = engine.modes().clone();
    engine.process(b"\x1b[?1h\x1b[>1u");
    super::rebuild_parser_preserving_size(&mut engine);
    assert_eq!(modes.get(), Modes::default(), "the new engine's");
    engine.process(b"\x1b[?1h");
    assert!(modes.get().application_cursor, "and what follows");
}

/// What a program says about itself is taken once, and only then costs a lock.
#[test]
fn a_programs_report_is_taken_once() {
    let (mut jar, mut pane) = pane(std::process::id());
    let mut offset = 0;
    prints(&mut jar, &pane, &mut offset, b"\x1b]133;A\x07$ ");
    let (taken, events) = locks(&mut pane, |p| p.take_program_events());
    assert_eq!((taken, events), (1, vec![ProgramEvent::PromptStart]));
    let (taken, events) = locks(&mut pane, |p| p.take_program_events());
    assert_eq!((taken, events), (0, Vec::new()));
}

/// Whatever order modes are set, saved, restored and reset in, on either
/// screen and in whatever pieces, the word published is what the engine holds.
#[test]
fn the_published_modes_are_the_engines_after_any_output() {
    const PIECES: [&[u8]; 34] = [
        b"\x1b[?1h",
        b"\x1b[?1l",
        b"\x1b[?2004h",
        b"\x1b[?2004l",
        b"\x1b[?1000h",
        b"\x1b[?1000l",
        b"\x1b[?1002h",
        b"\x1b[?1002l",
        b"\x1b[?1003h",
        b"\x1b[?1003l",
        b"\x1b[?1005h",
        b"\x1b[?1006h",
        b"\x1b[?1006l",
        b"\x1b[?9h",
        b"\x1b[?9l",
        b"\x1b[?47h",
        b"\x1b[?47l",
        b"\x1b[?1047h",
        b"\x1b[?1047l",
        b"\x1b[?1049h",
        b"\x1b[?1049l",
        b"\x1b[?1;1000;2004s",
        b"\x1b[?1;1000;2004r",
        b"\x1b[!p",
        b"\x1bc",
        b"\x1b[>1u",
        b"\x1b[>31u",
        b"\x1b[<u",
        b"\x1b[<9u",
        b"\x1b[=5;1u",
        b"\x1b[?2026h",
        b"\x1b[?2026l",
        b"text\r\n",
        b"\x1b]133;A\x07",
    ];
    let mut n = 0x9e37_79b9_u32;
    let mut next = |below: usize| {
        n ^= n << 13;
        n ^= n >> 17;
        n ^= n << 5;
        n as usize % below
    };
    let mut engine = PaneEngine::new(24, 80, 100);
    let mut seen = std::collections::HashSet::new();
    for step in 0..20_000 {
        let mut out = Vec::new();
        for _ in 0..=next(3) {
            out.extend_from_slice(PIECES[next(PIECES.len())]);
        }
        let cut = next(out.len() + 1);
        for part in [&out[..cut], &out[cut..]] {
            engine.process(part);
            assert_eq!(engine.modes().get(), held(&engine), "step {step}: {out:?}");
        }
        match next(12) {
            0 => engine
                .screen_mut()
                .set_size(10 + next(30) as u16, 40 + next(90) as u16),
            1 => engine.end_synchronized_update(),
            2 => engine.end_kitty_keyboard(),
            3 => {
                let events = engine.take_program_events();
                assert!(!engine.modes().get().program_events, "{events:?} taken");
            }
            _ => {}
        }
        assert_eq!(engine.modes().get(), held(&engine), "step {step}, after");
        seen.insert(format!("{:?}", engine.modes().get()));
    }
    assert!(seen.len() > 300, "only {} states reached", seen.len());
}
