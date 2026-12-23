//! A jar's end while its socket check waits for the jar's address (#1946).

use std::path::Path;

use super::*;
use crate::fork_lock::Fork;

/// What each of process `pid`'s threads waits in, for a hang guard to say:
/// its name, its kernel wait and its system call, from Linux's `/proc`. On
/// macOS the hang sampler takes the stacks.
fn thread_waits(pid: u32) -> String {
    if !cfg!(target_os = "linux") {
        return "(the hang sampler takes the stacks here)".to_string();
    }
    let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
        return format!("(no /proc/{pid}/task)");
    };
    let mut all: Vec<String> = tasks
        .flatten()
        .map(|t| {
            let read = |f: &str| std::fs::read_to_string(t.path().join(f)).unwrap_or_default();
            format!(
                "{}: wchan {}, syscall {}",
                read("comm").trim(),
                read("wchan").trim(),
                read("syscall").trim()
            )
        })
        .collect();
    all.sort();
    all.join("\n")
}

/// #1946: a jar ends even when its socket check finds the address held by
/// the end and waits for it. A debug build's end gap (`SPYC_JAR_END_GAP`)
/// holds an end, its socket gone and its lock file not yet, until a socket
/// check has run or waits for the address. The test holds the jar's end as
/// its socket goes (`socket-gone`) while its acceptor stands at the start of
/// a socket check (`socket-check`). Let on, the check finds the address
/// held and stops as it is about to wait for it (`address-waits`). Then the
/// end goes into its gap, the check already waiting: the jar must end, and
/// leave neither its socket nor its lock file.
#[test]
fn a_jar_ends_while_its_socket_check_waits_for_its_address() {
    let pause = Pause::new(&["socket-check", "socket-gone", "address-waits"]);
    let files = socket_dir();
    let quit = files.path().join("quit");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&quit)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo quit");
    let mut env = pause.env().to_vec();
    env.push(("SPYC_JAR_END_GAP", Path::new("1")));
    // A debug build looks at its socket this often, not once a minute.
    env.push(("SPYC_JAR_SOCKET_CHECK_MS", Path::new("100")));
    // The program ends once the test has written to `quit`, which it holds
    // open until then: macOS can lose a FIFO's end of file (#2448). No owner
    // comes, and with no linger after the exit the jar ends with it.
    let program = format!("exec head -c 1 '{}'", quit.display());
    let mut jar = Jar::start_env(&env, &["--linger-ms", "0"], &sh(&program));
    let lock = spyc_jar::lock::path(&jar.socket);

    let checking = pause.reached("socket-check");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(std::fs::OpenOptions::new().write(true).open(quit));
    });
    let mut quitting = received(&rx, "the program's open of quit").expect("open quit");
    quitting.write_all(b"q").expect("tell the program to end");
    let ending = pause.reached("socket-gone");
    drop(quitting);
    drop(checking);
    drop(pause.reached("address-waits"));
    drop(ending);

    let pid = jar.process.id();
    let mut patience = Patience::new("the jar to end, its socket check waiting for its address");
    while jar.process.try_wait().ok().flatten().is_none() {
        patience.tick(|| format!("the jar's threads:\n{}", thread_waits(pid)));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!jar.socket.exists(), "the jar left its socket");
    assert!(!lock.exists(), "the jar left its lock file");
}

/// #1970: a debug build's end gap holds an end, its socket gone and its lock
/// file not yet, while no socket check has run or waits; the trap test
/// (`an_ending_jar_leaves_no_socket_for_its_tab_to_be_refused_on`) leans on
/// it. The test holds the jar's acceptor at the start of a socket check
/// (`socket-check`) and lets its end past its socket's going: the end must
/// stop in its gap (`gap-holds`), alive and its lock file there, and end
/// once the check is let go.
#[test]
fn a_jars_end_gap_holds_its_end_until_a_socket_check_comes() {
    let pause = Pause::new(&["socket-check", "socket-gone", "gap-holds"]);
    let files = socket_dir();
    let quit = files.path().join("quit");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&quit)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo quit");
    let mut env = pause.env().to_vec();
    env.push(("SPYC_JAR_END_GAP", Path::new("1")));
    env.push(("SPYC_JAR_SOCKET_CHECK_MS", Path::new("100")));
    let program = format!("exec head -c 1 '{}'", quit.display());
    let mut jar = Jar::start_env(&env, &["--linger-ms", "0"], &sh(&program));
    let lock = spyc_jar::lock::path(&jar.socket);

    let checking = pause.reached("socket-check");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(std::fs::OpenOptions::new().write(true).open(quit));
    });
    let mut quitting = received(&rx, "the program's open of quit").expect("open quit");
    quitting.write_all(b"q").expect("tell the program to end");
    drop(pause.reached("socket-gone"));
    drop(quitting);

    let pid = jar.process.id();
    let mut patience = Patience::new("the jar's end to stop in its gap");
    let holding = loop {
        if let Some(at) = pause.at_now("gap-holds") {
            break at;
        }
        let ended = jar.process.try_wait().ok().flatten();
        assert!(
            ended.is_none(),
            "the jar ended ({ended:?}) with no socket check run: its end gap held nothing"
        );
        patience.tick(|| format!("the jar's threads:\n{}", thread_waits(pid)));
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(!jar.socket.exists(), "the jar's socket outlived its going");
    assert!(
        lock.exists(),
        "the jar's lock file went before its gap ended"
    );
    drop(holding);
    drop(checking);

    let mut patience = Patience::new("the jar to end, its socket check let go");
    while jar.process.try_wait().ok().flatten().is_none() {
        patience.tick(|| format!("the jar's threads:\n{}", thread_waits(pid)));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!lock.exists(), "the jar left its lock file");
}

/// #1969: the end gap waits for a socket check, which only the acceptor
/// runs, so an acceptor that panics must end the jar without it. Its panic
/// comes just after a check (`socket-checked`). An end that goes into its gap
/// (`gap-holds`) waits there for a check nothing is left to run.
#[test]
fn an_acceptor_that_panics_with_the_end_gap_set_ends_the_jar() {
    let pause = Pause::new(&["gap-holds"]);
    let mut env = pause.env().to_vec();
    env.push(("SPYC_JAR_END_GAP", Path::new("1")));
    env.push(("SPYC_JAR_SOCKET_CHECK_MS", Path::new("100")));
    env.push(("SPYC_JAR_PANIC_AT", Path::new("socket-checked")));
    let mut jar = Jar::start_env(&env, &[], &["/bin/cat"]);
    let held = pause.reached_or_ended("gap-holds", &mut jar);
    assert!(
        held.is_none(),
        "the panicked acceptor waits in the end's gap for its own next check"
    );
    let status = jar.process.wait().expect("the jar's status");
    assert_eq!(
        status.code(),
        Some(101),
        "the jar's exit status: {status:?}"
    );
    let text = std::fs::read_to_string(spyc_jar::record::path(&jar.socket)).unwrap_or_default();
    assert!(
        text.contains("a panic at socket-checked"),
        "the record doesn't hold the acceptor's panic: {text:?}"
    );
}
