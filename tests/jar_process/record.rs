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

/// #1792: a jar started at a live jar's socket doesn't start, and writes
/// nothing into the record there, which is the live jar's: once that jar is
/// lost, its record doesn't read as a failure. The jar that didn't start says
/// why on its standard error and exits with code 1, as it always has.
#[test]
fn a_jar_that_didnt_start_beside_a_live_one_leaves_no_failure_in_its_record() {
    let mut live = Jar::start(&[], &["/bin/cat"]);
    let owner = live.connect(Role::Owner);
    let mut second = Jar::spawn_placed(
        Placed {
            socket: Some(live.socket.clone()),
            cwd: None,
        },
        (None, &[]),
        None,
        &[],
        &["/bin/cat"],
        None,
    );
    assert!(
        second.ended(),
        "premise: a second jar at a live jar's socket doesn't start"
    );
    let status = second.process.wait().expect("the second jar's status");
    assert_eq!(status.code(), Some(1), "the second jar's exit: {status:?}");
    assert_eq!(
        std::fs::read_to_string(second.stderr.path()).expect("the second jar's stderr"),
        format!("Error: a jar already runs at {}\n", live.socket.display()),
        "the second jar's standard error"
    );
    let record = spyc_jar::record::path(&live.socket);
    drop(owner);
    let pid = nix::unistd::Pid::from_raw(i32::try_from(live.process.id()).expect("a pid"));
    nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGKILL).expect("kill the live jar");
    assert!(live.ended());
    let text = std::fs::read_to_string(&record).unwrap_or_default();
    assert!(
        !matches!(
            spyc_jar::record::said(&text),
            spyc_jar::record::Said::Failed(_)
        ),
        "the live jar's record reads as its failure once another jar didn't start at its socket: {text:?}"
    );
}

/// #1792: a jar started where another jar answers at the socket and holds no
/// lock there, as a jar from before the lock does, doesn't start, and writes
/// nothing into the record beside that socket, which is the answering jar's.
/// It says why on its standard error and exits with code 1, as it always has.
#[test]
fn a_jar_that_didnt_start_beside_an_answering_one_writes_nothing_in_its_record() {
    use std::os::unix::net::UnixListener;
    let dir = socket_dir();
    let socket = dir.path().join("j.sock");
    // A jar from before the lock: it answers at the socket and holds no lock.
    let _answering = UnixListener::bind(&socket).expect("listen at the socket");
    let record = spyc_jar::record::path(&socket);
    let before = std::fs::read_to_string(&record).unwrap_or_default();
    let mut jar = Jar::spawn_placed(
        Placed {
            socket: Some(socket.clone()),
            cwd: None,
        },
        (None, &[]),
        None,
        &[],
        &["/bin/cat"],
        None,
    );
    assert!(
        jar.ended(),
        "premise: a jar where another jar answers doesn't start"
    );
    let status = jar.process.wait().expect("the jar's status");
    assert_eq!(status.code(), Some(1), "the jar's exit: {status:?}");
    assert_eq!(
        std::fs::read_to_string(jar.stderr.path()).expect("the jar's stderr"),
        format!(
            "Error: a jar is already listening on {}\n",
            socket.display()
        ),
        "the jar's standard error"
    );
    let after = std::fs::read_to_string(&record).unwrap_or_default();
    assert_eq!(after, before, "it wrote into the answering jar's record");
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

/// Issue #1933: a jar that couldn't reap its program and whose linger then
/// ran out with nobody there leaves its record, which says so: a jar that
/// failed didn't end well, and its record is all that says why it went.
#[test]
fn a_jar_that_couldnt_reap_and_whose_linger_ran_out_keeps_its_failure() {
    let mut jar = Jar::start_env(
        &[("SPYC_JAR_REAP_FAULT", std::path::Path::new("1"))],
        &["--linger-ms", "300"],
        &sh("exit 3"),
    );
    let log = spyc_jar::record::path(&jar.socket);
    assert!(jar.ended(), "premise: the jar's linger ends it");
    let status = jar.process.wait().expect("the jar's status");
    assert_eq!(status.code(), Some(0), "the jar's exit status: {status:?}");
    let text = std::fs::read_to_string(&log).unwrap_or_else(|e| format!("({e})"));
    assert!(
        matches!(
            spyc_jar::record::said(&text),
            spyc_jar::record::Said::Failed(t) if t.contains("couldn't be reaped")
        ),
        "the jar that couldn't reap its program took its failure with it: {text:?}"
    );
}
