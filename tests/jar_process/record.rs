//! What a jar leaves behind when it fails: a record its user can read.

use super::*;

/// Issue #1427 (review finding B2): a jar whose thread panics doesn't live on
/// half-alive. It ends, with code 101, and its panic is in a log beside its
/// socket that its description names (`record`), private to its user. Here the
/// program's input thread panics as it takes the owner's first input.
#[test]
#[ignore = "red until #1427 (fix/jar-failure-record-1427)"]
fn a_jar_whose_thread_panics_ends_and_says_why() {
    let mut jar = Jar::start_env(
        &[("SPYC_JAR_PANIC", std::path::Path::new("jar-input"))],
        &[],
        &["/bin/cat"],
    );
    let log = PathBuf::from(described(&jar, "record"));
    let owner = jar.connect(Role::Owner);
    owner
        .send(&Msg::Input {
            bytes: b"x\n".to_vec(),
        })
        .expect("input");
    assert!(
        jar.ended_within(WAIT),
        "a jar whose input thread panicked lives on without it"
    );
    let status = jar.process.wait().expect("the jar's status");
    assert_eq!(
        status.code(),
        Some(101),
        "the jar's exit status: {status:?}"
    );
    assert!(
        log.is_absolute(),
        "the description names the jar's log: {log:?}"
    );
    let text = std::fs::read_to_string(&log).unwrap_or_else(|e| panic!("{}: {e}", log.display()));
    assert!(
        text.contains("jar-input") && text.contains("as SPYC_JAR_PANIC asks"),
        "the log says which thread panicked and why: {text:?}"
    );
    assert!(
        text.contains("101"),
        "the log says how the jar ended: {text:?}"
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&log)
        .expect("the log")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "the log is its user's alone");
}

/// Issue #1427: a jar that ends as it should, its program's exit collected,
/// leaves no log behind: there is nothing to say.
#[test]
#[ignore = "red until #1427 (fix/jar-failure-record-1427)"]
fn a_jar_that_ends_well_leaves_no_log() {
    let mut jar = Jar::start(&[], &sh("exit 0"));
    let log = PathBuf::from(described(&jar, "record"));
    assert!(
        log.is_absolute(),
        "the description names the jar's log: {log:?}"
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    recv_matching(&mut owner, |m| matches!(m, Msg::Exited { .. }));
    owner.send(&Msg::AckExit).expect("ack the exit");
    assert!(
        jar.ended_within(WAIT),
        "the jar outlived its collected exit"
    );
    assert!(
        !log.exists(),
        "a jar that ended well left {}",
        log.display()
    );
}
