//! An owner's last frames (the owner's ruling of 2026-12-06): a connection is
//! an ordered stream, and every whole frame an owner sent before it shut its
//! side or closed is the owner's and is acted on. The jar writes to the owner
//! after its end, as a program that prints does, while its reader still holds
//! those frames: the lease stays until the reader reaches the end of what the
//! owner sent, an end of file or, for an owner that closed with output unread,
//! a reset. A partial frame at the end is dropped.

use super::*;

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
fn raw_owner(socket: &std::path::Path) -> UnixStream {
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
fn readable(s: &UnixStream) -> bool {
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
fn output_until(s: &mut UnixStream, seen: &mut Vec<u8>, needle: &str) -> bool {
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
fn said_until_the_writer_stops(pause: &Pause, say: &impl Fn(&str)) -> std::fs::File {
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
    let made = Command::new("mkfifo").arg(&said).status().expect("mkfifo");
    assert!(made.success(), "mkfifo say");
    // The program prints each line the test says, and writes its input to
    // a file.
    let program = format!(
        "stty raw -echo; exec 3<>'{}'; (while IFS= read -r l <&3; do echo \"$l\"; done) & \
         echo READY; exec cat > '{}'",
        said.display(),
        out.display()
    );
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
    let mut leaving = pause.reached("owner-leaving");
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
    leaving.write_all(b"!").expect("let the lease go");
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
