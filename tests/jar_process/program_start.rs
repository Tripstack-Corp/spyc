//! What a program, and its jar, start with: the program what a plain child
//! of its starter would, and the jar holding no directory of its starter's.

use super::*;
use crate::fork_lock::Fork;
use nix::sys::signal::Signal;

/// The directory process `pid` works in, as the system says.
fn cwd_of(pid: u32) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/cwd")).expect("the jar's cwd")
    }
    #[cfg(not(target_os = "linux"))]
    {
        let out = Command::new(crate::fork_lock::tool("lsof"))
            .args(["-a", "-p", &pid.to_string(), "-d", "cwd", "-Fn"])
            .fork_output()
            .expect("lsof");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        PathBuf::from(
            text.lines()
                .find_map(|l| l.strip_prefix('n'))
                .unwrap_or_else(|| panic!("no cwd for {pid} in {text:?}")),
        )
    }
}

/// Review finding B6 (issue #1443): a jar works in `/`, so a volume that was
/// open in a column when its tab started can be ejected while the jar runs;
/// its program still starts where it was started.
#[test]
fn a_jar_holds_no_directory_and_its_program_starts_where_it_was_started() {
    let here = std::env::current_dir()
        .and_then(std::fs::canonicalize)
        .expect("the test's directory");
    let mut jar = Jar::start(&[], &sh("echo \"cwd=$(pwd -P)\"; exec sleep 100"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let want = format!("cwd={}", here.display());
    read_until(&mut owner, true, |s| s.contains(&want));
    assert_eq!(
        cwd_of(jar.process.id()),
        PathBuf::from("/"),
        "the jar works in its starter's directory"
    );
}

/// Whether the `SigIgn` mask of `/proc/self/status` in `text` has
/// `SIGTTOU` (22, bit 21).
#[cfg(target_os = "linux")]
fn ignores_ttou(text: &str) -> bool {
    let mask = text
        .split("SigIgn:")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|hex| u64::from_str_radix(hex, 16).ok())
        .unwrap_or_else(|| panic!("no SigIgn in {text:?}"));
    mask & (1 << 21) != 0
}

/// Review finding B6 (issue #1443): a program in a jar started by one that
/// ignores `SIGTTOU`, as spyc does, treats `SIGTTOU` as a plain child of
/// the test does, so `stty tostop` works for its background jobs. Only that
/// signal is compared: on Alpine the shells between leave a plain child's
/// inherited `SIGQUIT` and the program's apart, whatever the jar does.
#[cfg(target_os = "linux")]
#[test]
fn a_jarred_program_ignores_what_a_plain_child_ignores() {
    let plain = Command::new("/bin/sh")
        .args(["-c", "grep SigIgn /proc/self/status"])
        .fork_output()
        .expect("a plain child");
    let plain = ignores_ttou(&String::from_utf8_lossy(&plain.stdout));
    let mut jar = Jar::start_after(
        "trap '' TTOU",
        &sh("grep SigIgn /proc/self/status; echo status-done; exec sleep 100"),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_until(&mut owner, true, |s| s.contains("status-done"));
    assert_eq!(
        ignores_ttou(&String::from_utf8_lossy(&seen.text)),
        plain,
        "the program's SIGTTOU isn't a plain child's (ignored: left)"
    );
}

/// The signals process `pid` ignores and blocks, as `/proc/<pid>/status`
/// gives them.
#[cfg(target_os = "linux")]
fn masks_of(pid: u32) -> (u64, u64) {
    let text =
        std::fs::read_to_string(format!("/proc/{pid}/status")).expect("the program's status");
    let mask = |field: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(field))
            .and_then(|hex| u64::from_str_radix(hex.trim(), 16).ok())
            .unwrap_or_else(|| panic!("no {field} in {text:?}"))
    };
    (mask("SigIgn:"), mask("SigBlk:"))
}

/// The signals program `argv` starts with ignored and blocked in a jar
/// whose starter blocked `blocked` and ran `prelude`, as `masks_of`
/// reads them in its helper held just before the helper's `exec` of it
/// (`program-exec`). An `exec` keeps what is ignored and the mask, and
/// puts a signal with a handler back at its default, so this is what the
/// program starts with, before any code of its own runs: a program's own
/// start may change its signals, as a Rust program's runtime ignores
/// `SIGPIPE` (#2023).
#[cfg(target_os = "linux")]
fn program_masks(blocked: &[Signal], prelude: &str, argv: &[&str]) -> (u64, u64) {
    let pause = Pause::new(&["program-exec"]);
    let mut jar = Jar::start_blocking(blocked, prelude, &pause.env(), argv);
    let (_owner, welcome) = jar.welcome(Role::Owner);
    let Msg::Welcome { child_pid, .. } = welcome else {
        panic!("no welcome: {welcome:?}")
    };
    let _at = pause.reached("program-exec");
    masks_of(child_pid)
}

/// Issue #1696: a program in a jar whose starter ignores `SIGHUP` and
/// `SIGTTOU` (spyc ignores `SIGTTOU`, and a spyc under `nohup` passes
/// `SIGHUP` on) starts with every signal at its default and none blocked.
#[cfg(target_os = "linux")]
#[test]
fn a_jarred_program_starts_with_every_signal_at_its_default() {
    let (ignored, blocked) = program_masks(&[], "trap '' HUP TTOU", &["sleep", "100"]);
    assert_eq!(
        (ignored, blocked),
        (0, 0),
        "the program ignores {ignored:#x} and blocks {blocked:#x}"
    );
}

/// Issue #2023: what a jarred program starts with is read before any code
/// of its own runs. A program's own start may change its signals: Ubuntu
/// 26.04's `sleep` is uutils', a Rust program, whose runtime ignores
/// `SIGPIPE` as it starts until its `main` puts it back, and CI read one
/// in between. This program's own start ignores `SIGPIPE` and keeps it
/// ignored, then runs `sleep`.
#[cfg(target_os = "linux")]
#[test]
fn what_a_jarred_program_starts_with_is_read_before_its_own_start() {
    let (ignored, blocked) =
        program_masks(&[], "trap '' HUP TTOU", &sh("trap '' PIPE; exec sleep 100"));
    assert_eq!(
        (ignored, blocked),
        (0, 0),
        "the program ignores {ignored:#x} and blocks {blocked:#x}"
    );
}

/// Issue #1696, parity with a tab without a jar, whose portable-pty start
/// resets `SIGHUP`, `SIGINT`, `SIGQUIT` and `SIGTERM` and empties the
/// signal mask: a jarred program has those four at their defaults and
/// blocks nothing, though the jar's starter ignored and blocked them.
#[cfg(target_os = "linux")]
#[test]
fn a_jarred_program_has_what_a_jarless_start_resets_at_its_default() {
    let (ignored, blocked) = program_masks(
        &[
            Signal::SIGHUP,
            Signal::SIGINT,
            Signal::SIGQUIT,
            Signal::SIGTERM,
        ],
        "trap '' HUP INT QUIT TERM",
        &["sleep", "100"],
    );
    // Bit n - 1 is signal n: SIGHUP 1, SIGINT 2, SIGQUIT 3, SIGTERM 15.
    let reset = 0b111 | 1 << 14;
    assert_eq!(
        (ignored & reset, blocked),
        (0, 0),
        "the program ignores {:#x} of those a jarless start resets, and blocks {blocked:#x}",
        ignored & reset
    );
}

/// Issue #1696: a hangup ends a program whose jar's starter ignored and
/// blocked `SIGHUP`, so closing its tab or discarding its jar doesn't wait
/// out the `SIGKILL` grace. The owner sends the hangup and then a
/// terminate, so a program that ignored or blocked the hangup ends on the
/// terminate instead.
#[test]
fn a_hangup_ends_a_program_whose_jars_starter_ignored_it() {
    use spyc_jar::proto::JarSignal;
    let mut jar = Jar::start_blocking(
        &[Signal::SIGHUP],
        "trap '' HUP TTOU",
        &[],
        &sh("echo ready; exec sleep 100"),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, true, |s| s.contains("ready"));
    for signal in [JarSignal::Hangup, JarSignal::Terminate] {
        owner
            .send(&Msg::Signal {
                signal: signal as i32,
            })
            .expect("a signal");
    }
    let seen = read_until(&mut owner, true, |s| {
        s.frames.iter().any(|f| matches!(f, Msg::Exited { .. }))
    });
    let exited = seen.frames.iter().find(|f| matches!(f, Msg::Exited { .. }));
    assert!(
        matches!(
            exited,
            Some(Msg::Exited {
                code: 1,
                signaled: true
            })
        ),
        "the program didn't end on the hangup: {exited:?}"
    );
}

/// Issue #1696's refuter: a program named by a path to a script with no `#!`
/// line runs through `/bin/sh`, as `execvp` runs it on macOS and glibc.
/// musl's `execvp` runs no shell for it, so neither does a jar built on
/// musl. The script is written by a shell of its own, so no child this test
/// process forks meanwhile holds it open for writing when the jar runs it.
#[cfg(not(target_env = "musl"))]
#[test]
fn a_script_with_no_interpreter_line_runs_through_the_shell() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("no-interpreter-line");
    let made = Command::new("/bin/sh")
        .args([
            "-c",
            "printf 'echo no-interpreter-line-ran\\nexec sleep 100\\n' > \"$1\" && chmod +x \"$1\"",
            "sh",
        ])
        .arg(&script)
        .fork_status()
        .expect("write the script");
    assert!(made.success(), "the script wasn't written");
    let mut jar = Jar::start(&[], &[script.to_str().expect("a UTF-8 path")]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, true, |s| s.contains("no-interpreter-line-ran"));
}

/// Review finding B6, as its refuter found it: a jar starts while the
/// directory its starter works in has been deleted (a column showing a
/// directory something then removed), since it needs no directory of its own.
#[test]
fn a_jar_starts_from_a_directory_since_deleted() {
    let gone = tempfile::Builder::new()
        .prefix("gone")
        .tempdir_in("/tmp")
        .expect("a directory to delete");
    let mut jar = Jar::spawn(
        Some(format!("cd {d} && rmdir {d}", d = gone.path().display())),
        &[],
        None,
        &[],
        &sh("echo started-in-$(pwd -P); exec sleep 100"),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, true, |s| s.contains("started-in-"));
}

/// #1473, the jar's half: a program whose start stalls after the jar has
/// started it (macOS checking a new executable can hold its helper before
/// it runs a line) gets its tab told, rather than a blank screen, and the
/// jar waits on for it. The helper stands before it leads a session of its
/// own (`program-start`) past the jar's bound, here 200 ms (a debug build's
/// `SPYC_JAR_START_NOTICE_MS`): its owner reads the notice; let go, the
/// program runs and prints.
#[test]
fn a_program_whose_start_stalls_has_its_tab_told_and_is_waited_for() {
    let pause = Pause::new(&["program-start"]);
    let mut env = pause.env().to_vec();
    env.push(("SPYC_JAR_START_NOTICE_MS", std::path::Path::new("200")));
    let mut jar = Jar::start_env(&env, &[], &sh("echo running; exec sleep 100"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let at = pause.reached("program-start");
    // The owner pings, as spyc's does, so only a missing notice ends the wait.
    let mut seen = Seen::default();
    let mut patience = Patience::new("the owner to be told the program hasn't started");
    let mut n = 0;
    while !seen.contains("hasn't started") {
        patience.tick(|| format!("{:?}", String::from_utf8_lossy(&seen.text)));
        n += 1;
        owner.send(&Msg::Ping { n }).expect("ping");
        if let Some(m) = owner.recv(Duration::from_millis(500)).expect("recv") {
            seen.take(m);
            if let Some(next) = seen.next_offset {
                owner.send(&Msg::Ack { offset: next }).expect("ack");
            }
        }
    }
    assert!(
        seen.contains("[spyc] This program hasn't started after")
            && seen.contains("spyc keeps waiting for it."),
        "the owner was told the program hasn't started: {:?}",
        String::from_utf8_lossy(&seen.text)
    );
    drop(at);
    read_until(&mut owner, true, |s| s.contains("running"));
}

/// #1473, the tests' half: a jar held for its first owner starts the program
/// as that owner comes, before its welcome, and a loaded machine can take
/// longer than the welcome wait to start it. The test harness waits for the
/// welcome as long as the jar runs, so a slow start never fails a test that
/// isn't about it. The program's start is held (`program-spawn`) for 12 s,
/// past the 10 s the harness once gave the welcome.
#[test]
fn a_first_owner_is_welcomed_however_long_the_programs_start_takes() {
    let pause = Pause::new(&["program-spawn"]);
    let mut jar = Jar::spawn(None, &pause.env(), Some(30_000), &[], &["/bin/cat"]);
    std::thread::scope(|s| {
        s.spawn(|| {
            let at = pause.reached("program-spawn");
            std::thread::sleep(Duration::from_secs(12));
            drop(at);
        });
        let (_owner, welcome) = jar.welcome(Role::Owner);
        assert!(
            matches!(welcome, Msg::Welcome { child_pid, .. } if child_pid != 0),
            "{welcome:?}"
        );
    });
}

/// Round 7 of slice J's refuter, on #1473: the jar's start notice never
/// lands among the program's own output. The watch found the program not
/// started, and the program started and printed before the line was
/// written: the line came after the program's first words. The watch stands
/// between its finding and its write (`start-checked`) while the program
/// runs and prints; let go, no notice may follow, which a line the program
/// prints later, once the watch is done (`start-watched`), shows.
#[test]
fn a_start_notice_never_follows_the_programs_own_output() {
    let pause = Pause::new(&["program-start", "start-checked", "start-watched"]);
    let mut env = pause.env().to_vec();
    env.push(("SPYC_JAR_START_NOTICE_MS", std::path::Path::new("200")));
    let mut jar = Jar::start_env(
        &env,
        &[],
        &sh("stty -echo; echo running; read l; echo after-$l; exec sleep 100"),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let held = pause.reached("program-start");
    let checked = pause.reached("start-checked");
    drop(held);
    let mut seen = read_until(&mut owner, true, |s| s.contains("running"));
    drop(checked);
    drop(pause.reached("start-watched"));
    owner
        .send(&Msg::Input {
            bytes: b"x\n".to_vec(),
        })
        .expect("a line");
    let more = read_until(&mut owner, true, |s| s.contains("after-x"));
    seen.text.extend(&more.text);
    let text = String::from_utf8_lossy(&seen.text);
    assert!(
        !text.contains("hasn't started"),
        "the start notice landed among the program's output: {text:?}"
    );
}

/// Whether some process has `fifo` open to read: then a writer opens it
/// without waiting, and that writer, kept, is what lets the jar go on.
fn read_at(fifo: &std::path::Path) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).expect("O_NONBLOCK"))
        .open(fifo)
        .ok()
}

/// #1614: a jar held for its first owner starts the program only while it
/// takes no connection. On macOS a connection the jar has just taken isn't
/// close-on-exec for a moment, and a program started in that moment would
/// hold it for its life, its client never seeing it close. The jar takes a
/// second connection and stops there (`accepting`) while the owner's hello
/// starts the program: the start waits for it (`program-waits-for-fds`), and
/// no welcome comes first.
#[test]
fn a_program_never_starts_while_its_jar_takes_a_connection() {
    let pause = Pause::new(&["program-spawn", "program-waits-for-fds"]);
    let names = PathBuf::from("program-spawn,program-waits-for-fds,accepting");
    let env = [
        ("SPYC_JAR_PAUSE", names.as_path()),
        ("SPYC_JAR_PAUSE_DIR", pause.dir.path()),
    ];
    let mut jar = Jar::spawn(None, &env, Some(30_000), &[], &["/bin/cat"]);
    let socket = jar.socket.clone();
    let accepting = pause.dir.path().join("accepting");
    let waits = pause.dir.path().join("program-waits-for-fds");
    let welcomed = AtomicBool::new(false);
    std::thread::scope(|s| {
        let owner = s.spawn(|| {
            let answered = jar.welcome(Role::Owner);
            welcomed.store(true, Ordering::SeqCst);
            answered
        });
        let spawning = pause.reached("program-spawn");
        // Made now, so the owner's own connection was taken without a stop.
        let made = Command::new(crate::fork_lock::tool("mkfifo"))
            .arg(&accepting)
            .fork_status()
            .expect("mkfifo");
        assert!(made.success(), "mkfifo accepting");
        let _second = UnixStream::connect(&socket).expect("a second connection");
        let mut taking = None;
        eventually("the jar taking the second connection", || {
            taking = read_at(&accepting);
            taking.is_some()
        });
        drop(spawning);
        let mut waited = None;
        eventually("the program's start to wait, or a welcome", || {
            waited = read_at(&waits);
            waited.is_some() || welcomed.load(Ordering::SeqCst)
        });
        let started_first = waited.is_none();
        taking
            .expect("the acceptor's FIFO")
            .write_all(b"!")
            .expect("let the acceptor go");
        std::fs::remove_file(&accepting).expect("remove the acceptor's FIFO");
        drop(waited);
        let (_client, welcome) = owner.join().expect("the owner's thread");
        assert!(
            !started_first,
            "the program started while the jar took a connection"
        );
        assert!(
            matches!(welcome, Msg::Welcome { child_pid, .. } if child_pid != 0),
            "{welcome:?}"
        );
    });
}
