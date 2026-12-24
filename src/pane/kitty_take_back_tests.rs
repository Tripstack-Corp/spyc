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
    taken_back_at(fg, REPLAY.len())
}

/// [`taken_back`], its jar at `head`, the end of the replay.
fn taken_back_at(fg: u32, head: usize) -> (FakeJar, Pane, std::sync::mpsc::Sender<Option<u32>>) {
    let head = u64::try_from(head).expect("a short replay");
    let (mut jar, host) = host_in_fake_jar_at(fg, head);
    let engine = <PaneEngine as Engine>::new(24, 80, 1_000);
    let mut pane = Pane::adopt(host, engine, Arc::new(|| {}));
    let (tx, answer) = std::sync::mpsc::channel();
    pane.kitty_owner_asked = Some(answer);
    in_front(&mut jar, &pane, fg);
    (jar, pane, tx)
}

/// The jar says `pgid` is the group in front, and the pane has heard it.
fn in_front(jar: &mut FakeJar, pane: &Pane, pgid: u32) {
    jar.send(&Msg::Foreground { pgid });
    crate::patience::until(
        "the jar's word on the group in front",
        Duration::from_millis(10),
        || pane.foreground_pgrp() == Some(pgid),
    );
}

/// The jar replays `bytes` from `offset`, and the pane has drawn them, up to
/// `word`, and looked.
fn drawn(jar: &mut FakeJar, pane: &mut Pane, offset: usize, bytes: &[u8], word: &str) {
    jar.send(&Msg::Output {
        offset: u64::try_from(offset).expect("a short replay"),
        bytes: bytes.to_vec(),
    });
    crate::patience::until("the replay drawn", Duration::from_millis(10), || {
        pane.drain_output();
        pane.with_screen(super::engine::TerminalScreen::contents)
            .contains(word)
    });
    // The words may be drawn after that look, and no other output comes.
    pane.drain_output();
}

/// The replay comes, and the pane parses it and looks again, as the loop
/// does on the wake the parse sends: the replay may be drawn after the
/// pane's last look, and only a look after it lets the held key go.
fn replay(jar: &mut FakeJar, pane: &mut Pane) {
    drawn(jar, pane, 0, REPLAY, "pushed");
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
    jar.vanish();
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
    jar.vanish();
}

/// #2535: what the ended connection never took was typed before what the pane
/// held for its jar's answer, and reaches the program first.
#[test]
fn what_never_went_goes_ahead_of_what_the_pane_held() {
    let program = std::process::id();
    let (jar, mut lapsed, _never) = taken_back(program);
    jar.vanish();
    crate::patience::until(
        "the pane to hear that its jar went",
        Duration::from_millis(10),
        || lapsed.host.own_link().is_none(),
    );
    lapsed.host.write_all(b"a").expect("queued");
    lapsed.send_bytes(b"b").expect("held for the answer");
    let (mut jar, mut next, answer) = taken_back(program);
    next.carry_held_input(lapsed.take_undelivered_input());
    answer.send(Some(program)).expect("the answer");
    replay(&mut jar, &mut next);
    let mut sent = next_input(&jar);
    while sent.len() < 2 {
        sent.extend(next_input(&jar));
    }
    assert_eq!(String::from_utf8_lossy(&sent), "ab");
    jar.vanish();
}

/// #1750: the replay draws words before the program's push, so the pane looks
/// with the flags off after the jar's answer, whether that came before the
/// replay or in it. The owner the jar named still owns the flags the push then
/// turns on: the shell in front gets its keys the legacy way, and the program
/// its own by the flags once it is in front.
#[test]
fn a_take_back_whose_replay_shows_output_before_the_push_keeps_the_jars_owner() {
    let program = u32::try_from(rustix::process::getpgrp().as_raw_nonzero().get())
        .expect("a process group is positive");
    let shell = program + 1;
    let (one, two): (&[u8], &[u8]) = (b"one ", b"two ");
    for answered_first in [true, false] {
        let head = one.len() + two.len() + REPLAY.len();
        let (mut jar, mut pane, answer) = taken_back_at(shell, head);
        if answered_first {
            answer.send(Some(program)).expect("the answer");
            pane.drain_output();
        }
        drawn(&mut jar, &mut pane, 0, one, "one");
        if !answered_first {
            answer.send(Some(program)).expect("the answer");
            pane.drain_output();
        }
        drawn(&mut jar, &mut pane, one.len(), two, "two");
        assert_eq!(
            pane.kitty_keyboard_flags(),
            0,
            "premise: the pane looked before the push"
        );
        drawn(&mut jar, &mut pane, one.len() + two.len(), REPLAY, "pushed");
        crate::patience::until(
            "the jar's answer applied",
            Duration::from_millis(10),
            || !pane.kitty_owner_pending(),
        );

        for (pgid, who, keyed) in [
            (shell, "the shell", &b"\n"[..]),
            (program, "the program", &b"\x1b[13;2u"[..]),
        ] {
            in_front(&mut jar, &pane, pgid);
            pane.send_key(shift_enter()).expect("a key to the jar");
            let sent = next_input(&jar);
            assert_eq!(
                String::from_utf8_lossy(&sent),
                String::from_utf8_lossy(keyed),
                "to {who}, the answer before the replay: {answered_first}"
            );
        }
        jar.vanish();
    }
}
