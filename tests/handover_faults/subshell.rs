//! #2136: `$` gives its subshell the terminal before the shell can look. An
//! interactive shell looks as it starts whether its group holds its terminal,
//! and one that doesn't stops itself (`SIGTTIN`), which nothing continues:
//! keys echo and nothing runs. spyc is held here between starting the
//! subshell and its own hand-over (`foreground.spawned`), the moment that
//! shell looks in, and the subshell still prompts and runs what is typed.

use super::*;

/// The subshell's prompt (`PS1`, which spyc passes on).
pub const PROMPT: &str = "SUBSHELL-READY> ";

/// A stopped (`T`) child of `parent`: its pid and what it is.
fn stopped_child(parent: i32) -> Option<(i32, String)> {
    let parent = parent.to_string();
    if Path::new("/proc").is_dir() {
        return std::fs::read_dir("/proc").ok()?.flatten().find_map(|e| {
            let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
            let (head, rest) = stat.rsplit_once(')')?;
            let mut fields = rest.split_whitespace();
            let (state, ppid) = (fields.next()?, fields.next()?);
            let pid = e.file_name().to_str()?.parse().ok()?;
            (state == "T" && ppid == parent).then(|| (pid, format!("{head}) {state}")))
        });
    }
    let out = std::process::Command::new(crate::fork_lock::tool("ps"))
        .args(["-A", "-o", "pid=,ppid=,stat=,comm="])
        .fork_output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).lines().find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() >= 4 && f[1] == parent && f[2].starts_with('T') {
            return Some((f[0].parse().ok()?, l.trim().to_string()));
        }
        None
    })
}

/// What spyc showed from byte `from` on.
pub fn shown_since(at: &Spyc, from: usize) -> String {
    String::from_utf8_lossy(&at.seen.lock().unwrap()[from..]).into_owned()
}

/// Wait for spyc to draw its listing again after `answer`, once the subshell
/// ends: its loop has its terminal back.
pub fn drawn_after(at: &Spyc, from: usize, answer: &str) {
    eventually(
        "spyc draws its listing again once the subshell ends",
        || {
            let shown = shown_since(at, from);
            shown
                .rfind(answer)
                .is_some_and(|i| shown[i..].contains("alpha-files.txt"))
        },
        || at.tail(),
    );
}

#[test]
fn a_subshell_that_looks_for_its_terminal_at_once_runs_what_is_typed() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("foreground.spawned");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", 0);
    let alpha = world.project("alpha");
    let a = Spyc::start_with(
        &world,
        spyc,
        (&home, &alpha),
        &[],
        &[("PS1", PROMPT), ("ENV", "")],
    );
    a.wait_drawn("alpha-files.txt");
    let from = a.seen.lock().unwrap().len();
    a.type_keys(b"$");
    let gate = detach_window::hold(
        &go,
        "spyc stands between starting its subshell and handing it the terminal",
    );
    let mut stopped = None;
    eventually(
        "the subshell prompts, or stops itself",
        || {
            stopped = stopped_child(a.pid());
            stopped.is_some() || shown_since(&a, from).contains(PROMPT)
        },
        || a.tail(),
    );
    drop(gate);
    if let Some((pid, what)) = stopped {
        let _ = rustix::process::kill_process(
            rustix::process::Pid::from_raw(pid).unwrap(),
            rustix::process::Signal::KILL,
        );
        panic!(
            "the subshell stopped itself before it held its terminal ({what}), so it never \
             runs what is typed; {}",
            a.tail()
        );
    }
    a.type_keys(b"echo answer-$((6*7))\r");
    eventually(
        "the subshell runs what is typed",
        || shown_since(&a, from).contains("answer-42"),
        || a.tail(),
    );
    a.type_keys(b"exit\r");
    drawn_after(&a, from, "answer-42");
    no_check_fired(&world, "after the subshell");
}
