//! An owner's going, as the jar reports it while it happens.

use super::*;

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

/// Issue #1474: an owner that has handed the jar on (R22) is gone once its
/// connection ends, so a successor that connects as soon as it sees the end
/// is welcomed. The jar ended the connection, then let the lease go, and a
/// successor in between met "the jar already has an owner". The jar's
/// reader stands just after the end (`owner-closed`) while the successor
/// connects.
#[test]
fn a_successor_is_welcomed_once_the_released_owners_connection_ends() {
    let pause = Pause::new(&["owner-closed"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &["/bin/cat"]);
    let owner = jar.connect(Role::Owner);
    owner
        .send(&Msg::Release {
            token: NEXT_TOKEN.to_vec(),
        })
        .expect("release");
    let at = pause.reached("owner-closed");
    let next = connect_within(&jar, Role::Owner, NEXT_TOKEN, WAIT);
    drop(at);
    assert!(
        next.is_ok(),
        "the successor is welcomed once the release has ended the owner's connection: {:?}",
        next.err()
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
/// (`owner-acts`) while the owner's connection goes and its writer, failing
/// to write, lets the lease go. Let on, the line must not reach the
/// program: a successor's line, which the program does get, comes alone.
#[test]
#[ignore = "red until a gone owner's message can't act (fix/jar-owner-acts-exact-1474)"]
fn a_line_taken_before_the_owner_went_never_reaches_the_program() {
    let out = tempfile::NamedTempFile::new().expect("a file for what the program reads");
    let program = format!(
        "stty -echo; (while :; do echo tick; sleep 0.1; done) & exec cat > {}",
        out.path().display()
    );
    let pause = Pause::new(&["owner-acts", "owner-closed"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &sh(&program));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    // Unacknowledged: an acknowledgement is an owner's message too, and the
    // line must be the first the jar takes for the owner's.
    read_until(&mut owner, false, |s| s.contains("tick"));
    owner
        .send(&Msg::Input {
            bytes: b"late\n".to_vec(),
        })
        .expect("a line");
    let at = pause.reached("owner-acts");
    drop(owner);
    eventually("the gone owner's lease let go", || {
        field(&describe_within(&jar.socket).unwrap_or_default(), "owner").starts_with("none")
    });
    drop(at);
    drop(pause.reached("owner-closed"));
    let successor = jar.connect(Role::Owner);
    successor
        .send(&Msg::Input {
            bytes: b"next\n".to_vec(),
        })
        .expect("the successor's line");
    let read = || std::fs::read_to_string(out.path()).unwrap_or_default();
    eventually("the successor's line read", || read().contains("next"));
    assert!(
        !read().contains("late"),
        "a line taken before its owner went reached the program: {:?}",
        read()
    );
}
