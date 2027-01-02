//! What a stopped `^d` leaves, and what a wait cut short does, through a real
//! spyc: the paste and what was typed after it reach the program once and in
//! order, and a spyc that ends in the wait or after it comes back whole.

use rustix::process::{Pid, Signal, kill_process};

use super::*;

fn waits(p: &Pasted) {
    let at = p.seen();
    p.a.type_keys(b"y");
    p.says(at, "detach (^c stops): waiting for");
}

/// Typed into the pane in the wait: it stays, and the program has the paste,
/// then what was typed, each once.
#[test]
fn what_is_typed_in_the_wait_follows_the_paste() {
    let _turn = Turn::take();
    let p = detach_asks();
    waits(&p);
    p.a.type_keys(b"\x01j");
    // The screen, not the bytes: before these the row had the reader's folder, whose
    // name is any letters, and a frame skips one already in its place.
    eventually(
        "spyc says that it stays, and how to go",
        || on_screen(&p.a.text()).contains(&squeezed("you were using spyc (^d to go now)")),
        || p.a.tail(),
    );
    p.a.type_keys(b"after");
    p.lets_it_read();
    eventually(
        "the program reads it all",
        || p.got().len() >= PASTE + 5,
        || format!("{} bytes; {}", p.got().len(), p.a.tail()),
    );
    let got = p.got();
    assert_eq!(got.len(), PASTE + 5);
    assert!(got[..PASTE].iter().all(|b| *b == b'x') && got.ends_with(b"xafter"));
    nothing_lost(&p.world, &p.before, "typed in the wait");
}

/// Wait until the saved session names every jar, as a spyc a few seconds old
/// has it.
fn is_saved(p: &Pasted) {
    eventually(
        "the session is saved with its tab",
        || {
            let saved = p.world.saved();
            (saved.iter()).any(|m| p.before.jars.keys().all(|j| m.jars.contains(j)))
        },
        || format!("{:?}", p.world.saved()),
    );
}

/// Killed, or its terminal hung up, in the wait or once `^c` has ended it:
/// the tab's program runs on, no session's jar was started, and `spyc -r`
/// takes the tab back.
#[test]
fn a_spyc_that_ends_in_the_wait_or_after_it_comes_back_whole() {
    for (signal, stopped) in [
        (Signal::KILL, false),
        (Signal::HUP, false),
        (Signal::KILL, true),
        (Signal::HUP, true),
    ] {
        let _turn = Turn::take();
        let when = format!("{signal:?}, the wait stopped first: {stopped}");
        let mut p = detach_asks();
        is_saved(&p);
        waits(&p);
        if stopped {
            let at = p.seen();
            p.a.type_keys(b"\x03");
            p.says(at, "detach: stopped waiting; spyc stays");
        }
        kill_process(Pid::from_raw(p.a.pid()).unwrap(), signal).unwrap();
        p.a.exit();
        assert!(
            p.world.sessions().is_empty(),
            "{when}: a session's jar runs"
        );
        nothing_lost(&p.world, &p.before, &when);
        let _back = bring_back(&p.world, &p.before, Back::Restore);
        nothing_lost(&p.world, &p.before, &when);
    }
}
