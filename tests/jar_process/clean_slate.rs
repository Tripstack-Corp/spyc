//! What a jar keeps of whoever started it (#1845): no descriptor, no signal
//! ignored or blocked that ends it, and no umask of its files; and what its
//! program never sees of it (#1849, #1850).

use super::*;
use crate::fork_lock::Fork;
use nix::sys::signal::Signal;
use rustix::process::{Pid, kill_process};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;

/// The signals that end a jar, each with its name for `trap`.
const ENDING: [(Signal, &str); 4] = [
    (Signal::SIGTERM, "TERM"),
    (Signal::SIGINT, "INT"),
    (Signal::SIGQUIT, "QUIT"),
    (Signal::SIGHUP, "HUP"),
];

/// Whether process `pid` holds `path` open, as the system says.
fn holds(pid: u32, path: &std::path::Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        let open: Vec<_> = std::fs::read_dir(format!("/proc/{pid}/fd"))
            .expect("the process's descriptors")
            .filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
            .collect();
        assert!(open.len() >= 3, "too few descriptors read: {open:?}");
        open.iter().any(|to| to == path)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let out = Command::new(crate::fork_lock::tool("lsof"))
            .args(["-a", "-p", &pid.to_string(), "-Fn"])
            .fork_output()
            .expect("lsof");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(text.contains('n'), "lsof named nothing: {text:?}");
        text.lines()
            .any(|l| l.strip_prefix('n') == Some(&*path.to_string_lossy()))
    }
}

/// The program's pid, from its owner's welcome.
fn program_of(jar: &mut Jar) -> (Client, u32) {
    match jar.welcome(Role::Owner) {
        (owner, Msg::Welcome { child_pid, .. }) if child_pid != 0 => (owner, child_pid),
        (_, other) => panic!("no program in the welcome: {other:?}"),
    }
}

/// #1845: a jar whose starter left files open and inheritable, as a
/// terminal or a service manager may, holds none of them, and neither does
/// its program.
#[test]
fn a_jar_and_its_program_hold_no_descriptor_they_werent_given() {
    let dir = tempfile::tempdir().expect("tempdir");
    let stray = std::fs::canonicalize(dir.path())
        .expect("the directory")
        .join("stray");
    std::fs::write(&stray, "").expect("the file left open");
    let prelude = (3..=9)
        .map(|fd| format!("exec {fd}<'{}'", stray.display()))
        .collect::<Vec<_>>()
        .join(" && ");
    let plain = Command::new("/bin/sh")
        .args(["-c", &format!("{prelude} && exec sh -c '[ -e /dev/fd/9 ]'")])
        .fork_status()
        .expect("a plain child");
    assert!(plain.success(), "premise: a plain child is handed the file");
    let mut jar = Jar::start_after(&prelude, &["sleep", "100"]);
    let (_owner, program) = program_of(&mut jar);
    assert_eq!(
        (holds(jar.process.id(), &stray), holds(program, &stray)),
        (false, false),
        "whether the jar, and its program, keep a file they weren't given"
    );
}

/// Send `signal` to `jar`: it ends by it.
fn ends_on(jar: &mut Jar, signal: Signal, how: &str) {
    let pid = Pid::from_child(&jar.process);
    let raw = signal as i32;
    let sent = rustix::process::Signal::from_named_raw(raw).expect("a signal");
    kill_process(pid, sent).expect("signal the jar");
    let mut patience = Patience::new("the jar to end by its signal");
    let status = loop {
        if let Some(status) = jar.process.try_wait().expect("the jar's status") {
            break status;
        }
        patience.tick(|| format!("the jar, started with {signal} {how}, runs on"));
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.signal(), Some(raw), "{signal} {how}: {status}");
}

/// #1845: a jar started with an ending signal ignored, as under `nohup`,
/// ends on it.
#[test]
fn a_jar_started_with_sigterm_ignored_ends_on_it() {
    for (signal, name) in ENDING {
        let mut jar = Jar::start_after(&format!("trap '' {name}"), &["sleep", "100"]);
        ends_on(&mut jar, signal, "ignored");
    }
}

/// #1845: a jar started with an ending signal blocked ends on it.
#[test]
fn a_jar_started_with_sigterm_blocked_ends_on_it() {
    for (signal, _) in ENDING {
        let mut jar = Jar::start_blocking(&[signal], ":", &[], &["sleep", "100"]);
        ends_on(&mut jar, signal, "blocked");
    }
}

/// Process `pid`'s umask, as `/proc` gives it.
#[cfg(target_os = "linux")]
fn umask_of(pid: u32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .expect("the jar's status")
        .lines()
        .find_map(|l| l.strip_prefix("Umask:"))
        .map(|mask| mask.trim().to_string())
        .expect("a Umask line")
}

/// #1845: whatever its starter's umask, a jar makes its files its user's
/// alone, and its program gets the starter's umask exactly.
#[test]
fn a_jars_files_are_its_users_alone_whatever_the_umask() {
    for umask in ["000", "022", "0277"] {
        let mut jar = Jar::start_after(
            &format!("umask {umask}"),
            &sh("echo \"umask=$(umask) said\"; exec sleep 100"),
        );
        let mut owner = jar.connect(Role::Owner);
        owner.send(&Msg::Replay { from: 0 }).expect("replay");
        let seen = read_until(&mut owner, true, |s| s.contains(" said"));
        let text = String::from_utf8_lossy(&seen.text).into_owned();
        let said = text
            .split("umask=")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|mask| u32::from_str_radix(mask, 8).ok());
        assert_eq!(
            said,
            u32::from_str_radix(umask, 8).ok(),
            "the program's umask, its starter's {umask}: {text:?}"
        );
        #[cfg(target_os = "linux")]
        assert_eq!(umask_of(jar.process.id()), "0077", "the jar's own umask");
        let lock = jar.socket.with_extension("sock.lock");
        for file in [&jar.socket, &lock] {
            let mode = std::fs::metadata(file).expect("the jar's file").permissions();
            assert_eq!(
                mode.mode() & 0o777,
                0o600,
                "{} at umask {umask}",
                file.display()
            );
        }
    }
}

/// #1850, #1849: a jar started with a service manager's variables, or with
/// the size of its starter's terminal, passes none of them to its program.
#[test]
fn a_tabs_program_sees_no_service_manager_variable() {
    const NOT_ITS: [&str; 7] = [
        "NOTIFY_SOCKET",
        "LISTEN_FDS",
        "LISTEN_PID",
        "LISTEN_FDNAMES",
        "INVOCATION_ID",
        "COLUMNS",
        "LINES",
    ];
    let one = std::path::Path::new("1");
    let mut env = NOT_ITS.map(|name| (name, one)).to_vec();
    env.push(("A_USERS_OWN", one));
    let mut jar = Jar::start_env(&env, &[], &sh("env; echo all-said; exec sleep 100"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_until(&mut owner, true, |s| s.contains("all-said"));
    let text = String::from_utf8_lossy(&seen.text).into_owned();
    assert!(text.contains("A_USERS_OWN=1"), "premise: {text}");
    let given: Vec<_> = NOT_ITS
        .into_iter()
        .filter(|name| text.lines().any(|l| l.starts_with(&format!("{name}="))))
        .collect();
    assert!(given.is_empty(), "the program was given {given:?}");
}

/// #1845: an upgrade's new image starts clean too, so one of a later build
/// mends a jar whose image didn't: here the old image leaves it `SIGTERM`
/// ignored and a umask of 000. It keeps the lock and the program it is
/// handed.
#[test]
fn a_new_image_starts_clean_whatever_the_old_one_left() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let (mut owner, program) = program_of(&mut jar);
    let next = upgrade::jar_script(
        jar.dir.path(),
        "jar-next",
        "resume-handover) umask 000; trap '' TERM;;",
    );
    upgrade_binary(&mut owner, &next).expect("upgrade");
    #[cfg(target_os = "linux")]
    assert_eq!(umask_of(jar.process.id()), "0077", "the new image's umask");
    assert_eq!(
        spyc_jar::lock::state(&jar.socket),
        spyc_jar::lock::LockState::Held,
        "the new image keeps the lock"
    );
    owner.send(&Msg::Ping { n: 1845 }).expect("ping");
    recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: 1845 }));
    let program = Pid::from_raw(i32::try_from(program).expect("a pid"));
    rustix::process::test_kill_process(program.expect("a pid")).expect("the program runs on");
    ends_on(&mut jar, Signal::SIGTERM, "ignored by the old image");
}
