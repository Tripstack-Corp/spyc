//! #2136: a foreground start whose `exec` fails (no such `$SHELL`, a
//! misspelled `$EDITOR`) leaves spyc its terminal. The child takes the
//! terminal for its own group before its `exec`, so a start that fails after
//! that must give it back: else the terminal's foreground group is the dead
//! child's, and spyc's next read is stopped (`SIGTTIN`) under a job-control
//! shell, or refused. Linux: the tests read `/proc`.

use super::*;

/// `pid`'s name, state and parent, from `/proc`.
fn proc_stat(pid: i32) -> Option<(String, char, i32)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (head, rest) = stat.rsplit_once(')')?;
    let comm = head.split_once('(')?.1.to_string();
    let mut fields = rest.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let ppid = fields.next()?.parse().ok()?;
    Some((comm, state, ppid))
}

/// Whether `/proc` shows `pid` stopped.
fn is_stopped(pid: i32) -> bool {
    proc_stat(pid).is_some_and(|s| matches!(s.1, 'T' | 't'))
}

/// Every descendant of `root`: its pid, name and state.
pub fn descendants(root: i32) -> Vec<(i32, String, char)> {
    let table: Vec<(i32, String, char, i32)> = std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter_map(|p| proc_stat(p).map(|(c, s, pp)| (p, c, s, pp)))
        .collect();
    let mut out = Vec::new();
    let mut frontier = vec![root];
    while let Some(p) = frontier.pop() {
        for (pid, c, s, pp) in &table {
            if *pp == p {
                out.push((*pid, c.clone(), *s));
                frontier.push(*pid);
            }
        }
    }
    out
}

/// How much spyc has shown so far.
pub fn mark(at: &Spyc) -> usize {
    at.seen.lock().unwrap().len()
}

/// Whether spyc took its screen again after byte `from` and flashed that the
/// shell didn't start there.
fn flashed_no_shell_since(at: &Spyc, from: usize) -> bool {
    let shown = String::from_utf8_lossy(&at.seen.lock().unwrap()[from..]).into_owned();
    shown
        .rfind(ALT_SCREEN)
        .is_some_and(|i| shown[i..].contains("os error 2"))
}

/// The terminal's foreground process group, read on its master.
// `_master` is named for keeping the PTY open; this reads it too.
#[allow(clippy::used_underscore_binding)]
fn foreground_group(at: &Spyc) -> Option<i32> {
    at._master.lock().unwrap().as_ref()?.process_group_leader()
}

/// spyc's group holds its terminal, spyc isn't stopped, and nothing under it
/// is.
pub fn spyc_holds_its_terminal(at: &Spyc, when: &str) {
    let me = proc_stat(at.pid());
    assert_eq!(
        foreground_group(at),
        Some(at.pid()),
        "{when}: the terminal's foreground group isn't spyc's ({me:?}); {}",
        at.tail()
    );
    assert!(
        me.as_ref().is_some_and(|m| !matches!(m.1, 'T' | 't' | 'Z')),
        "{when}: spyc is {me:?}; {}",
        at.tail()
    );
    let stopped: Vec<_> = descendants(at.pid())
        .into_iter()
        .filter(|d| matches!(d.2, 'T' | 't'))
        .collect();
    assert!(
        stopped.is_empty(),
        "{when}: stopped under spyc: {stopped:?}"
    );
}

/// spyc, with `SHELL` naming no program, run directly on the test's
/// terminal.
fn spyc_with_no_shell(world: &World) -> Spyc {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", 0);
    let alpha = world.project("alpha");
    let a = Spyc::start_with(
        world,
        spyc,
        (&home, &alpha),
        &[],
        &[("ENV", ""), ("SHELL", "/nonexistent/no-such-sh")],
    );
    a.wait_drawn("alpha-files.txt");
    a
}

#[test]
fn a_foreground_start_whose_exec_fails_leaves_spyc_its_terminal() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let a = spyc_with_no_shell(&world);
    for attempt in ["the first", "a second"] {
        let from = mark(&a);
        a.type_keys(b"$");
        eventually(
            &format!("spyc hears {attempt} `$` and says the shell didn't start"),
            || flashed_no_shell_since(&a, from),
            || a.tail(),
        );
        spyc_holds_its_terminal(&a, &format!("after {attempt} failed start"));
    }
}

/// spyc started by a job-control shell, as from a user's terminal: its group
/// isn't orphaned, so a read while another group holds the terminal stops it.
#[test]
fn a_failed_start_under_a_job_control_shell_never_stops_spyc() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = env!("CARGO_BIN_EXE_spyc");
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", 0);
    let alpha = world.project("alpha");
    let script = format!("{spyc}; exec sleep 100000");
    let a = Spyc::start_with(
        &world,
        Path::new("/bin/sh"),
        (&home, &alpha),
        &["-m", "-c", script.as_str()],
        &[("ENV", ""), ("SHELL", "/nonexistent/no-such-sh")],
    );
    a.wait_drawn("alpha-files.txt");
    let mut spyc_pid = 0;
    eventually(
        "spyc runs under its job-control shell",
        || {
            spyc_pid = descendants(a.pid())
                .into_iter()
                .find(|d| d.1 == "spyc")
                .map_or(0, |d| d.0);
            spyc_pid != 0
        },
        || format!("{:?}; {}", descendants(a.pid()), a.tail()),
    );
    let mut stopped = false;
    for attempt in ["the first", "a second"] {
        let from = mark(&a);
        a.type_keys(b"$");
        eventually(
            &format!("spyc hears {attempt} `$` and says the shell didn't start, or stops"),
            || {
                stopped = is_stopped(spyc_pid);
                stopped || flashed_no_shell_since(&a, from)
            },
            || a.tail(),
        );
        if stopped {
            let st = proc_stat(spyc_pid);
            let fg = foreground_group(&a);
            let _ = rustix::process::kill_process(
                rustix::process::Pid::from_raw(spyc_pid).unwrap(),
                rustix::process::Signal::KILL,
            );
            panic!(
                "spyc stopped itself after a failed start, before {attempt} `$`: spyc \
                 {spyc_pid} {st:?}, the terminal's foreground group {fg:?}; {}",
                a.tail()
            );
        }
    }
    let _ = rustix::process::kill_process(
        rustix::process::Pid::from_raw(spyc_pid).unwrap(),
        rustix::process::Signal::KILL,
    );
}
