//! An owner's last frames (the owner's ruling of 2026-12-06): a connection is
//! an ordered stream, and every whole frame an owner sent before it shut its
//! side or closed is the owner's and is acted on. The jar writes to the owner
//! after its end, as a program that prints does, while its reader still holds
//! those frames: the lease stays until the reader reaches the end of what the
//! owner sent, an end of file or, for an owner that closed with output unread,
//! a reset. A partial frame at the end is dropped.

use super::*;
use crate::fork_lock::Fork;

/// How the owner ends its connection.
#[derive(Clone, Copy, Debug)]
enum End {
    /// It shuts its sending side and stays to read: the jar's writes land.
    Shut,
    /// It closes having read all the jar sent: the jar reads to an end of
    /// file, and its next write fails.
    Closed,
    /// It closes with the jar's output unread, as a quitting spyc does: on
    /// Linux the jar's read meets a reset after the owner's frames, not an
    /// end of file, and its next write fails.
    ClosedUnread,
}

/// The owner's last frames: a line for the program, a snapshot, and a pair
/// of what the jar holds for it.
fn last_frames() -> (Vec<u8>, Snapshot, (String, String)) {
    let snap = Snapshot {
        format: SNAPSHOT_VT,
        offset: 0,
        rows: 24,
        cols: 80,
        blob: b"\x1b[2Jlast screen".to_vec(),
    };
    (
        b"LAST\n".to_vec(),
        snap,
        ("last_words".into(), "kept".into()),
    )
}

/// An owner's connection made by hand, so the test can shut one side of
/// it: welcomed, and streaming from the start of the log.
pub fn raw_owner(socket: &std::path::Path) -> UnixStream {
    let mut s = UnixStream::connect(socket).expect("connect");
    s.set_read_timeout(Some(SETTLE_GUARD)).expect("timeout");
    let hello = Msg::Hello {
        version: spyc_jar::proto::VERSION,
        role: Role::Owner,
        token: TOKEN.to_vec(),
    };
    spyc_jar::proto::write_msg(&mut s, &hello).expect("hello");
    let welcome = spyc_jar::proto::read_msg(&mut s);
    assert!(
        matches!(welcome, Ok(Some(Msg::Welcome { .. }))),
        "the owner is welcomed: {welcome:?}"
    );
    spyc_jar::proto::write_msg(&mut s, &Msg::Replay { from: 0 }).expect("replay");
    s
}

/// Whether `s` has bytes to read, looked at once.
pub fn readable(s: &UnixStream) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let mut fds = [PollFd::new(s, PollFlags::IN)];
    let now = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    poll(&mut fds, Some(&now)).is_ok_and(|n| n > 0)
}

/// Read output on `s` until it holds `needle`: false if the connection
/// ends first. Its read timeout is the hang guard.
pub fn output_until(s: &mut UnixStream, seen: &mut Vec<u8>, needle: &str) -> bool {
    spyc_jar::patience::install_hang_sampler();
    while !String::from_utf8_lossy(seen).contains(needle) {
        match spyc_jar::proto::read_msg(s) {
            Ok(Some(Msg::Output { bytes, .. })) => seen.extend(bytes),
            Ok(_) => {}
            Err(spyc_jar::proto::ReadError::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                panic!("hang guard, not a verdict: no {needle:?} in {SETTLE_GUARD:?}")
            }
            Err(_) => return false,
        }
    }
    true
}

/// Have the program print a line until the jar's writer stops at a write it
/// can't make (`writer-stops`), and hold it there. A process another test
/// spawns holds a copy of every descriptor until it runs its program, so a
/// write the jar makes to a client that has closed can still land; a later
/// one fails once the copy has gone.
pub fn said_until_the_writer_stops(pause: &Pause, say: &impl Fn(&str)) -> Gate {
    let mut patience = Patience::new("the jar's pause at writer-stops");
    loop {
        say("ONE");
        if let Some(at) = pause.at_now("writer-stops") {
            return at;
        }
        patience.tick(String::new);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The owner sends its last frames and ends its connection while the jar's
/// reader is held before acting on the first of them (`owner-acts`). The
/// program then prints, so the jar writes to the owner after its end: a
/// write that lands on a shut side, or one that fails on a closed one. The
/// lease must stay while the reader holds the frames, and each whole frame
/// must be acted on once it is let on: the line reaches the program, the
/// snapshot is stored, the pair is kept. A partial frame sent last is
/// dropped.
fn an_owners_last_frames_are_acted_on(end: End) {
    let files = socket_dir();
    let (said, out) = (files.path().join("say"), files.path().join("out"));
    let made = Command::new("mkfifo")
        .arg(&said)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo say");
    // The program prints each line the test says, and writes its input to
    // a file.
    let program = test_programs::says_lines_from_and_copies_to(&said, &out);
    let say = |line: &str| {
        let mut fifo = std::fs::OpenOptions::new()
            .write(true)
            .open(&said)
            .expect("the program's FIFO");
        fifo.write_all(format!("{line}\n").as_bytes())
            .expect("say a line");
    };
    let pause = Pause::with_later(&["owner-acts", "writer-stops"], &["owner-leaving"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &sh(&program));
    let mut owner = raw_owner(&jar.socket);
    let mut seen = Vec::new();
    assert!(
        output_until(&mut owner, &mut seen, "READY"),
        "the program started"
    );
    // Unacknowledged: an acknowledgement is an owner's message too, and the
    // line must be the first the jar takes for the owner's.
    let (line, snap, (key, value)) = last_frames();
    for msg in [
        Msg::Input { bytes: line },
        Msg::StoreSnapshot(snap.clone()),
        Msg::SetInfo {
            key: key.clone(),
            value: value.clone(),
        },
    ] {
        spyc_jar::proto::write_msg(&mut owner, &msg).expect("an owner's last frame");
    }
    // Then the start of one more, never finished: dropped.
    let partial = spyc_jar::proto::encode(&Msg::SetInfo {
        key: "partial".into(),
        value: "dropped".into(),
    });
    owner
        .write_all(&partial[..partial.len() - 1])
        .expect("a partial last frame");
    let reader = pause.reached("owner-acts");
    let writer = match end {
        End::Shut => {
            owner.shutdown(std::net::Shutdown::Write).expect("shut");
            say("ONE");
            let one = output_until(&mut owner, &mut seen, "ONE");
            // Written after the first: the jar carried on writing to the
            // owner, rather than end its connection.
            say("TWO");
            assert!(
                one && output_until(&mut owner, &mut seen, "TWO"),
                "the jar ended the owner's connection, its reader holding frames it sent"
            );
            None
        }
        End::Closed => {
            // Everything the jar sent read: the program is quiet until the
            // test says a line.
            while readable(&owner) {
                let _ = spyc_jar::proto::read_msg(&mut owner);
            }
            drop(owner);
            Some(said_until_the_writer_stops(&pause, &say))
        }
        End::ClosedUnread => {
            say("UNREAD");
            eventually("output left unread on the owner's side", || {
                readable(&owner)
            });
            drop(owner);
            Some(said_until_the_writer_stops(&pause, &say))
        }
    };
    assert_eq!(
        field(&describe_within(&jar.socket).expect("describe"), "owner"),
        "connected",
        "the lease went at the jar's write, its reader holding frames the owner sent"
    );
    drop(writer);
    // Its reader, at the end of what the owner sent, lets the lease go: held
    // there while the test looks.
    pause.make("owner-leaving");
    drop(reader);
    let leaving = pause.reached("owner-leaving");
    eventually("the owner's last line to reach the program", || {
        std::fs::read_to_string(&out).is_ok_and(|s| s.contains("LAST"))
    });
    let mut next = jar.connect(Role::Reader);
    next.send(&Msg::FetchSnapshot).expect("fetch");
    assert_eq!(
        next_msg(&mut next).expect("the snapshot"),
        Some(Msg::Snapshot(Some(snap))),
        "the owner's last snapshot is stored"
    );
    assert_eq!(
        described(&jar, &key),
        value,
        "the owner's last pair is kept"
    );
    drop(leaving);
    eventually("the owner's lease to go at the end of what it sent", || {
        described(&jar, "owner").starts_with("none")
    });
    assert_eq!(
        described(&jar, "partial"),
        "",
        "a partial last frame is dropped"
    );
}

/// An owner that shuts its sending side after its last frames, the jar's
/// writes to it landing.
#[test]
fn the_last_frames_of_an_owner_that_shuts_its_side_are_acted_on() {
    an_owners_last_frames_are_acted_on(End::Shut);
}

/// An owner that closes after its last frames, having read all the jar
/// sent: the jar's next write to it fails.
#[test]
fn the_last_frames_of_an_owner_that_closes_are_acted_on() {
    an_owners_last_frames_are_acted_on(End::Closed);
}

/// An owner that closes after its last frames with the jar's output unread,
/// as a spyc that sends its snapshot and quits does: the jar's read of it
/// ends in a reset on Linux, and its next write to it fails.
#[test]
fn the_last_frames_of_an_owner_that_closes_with_output_unread_are_acted_on() {
    an_owners_last_frames_are_acted_on(End::ClosedUnread);
}
/// Questions whose answers, 80 MiB of them left unread, pass an outbox's cap
/// (48 MiB).
fn questions_past_the_outbox() -> Vec<u8> {
    let big = Snapshot {
        format: SNAPSHOT_VT,
        offset: 0,
        rows: 24,
        cols: 80,
        blob: vec![b'x'; 4 << 20],
    };
    let mut frames = spyc_jar::proto::encode(&Msg::StoreSnapshot(big));
    for _ in 0..20 {
        frames.extend(spyc_jar::proto::encode(&Msg::FetchSnapshot));
    }
    frames
}

/// Read `s` to the end of what the jar sends it. Its read timeout is the
/// hang guard.
fn read_to_the_end(s: &mut UnixStream) {
    spyc_jar::patience::install_hang_sampler();
    loop {
        match spyc_jar::proto::read_msg(s) {
            Ok(_) => {}
            Err(spyc_jar::proto::ReadError::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                panic!("hang guard, not a verdict: the jar's side didn't end in {SETTLE_GUARD:?}")
            }
            Err(_) => return,
        }
    }
}

/// The owner's ruling of 2026-12-06 on a full outbox (#1827): the jar stops
/// writing to an owner whose outbox fills, as to one it can't write to, and
/// that ends neither the lease nor the reading of what the owner sends. The
/// owner asks for more answers than its outbox holds and reads none until
/// the jar has read a pair behind its questions, unread when the jar stops
/// (on macOS a close of the reading half discards it). The owner reads to
/// the end of the jar's side, then sends another pair: it is kept, and the
/// lease stays until the owner closes.
#[test]
fn an_owner_whose_outbox_fills_keeps_its_connection() {
    let jar = Jar::start(&["--deadline-ms", "60000"], &["/bin/cat"]);
    let mut owner = raw_owner(&jar.socket);
    let mut frames = questions_past_the_outbox();
    frames.extend(spyc_jar::proto::encode(&Msg::SetInfo {
        key: "before".into(),
        value: "kept".into(),
    }));
    owner.write_all(&frames).expect("the owner's questions");
    // Nothing read until the jar has read every question: their answers
    // pass the outbox's cap while the jar's first write waits on the owner.
    eventually("the pair behind the questions to be kept", || {
        described(&jar, "before") == "kept"
    });
    read_to_the_end(&mut owner);
    let after = spyc_jar::proto::write_msg(
        &mut owner,
        &Msg::SetInfo {
            key: "after".into(),
            value: "kept".into(),
        },
    );
    assert!(
        after.is_ok(),
        "the jar stopped reading an owner whose outbox filled: {after:?}"
    );
    eventually(
        "the pair sent after the jar stopped writing to be kept",
        || described(&jar, "after") == "kept",
    );
    assert_eq!(
        described(&jar, "owner"),
        "connected",
        "an owner whose outbox filled keeps its lease"
    );
    drop(owner);
    eventually("the lease to go once the owner closes", || {
        described(&jar, "owner").starts_with("none")
    });
}

/// An owner that takes nothing more (it shuts its reading side) stops the
/// jar's writes to it, and nothing more (R21): whole frames it sent that the
/// jar hadn't read when a write failed are acted on, and so are frames it
/// sends after, its lease kept until it closes. Its first frame, a line,
/// holds the jar's reader (`owner-acts`), with a snapshot and a pair behind
/// it unread; the owner shuts its reading side and the program prints, so
/// the jar's next write to it fails (`writer-stops`). Linux only: macOS
/// isn't known to fail a write to a client that shut only its reading side.
#[cfg(target_os = "linux")]
#[test]
fn an_owner_that_takes_nothing_more_keeps_its_connection() {
    let files = socket_dir();
    let (said, out) = (files.path().join("say"), files.path().join("out"));
    let made = Command::new("mkfifo")
        .arg(&said)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo say");
    // The program prints each line the test says, and writes its input to
    // a file.
    let program = test_programs::says_lines_from_and_copies_to(&said, &out);
    let pause = Pause::new(&["owner-acts", "writer-stops"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &sh(&program));
    let mut owner = raw_owner(&jar.socket);
    let mut seen = Vec::new();
    assert!(
        output_until(&mut owner, &mut seen, "READY"),
        "the program started"
    );
    let (line, snap, (key, value)) = last_frames();
    spyc_jar::proto::write_msg(&mut owner, &Msg::Input { bytes: line }).expect("a line");
    let reader = pause.reached("owner-acts");
    for msg in [
        Msg::StoreSnapshot(snap.clone()),
        Msg::SetInfo {
            key: key.clone(),
            value: value.clone(),
        },
    ] {
        spyc_jar::proto::write_msg(&mut owner, &msg).expect("a frame the jar hasn't read");
    }
    owner
        .shutdown(std::net::Shutdown::Read)
        .expect("shut the reading side");
    let mut fifo = std::fs::OpenOptions::new()
        .write(true)
        .open(&said)
        .expect("the program's FIFO");
    fifo.write_all(b"ONE\n").expect("say a line");
    drop(pause.reached("writer-stops"));
    drop(reader);
    // The reader acts on the owner's frames in order: once the pair, sent
    // last, is kept, the snapshot before it has been acted on. A lease gone
    // instead ends the wait too, for the checks below to name.
    eventually("the frames the jar hadn't read to be acted on", || {
        described(&jar, &key) == value || described(&jar, "owner").starts_with("none")
    });
    let mut next = jar.connect(Role::Reader);
    next.send(&Msg::FetchSnapshot).expect("fetch");
    assert_eq!(
        next_msg(&mut next).expect("the snapshot"),
        Some(Msg::Snapshot(Some(snap))),
        "the snapshot the jar hadn't read when its write failed is stored"
    );
    assert_eq!(
        described(&jar, &key),
        value,
        "the pair the jar hadn't read when its write failed is kept"
    );
    let after = spyc_jar::proto::write_msg(
        &mut owner,
        &Msg::SetInfo {
            key: "after".into(),
            value: "kept".into(),
        },
    );
    assert!(
        after.is_ok(),
        "the jar ended the connection of an owner that only stopped reading: {after:?}"
    );
    eventually("the pair sent after the failed write to be kept", || {
        described(&jar, "after") == "kept"
    });
    eventually("the owner's line to reach the program", || {
        std::fs::read_to_string(&out).is_ok_and(|s| s.contains("LAST"))
    });
    assert_eq!(
        described(&jar, "owner"),
        "connected",
        "an owner that only stopped reading keeps its lease"
    );
    drop(owner);
    eventually("the lease to go once the owner closes", || {
        described(&jar, "owner").starts_with("none")
    });
}

/// How an owner whose last frame is a line for the program ends.
#[derive(Clone, Copy, Debug)]
enum Going {
    /// It shuts its sending side: the jar reads to an end of file.
    Shut,
    /// It closes having read all the jar sent.
    Closed,
    /// It closes with the jar's output unread: on Linux the jar's read meets
    /// a reset after the line.
    ClosedUnread,
    /// It closes after the start of one more frame, never finished.
    ClosedMidFrame,
    /// The jar stops writing to it, its outbox full of answers the owner
    /// never read, with the line sent after the questions; then it closes.
    OutboxFull,
}

/// The owner's ruling of 2026-12-06 on input left unwritten: an owner's last
/// frame is a line, and its connection ends (`going`) while the program
/// reads, the jar's input thread holding the line (`input-chunk`) before it
/// writes it. The lease goes at the end of what the owner sent, and the
/// program must get the line all the same, once, ahead of a successor's.
fn an_owners_last_line_reaches_a_program_that_reads(going: Going) {
    let out = tempfile::NamedTempFile::new().expect("a file for the program's input");
    let unread = matches!(going, Going::ClosedUnread);
    let program = if unread {
        test_programs::says_ready_and_lines_then_copies_to(200, out.path())
    } else {
        format!(
            "stty raw -echo; echo READY; exec cat > '{}'",
            out.path().display()
        )
    };
    let pause = Pause::new(&["input-chunk"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &sh(&program));
    let mut owner = raw_owner(&jar.socket);
    let mut seen = Vec::new();
    assert!(
        output_until(&mut owner, &mut seen, "READY"),
        "the program started"
    );
    let mut frames = if matches!(going, Going::OutboxFull) {
        questions_past_the_outbox()
    } else {
        Vec::new()
    };
    frames.extend(spyc_jar::proto::encode(&Msg::Input {
        bytes: b"LINE\n".to_vec(),
    }));
    if matches!(going, Going::ClosedMidFrame) {
        let partial = spyc_jar::proto::encode(&Msg::SetInfo {
            key: "partial".into(),
            value: "dropped".into(),
        });
        frames.extend(&partial[..partial.len() - 1]);
    }
    owner.write_all(&frames).expect("the owner's last frames");
    let held = pause.reached("input-chunk");
    let kept = match going {
        Going::Shut => {
            owner.shutdown(std::net::Shutdown::Write).expect("shut");
            Some(owner)
        }
        Going::Closed => {
            while readable(&owner) {
                let _ = spyc_jar::proto::read_msg(&mut owner);
            }
            drop(owner);
            None
        }
        Going::ClosedUnread => {
            eventually("output left unread on the owner's side", || {
                readable(&owner)
            });
            drop(owner);
            None
        }
        Going::ClosedMidFrame => {
            drop(owner);
            None
        }
        Going::OutboxFull => {
            read_to_the_end(&mut owner);
            drop(owner);
            None
        }
    };
    eventually("the owner's lease to go", || {
        described(&jar, "owner").starts_with("none")
    });
    drop(held);
    let successor = jar.connect(Role::Owner);
    successor
        .send(&Msg::Input {
            bytes: b"NEXT\n".to_vec(),
        })
        .expect("the successor's line");
    let read = || std::fs::read_to_string(out.path()).unwrap_or_default();
    eventually("the successor's line read", || read().contains("NEXT"));
    assert_eq!(
        read(),
        "LINE\nNEXT\n",
        "the program got its gone owner's last line once, ahead of the successor's ({going:?})"
    );
    drop(kept);
}

/// An owner that shuts its sending side after its last line.
#[test]
fn the_last_line_of_an_owner_that_shuts_its_side_reaches_the_program() {
    an_owners_last_line_reaches_a_program_that_reads(Going::Shut);
}

/// An owner that closes after its last line, having read all the jar sent.
#[test]
fn the_last_line_of_an_owner_that_closes_reaches_the_program() {
    an_owners_last_line_reaches_a_program_that_reads(Going::Closed);
}

/// An owner that closes after its last line with the jar's output unread.
#[test]
fn the_last_line_of_an_owner_that_closes_with_output_unread_reaches_the_program() {
    an_owners_last_line_reaches_a_program_that_reads(Going::ClosedUnread);
}

/// An owner that closes after its last line and the start of one more frame.
#[test]
fn the_last_line_of_an_owner_that_closes_mid_frame_reaches_the_program() {
    an_owners_last_line_reaches_a_program_that_reads(Going::ClosedMidFrame);
}

/// An owner the jar stops writing to on a full outbox, its line sent after
/// the questions that filled it, that then closes.
#[test]
fn the_last_line_of_an_owner_closed_on_a_full_outbox_reaches_the_program() {
    an_owners_last_line_reaches_a_program_that_reads(Going::OutboxFull);
}

/// Issue #1838: one answer to one question always fits the outbox. The owner
/// stores two snapshots of 15 MiB, both of which a jar keeps, and asks for
/// them once while the jar's writers are held, so the whole answer waits in
/// its outbox (the pair sent behind the question is kept once it does). Let
/// go, the owner reads both snapshots and the list's end, and keeps its lease.
#[test]
fn one_fetch_of_the_largest_snapshots_a_jar_keeps_is_answered_whole() {
    let files = socket_dir();
    let hold = files.path().join("hold");
    let jar = Jar::start_env(
        &[("SPYC_JAR_HOLD_WRITERS", &hold)],
        &["--deadline-ms", "60000"],
        &["/bin/cat"],
    );
    // Welcomed, as a held writer would welcome nobody.
    let mut owner = raw_owner(&jar.socket);
    std::fs::write(&hold, "").expect("hold the writers");
    let formats = [spyc_jar::proto::SNAPSHOT_BINARY, SNAPSHOT_VT];
    for format in formats {
        let big = Snapshot {
            format,
            offset: 0,
            rows: 24,
            cols: 80,
            blob: vec![b'x'; 15 << 20],
        };
        spyc_jar::proto::write_msg(&mut owner, &Msg::StoreSnapshot(big)).expect("a snapshot");
    }
    let pair = |key: &str| Msg::SetInfo {
        key: key.into(),
        value: "kept".into(),
    };
    for msg in [Msg::FetchSnapshot, pair("behind")] {
        spyc_jar::proto::write_msg(&mut owner, &msg).expect("a question, and a pair behind it");
    }
    eventually("the pair behind the question to be kept", || {
        described(&jar, "behind") == "kept"
    });
    std::fs::remove_file(&hold).expect("let the writers go");
    // An ack wakes them to look.
    spyc_jar::proto::write_msg(&mut owner, &Msg::Ack { offset: 0 }).expect("an ack");
    let mut got = Vec::new();
    let end = loop {
        match spyc_jar::proto::read_msg(&mut owner) {
            Ok(Some(Msg::Snapshot(Some(s)))) => got.push((s.format, s.blob.len())),
            Ok(Some(Msg::Snapshot(None))) => break Ok(()),
            Ok(_) => {}
            Err(e) => break Err(e),
        }
    };
    assert!(
        end.is_ok() && got == formats.map(|f| (f, 15 << 20)),
        "the jar cut its answer to one question short: {got:?}, then {end:?}"
    );
    spyc_jar::proto::write_msg(&mut owner, &pair("after")).expect("a pair after the answer");
    eventually("the pair sent after the answer to be kept", || {
        described(&jar, "after") == "kept"
    });
    assert_eq!(described(&jar, "owner"), "connected", "the owner's lease");
}

/// #2090, F23's other half: a detach asked for after the owner has closed
/// leaves its last frames its own. The jar's reader holds the first of them
/// (`owner-acts`) while the owner closes, the jar's writer stops at a write it
/// can't make, and the program asks to be detached. The detach must leave the
/// lease to the reader (`detach-waits-on-reader`), and the pair sent last is
/// kept.
#[test]
fn a_detach_leaves_a_closed_owners_last_frames_its_own() {
    let files = socket_dir();
    let (said, _say) = super::release::fifo_in(&files, "say");
    let (asks, mut ask) = super::release::fifo_in(&files, "asks");
    // Prints each line the test says, beside the program that detaches.
    let program = format!(
        "while read l; do echo \"$l\"; done < '{}' & exec '{}' program-events < '{}'",
        said.display(),
        env!("CARGO_BIN_EXE_spyc-jar"),
        asks.display()
    );
    let pause = Pause::new(&["owner-acts", "writer-stops", "detach-waits-on-reader"]);
    let jar = Jar::start_env(&pause.env(), &["--deadline-ms", "600000"], &sh(&program));
    let mut owner = raw_owner(&jar.socket);
    assert!(
        output_until(&mut owner, &mut Vec::new(), "program: attached"),
        "premise: the program saw its owner attach"
    );
    for key in ["first", "last"] {
        let pair = Msg::SetInfo {
            key: key.into(),
            value: "kept".into(),
        };
        spyc_jar::proto::write_msg(&mut owner, &pair).expect("a last frame");
    }
    let reader = pause.reached("owner-acts");
    drop(owner);
    drop(said_until_the_writer_stops(&pause, &|line| {
        std::fs::write(&said, format!("{line}\n")).expect("say a line");
    }));
    ask.write_all(b"detach\n")
        .expect("ask the program to detach its owner");
    let mut waits = None;
    eventually("the detach to wait on the reader, or end the lease", || {
        waits = pause.at_now("detach-waits-on-reader");
        waits.is_some() || described(&jar, "owner").starts_with("none")
    });
    assert!(
        waits.is_some(),
        "a detach ended the lease, its reader holding frames the owner sent"
    );
    drop(waits);
    drop(reader);
    eventually("the lease to go at the end of what the owner sent", || {
        described(&jar, "owner").starts_with("none")
    });
    assert_eq!(described(&jar, "last"), "kept", "the owner's last pair");
}
