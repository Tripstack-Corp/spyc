//! The program's output, as a live owner reads it.

use super::*;

/// Review finding B7: output read a piece at a time joins the event before
/// it, and an owner streaming meanwhile still gets every byte once, in order,
/// however the joins fall between its batches.
#[test]
fn output_printed_a_byte_at_a_time_reaches_a_live_owner_whole() {
    let mut jar = Jar::start(
        &[],
        &sh("i=0; while [ $i -lt 3000 ]; do i=$((i+1)); printf '%d,' $i; done; echo end"),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_while_it_comes(&mut owner, true, |s| s.contains("end"));
    let text = String::from_utf8_lossy(&seen.text);
    let mut want = String::new();
    for i in 1..=3000 {
        want.push_str(&i.to_string());
        want.push(',');
    }
    want.push_str("end");
    assert!(
        text.starts_with(&want),
        "the output arrived broken: {:?}",
        &text[..text.len().min(200)]
    );
}

/// #1497: what spyc's repaint after a gap (R12c) waits on before it sends
/// the real size: the jar's word that the PTY took the row-off one. Each
/// `resize` the jar applies comes back to its owner as a `resized` frame
/// carrying that size, even from a program that prints nothing, and two
/// sent back to back come back as two, in order, each where the PTY took it.
#[test]
fn every_resize_the_jar_applies_comes_back_to_its_owner() {
    let mut jar = Jar::start(&[], &sh("exec sleep 100"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let resized = |s: &Seen| -> Vec<(u16, u16)> {
        s.frames
            .iter()
            .filter_map(|f| match f {
                Msg::Resized { rows, cols, .. } => Some((*rows, *cols)),
                _ => None,
            })
            .collect()
    };
    let resize = |rows: u16| Msg::Resize {
        rows,
        cols: 80,
        px_w: 0,
        px_h: 0,
    };
    owner.send(&resize(23)).expect("a row off");
    let seen = read_until(&mut owner, true, |s| !resized(s).is_empty());
    assert_eq!(resized(&seen), [(23, 80)], "the row-off size came back");
    owner.send(&resize(30)).expect("one size");
    owner.send(&resize(24)).expect("then another at once");
    let seen = read_until(&mut owner, true, |s| resized(s).len() >= 2);
    assert_eq!(
        resized(&seen),
        [(30, 80), (24, 80)],
        "two resizes sent together came back as two, in order"
    );
}
