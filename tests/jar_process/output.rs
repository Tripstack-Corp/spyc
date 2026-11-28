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
