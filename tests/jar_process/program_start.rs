//! What a program, and its jar, start with: the program what a plain child
//! of its starter would, and the jar holding no directory of its starter's.

use super::*;

/// The directory process `pid` works in, as the system says.
fn cwd_of(pid: u32) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/cwd")).expect("the jar's cwd")
    }
    #[cfg(not(target_os = "linux"))]
    {
        let out = Command::new("lsof")
            .args(["-a", "-p", &pid.to_string(), "-d", "cwd", "-Fn"])
            .output()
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
        .output()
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
    let until = Instant::now() + WAIT;
    let mut n = 0;
    while !seen.contains("hasn't started") {
        assert!(
            Instant::now() < until,
            "the owner wasn't told the program hasn't started: {:?}",
            String::from_utf8_lossy(&seen.text)
        );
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
#[ignore = "red until the notice is decided under the output's lock (fix/jar-start-notice-race-1473)"]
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
