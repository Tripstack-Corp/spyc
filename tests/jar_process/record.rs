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

/// The kind a record's `line` is marked with: the word after its header's
/// pid, `<secs> spyc-jar <version> pid <pid> <kind>: <text>`.
pub fn marked_kind(line: &str) -> Option<&str> {
    let (head, _) = line.split_once(": ")?;
    match head.split(' ').collect::<Vec<_>>()[..] {
        [_, "spyc-jar", _, "pid", _, kind] => Some(kind),
        _ => None,
    }
}

/// The owner's ruling on #1792: every line a jar writes to its record is
/// marked with its kind, `failure` for why the jar failed, `program-end`
/// for how its program ended and `note` for what happened as it ran on
/// (`upgrade_claim.rs`), never left to its wording.
#[test]
fn every_line_of_a_record_is_marked_with_its_kind() {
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
    assert!(jar.ended(), "premise: the jar's panic ends it");
    let text = std::fs::read_to_string(&log).unwrap_or_else(|e| panic!("{}: {e}", log.display()));
    assert!(
        text.lines().all(|l| marked_kind(l) == Some("failure")),
        "a failed jar's record has a line not marked a failure: {text:?}"
    );
    let jar = Jar::keeping_its_exit(&[], &sh("exit 3"));
    let log = PathBuf::from(described(&jar, "record"));
    let text = once_its_program_ended(&jar, &log);
    assert!(
        text.lines().all(|l| marked_kind(l) == Some("program-end")),
        "a program's end isn't marked as one: {text:?}"
    );
}

/// #1792, the refuter's round on c86eef869: a jar whose wait for its
/// program finds no child, here because `SPYC_JAR_REAP_FAULT` reaped it
/// first, doesn't know how its program ended, so its record says it failed
/// to learn that, never a program-end it made up.
#[test]
fn a_jar_that_cant_reap_its_program_records_that_it_failed_to() {
    let jar = Jar::spawn_with(
        None,
        &[("SPYC_JAR_REAP_FAULT", std::path::Path::new("1"))],
        None,
        &[],
        &sh("exit 3"),
        Some(spyc_jar::cli::UNTIL_READ),
    );
    let log = PathBuf::from(described(&jar, "record"));
    let text = once_its_program_ended(&jar, &log);
    use spyc_jar::record::{Kind, last};
    assert!(
        last(&text, Kind::Failure).is_some_and(|t| t.contains("couldn't be reaped")),
        "the record doesn't say the jar failed to reap its program: {text:?}"
    );
    assert_eq!(
        last(&text, Kind::ProgramEnd),
        None,
        "the record says how a program ended that the jar never learnt: {text:?}"
    );
}

/// #1792: a jar that didn't start, here because it can't leave its
/// starter's session, as a process group leader can't, says why in its
/// record as a failure, which is how a reader takes it.
#[test]
fn a_jar_that_didnt_start_records_it_as_a_failure() {
    let mut jar = Jar::start_after(
        r#"exec perl -e 'setpgrp(0, 0); exec @ARGV' "$0" "$@""#,
        &["/bin/cat"],
    );
    assert!(jar.ended(), "premise: a jar that can't start ends");
    let log = spyc_jar::record::path(&jar.socket);
    let text =
        std::fs::read_to_string(&log).unwrap_or_else(|e| format!("({}: {e})", log.display()));
    assert!(
        spyc_jar::record::last(&text, spyc_jar::record::Kind::Failure)
            .is_some_and(|t| t.contains("its own session")),
        "the record doesn't read as a failure that says why the jar didn't start: {text:?}"
    );
}

/// #1792: a jar that started with `SIGCHLD` ignored can't collect its
/// program's exit: Linux reaps the program itself, and the jar's wait fails
/// with `ECHILD`. The jar then doesn't know how its program ended, so its
/// record says it failed to learn that, never a program-end it made up.
#[cfg(target_os = "linux")]
#[test]
fn a_jar_that_cant_reap_its_program_records_a_failure() {
    let jar = Jar::spawn_with(
        Some(r#"exec perl -e '$SIG{CHLD} = "IGNORE"; exec @ARGV' "$0" "$@""#.into()),
        &[],
        None,
        &[],
        &sh("exit 3"),
        Some(spyc_jar::cli::UNTIL_READ),
    );
    let log = PathBuf::from(described(&jar, "record"));
    let text = once_its_program_ended(&jar, &log);
    assert!(
        text.contains("couldn't be reaped"),
        "premise: the jar couldn't reap its program: {text:?}"
    );
    use spyc_jar::record::{Kind, last};
    assert_eq!(
        last(&text, Kind::ProgramEnd),
        None,
        "the record says how a program ended that the jar never learnt: {text:?}"
    );
    assert!(
        last(&text, Kind::Failure).is_some(),
        "the record doesn't say the jar failed: {text:?}"
    );
}

/// #1792: a jar whose starter left `SIGCHLD` ignored still collects its
/// program's exit, and its record says the code the program exited with.
#[test]
fn a_jar_started_with_sigchld_ignored_records_its_programs_exit_code() {
    let jar = Jar::spawn_with(
        Some(r#"exec perl -e '$SIG{CHLD} = "IGNORE"; exec @ARGV' "$0" "$@""#.into()),
        &[],
        None,
        &[],
        &sh("exit 3"),
        Some(spyc_jar::cli::UNTIL_READ),
    );
    let log = PathBuf::from(described(&jar, "record"));
    let text = once_its_program_ended(&jar, &log);
    use spyc_jar::record::{Kind, last};
    assert!(
        last(&text, Kind::ProgramEnd).is_some_and(|t| t.contains("exited with code 3")),
        "the record doesn't say the code the program exited with: {text:?}"
    );
    assert_eq!(
        last(&text, Kind::Failure),
        None,
        "a jar that kept its program's exit failed: {text:?}"
    );
}
