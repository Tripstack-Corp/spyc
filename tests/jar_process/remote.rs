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
    let script =
        "printf 'env:%s|%s|%s\\n' \"$SPYC_PANE_ID\" \"$TERM\" \"$SPYC_JAR_SOCKET\"; exec cat";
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
/// directory. Linux reads them from `/proc`, macOS from the kernel's
/// process table (`proc_pidinfo`, `sysctl`).
#[cfg(any(target_os = "linux", target_os = "macos"))]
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
    let jar = Jar::start(&[], &sh(&script));
    let program = described(&jar, "program_pid");
    // The job's shell `exec`s `sleep` once it is in front. No owner is
    // connected: the lookup has the jar read which group is in front.
    let mut patience = Patience::new("the job in front to run sleep");
    let fields = loop {
        let fields = spyc_jar::client::describe(&jar.socket).expect("describe");
        if field(&fields, "foreground_command") == "sleep 1000" {
            break fields;
        }
        patience.tick(|| format!("{fields:?}"));
        std::thread::sleep(Duration::from_millis(20));
    };
    let real = |dir: &Path| {
        std::fs::canonicalize(dir)
            .expect("the directory's real path")
            .display()
            .to_string()
    };
    let job_pid: i32 = field(&fields, "foreground_pid")
        .parse()
        .expect("the group in front");
    assert_ne!(job_pid.to_string(), program, "a job in front: {fields:?}");
    assert_eq!(
        rustix::process::Pid::from_raw(job_pid)
            .and_then(|pid| rustix::process::getpgid(Some(pid)).ok())
            .map(|group| group.as_raw_nonzero().get()),
        Some(job_pid),
        "the job leads the group in front: {fields:?}"
    );
    assert_eq!(
        field(&fields, "program_cwd"),
        real(&shell),
        "the program's directory now: {fields:?}"
    );
    assert_eq!(
        field(&fields, "foreground_cwd"),
        real(&job),
        "the directory of the job in front: {fields:?}"
    );
}

/// The pids of `parent`'s children whose command line is `command`, its
/// arguments joined by spaces, read from `/proc`.
#[cfg(target_os = "linux")]
fn children_running(parent: u32, command: &str) -> Vec<u32> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir("/proc").expect("/proc").flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let ppid = stat
            .rsplit_once(") ")
            .and_then(|(_, rest)| rest.split(' ').nth(1))
            .and_then(|p| p.parse::<u32>().ok());
        if ppid != Some(parent) {
            continue;
        }
        let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let words: Vec<String> = line
            .split(|&b| b == 0)
            .filter(|w| !w.is_empty())
            .map(|w| String::from_utf8_lossy(w).into_owned())
            .collect();
        if words.join(" ") == command {
            out.push(pid);
        }
    }
    out
}

/// J3: with no owner connected, nothing has the jar read which group is in
/// front of its terminal: no output, no owner's word. A lookup's
/// `describe` still names the job in front now, not the one before it.
#[cfg(target_os = "linux")]
#[test]
fn a_lookup_with_no_owner_hears_the_job_in_front_now() {
    let jar = Jar::start(&[], &sh("set -m\nsleep 0.2\nsleep 1000\nexec sleep 1000"));
    let program: u32 = described(&jar, "program_pid")
        .parse()
        .expect("the program's pid");
    let mut job = Vec::new();
    eventually("the shell's job to run sleep 1000", || {
        job = children_running(program, "sleep 1000");
        !job.is_empty()
    });
    let fields = spyc_jar::client::describe(&jar.socket).expect("describe");
    assert_eq!(
        field(&fields, "foreground_pid"),
        job[0].to_string(),
        "the job in front: {fields:?}"
    );
    assert_eq!(
        field(&fields, "foreground_command"),
        "sleep 1000",
        "{fields:?}"
    );
}

/// Ends a detached jar and its program, neither of them this test's child,
/// by their pids, however the test ends; each leads a process group of its
/// own. The jar's lifeline (`test_jars::tie`) ends one this test never
/// learned of.
struct EndByPid(Vec<u32>);

impl Drop for EndByPid {
    fn drop(&mut self) {
        use rustix::process::{Pid, Signal, kill_process, kill_process_group};
        for pid in self
            .0
            .iter()
            .filter_map(|p| i32::try_from(*p).ok().and_then(Pid::from_raw))
        {
            let _ = kill_process_group(pid, Signal::CONT);
            let _ = kill_process_group(pid, Signal::KILL);
            let _ = kill_process(pid, Signal::KILL);
        }
    }
}

/// Run a detached start (`--detach`) of a jar at `socket` running `argv`,
/// as `ssh host spyc-jar …` runs one: whether it exited 0, then what it
/// printed and what it wrote to its standard error, each read to its end.
/// A start whose jar kept either open would hold an ssh session open; here
/// the hang guard reports it.
fn detached_start(socket: &Path, argv: &[&str]) -> (bool, String, String) {
    let start_at = socket.with_extension("start");
    std::fs::write(&start_at, start(socket, None, argv).encode()).expect("write the start");
    let binary = env!("CARGO_BIN_EXE_spyc-jar");
    warm(binary);
    let mut command = Command::new(binary);
    test_jars::tie(&mut command);
    let mut started = command
        .env_remove("RUST_BACKTRACE")
        .env_remove("RUST_LIB_BACKTRACE")
        .args(["--wire", "1", "--detach"])
        .stdin(std::fs::File::open(&start_at).expect("open the start"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .fork_spawn()
        .expect("run the detached start");
    std::fs::remove_file(&start_at).expect("remove the start");
    let to_end = |mut from: Box<dyn Read + Send>| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut all = Vec::new();
            let _ = from.read_to_end(&mut all);
            let _ = tx.send(all);
        });
        rx
    };
    let out = to_end(Box::new(started.stdout.take().expect("its output")));
    let err = to_end(Box::new(started.stderr.take().expect("its errors")));
    let out = received(&out, "the detached start's output to end");
    let err = received(&err, "the detached start's errors to end");
    let mut status = None;
    eventually("the detached start to exit", || {
        status = started.try_wait().expect("try_wait");
        status.is_some()
    });
    (
        status.is_some_and(|s| s.success()),
        String::from_utf8_lossy(&out).into_owned(),
        String::from_utf8_lossy(&err).into_owned(),
    )
}

/// J1: `ssh host spyc-jar …` returns only once every descriptor of the
/// session's is closed, and spyc can't watch for a socket on another host.
/// So a detached start reads its start, leaves a jar running in a session of
/// its own, and exits 0 once that jar holds its lock and listens, having
/// printed one line, `ready PID INSTANCE`: the jar's pid and its instance,
/// as its `describe` gives them. Neither its output nor its errors stay
/// open behind it.
#[test]
fn a_detached_start_returns_once_its_jar_is_ready_and_names_it() {
    let dir = socket_dir();
    let socket = dir.path().join("j.sock");
    let (ok, out, err) = detached_start(&socket, &["/bin/cat"]);
    let words: Vec<&str> = out
        .strip_suffix('\n')
        .filter(|line| !line.contains('\n'))
        .map_or_else(Vec::new, |line| line.split(' ').collect());
    let ["ready", pid, instance] = words.as_slice() else {
        panic!("not one ready line: {out:?}; its errors: {err:?}");
    };
    let pid: u32 = pid.parse().expect("the jar's pid");
    let fields = spyc_jar::client::describe(&socket).expect("describe the jar");
    let program: u32 = field(&fields, "program_pid").parse().unwrap_or(0);
    let _end = EndByPid(vec![pid, program]);
    assert!(ok, "the detached start exited 0: {out:?} {err:?}");
    assert_eq!(field(&fields, "pid"), pid.to_string(), "{fields:?}");
    assert_eq!(field(&fields, "instance"), *instance, "{fields:?}");
    assert_eq!(
        rustix::process::Pid::from_raw(i32::try_from(pid).expect("a pid"))
            .and_then(spyc_jar::process::session_of),
        Some(i32::try_from(pid).expect("a pid")),
        "the jar leads a session of its own"
    );
    assert!(
        !test_jars::children_of(std::process::id()).contains(&pid),
        "the jar is no child of the test's"
    );
    let (mut owner, _) =
        Client::connect(&socket, Role::Owner, WAIT, TOKEN).expect("the jar welcomes its owner");
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    owner
        .send(&Msg::Input {
            bytes: b"detached\n".to_vec(),
        })
        .expect("input");
    read_until(&mut owner, true, |s| s.contains("detached\r\ndetached"));
}

/// A detached start whose jar can't start says why on its one line,
/// `failed WHY`, exits non-zero, and leaves no jar: here the socket's
/// directory is open to others, which a jar refuses.
#[test]
fn a_detached_start_that_fails_says_why_on_its_one_line() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let dir = socket_dir();
    let open = dir.path().join("open");
    std::fs::DirBuilder::new()
        .mode(0o755)
        .create(&open)
        .expect("a directory");
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let socket = open.join("j.sock");
    let (ok, out, err) = detached_start(&socket, &["/bin/cat"]);
    assert!(!ok, "a failed start exits non-zero: {out:?} {err:?}");
    assert!(
        out.starts_with("failed ") && out.ends_with('\n') && out.lines().count() == 1,
        "one failed line: {out:?}; its errors: {err:?}"
    );
    assert!(out.contains("0700"), "it says why: {out:?}");
    assert!(
        socket.symlink_metadata().is_err(),
        "no jar listens at the socket"
    );
}

/// A detached start whose reader has gone before its ready line, as when
/// the ssh link drops, exits 1 and never panics. Its jar runs on, where
/// `probe` and a connect find it: spyc chose its socket and token.
#[test]
fn a_detached_start_whose_reader_has_gone_exits_1() {
    reader_gone_exits_1(false);
}

/// #2337: the start of the test above, its reader gone while another of
/// this test process's threads starts a process. That process holds a copy
/// of every descriptor open here from its fork to its exec, the reader's
/// among them, and the start still exits 1.
#[test]
fn a_detached_start_whose_reader_has_gone_while_another_start_forks_exits_1() {
    reader_gone_exits_1(true);
}

/// The most a [`ForkInFlight`] stays between its fork and its exec unless
/// released.
const IN_FLIGHT_AT_MOST: std::time::Duration = std::time::Duration::from_secs(2);

/// A process another thread starts, held between its fork and its exec, so
/// it keeps a copy of every descriptor this test process had open at its
/// fork, until [`ForkInFlight::release_on_cue`]'s release or
/// [`IN_FLIGHT_AT_MOST`].
struct ForkInFlight {
    go: std::os::unix::net::UnixStream,
    /// Where the process says `f` once forked and, as it goes to exec, what
    /// ended its hold: `r` its release, `t` [`IN_FLIGHT_AT_MOST`].
    said: std::os::unix::net::UnixStream,
    thread: std::thread::JoinHandle<std::io::Result<Child>>,
    /// The thread that releases the process on its cue.
    releaser: Option<std::thread::JoinHandle<()>>,
}

impl ForkInFlight {
    /// Start the process, back once it has forked.
    fn start() -> Self {
        use std::os::fd::{AsRawFd, BorrowedFd};
        use std::os::unix::process::CommandExt;
        let (ready_read, ready_write) = UnixStream::pair().expect("a ready pair");
        let (go, go_read) = UnixStream::pair().expect("a go pair");
        let (said, wait) = (ready_write.as_raw_fd(), go_read.as_raw_fd());
        let thread = std::thread::spawn(move || {
            let mut command = Command::new("true");
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            // SAFETY: the hook runs in the forked child before its exec and
            // makes only `write` and `poll` calls, which are
            // async-signal-safe, on two descriptors this thread keeps open
            // until the start returns.
            unsafe {
                command.pre_exec(move || {
                    let (said, wait) = (BorrowedFd::borrow_raw(said), BorrowedFd::borrow_raw(wait));
                    let _ = rustix::io::write(said, b"f");
                    let at_most = rustix::event::Timespec {
                        tv_sec: IN_FLIGHT_AT_MOST.as_secs().try_into().unwrap_or(2),
                        tv_nsec: 0,
                    };
                    let mut fds = [rustix::event::PollFd::new(
                        &wait,
                        rustix::event::PollFlags::IN,
                    )];
                    let ended = match rustix::event::poll(&mut fds, Some(&at_most)) {
                        Ok(0) => b"t",
                        Ok(_) => b"r",
                        Err(_) => b"?",
                    };
                    let _ = rustix::io::write(said, ended);
                    Ok(())
                });
            }
            let started = command.fork_spawn();
            drop((ready_write, go_read));
            started
        });
        let mut forked = [0u8];
        (&ready_read)
            .read_exact(&mut forked)
            .expect("the process in flight forked");
        Self {
            go,
            said: ready_read,
            thread,
            releaser: None,
        }
    }

    /// What ended the process's hold as it left for its exec (`r` or `t`),
    /// or `None` while it holds, asked without waiting.
    fn left_hold(&self) -> Option<u8> {
        self.said
            .set_nonblocking(true)
            .expect("ask the process in flight without waiting");
        let mut said = [0u8];
        match (&self.said).read(&mut said) {
            Ok(1) => Some(said[0]),
            Ok(_) => None,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => None,
            Err(e) => panic!("ask the process in flight: {e}"),
        }
    }

    /// A cue on which another thread lets the process exec: a byte written
    /// to it, or its drop.
    fn release_on_cue(&mut self) -> std::os::unix::net::UnixStream {
        let (cue, heard) = UnixStream::pair().expect("a cue pair");
        let go = self.go.try_clone().expect("a release for the releaser");
        self.releaser = Some(std::thread::spawn(move || {
            let _ = (&heard).read(&mut [0u8]);
            (&go)
                .write_all(b"g")
                .expect("release the process in flight");
        }));
        cue
    }

    /// Wait for the process's end.
    fn end(self) {
        if let Some(releaser) = self.releaser {
            releaser.join().expect("the releasing thread");
        }
        let mut child = self
            .thread
            .join()
            .expect("the starting thread")
            .expect("the process in flight started");
        let _ = child.wait();
    }
}

/// A detached start whose reader goes once its jar holds its lock exits 1
/// and never panics; with `fork_across`, a [`ForkInFlight`] forked before
/// the reader goes is released as the reader's close begins, so the close
/// waits for it to leave for its exec.
fn reader_gone_exits_1(fork_across: bool) {
    let pause = Pause::new(&["lock-taken"]);
    let dir = socket_dir();
    let socket = dir.path().join("j.sock");
    let start_at = dir.path().join("start");
    std::fs::write(&start_at, start(&socket, None, &["/bin/cat"]).encode())
        .expect("write the start");
    let binary = env!("CARGO_BIN_EXE_spyc-jar");
    warm(binary);
    // Pipes that no process another thread starts can keep (#2337).
    let (reader, writer) = fork_lock::pipe_unforked().expect("a pipe for its line");
    let (mut stderr, errors_writer) = fork_lock::pipe_unforked().expect("a pipe for its errors");
    // A writer of the line's pipe, which learns when its last reader goes.
    let line = writer.try_clone().expect("a second writer for the line");
    let mut command = Command::new(binary);
    test_jars::tie(&mut command);
    let mut started = command
        .env_remove("RUST_BACKTRACE")
        .env_remove("RUST_LIB_BACKTRACE")
        .envs(pause.env())
        .args(["--wire", "1", "--detach"])
        .stdin(std::fs::File::open(&start_at).expect("open the start"))
        .stdout(writer)
        .stderr(errors_writer)
        .fork_spawn()
        .expect("run the detached start");
    // The command's ends of the pipes, so its errors end with the start.
    drop(command);
    let held = pause.reached("lock-taken");
    let jar = match spyc_jar::lock::holder(&socket) {
        spyc_jar::lock::Holder::Held(pid) => pid,
        other => panic!("the jar holds its lock: {other:?}"),
    };
    let _end = EndByPid(vec![jar]);
    let mut in_flight = fork_across.then(ForkInFlight::start);
    // Released by another thread as the close begins, so its hold ends at
    // the release and never at its bound; it still holds the reader until
    // its exec, which the close waits for.
    if let Some(in_flight) = &mut in_flight {
        (&in_flight.release_on_cue())
            .write_all(b"c")
            .expect("cue the release");
    }
    // The reader's end of the start's output gone before its line, closed
    // while no process forks: one another thread forks holds a copy until it
    // execs, and the line would find that reader (#2337).
    fork_lock::close_unforked(reader);
    if let Some(in_flight) = &in_flight {
        match in_flight.left_hold() {
            Some(b'r') => {}
            Some(b't') => panic!(
                "the process in flight left for its exec at its {IN_FLIGHT_AT_MOST:?} bound, \
                 not at its release"
            ),
            said => panic!(
                "the reader closed while a process another thread started had yet to exec: \
                 it said {said:?}"
            ),
        }
    }
    // A process that execs still holds the reader a moment after its start
    // returns on macOS (see `close_unforked`), so the jar goes on only once
    // a write finds no reader at all.
    eventually("every copy of the start's reader to close", || {
        rustix::io::write(&line, b"-") == Err(rustix::io::Errno::PIPE)
    });
    drop(held);
    let mut errors = String::new();
    let _ = stderr.read_to_string(&mut errors);
    let status = started.wait().expect("wait for the detached start");
    if let Some(in_flight) = in_flight {
        in_flight.end();
    }
    let program: u32 = spyc_jar::client::describe(&socket).map_or(0, |fields| {
        field(&fields, "program_pid").parse().unwrap_or(0)
    });
    let _end_program = EndByPid(vec![program]);
    assert!(!errors.contains("panicked"), "it panicked: {errors}");
    assert_eq!(status.code(), Some(1), "{status:?}: {errors}");
}

/// #2182: `owner_spyc`, which spyc owns the jar in that spyc's own word,
/// is the owner's and goes with it, as `owner_mcp` does: a spyc that takes
/// the jar next is never named by the last one's word before it gives its
/// own.
#[test]
fn a_jar_forgets_which_spyc_owned_it_when_that_owner_goes() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    owner
        .send(&Msg::SetInfo {
            key: "owner_spyc".into(),
            value: "42@here".into(),
        })
        .expect("set_info");
    owner.send(&Msg::Ping { n: 2182 }).expect("ping");
    recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: 2182 }));
    assert_eq!(
        described(&jar, "owner_spyc"),
        "42@here",
        "premise: the jar keeps what its owner told it"
    );
    drop(owner);
    eventually("the jar to say its owner left", || {
        !described(&jar, "owner_left").is_empty()
    });
    assert_eq!(
        described(&jar, "owner_spyc"),
        "",
        "the word of an owner that has gone"
    );
}
