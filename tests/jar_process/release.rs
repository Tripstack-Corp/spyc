//! An owner's going, as the jar reports it while it happens.

use super::*;
use crate::fork_lock::Fork;
use spyc_jar::proto::reason;

/// Issue #1398: an owner going is never reported half-gone. While the jar
/// releases an owner (paused at `owner-released`), a lookup's `describe`
/// reads either the owner with its pid, or no owner: never an owner
/// `connected` with no pid, which spyc once took for another spyc's.
#[test]
fn a_query_during_an_owners_release_sees_it_whole_or_gone() {
    let pause = Pause::new(&["owner-released"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &["/bin/cat"]);
    let owner = jar.connect(Role::Owner);
    let pid = described(&jar, "owner_pid");
    assert!(
        !pid.is_empty(),
        "premise: a connected owner's pid is described"
    );
    drop(owner);
    let at = pause.reached("owner-released");
    let fields = describe_within(&jar.socket).expect("a describe during the release");
    drop(at);
    let (owner, owner_pid) = (field(&fields, "owner"), field(&fields, "owner_pid"));
    assert!(
        (owner == "connected" && owner_pid == pid) || owner.starts_with("none"),
        "a query during the release read owner {owner:?} with pid {owner_pid:?}"
    );
}

/// Issue #1425, as its refuter found it, and the owner's ruling of
/// 2026-12-06: what an owner that has gone sent and the program isn't taking
/// goes with it, the chunk the input's writer had already taken included.
/// The program reads nothing until the test says so, and the owner's input
/// fills its terminal before the bytes that matter. The writer is held with
/// the first chunk (`input-chunk`) while the owner goes; let on once the jar
/// has seen it go, it writes nothing more of it, and the program, reading at
/// last, gets what its terminal took and a later owner's line, never the
/// owner's last bytes. The filler's words are numbered, so what the program
/// reads must be an in-order start of it, then the later owner's line: a
/// chunk of it written again shows.
#[test]
fn a_gone_owners_input_never_reaches_the_program() {
    let out = tempfile::NamedTempFile::new().expect("a file for the program's input");
    let files = socket_dir();
    let go = files.path().join("go");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&go)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo go");
    // Read and written here, so the program's open of it never waits.
    let mut gate = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&go)
        .expect("the program's gate");
    let pause = Pause::new(&["input-chunk"]);
    let mut jar = Jar::start_env(
        &pause.env(),
        &[],
        &sh(&format!(
            "stty raw -echo; echo READY; read l < '{}'; exec cat > {}",
            go.display(),
            out.path().display()
        )),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, true, |s| s.contains("READY"));
    let filler: Vec<u8> = (0..1u32 << 17)
        .flat_map(|i| format!("F{i:07}").into_bytes())
        .collect();
    owner
        .send(&Msg::Input {
            bytes: filler.clone(),
        })
        .expect("input that fills the program's terminal");
    owner
        .send(&Msg::Input {
            bytes: b"GONE".repeat(1024),
        })
        .expect("input");
    let at = pause.reached("input-chunk");
    drop(owner);
    eventually("the owner's going", || {
        described(&jar, "owner").starts_with("none")
    });
    drop(at);
    let next = jar.connect(Role::Owner);
    next.send(&Msg::Input {
        bytes: b"NEXT\n".to_vec(),
    })
    .expect("input");
    gate.write_all(b"go\n").expect("let the program read");
    // An in-order start of the filler, then the next owner's line: none of
    // the owner's last bytes, and nothing twice. Named as soon as it is read.
    let in_order = |got: &[u8]| {
        (0..=5).any(|j| got.ends_with(&b"NEXT\n"[..j]) && filler.starts_with(&got[..got.len() - j]))
    };
    eventually("the next owner's line", || {
        let got = std::fs::read(out.path()).unwrap_or_default();
        assert!(
            in_order(&got),
            "the program got more than an in-order start of its gone owner's input: {} bytes read",
            got.len()
        );
        got.ends_with(b"NEXT\n")
    });
}

/// Issue #1425's held chunk under the owner's ruling of 2026-12-06: the
/// input's writer is held with the first chunk of an owner's input
/// (`input-chunk`), all of it GONE, while the owner goes. The program
/// reads, so the release hands it what it takes at once of that input, the
/// held chunk's bytes included, and the test waits for the release to have
/// run (`owner-closed`). Let on, the writer writes nothing of its chunk: the
/// program gets the gone owner's input once, in order, then a later owner's
/// line.
#[test]
fn the_input_writer_never_writes_a_chunk_it_held_for_a_gone_owner() {
    let out = tempfile::NamedTempFile::new().expect("a file for the program's input");
    let pause = Pause::new(&["input-chunk", "owner-closed"]);
    let mut jar = Jar::start_env(
        &pause.env(),
        &[],
        &sh(&format!(
            "stty raw -echo; echo READY; exec cat > {}",
            out.path().display()
        )),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, true, |s| s.contains("READY"));
    // One chunk, its words numbered, so the chunk written again can't pass
    // for the rest of it.
    let sent: Vec<u8> = (0..512)
        .flat_map(|i| format!("GONE{i:04}").into_bytes())
        .collect();
    owner
        .send(&Msg::Input {
            bytes: sent.clone(),
        })
        .expect("input");
    let held = pause.reached("input-chunk");
    drop(owner);
    let released = pause.reached("owner-closed");
    drop(held);
    drop(released);
    let next = jar.connect(Role::Owner);
    next.send(&Msg::Input {
        bytes: b"NEXT\n".to_vec(),
    })
    .expect("input");
    // Some of the gone owner's input from its start, then the next owner's
    // line: anything else is named as soon as it is read.
    let in_order = |got: &[u8]| {
        (0..=5).any(|j| got.ends_with(&b"NEXT\n"[..j]) && sent.starts_with(&got[..got.len() - j]))
    };
    eventually("the next owner's line", || {
        let got = std::fs::read(out.path()).unwrap_or_default();
        assert!(
            in_order(&got),
            "the input's writer wrote the chunk it held for its gone owner: {} bytes read, {} sent",
            got.len(),
            sent.len()
        );
        got.ends_with(b"NEXT\n")
    });
}

/// Issue #1474, the program's detach: an owner the jar has ended for its
/// program (`detach`) is gone once its connection ends. Another thread
/// ended the connection, and the lease went only when the connection's
/// reader saw the end, so a lookup in between read the owner still
/// `connected`, which spyc takes for an owner present.
#[test]
fn a_detached_owner_is_gone_once_its_connection_ends() {
    let pause = Pause::new(&["owner-closed"]);
    let mut jar = Jar::start_env(
        &pause.env(),
        &[],
        &[env!("CARGO_BIN_EXE_spyc-jar"), "program-events"],
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, true, |s| s.contains("program: attached"));
    owner
        .send(&Msg::Input {
            bytes: b"detach\n".to_vec(),
        })
        .expect("ask the program to detach");
    let at = pause.reached("owner-closed");
    let fields = describe_within(&jar.socket).expect("a describe as the connection ends");
    drop(at);
    let owner_is = field(&fields, "owner");
    assert!(
        owner_is.starts_with("none"),
        "the owner reads {owner_is:?} once its connection has ended"
    );
}

/// Round 7 of slice J's refuter, on #1474: an owner's message the jar has
/// taken for the owner's never acts once the lease has gone, even when
/// another thread let it go between the jar's look and the act. The owner
/// sends a line; the jar's reader stands just before acting on it
/// (`owner-acts`) while the program has the jar detach the owner, which
/// lets the lease go on another thread. Let on, the line must not reach the
/// program's terminal: a successor's line, which the terminal echoes, comes
/// alone.
#[test]
fn a_line_taken_before_the_owner_went_never_reaches_the_program() {
    let files = socket_dir();
    let asks = files.path().join("asks");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&asks)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo asks");
    // Read and written here, so neither end waits for the other to open.
    let mut ask = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&asks)
        .expect("the program's FIFO");
    // The program asks for the detach when `detach` comes on the FIFO; what
    // it is typed, its terminal echoes into the log.
    let program = format!(
        "exec '{}' program-events < '{}'",
        env!("CARGO_BIN_EXE_spyc-jar"),
        asks.display()
    );
    let pause = Pause::new(&["owner-acts", "owner-closed"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &sh(&program));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    // Unacknowledged: an acknowledgement is an owner's message too, and the
    // line must be the first the jar takes for the owner's.
    read_until(&mut owner, false, |s| s.contains("program: attached"));
    owner
        .send(&Msg::Input {
            bytes: b"late\n".to_vec(),
        })
        .expect("a line");
    let at = pause.reached("owner-acts");
    ask.write_all(b"detach\n")
        .expect("ask the program to detach its owner");
    eventually("the detached owner's lease let go", || {
        field(&describe_within(&jar.socket).unwrap_or_default(), "owner").starts_with("none")
    });
    drop(at);
    drop(pause.reached("owner-closed"));
    let mut successor = jar.connect(Role::Owner);
    successor
        .send(&Msg::Replay { from: 0 })
        .expect("the successor's replay");
    successor
        .send(&Msg::Input {
            bytes: b"next\n".to_vec(),
        })
        .expect("the successor's line");
    let seen = read_until(&mut successor, false, |s| s.contains("next"));
    assert!(
        !seen.contains("late"),
        "a line taken before its owner went reached the program: {:?}",
        String::from_utf8_lossy(&seen.text)
    );
}
/// Issues #2458 and #2081, R21: what a gone owner sent and the program isn't
/// taking is dropped before the next owner can have the lease. The program
/// reads nothing until the test says so, and the first owner sends more than
/// its terminal takes, then goes, the jar held once the lease has gone
/// (`owner-released`). A new owner connects and types there, its line known
/// queued by the answer to a ping sent after it. Let on, and the program
/// reading at last, it gets what its terminal took of the first owner's
/// input, then the new owner's line: never the first owner's input to its
/// end, which waited in the jar.
#[test]
fn the_next_owners_first_input_never_carries_the_last_owners() {
    let out = tempfile::NamedTempFile::new().expect("a file for the program's input");
    let files = socket_dir();
    let (go, mut gate) = fifo_in(&files, "go");
    let pause = Pause::new(&["owner-released"]);
    let mut jar = Jar::start_env(
        &pause.env(),
        &["--deadline-ms", "600000"],
        &sh(&format!(
            "stty raw -echo; echo READY; read l < '{}'; exec cat > '{}'",
            go.display(),
            out.path().display()
        )),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, true, |s| s.contains("READY"));
    let sent: Vec<u8> = (0..1u32 << 17)
        .flat_map(|i| format!("G{i:07}").into_bytes())
        .collect();
    owner
        .send(&Msg::Input {
            bytes: sent.clone(),
        })
        .expect("more input than the program's terminal takes");
    drop(owner);
    let released = pause.reached("owner-released");
    let mut next = jar.connect(Role::Owner);
    next.send(&Msg::Input {
        bytes: b"NEXT\n".to_vec(),
    })
    .expect("the next owner's line");
    next.send(&Msg::Ping { n: 7 }).expect("a ping behind it");
    recv_matching(&mut next, |m| matches!(m, Msg::Pong { n: 7 }));
    drop(released);
    gate.write_all(b"go\n").expect("let the program read");
    eventually("the next owner's line", || {
        std::fs::read(out.path()).is_ok_and(|got| got.ends_with(b"NEXT\n"))
    });
    let got = std::fs::read(out.path()).expect("the program's input");
    let before = &got[..got.len() - b"NEXT\n".len()];
    assert!(
        sent.starts_with(before),
        "the program got more than an in-order start of its gone owner's input: {} bytes read",
        got.len()
    );
    assert!(
        before.len() < sent.len(),
        "what the gone owner left unread, {} bytes in all, went to the program ahead of the next owner's line",
        sent.len()
    );
}

/// A FIFO `name` in `dir`, open here to read and write, so neither end's
/// open waits for the other.
pub fn fifo_in(dir: &tempfile::TempDir, name: &str) -> (PathBuf, std::fs::File) {
    let at = dir.path().join(name);
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&at)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo {name}");
    let open = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&at)
        .expect("open the FIFO");
    (at, open)
}

/// Issue #2085: an owner's message the jar took for the owner's, not yet
/// acted on (`owner-acts`), while the lease went to another owner. The
/// detach that let it go is held before it ends the last owner's connection
/// (`owner-released`), so that owner still hears what the jar answers.
struct Overtaken {
    jar: Jar,
    /// The owner now, if another came.
    next: Option<Client>,
    /// The last owner, its connection not yet ended.
    gone: Client,
    acts: Option<Gate>,
    _released: Gate,
    _pause: Pause,
    _asks: std::fs::File,
    _files: tempfile::TempDir,
}

impl Overtaken {
    /// [`Overtaken::by_none`], and then a new owner connects.
    fn by(extra: &[&str], prelude: &str, late: impl FnOnce(&Seen) -> Msg) -> Self {
        let mut held = Self::by_none(extra, prelude, late);
        held.next = Some(held.jar.connect(Role::Owner));
        held
    }

    /// The first owner reads until the program has seen it attach, then sends
    /// `late` of what it read. The jar's reader stands about to act on it
    /// while the program, which first runs `prelude`, has the jar detach that
    /// owner.
    fn by_none(extra: &[&str], prelude: &str, late: impl FnOnce(&Seen) -> Msg) -> Self {
        let files = socket_dir();
        let (asks, mut ask) = fifo_in(&files, "asks");
        let program = format!(
            "{prelude} exec '{}' program-events < '{}'",
            env!("CARGO_BIN_EXE_spyc-jar"),
            asks.display()
        );
        let pause = Pause::new(&["owner-acts", "owner-released"]);
        let extra: Vec<&str> = extra
            .iter()
            .copied()
            .chain(["--deadline-ms", "600000"])
            .collect();
        let mut jar = Jar::start_env(&pause.env(), &extra, &sh(&program));
        let mut gone = jar.connect(Role::Owner);
        gone.send(&Msg::Replay { from: 0 }).expect("replay");
        // Unacknowledged: `late` must be the first message the jar takes for
        // the owner's.
        let seen = read_until(&mut gone, false, |s| s.contains("program: attached"));
        gone.send(&late(&seen)).expect("the late message");
        let acts = pause.reached("owner-acts");
        ask.write_all(b"detach\n")
            .expect("ask the program to detach its owner");
        let released = pause.reached("owner-released");
        Self {
            jar,
            next: None,
            gone,
            acts: Some(acts),
            _released: released,
            _pause: pause,
            _asks: ask,
            _files: files,
        }
    }

    /// The owner that came after.
    const fn next(&mut self) -> &mut Client {
        self.next.as_mut().expect("another owner connected")
    }

    /// Let the jar act on the late message, and wait until it has: it answers
    /// a connection's frames in order, so it has once it answers a ping sent
    /// after. The reason it refused the message with, if it did.
    fn act(&mut self) -> Option<u16> {
        drop(self.acts.take());
        self.gone.send(&Msg::Ping { n: 7 }).expect("a ping");
        let mut refused = None;
        loop {
            match recv_matching(&mut self.gone, |m| {
                matches!(m, Msg::Refused { .. } | Msg::Pong { n: 7 })
            }) {
                Msg::Refused { reason, .. } => refused = Some(reason),
                _ => return refused,
            }
        }
    }
}

/// Issue #2085: a snapshot a gone owner stored too late never takes the
/// place of the next owner's.
#[test]
fn a_gone_owners_snapshot_never_replaces_the_next_owners() {
    let snap = |blob: &[u8], offset| Snapshot {
        format: SNAPSHOT_VT,
        offset,
        rows: 24,
        cols: 80,
        blob: blob.to_vec(),
    };
    let mut held = Overtaken::by(&[], "", |_| {
        Msg::StoreSnapshot(snap(b"the gone owner's", 0))
    });
    let theirs = snap(b"the next owner's", 1);
    held.next()
        .send(&Msg::StoreSnapshot(theirs.clone()))
        .expect("the next owner's snapshot");
    eventually("the next owner's snapshot to be stored", || {
        described(&held.jar, "snapshots") == format!("{SNAPSHOT_VT}@1")
    });
    let refused = held.act();
    held.next().send(&Msg::FetchSnapshot).expect("fetch");
    let kept = recv_matching(held.next(), |m| matches!(m, Msg::Snapshot(_)));
    assert_eq!(
        kept,
        Msg::Snapshot(Some(theirs)),
        "a gone owner's snapshot took the place of the next owner's"
    );
    assert_eq!(refused, Some(reason::ROLE_NOT_PERMITTED), "its answer");
}

/// Issue #2085: a pair a gone owner set too late never takes the place of
/// the next owner's: here its MCP socket (R30a), which the lease's going has
/// just dropped.
#[test]
fn a_gone_owners_pair_is_never_the_next_owners() {
    let pair = |value: &str| Msg::SetInfo {
        key: "owner_mcp".into(),
        value: value.into(),
    };
    let mut held = Overtaken::by(&[], "", |_| pair("/the/gone/owners"));
    held.next()
        .send(&pair("/the/next/owners"))
        .expect("the next owner's pair");
    eventually("the next owner's pair to be kept", || {
        described(&held.jar, "owner_mcp") == "/the/next/owners"
    });
    let refused = held.act();
    assert_eq!(
        described(&held.jar, "owner_mcp"),
        "/the/next/owners",
        "a gone owner's pair took the place of the next owner's"
    );
    assert_eq!(refused, Some(reason::ROLE_NOT_PERMITTED), "its answer");
}

/// Issue #2085, R11: a gone owner's late ack never counts as the next
/// owner's, which would let the program print on past the window the next
/// owner has yet to read. The first owner read most of a window and its ack
/// of it is late; the new owner has acknowledged nothing. The program then
/// prints without end, and the new owner acknowledges a little at a time:
/// at every step the jar has read no more than one read (`PTY_READ`, 8 KiB)
/// past the window from what the new owner acknowledged.
#[test]
fn a_gone_owners_ack_opens_no_window_for_the_next_owner() {
    const WINDOW: u64 = 65_536;
    let files = socket_dir();
    let (go, mut gate) = fifo_in(&files, "go");
    let prelude = format!(
        "{{ read l < '{}'; {MILLION_BS}; }} & head -c 57344 /dev/zero | tr '\\000' a;",
        go.display()
    );
    let mut read = 0;
    let mut held = Overtaken::by(&["--window", &WINDOW.to_string()], &prelude, |seen| {
        read = seen.next_offset.expect("the program printed");
        Msg::Ack { offset: read }
    });
    assert!(
        (57_344..WINDOW).contains(&read),
        "premise: the first owner read most of a window: {read} bytes"
    );
    let refused = held.act();
    gate.write_all(b"go\n").expect("let the program print on");
    let mut acked = 0;
    while acked < read {
        let printed = || printed_in(&described(&held.jar, "log"));
        while_it_grows("the program to fill the window", printed, |n| {
            n >= acked + WINDOW
        });
        let printed = printed();
        assert!(
            printed < acked + WINDOW + 8_192,
            "the program printed {printed} bytes with {acked} acknowledged by its owner, \
             against a window of {WINDOW}"
        );
        acked = printed - WINDOW + 1;
        held.next()
            .send(&Msg::Ack { offset: acked })
            .expect("acknowledge a little more");
    }
    assert_eq!(refused, Some(reason::ROLE_NOT_PERMITTED), "its answer");
}

/// Issue #2458: a gone owner's late message is refused, and changes nothing,
/// while the jar has no owner too: a resize, a pair, a snapshot or an ack.
#[test]
fn a_gone_owners_late_message_is_refused_while_no_owner_has_the_jar() {
    let late = [
        (
            "size",
            Msg::Resize {
                rows: 41,
                cols: 133,
                px_w: 0,
                px_h: 0,
            },
        ),
        (
            "owner_mcp",
            Msg::SetInfo {
                key: "owner_mcp".into(),
                value: "/the/gone/owners".into(),
            },
        ),
        (
            "snapshots",
            Msg::StoreSnapshot(Snapshot {
                format: SNAPSHOT_VT,
                offset: 0,
                rows: 24,
                cols: 80,
                blob: b"the gone owner's".to_vec(),
            }),
        ),
        ("owner", Msg::Ack { offset: 1 }),
    ];
    for (key, late) in late {
        let what = format!("{late:?}");
        let mut held = Overtaken::by_none(&[], "", move |_| late);
        assert!(
            described(&held.jar, "owner").starts_with("none"),
            "premise: no owner has the jar"
        );
        let before = described(&held.jar, key);
        let refused = held.act();
        assert_eq!(refused, Some(reason::ROLE_NOT_PERMITTED), "{what}");
        assert_eq!(described(&held.jar, key), before, "{key} after {what}");
    }
}

/// An exit acknowledged by the owner it went to ends the jar when a detach
/// lets that owner's lease go between the ack's read and its decision
/// (`State::exit_sent_to`). The program has the jar detach its owner, held
/// as it lets the lease go (`owner-leaving`); the program exits, and the
/// jar's writer is held once it has written the exit (`exit-written`). The
/// owner reads the exit and acknowledges it, its reader held about to decide
/// (`ack-decides`). The lease goes, the detach held before it ends the
/// connection (`owner-released`), then the reader decides (`ack-decided`)
/// before the writer goes on (#1939): the ack is the owner's, so the jar
/// refuses nothing and, lingering an hour for an ack, ends. It may end
/// before it reaches `ack-decided`, which the test takes as the same.
#[test]
fn an_exit_acknowledged_as_a_detach_lets_the_lease_go_ends_the_jar() {
    let files = socket_dir();
    let asks = files.path().join("asks");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&asks)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo asks");
    // Read and written here, so neither end waits for the other to open.
    let mut ask = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&asks)
        .expect("the program's FIFO");
    let program = format!(
        "exec '{}' program-events < '{}'",
        env!("CARGO_BIN_EXE_spyc-jar"),
        asks.display()
    );
    let pause = Pause::with_later(
        &[
            "exit-written",
            "ack-decides",
            "ack-decided",
            "owner-released",
        ],
        &["owner-leaving"],
    );
    let mut jar = Jar::spawn_with(
        None,
        &pause.env(),
        None,
        &[],
        &sh(&program),
        Some(Duration::from_secs(3600)),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, false, |s| s.contains("program: attached"));
    pause.make("owner-leaving");
    ask.write_all(b"detach\n")
        .expect("ask the program to detach its owner");
    let leaving = pause.reached("owner-leaving");
    owner
        .send(&Msg::Signal {
            signal: spyc_jar::proto::JarSignal::Hangup as i32,
        })
        .expect("end the program");
    let written = pause.reached("exit-written");
    loop {
        match next_msg(&mut owner) {
            Ok(Some(Msg::Exited { .. })) => break,
            Ok(Some(_)) => {}
            other => panic!("the owner wasn't sent the exit: {other:?}"),
        }
    }
    owner.send(&Msg::AckExit).expect("acknowledge the exit");
    let deciding = pause.reached("ack-decides");
    drop(leaving);
    let released = pause.reached("owner-released");
    assert!(
        described(&jar, "owner").starts_with("none"),
        "premise: the detached owner's lease has gone"
    );
    drop(deciding);
    // A taken ack ends the jar the next time anything wakes its reaper, so
    // it may end before it reaches `ack-decided` (#2122). Ended while its
    // writer is still held at `exit-written`, it took the ack before the
    // writer went on; a refused ack would leave it lingering an hour.
    if let Some(decided) = pause.reached_or_ended("ack-decided", &mut jar) {
        drop(decided);
    } else {
        let status = jar.process.try_wait().ok().flatten();
        assert!(
            status.is_some_and(|s| s.success()),
            "the jar ended on the ack, but not as a taken ack ends it: {status:?}"
        );
    }
    drop(written);
    // Its connection still open, the owner hears a refusal of its ack, or
    // the end of the jar.
    loop {
        match next_msg(&mut owner) {
            Ok(Some(Msg::Refused { reason, why })) => {
                panic!("the jar refused the ack of the owner its exit went to: {reason} {why}")
            }
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    drop(released);
    eventually("the acknowledged jar to end", || !jar.socket.exists());
}

/// An owner whose lease a detach let go, its connection not yet closed, is
/// never sent an exit it can't acknowledge (#1939). The detach is held once
/// the lease has gone (`owner-released`), the program is ended, and a reader
/// sees the exit. Whatever the jar would send the old owner then has gone out
/// ahead of the answer to its second ping; an exit among it takes its ack.
/// The jar, lingering an hour for an ack, ends on an ack from whoever it sent
/// the exit to: the old owner, or the next.
#[test]
fn an_owner_detached_before_the_exit_is_never_sent_one_it_cant_acknowledge() {
    let files = socket_dir();
    let asks = files.path().join("asks");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&asks)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo asks");
    // Read and written here, so neither end waits for the other to open.
    let mut ask = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&asks)
        .expect("the program's FIFO");
    let program = format!(
        "exec '{}' program-events < '{}'",
        env!("CARGO_BIN_EXE_spyc-jar"),
        asks.display()
    );
    let pause = Pause::new(&["owner-released"]);
    let mut jar = Jar::spawn_with(
        None,
        &pause.env(),
        None,
        &[],
        &sh(&program),
        Some(Duration::from_secs(3600)),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, false, |s| s.contains("program: attached"));
    ask.write_all(b"detach\n")
        .expect("ask the program to detach its owner");
    let released = pause.reached("owner-released");
    let mut reader = jar.connect(Role::Reader);
    reader
        .send(&Msg::Replay { from: 0 })
        .expect("the reader's replay");
    let pid = described(&jar, "program_pid");
    let hung_up = Command::new(crate::fork_lock::tool("kill"))
        .args(["-HUP", pid.as_str()])
        .fork_status()
        .expect("kill");
    assert!(hung_up.success(), "end the program");
    read_until(&mut reader, false, |s| {
        s.frames.iter().any(|f| matches!(f, Msg::Exited { .. }))
    });
    drop(reader);
    // The exit is due to every connection now: the old owner's writer, woken
    // by the first answer, writes all it would before it takes the second.
    let mut sent_the_exit = false;
    for n in [1, 2] {
        owner.send(&Msg::Ping { n }).expect("ping the old owner");
        loop {
            match next_msg(&mut owner) {
                Ok(Some(Msg::Pong { n: answered })) if answered == n => break,
                Ok(Some(Msg::Exited { .. })) => sent_the_exit = true,
                Ok(Some(_)) => {}
                other => panic!("the old owner's connection ended while held: {other:?}"),
            }
        }
    }
    if sent_the_exit {
        owner.send(&Msg::AckExit).expect("acknowledge the exit");
        owner.send(&Msg::Ping { n: 3 }).expect("ping after the ack");
        loop {
            match next_msg(&mut owner) {
                Ok(Some(Msg::Refused { reason, why })) => {
                    panic!(
                        "the jar refused the ack of an owner it sent the exit to: {reason} {why}"
                    )
                }
                Ok(Some(Msg::Pong { n: 3 })) => break,
                Ok(Some(_)) => {}
                _ => break,
            }
        }
        drop(released);
        drop(owner);
        assert!(
            jar.ended(),
            "the jar ends on the ack of the owner it sent the exit to"
        );
        return;
    }
    drop(released);
    drop(owner);
    let (mut taker, welcome) = jar.welcome(Role::Owner);
    assert!(
        matches!(welcome, Msg::Welcome { .. }),
        "the ownerless jar didn't welcome the take: {welcome:?}"
    );
    taker
        .send(&Msg::Replay { from: 0 })
        .expect("the take's replay");
    read_until(&mut taker, false, |s| {
        s.frames.iter().any(|f| matches!(f, Msg::Exited { .. }))
    });
    taker.send(&Msg::AckExit).expect("the take's ack");
    assert!(jar.ended(), "the taken jar ends on its owner's ack");
}

/// An exit is recorded as sent to its owner when the jar's writer takes it
/// to write, so a detach that lets the lease go between that take and the
/// write leaves the owner's ack of it taken (#1939). The program has the jar
/// detach its owner, held as it lets the lease go (`owner-leaving`); the
/// program exits, and the writer is held with the exit taken, not yet
/// written (`exit-taken`). The lease goes, the detach held before it ends
/// the connection (`owner-released`), then the writer writes the exit: the
/// owner acknowledges it, and the jar, lingering an hour for an ack, refuses
/// nothing and ends.
#[test]
fn an_exit_taken_before_a_detach_lets_the_lease_go_has_its_ack_taken() {
    let files = socket_dir();
    let asks = files.path().join("asks");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&asks)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo asks");
    // Read and written here, so neither end waits for the other to open.
    let mut ask = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&asks)
        .expect("the program's FIFO");
    let program = format!(
        "exec '{}' program-events < '{}'",
        env!("CARGO_BIN_EXE_spyc-jar"),
        asks.display()
    );
    let pause = Pause::with_later(&["exit-taken", "owner-released"], &["owner-leaving"]);
    let mut jar = Jar::spawn_with(
        None,
        &pause.env(),
        None,
        &[],
        &sh(&program),
        Some(Duration::from_secs(3600)),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, false, |s| s.contains("program: attached"));
    pause.make("owner-leaving");
    ask.write_all(b"detach\n")
        .expect("ask the program to detach its owner");
    let leaving = pause.reached("owner-leaving");
    owner
        .send(&Msg::Signal {
            signal: spyc_jar::proto::JarSignal::Hangup as i32,
        })
        .expect("end the program");
    let taken = pause.reached("exit-taken");
    drop(leaving);
    // Only this detach is held there.
    let _ = std::fs::remove_file(pause.dir.path().join("owner-leaving"));
    let released = pause.reached("owner-released");
    assert!(
        described(&jar, "owner").starts_with("none"),
        "premise: the detached owner's lease has gone"
    );
    drop(taken);
    loop {
        match next_msg(&mut owner) {
            Ok(Some(Msg::Exited { .. })) => break,
            Ok(Some(_)) => {}
            other => panic!("the owner wasn't sent the exit taken for it: {other:?}"),
        }
    }
    owner.send(&Msg::AckExit).expect("acknowledge the exit");
    // A jar that takes the ack has nothing left to hold and ends, so a frame
    // written after the ack can meet a closed socket (#2120). What the jar
    // says is read first: a refusal fails, the connection's end passes, and a
    // jar still up is pinged, its pong coming after any refusal of the ack.
    let mut pinged = false;
    let mut patience = Patience::new("the jar's word on the ack");
    loop {
        match owner.recv(Duration::from_millis(200)) {
            Ok(Some(Msg::Refused { reason, why })) => {
                panic!(
                    "the jar refused the ack of the owner its exit was taken for: {reason} {why}"
                )
            }
            Ok(Some(Msg::Pong { n: 1 })) => break,
            Ok(Some(_)) => {}
            Ok(None) if !pinged => {
                // A jar that ends meanwhile fails the write, and the next
                // read says so.
                let _ = owner.send(&Msg::Ping { n: 1 });
                pinged = true;
            }
            Ok(None) => patience.tick(String::new),
            Err(e) => {
                let kind = e.downcast_ref::<std::io::Error>().map(std::io::Error::kind);
                assert!(
                    matches!(
                        kind,
                        Some(
                            std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                        )
                    ),
                    "the owner's connection ended other than by the jar's end: {e:#}"
                );
                break;
            }
        }
    }
    drop(released);
    assert!(jar.ended(), "the jar ends on the owner's ack");
}

/// An ack of the exit the owner sent before a detach ended its connection is
/// read and taken, though the jar hadn't read it when the detach let the
/// lease go and closed the connection (#2082). The program has the jar detach
/// its owner, held as it lets the lease go (`owner-leaving`); the program is
/// ended and its exit goes to the owner. The owner sends a frame its reader
/// is held on (`owner-acts`), then the ack, which waits unread in the
/// socket. The detach lets the lease go and closes the connection, which the
/// owner sees end; then the reader goes on. It must hear the ack
/// (`exit-ack-heard`) before it stops reading (`owner-read-ended`), and the
/// jar, lingering an hour for an ack, ends.
#[test]
fn an_exit_ack_unread_when_a_detach_closes_the_connection_is_taken() {
    let files = socket_dir();
    let asks = files.path().join("asks");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&asks)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo asks");
    // Read and written here, so neither end waits for the other to open.
    let mut ask = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&asks)
        .expect("the program's FIFO");
    let program = format!(
        "exec '{}' program-events < '{}'",
        env!("CARGO_BIN_EXE_spyc-jar"),
        asks.display()
    );
    let pause = Pause::with_later(
        &["owner-acts", "exit-ack-heard", "owner-read-ended"],
        &["owner-leaving"],
    );
    let mut jar = Jar::spawn_with(
        None,
        &pause.env(),
        None,
        &[],
        &sh(&program),
        Some(Duration::from_secs(3600)),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, false, |s| s.contains("program: attached"));
    pause.make("owner-leaving");
    ask.write_all(b"detach\n")
        .expect("ask the program to detach its owner");
    let leaving = pause.reached("owner-leaving");
    // Only this detach is held there.
    let _ = std::fs::remove_file(pause.dir.path().join("owner-leaving"));
    // Ended from outside, so no frame of the owner's reaches its reader yet.
    let pid = described(&jar, "program_pid");
    let hung_up = Command::new(crate::fork_lock::tool("kill"))
        .args(["-HUP", pid.as_str()])
        .fork_status()
        .expect("kill");
    assert!(hung_up.success(), "end the program");
    loop {
        match next_msg(&mut owner) {
            Ok(Some(Msg::Exited { .. })) => break,
            Ok(Some(_)) => {}
            other => panic!("the owner wasn't sent the exit: {other:?}"),
        }
    }
    owner
        .send(&Msg::Ack { offset: 0 })
        .expect("a frame to hold the reader on");
    let acting = pause.reached("owner-acts");
    owner.send(&Msg::AckExit).expect("acknowledge the exit");
    drop(leaving);
    // To the end of what the jar sends: the detach has let the lease go,
    // then closed the connection, the ack still unread.
    while let Ok(Some(_)) = next_msg(&mut owner) {}
    assert!(
        described(&jar, "owner").starts_with("none"),
        "premise: the detached owner's lease has gone"
    );
    drop(acting);
    // The reader stops at the first of the two it comes to.
    let mut patience = Patience::new("the reader to hear the ack or reach the end");
    let heard = loop {
        if let Some(at) = pause.at_now("exit-ack-heard") {
            break at;
        }
        assert!(
            pause.at_now("owner-read-ended").is_none(),
            "the jar stopped reading the owner's connection without its ack"
        );
        patience.tick(String::new);
        std::thread::sleep(Duration::from_millis(20));
    };
    drop(heard);
    if let Some(closed) = pause.reached_or_ended("owner-read-ended", &mut jar) {
        drop(closed);
    }
    assert!(jar.ended(), "the jar ends on the owner's ack");
}

/// A detached owner's connection is let go (`conn::release`), so the jar
/// shuts it both ways (`Conn::close`) and reads nothing more from it: only
/// a connection that holds the lease is left open to read. The program has
/// the jar detach its owner, which reads to the end of what the jar sends it
/// and then sends a frame: the frame must fail. Linux only: there a socket
/// shut both ways fails its peer's next write at once, which macOS isn't
/// known to do.
#[cfg(target_os = "linux")]
#[test]
fn a_detached_owners_connection_is_read_no_more() {
    let files = socket_dir();
    let asks = files.path().join("asks");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&asks)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo asks");
    // Read and written here, so neither end waits for the other to open.
    let mut ask = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&asks)
        .expect("the program's FIFO");
    let program = format!(
        "exec '{}' program-events < '{}'",
        env!("CARGO_BIN_EXE_spyc-jar"),
        asks.display()
    );
    // A deadline past the test's length: the owner's lease goes by the
    // detach, never by its silence.
    let mut jar = Jar::start(&["--deadline-ms", "600000"], &sh(&program));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, false, |s| s.contains("program: attached"));
    ask.write_all(b"detach\n")
        .expect("ask the program to detach its owner");
    // To the end of what the jar sends: the detach has let the lease go,
    // then closed the connection.
    while let Ok(Some(_)) = next_msg(&mut owner) {}
    assert!(
        described(&jar, "owner").starts_with("none"),
        "premise: the detached owner's lease has gone"
    );
    let after = owner.send(&Msg::Ping { n: 1 });
    assert!(
        after.is_err(),
        "the jar still reads the connection of an owner it detached"
    );
}

/// #2090, F23: a program that asks to be detached is, though its owner takes
/// nothing more (it shut its reading side) and so never gets the program's
/// last words. The jar waited for them to go out for as long as that owner
/// kept its lease, here until it fell silent. Linux only: macOS isn't known
/// to fail a write to a client that shut only its reading side.
#[cfg(target_os = "linux")]
#[test]
fn a_detach_doesnt_wait_on_an_owner_that_takes_nothing_more() {
    use super::last_frames::{output_until, raw_owner};
    let files = socket_dir();
    let (asks, mut ask) = fifo_in(&files, "asks");
    let program = format!(
        "exec '{}' program-events < '{}'",
        env!("CARGO_BIN_EXE_spyc-jar"),
        asks.display()
    );
    let jar = Jar::start(&["--deadline-ms", "60000"], &sh(&program));
    let mut owner = raw_owner(&jar.socket);
    assert!(
        output_until(&mut owner, &mut Vec::new(), "program: attached"),
        "premise: the program saw its owner attach"
    );
    owner
        .shutdown(std::net::Shutdown::Read)
        .expect("shut the reading side");
    ask.write_all(b"detach\n")
        .expect("ask the program to detach its owner");
    eventually("the owner's lease to go", || {
        described(&jar, "owner").starts_with("none")
    });
    assert_eq!(
        described(&jar, "owner_left"),
        "detached",
        "why the owner's lease went"
    );
}
