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
