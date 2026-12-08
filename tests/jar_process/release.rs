//! An owner's going, as the jar reports it while it happens.

use super::*;
use crate::fork_lock::Fork;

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

/// Issue #1425, as its refuter found it: what an owner that has gone sent
/// and the program never took goes with it, the chunk the input's writer had
/// already taken included. The writer is held with that chunk
/// (`input-chunk`) while the owner goes; let on once the jar has seen it go,
/// it writes nothing of it, and a later owner's line is all the program gets.
#[test]
fn a_gone_owners_input_never_reaches_the_program() {
    let out = tempfile::NamedTempFile::new().expect("a file for the program's input");
    let pause = Pause::new(&["input-chunk"]);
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
    eventually("the next owner's line", || {
        std::fs::read(out.path()).is_ok_and(|b| b.windows(4).any(|w| w == b"NEXT"))
    });
    let got = std::fs::read(out.path()).expect("the program's input");
    assert!(
        !got.windows(4).any(|w| w == b"GONE"),
        "the program received input its gone owner sent ({} bytes in all)",
        got.len()
    );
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
    let made = Command::new("mkfifo")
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
/// An exit acknowledged by the owner it went to ends the jar when a detach
/// lets that owner's lease go between the ack's read and its decision
/// (`State::exit_sent_to`). The program has the jar detach its owner, held
/// as it lets the lease go (`owner-leaving`); the program exits, and the
/// owner reads the exit and acknowledges it, its reader held about to decide
/// (`ack-decides`). The lease goes, the detach held before it ends the
/// connection (`owner-released`), then the reader decides: the ack is the
/// owner's, so the jar refuses nothing and, lingering an hour for an ack,
/// ends.
#[test]
fn an_exit_acknowledged_as_a_detach_lets_the_lease_go_ends_the_jar() {
    let files = socket_dir();
    let asks = files.path().join("asks");
    let made = Command::new("mkfifo")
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
    let pause = Pause::with_later(&["ack-decides", "owner-released"], &["owner-leaving"]);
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
    let mut leaving = pause.reached("owner-leaving");
    owner
        .send(&Msg::Signal {
            signal: spyc_jar::proto::JarSignal::Hangup as i32,
        })
        .expect("end the program");
    loop {
        match next_msg(&mut owner) {
            Ok(Some(Msg::Exited { .. })) => break,
            Ok(Some(_)) => {}
            other => panic!("the owner wasn't sent the exit: {other:?}"),
        }
    }
    owner.send(&Msg::AckExit).expect("acknowledge the exit");
    let deciding = pause.reached("ack-decides");
    leaving
        .write_all(b"!")
        .expect("let the detach's release go");
    let released = pause.reached("owner-released");
    assert!(
        described(&jar, "owner").starts_with("none"),
        "premise: the detached owner's lease has gone"
    );
    drop(deciding);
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
    let made = Command::new("mkfifo")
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
