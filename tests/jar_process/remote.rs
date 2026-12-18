//! What a jar on another host needs to say for itself (#2182). spyc reaches
//! such a jar through an ssh forward, which accepts a connection whether or
//! not the jar behind it lives, and it can read neither the jar's processes
//! nor its files: so the jar says what spyc would otherwise look up on its
//! own machine, and its own commands answer what a forward can't.

use std::path::Path;
use std::process::{Command, Stdio};

use super::*;

/// What `spyc-jar probe SOCKET` printed, and whether it exited 0.
fn probe(socket: &Path) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_spyc-jar"))
        .arg("probe")
        .arg(socket)
        .stdin(Stdio::null())
        .fork_output()
        .expect("run spyc-jar probe");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

/// J4: `spyc-jar probe`, run where the jar runs, reads the jar's lock (R32b)
/// as spyc reads it locally: `held` while the jar lives, however busy;
/// `free` once it has gone, its lock file left behind; `none` where no jar
/// took a lock, which concludes nothing. A forward always answers, so this
/// is how a busy remote jar is told from a gone one.
#[test]
fn a_probe_tells_a_live_jar_from_a_gone_one_by_its_lock() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let _owner = jar.connect(Role::Owner);
    assert_eq!(
        probe(&jar.socket),
        (true, "held\n".to_string()),
        "a running jar"
    );
    let never = jar.dir.path().join("never.sock");
    assert_eq!(
        probe(&never),
        (true, "none\n".to_string()),
        "where no jar ever ran"
    );
    jar.process.kill().expect("kill the jar");
    let _ = jar.process.wait();
    assert!(
        jar.socket.with_extension("sock.lock").exists(),
        "premise: a killed jar leaves its lock file"
    );
    eventually("the probe to say the killed jar is gone", || {
        probe(&jar.socket) == (true, "free\n".to_string())
    });
}

/// A jar started with `flags` after `--wire 1`, its start's bytes followed
/// by `tail`, as a later starter writes fields after the arguments.
fn started_with(flags: &[&str], tail: &[u8], argv: &[&str]) -> Jar {
    use std::os::unix::process::CommandExt;
    let dir = socket_dir();
    let socket = dir.path().join("j.sock");
    let stderr = tempfile::Builder::new()
        .prefix("jar-stderr")
        .tempfile()
        .expect("the jar's stderr file");
    let start_at = dir.path().join("start");
    std::fs::write(
        &start_at,
        [&start(&socket, None, argv).encode()[..], tail].concat(),
    )
    .expect("write the start");
    let binary = env!("CARGO_BIN_EXE_spyc-jar");
    warm(binary);
    let mut command = Command::new(binary);
    command.arg0(NAME);
    test_jars::tie(&mut command);
    let process = command
        .env_remove("RUST_BACKTRACE")
        .env_remove("RUST_LIB_BACKTRACE")
        .env("SPYC_JAR_STRETCH", STRETCHED)
        .args(["--wire", "1"])
        .args(flags)
        .stdin(std::fs::File::open(&start_at).expect("open the start"))
        .stdout(Stdio::null())
        .stderr(stderr.reopen().expect("the jar's stderr file"))
        .fork_spawn()
        .expect("spawn the jar");
    std::fs::remove_file(&start_at).expect("remove the start");
    let mut jar = Jar {
        dir,
        socket,
        process,
        program: None,
        stderr,
    };
    jar.until_bound();
    jar
}

/// The text after `tag` up to the end of its line, once that line has
/// ended.
fn line_after(text: &[u8], tag: &str) -> Option<String> {
    let text = String::from_utf8_lossy(text);
    let rest = &text[text.find(tag)? + tag.len()..];
    let end = rest.find(['\r', '\n'])?;
    Some(rest[..end].to_string())
}

/// J2: through ssh a jar gets sshd's login environment, not spyc's, so a
/// start carries the program's own (the tab's `SPYC_PANE_ID`, `TERM`, its
/// `[pane]` pairs) after its arguments, on standard input like the rest of
/// it, never on a command line `ps` shows. `--env` says it is there. The
/// jar's own `SPYC_JAR_SOCKET` still names the jar.
#[test]
fn a_start_carries_its_programs_environment() {
    let env = b"3\0SPYC_PANE_ID=pane-2182\0TERM=xterm-2182\0SPYC_JAR_SOCKET=/elsewhere\0";
    let script = "printf 'env:%s|%s|%s\\n' \"$SPYC_PANE_ID\" \"$TERM\" \"$SPYC_JAR_SOCKET\"; exec cat";
    let mut jar = started_with(&["--env"], env, &sh(script));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_until(&mut owner, true, |s| line_after(&s.text, "env:").is_some());
    assert_eq!(
        line_after(&seen.text, "env:"),
        Some(format!("pane-2182|xterm-2182|{}", jar.socket.display())),
        "the program's environment, as its start carried it"
    );
}

/// J3: spyc reads a tab's live directory and the job in front of its program
/// from its own process table, by the pids the jar names, and a remote jar's
/// pids name nothing there. So the jar says them itself, read on its own
/// host: `program_cwd`, the program's directory now, and for the process
/// group in front of its terminal, `foreground_pid`, its command and its
/// directory. Linux reads them from `/proc`.
#[cfg(target_os = "linux")]
#[test]
fn a_jar_says_where_its_program_is_and_what_runs_in_front() {
    let dirs = tempfile::tempdir().expect("tempdir");
    let (shell, job) = (dirs.path().join("shell"), dirs.path().join("job"));
    for dir in [&shell, &job] {
        std::fs::create_dir(dir).expect("a directory");
    }
    let script = format!(
        "set -m\ncd '{}'\nsh -c 'cd \"$1\" && exec sleep 1000' job '{}'\nexec sleep 1000",
        shell.display(),
        job.display()
    );
    let mut jar = Jar::start(&[], &sh(&script));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let program = jar.program.expect("the welcome names the program");
    let in_front = |s: &Seen| {
        s.frames.iter().rev().find_map(|f| match f {
            Msg::Foreground { pgid } => Some(*pgid),
            _ => None,
        })
    };
    let seen = read_until(&mut owner, true, |s| {
        in_front(s).is_some_and(|pgid| pgid != 0 && pgid != program)
    });
    let job_pid = in_front(&seen).expect("the job in front");
    let real = |dir: &Path| {
        std::fs::canonicalize(dir)
            .expect("the directory's real path")
            .display()
            .to_string()
    };
    // The job's shell `exec`s `sleep` once it is in front.
    let mut fields = Vec::new();
    eventually("the job in front to run sleep", || {
        fields = spyc_jar::client::describe(&jar.socket).expect("describe");
        field(&fields, "foreground_command") == "sleep 1000"
    });
    assert_eq!(
        field(&fields, "program_cwd"),
        real(&shell),
        "the program's directory now: {fields:?}"
    );
    assert_eq!(
        field(&fields, "foreground_pid"),
        job_pid.to_string(),
        "the group in front: {fields:?}"
    );
    assert_eq!(
        field(&fields, "foreground_cwd"),
        real(&job),
        "the directory of the job in front: {fields:?}"
    );
}
