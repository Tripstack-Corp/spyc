//! A key typed into a tab taken back from its jar before its replay has
//! redrawn the kitty keyboard flags (#1746). The program in front pushed
//! them, and the jar names it their owner: the key reaches it as the flags
//! say, never the legacy way, which reads Shift+Enter as Enter. Whether the
//! jar's answer comes before the key or after it.

use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use spyc_jar::proto::Msg;

use super::engine::Engine;
use super::jar::fake::{FakeJar, Heard, host_in_fake_jar_at};
use super::{Pane, PaneEngine};

/// What the replay holds: the program's push, and a word to see it by.
const REPLAY: &[u8] = b"\x1b[>1upushed";

/// The bytes the jar is handed next as the program's input, waited for
/// through [`crate::patience`]: only the input or the connection's close
/// decides.
fn next_input(jar: &FakeJar) -> Vec<u8> {
    loop {
        match jar.heard_for("an Input frame, what the program is sent") {
            Heard::Frame(Msg::Input { bytes }) => return bytes,
            Heard::Frame(_) => {}
            Heard::Closed => panic!("the owner's connection closed before it sent any input"),
        }
    }
}

/// A pane taken back, awaiting its jar's answer, the program in front, and
/// its replay not yet come: the jar, the pane, and where the answer goes.
fn taken_back(fg: u32) -> (FakeJar, Pane, std::sync::mpsc::Sender<Option<u32>>) {
    let head = u64::try_from(REPLAY.len()).expect("a short replay");
    let (mut jar, host) = host_in_fake_jar_at(fg, head);
    let engine = <PaneEngine as Engine>::new(24, 80, 1_000);
    let mut pane = Pane::adopt(host, engine, Arc::new(|| {}));
    let (tx, answer) = std::sync::mpsc::channel();
    pane.kitty_owner_asked = Some(answer);
    jar.send(&Msg::Foreground { pgid: fg });
    crate::patience::until(
        "the jar's word on the group in front",
        Duration::from_millis(10),
        || pane.foreground_pgrp() == Some(fg),
    );
    (jar, pane, tx)
}

/// The replay comes, and the pane parses it and looks again, as the loop
/// does on the wake the parse sends: the replay may be drawn after the
/// pane's last look, and only a look after it lets the held key go.
fn replay(jar: &mut FakeJar, pane: &mut Pane) {
    jar.send(&Msg::Output {
        offset: 0,
        bytes: REPLAY.to_vec(),
    });
    crate::patience::until("the replay drawn", Duration::from_millis(10), || {
        pane.drain_output();
        pane.with_screen(super::engine::TerminalScreen::contents)
            .contains("pushed")
    });
    crate::patience::until(
        "the key held for the answer let go",
        Duration::from_millis(10),
        || !pane.kitty_owner_pending(),
    );
}

fn shift_enter() -> KeyEvent {
    KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)
}

/// The key, then the jar's answer, then the replay.
#[test]
fn a_key_typed_before_the_answer_and_the_replay_goes_as_the_flags_say() {
    let program = std::process::id();
    let (mut jar, mut pane, answer) = taken_back(program);
    pane.send_key(shift_enter()).expect("a key to the jar");
    answer.send(Some(program)).expect("the answer");
    pane.drain_output();
    replay(&mut jar, &mut pane);
    let sent = next_input(&jar);
    assert_eq!(
        sent,
        b"\x1b[13;2u",
        "went as {:?}",
        String::from_utf8_lossy(&sent)
    );
    jar.hang_up();
}

/// The jar's answer, then the key, then the replay.
#[test]
fn a_key_typed_after_the_answer_before_the_replay_goes_as_the_flags_say() {
    let program = std::process::id();
    let (mut jar, mut pane, answer) = taken_back(program);
    answer.send(Some(program)).expect("the answer");
    pane.drain_output();
    pane.send_key(shift_enter()).expect("a key to the jar");
    replay(&mut jar, &mut pane);
    let sent = next_input(&jar);
    assert_eq!(
        sent,
        b"\x1b[13;2u",
        "went as {:?}",
        String::from_utf8_lossy(&sent)
    );
    jar.hang_up();
}
