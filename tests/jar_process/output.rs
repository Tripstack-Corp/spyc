//! The program's output, as a live owner reads it.

use super::*;

/// Review finding B7: output read a piece at a time joins the event before
/// it, and an owner streaming meanwhile still gets every byte once, in order,
/// however the joins fall between its batches.
#[test]
fn output_printed_a_byte_at_a_time_reaches_a_live_owner_whole() {
    let mut jar = Jar::start(&[], &sh(&test_programs::counts_to(3000)));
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

/// #2090, F24: a replay asked for while the jar's writer is mid-write is
/// served from where it asks, though that is before what is being written.
/// The program's output is more than a socket holds, so the writer waits on
/// the owner with all of it taken when the owner asks for it again.
#[test]
fn a_second_replay_from_earlier_is_served_from_there() {
    use super::last_frames::{raw_owner, readable};
    use spyc_jar::proto::{read_msg, write_msg};
    let mut jar = Jar::start(
        &[],
        &sh("head -c 600000 /dev/zero | tr '\\000' a; echo; echo END; exec sleep 1000"),
    );
    let mut reader = jar.connect(Role::Reader);
    reader.send(&Msg::Replay { from: 0 }).expect("replay");
    let printed = read_until(&mut reader, false, |s| s.contains("END\r\n"));
    assert_eq!(printed.first_offset, Some(0), "premise: nothing dropped");
    let total = printed.next_offset.expect("output");
    let mut owner = raw_owner(&jar.socket);
    eventually("the jar to begin writing", || readable(&owner));
    write_msg(&mut owner, &Msg::Replay { from: 0 }).expect("a second replay");
    let pair = Msg::SetInfo {
        key: "asked".into(),
        value: "again".into(),
    };
    write_msg(&mut owner, &pair).expect("a pair behind it");
    eventually("the second replay to be read", || {
        described(&jar, "asked") == "again"
    });
    // The first pass read, two pings: the writer takes all it owes between
    // the first one's answer and the second's.
    let (mut at, mut starts, mut ends) = (0, 0, 0);
    loop {
        match read_msg(&mut owner).expect("a frame") {
            Some(Msg::Output { offset, bytes }) => {
                assert!(offset == at || offset == 0, "output jumped to {offset}");
                starts += u32::from(offset == 0);
                at = offset + bytes.len() as u64;
                if at == total {
                    ends += 1;
                    if ends == 1 {
                        write_msg(&mut owner, &Msg::Ping { n: 1 }).expect("a ping");
                    }
                }
            }
            Some(Msg::Pong { n: 1 }) => {
                write_msg(&mut owner, &Msg::Ping { n: 2 }).expect("a second ping");
            }
            Some(Msg::Pong { n: 2 }) => break,
            _ => {}
        }
    }
    assert_eq!(
        (starts, ends),
        (2, 2),
        "the times the output was sent from its start, and to its end"
    );
}
