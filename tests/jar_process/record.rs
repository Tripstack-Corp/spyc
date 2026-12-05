//! What a jar leaves behind when it fails: a record its user can read.

use super::*;

/// Issue #1427 (review finding B2): a jar whose thread panics doesn't live on
/// half-alive. It ends, with code 101, and its panic is in a log beside its
/// socket that its description names (`record`), private to its user. Here the
/// program's input thread panics as it takes the owner's first input.
#[test]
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
        jar.ended(),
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
    assert!(jar.ended(), "the jar outlived its collected exit");
    assert!(
        !log.exists(),
        "a jar that ended well left {}",
        log.display()
    );
}

/// What the record at `log` holds once the jar has seen its program end:
/// its description has an `exit` then (#1792).
fn once_its_program_ended(jar: &Jar, log: &std::path::Path) -> String {
    eventually("the jar to see its program end", || {
        spyc_jar::client::describe(&jar.socket).is_ok_and(|f| f.iter().any(|(k, _)| k == "exit"))
    });
    std::fs::read_to_string(log).unwrap_or_else(|e| format!("({}: {e})", log.display()))
}

/// Issue #1792: a jar's record says which signal ended its program, as the
/// jar keeps the program's exit for an owner.
#[test]
fn a_jar_records_the_signal_that_ended_its_program() {
    let jar = Jar::keeping_its_exit(&[], &["/bin/cat"]);
    let log = PathBuf::from(described(&jar, "record"));
    let program: i32 = described(&jar, "program_pid")
        .parse()
        .expect("the program's pid");
    assert!(program > 0, "premise: the program runs");
    let term = nix::sys::signal::Signal::SIGTERM;
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(program), term).expect("end the program");
    let text = once_its_program_ended(&jar, &log);
    assert!(
        text.contains(&format!("signal {}", term as i32)),
        "the record doesn't name the signal that ended the program: {text:?}"
    );
}

/// Issue #1792: a jar's record says the code its program exited with.
#[test]
fn a_jar_records_the_code_its_program_exited_with() {
    let jar = Jar::keeping_its_exit(&[], &sh("exit 3"));
    let log = PathBuf::from(described(&jar, "record"));
    let text = once_its_program_ended(&jar, &log);
    assert!(
        text.contains("code 3"),
        "the record doesn't say the code the program exited with: {text:?}"
    );
}
