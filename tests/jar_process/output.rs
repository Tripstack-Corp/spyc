//! The program's output, as a live owner reads it.

use super::*;

/// Output read a piece at a time joins the event before it, and an owner
/// streaming meanwhile still gets every byte once, in order, however the joins
/// fall between its batches.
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

/// What spyc's repaint after a gap waits on before it sends the real size: the
/// jar's word that the PTY took the row-off one. Each `resize` the jar applies
/// comes back to its owner as a `resized` frame carrying that size, even from a
/// program that prints nothing, and two sent back to back come back as two, in
/// order, each where the PTY took it (#1497).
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

/// A replay asked for while the jar's writer is mid-write is served from where
/// it asks, though that is before what is being written. The program's output
/// is more than a socket holds, so the writer waits on the owner with all of it
/// taken when the owner asks for it again (#2090).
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

/// What a capture's owner acknowledged, inside an event of the log and inside a
/// character: its program printed [`EVENT`] bytes first.
const ACKED: u64 = EVENT - 1;
/// One event of the log: 4095 two-byte characters.
const EVENT: u64 = 8190;
/// A ring that reads of any one power of two fill to where that event, whole,
/// no longer fits beside them.
const RING: u64 = 62_976;

/// A capture's jar, a snapshot of its first 4000 bytes kept, whose owner went
/// having acknowledged [`ACKED`], and whose program then filled the ring and
/// waits, a million `b`s and `END` to print in all.
fn filled_past_an_acknowledgement_inside_an_event() -> (Jar, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (event, go) = (dir.path().join("event"), dir.path().join("go"));
    std::fs::write(&event, "é".repeat(4095)).expect("what it prints first");
    let mut jar = Jar::keeping_its_exit(
        &["--ring", &RING.to_string(), "--window", "32768"],
        &sh(&format!(
            "cat '{}'; {}; {MILLION_BS}; echo; echo END",
            event.display(),
            test_programs::held_until(&go)
        )),
    );
    let mut first = jar.connect(Role::Owner);
    first.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_while_it_comes(&mut first, false, |s| s.next_offset == Some(EVENT));
    assert_eq!(seen.text, "é".repeat(4095).as_bytes());
    first
        .send(&Msg::StoreSnapshot(Snapshot {
            format: SNAPSHOT_VT,
            offset: 4000,
            rows: 24,
            cols: 80,
            blob: b"screen".to_vec(),
        }))
        .expect("store");
    first.send(&Msg::Ack { offset: ACKED }).expect("ack");
    // The jar answers in order, so the acknowledgement is in.
    assert!(answers_ping(&mut first, 7), "the jar took the ack");
    first.drop_connection();
    eventually("the first owner's lease to end", || {
        described(&jar, "owner") != "connected"
    });
    std::fs::write(&go, "").expect("let the program print");
    // It stops once one more read (8 KiB) might not fit beside the unread.
    while_it_grows(
        "the jar to fill its ring",
        || printed_in(&described(&jar, "log")),
        |n| n > ACKED + RING - 8_192,
    );
    (jar, dir)
}

/// Output joins the event before it, so the byte an owner acknowledged can be
/// inside an event. With nobody there the program fills the ring and waits: the
/// next owner still gets every byte from there on.
#[test]
fn a_captures_jar_keeps_every_byte_after_an_acknowledgement_inside_an_event() {
    let (mut jar, _dir) = filled_past_an_acknowledgement_inside_an_event();
    let (mut owner, welcome) = jar.welcome(Role::Owner);
    let Msg::Welcome { base, .. } = welcome else {
        unreachable!()
    };
    assert!(
        base <= ACKED,
        "the jar dropped {} unread bytes",
        base - ACKED
    );
    owner.send(&Msg::Replay { from: ACKED }).expect("replay");
    let rest = read_while_it_comes(&mut owner, true, |s| s.contains("END"));
    assert!(
        !rest.frames.iter().any(|f| matches!(f, Msg::Gap { .. })),
        "{:?}",
        rest.frames
    );
    assert_eq!(rest.first_offset, Some(ACKED));
    assert_eq!(
        rest.text[0],
        "é".as_bytes()[1],
        "the character's other half"
    );
    let text = String::from_utf8_lossy(&rest.text);
    assert_eq!(text.matches('b').count(), 1_000_000);
}

/// A capture whose owner took all its jar held, more than a window of it, and
/// went without a word of having read it, stands where it stood: the jar keeps
/// all of it for the next owner, and has room for no more. It prints on once
/// that one has acknowledged some, in the moment its going makes the room:
/// while it was there a window was still unread, at which the program waits,
/// and with no owner the program has the whole ring.
#[test]
fn a_capture_prints_on_as_the_going_of_its_owner_makes_the_room() {
    const WINDOW: u64 = 32_768;
    let goes = |jar: &Jar, owner: Client| {
        owner.drop_connection();
        eventually("the owner's lease to end", || {
            described(jar, "owner") != "connected"
        });
    };
    let printed = |jar: &Jar| printed_in(&described(jar, "log"));
    let mut jar = Jar::keeping_its_exit(
        &["--ring", &RING.to_string(), "--window", &WINDOW.to_string()],
        &sh(&format!("{MILLION_BS}; echo; echo END")),
    );
    // It stops once one more read (8 KiB) might not fit beside the unread.
    while_it_grows(
        "the jar to fill its ring",
        || printed(&jar),
        |n| n > RING - 8_192,
    );
    let full = printed(&jar);

    let mut took_it_all = jar.connect(Role::Owner);
    took_it_all.send(&Msg::Replay { from: 0 }).expect("replay");
    read_while_it_comes(&mut took_it_all, false, |s| s.next_offset == Some(full));
    goes(&jar, took_it_all);

    let (mut owner, welcome) = jar.welcome(Role::Owner);
    let Msg::Welcome { head, .. } = welcome else {
        unreachable!()
    };
    assert_eq!(head, full, "nothing was acknowledged");
    let acked = full - WINDOW;
    owner.send(&Msg::Ack { offset: acked }).expect("ack");
    // The jar answers in order, so the acknowledgement is in.
    assert!(answers_ping(&mut owner, 7), "the jar took the ack");
    assert_eq!(printed(&jar), full, "a window is still unread");
    goes(&jar, owner);
    while_it_grows(
        "the program to fill the ring again",
        || printed(&jar),
        |n| n > acked + RING - 8_192,
    );
}

/// Whoever asks from before a log that starts inside an event, a reader from the
/// first byte or an owner from an older snapshot, is told what is gone, up to
/// that byte, and gets all from there on, across an upgrade too.
#[test]
fn a_log_that_starts_inside_an_event_is_replayed_from_there_to_everyone() {
    let gaps = |seen: &Seen| -> Vec<Msg> {
        (seen.frames.iter())
            .filter(|f| matches!(f, Msg::Gap { .. }))
            .cloned()
            .collect()
    };
    let (mut jar, _dir) = filled_past_an_acknowledgement_inside_an_event();
    let mut reader = jar.connect(Role::Reader);
    reader.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_while_it_comes(&mut reader, false, |s| s.text.len() > 50_000);
    assert_eq!(gaps(&seen), [Msg::Gap { from: 0, to: ACKED }]);
    assert_eq!(seen.first_offset, Some(ACKED));

    let mut owner = jar.connect(Role::Owner);
    upgrade(&jar, &mut owner).expect("the jar upgrades");
    owner.send(&Msg::FetchSnapshot).expect("fetch");
    let kept = recv_matching(&mut owner, |m| matches!(m, Msg::Snapshot(_)));
    assert!(
        matches!(&kept, Msg::Snapshot(Some(s)) if s.offset == 4000),
        "{kept:?}"
    );
    owner.send(&Msg::Replay { from: 4000 }).expect("replay");
    let rest = read_while_it_comes(&mut owner, true, |s| s.contains("END"));
    let gap = Msg::Gap {
        from: 4000,
        to: ACKED,
    };
    assert_eq!(gaps(&rest), [gap]);
    assert_eq!(rest.first_offset, Some(ACKED));
    let text = String::from_utf8_lossy(&rest.text);
    assert_eq!(text.matches('b').count(), 1_000_000);
}

/// A reader that has read up to one event as the log is cut inside the next
/// is told what it missed, less than an event though it is, and goes on from the
/// cut. The jar's writers are held meanwhile, as behind a reader that takes
/// nothing.
#[test]
fn a_reader_left_behind_by_less_than_an_event_is_told_what_it_missed() {
    let dir = tempfile::tempdir().expect("a directory");
    let [hold, more, go] = ["hold", "more", "go"].map(|f| dir.path().join(f));
    let event = format!("head -c {EVENT} /dev/zero | tr '\\0' a");
    let mut jar = Jar::spawn_with(
        None,
        &[("SPYC_JAR_HOLD_WRITERS", &hold)],
        None,
        &["--ring", &RING.to_string(), "--window", "32768"],
        &sh(&format!(
            "{event}; {}; {event}; {}; {MILLION_BS}; echo; echo END",
            test_programs::held_until(&more),
            test_programs::held_until(&go)
        )),
        Some(spyc_jar::cli::UNTIL_READ),
    );
    let mut reader = jar.connect(Role::Reader);
    reader.send(&Msg::Replay { from: 0 }).expect("replay");
    read_while_it_comes(&mut reader, false, |s| s.next_offset == Some(EVENT));
    let owner = jar.connect(Role::Owner);
    std::fs::write(&hold, "").expect("hold the writers");
    std::fs::write(&more, "").expect("let the program print an event more");
    let printed = |jar: &Jar| printed_in(&described(jar, "log"));
    eventually("the second event", || printed(&jar) == 2 * EVENT);
    let read = EVENT + ACKED;
    owner.send(&Msg::Ack { offset: read }).expect("ack");
    let (key, value) = ("behind".into(), "kept".into());
    owner.send(&Msg::SetInfo { key, value }).expect("a pair");
    eventually("the ack to be taken", || {
        described(&jar, "behind") == "kept"
    });
    owner.drop_connection();
    eventually("the owner's lease to end", || {
        described(&jar, "owner") != "connected"
    });
    std::fs::write(&go, "").expect("let the program print");
    while_it_grows(
        "the jar to fill its ring",
        || printed(&jar),
        |n| n > read + RING - 8_192,
    );
    std::fs::remove_file(&hold).expect("let the writers go");
    // Its coming wakes them.
    let _owner = jar.connect(Role::Owner);
    let seen = read_while_it_comes(&mut reader, false, |s| s.text.len() > 50_000);
    let gaps = (seen.frames.iter()).filter(|f| matches!(f, Msg::Gap { .. }));
    let gap = Msg::Gap {
        from: EVENT,
        to: read,
    };
    assert_eq!(gaps.collect::<Vec<_>>(), [&gap]);
    assert_eq!(seen.first_offset, Some(read));
}
