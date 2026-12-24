//! #2075, the owner's ruling (2026-12-16): a closed terminal is a crash, not a
//! quit. Every jar is kept, however spyc sees the loss first (a read or draw
//! error, or `SIGHUP`), so `spyc -r` takes every tab back.

use super::*;

/// A plain spyc running [`TABS`] tabs and a task, its terminal closed while
/// its session's leader holds back the `SIGHUP`, as a login shell does until
/// it passes it on: spyc sees the close only as its terminal's error. No jar
/// is told to end its program, and `spyc -r` takes each back. spyc itself
/// ends quietly: no panic, no abort, no crash report (#2243).
#[test]
fn a_closed_terminal_is_a_crash_not_a_quit_and_leaves_every_jar_running() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", TABS);
    let dir = world.project("alpha");
    let mut a = Spyc::start_closable(&world, spyc, (&home, &dir));
    a.wait_drawn("alpha-files.txt");
    start_task(&world, &a);
    let pid = a.spyc_pid();
    let before = running(&world, &[(pid, TABS + 1)]);
    a.close_terminal();
    let status = exit_drawing(&mut a, pid, &dir);
    // Its exit status is the shell's, spyc's own unless spyc outlived it:
    // a lost terminal is a normal end over SSH (#2243), neither a panic's
    // 101 nor a signal's 128 and over (an abort's 134), and no crash to
    // report.
    assert!(
        status.exit_code() != 101 && status.exit_code() < 128,
        "spyc crashed as its terminal closed: {status:?}; {}",
        a.tail()
    );
    let reports: Vec<_> = std::fs::read_dir(world.state().join("spyc/crash"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert!(
        reports.is_empty(),
        "a closed terminal left a crash report: {reports:?}"
    );
    eventually(
        "every jar hears its spyc go",
        || before.jars.keys().all(|s| answered_owner(s).is_none()),
        || {
            format!(
                "spyc ended {status:?}; jars {:?}",
                before.jars.keys().collect::<Vec<_>>()
            )
        },
    );
    nothing_lost(
        &world,
        &before,
        "a closed terminal is a crash, not a quit, and leaves the tabs' jars running",
    );
    let _back = bring_back(&world, &before, Back::Restore);
    nothing_lost(&world, &before, "back after the terminal closed");
}

/// An idle spyc, its terminal closed with no `SIGHUP` and nothing to draw,
/// ends as a lost terminal does: on its own, never a crash. On macOS and on
/// Linux a closed terminal reads as an end of file, which crossterm reads
/// again for ever rather than report, so there spyc spun at full CPU and
/// never ended (#2242).
#[test]
fn an_idle_spyc_ends_when_its_terminal_closes_with_nothing_to_draw() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("hi", 0);
    let dir = world.project("idle");
    let mut a = Spyc::start_closable(&world, spyc, (&home, &dir));
    a.wait_drawn("idle-files.txt");
    let pid = a.spyc_pid();
    a.close_terminal();
    let closed = cpu_time(pid);
    eventually(
        "spyc ends, its terminal closed and nothing drawn",
        || !alive(pid),
        || {
            format!(
                "spyc {pid} still runs: CPU time {closed} as its terminal closed, {} now",
                cpu_time(pid)
            )
        },
    );
    let status = a.exit();
    assert!(
        status.exit_code() != 101 && status.exit_code() < 128,
        "spyc crashed as its terminal closed: {status:?}; {}",
        a.tail()
    );
}

/// An idle spyc whose tabs run in jars, its terminal closed with no `SIGHUP`
/// and nothing to draw, leaves them as a hangup does: once spyc has ended,
/// each tab's program still runs in its jar, and `spyc -r` takes each back,
/// the same program. Its end is a lost terminal's, never a quit's, which
/// would end every tab's program.
#[test]
fn an_idle_spyc_whose_terminal_closes_leaves_every_jar_running() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("hj", TABS);
    let dir = world.project("jarred");
    let mut a = Spyc::start_closable(&world, spyc, (&home, &dir));
    a.wait_drawn("jarred-files.txt");
    let pid = a.spyc_pid();
    let before = running(&world, &[(pid, TABS)]);
    a.close_terminal();
    eventually(
        "spyc ends, its terminal closed and nothing drawn",
        || !alive(pid),
        || format!("spyc {pid} still runs"),
    );
    let status = a.exit();
    assert!(
        status.exit_code() != 101 && status.exit_code() < 128,
        "spyc crashed as its terminal closed: {status:?}; {}",
        a.tail()
    );
    nothing_lost(
        &world,
        &before,
        "an idle spyc's closed terminal leaves the tabs' jars running",
    );
    let _back = bring_back(&world, &before, Back::Restore);
    nothing_lost(
        &world,
        &before,
        "back after the idle spyc's terminal closed",
    );
}

/// The CPU time `pid` has used, as `ps` gives it.
#[cfg(not(target_os = "linux"))]
pub fn cpu_time(pid: i32) -> String {
    let out = std::process::Command::new(crate::fork_lock::tool("ps"))
        .args(["-o", "time=", "-p", &pid.to_string()])
        .fork_output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The CPU time `pid` has used, in clock ticks, as `/proc` gives it.
#[cfg(target_os = "linux")]
pub fn cpu_time(pid: i32) -> String {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return "unknown, as it has ended".to_string();
    };
    // After the command's closing parenthesis, `utime` and `stime`, fields
    // 14 and 15, are the 12th and 13th.
    let rest = stat.rsplit_once(')').map_or("", |(_, rest)| rest);
    let ticks: u64 = rest
        .split_whitespace()
        .skip(11)
        .take(2)
        .filter_map(|n| n.parse::<u64>().ok())
        .sum();
    format!("{ticks} ticks")
}

/// Wait for `a`, its terminal closed, to exit, spyc (`pid`) and its shell
/// both, adding a file to `dir`, the folder it shows, at each look, so that
/// it draws: a closed terminal reads as an end of file, on Linux as on
/// macOS, which crossterm never reports, and spyc learns of the close from
/// the frame its terminal refuses, or from its watch of the terminal
/// (#2242), whichever comes first. The files only bring frames; the
/// exit is the wait's answer.
fn exit_drawing(a: &mut Spyc, pid: i32, dir: &Path) -> portable_pty::ExitStatus {
    let drawn = std::cell::Cell::new(0);
    let mut shell_gone = false;
    eventually(
        "spyc exits, its terminal closed",
        || {
            drawn.set(drawn.get() + 1);
            std::fs::write(dir.join(format!("drawn-{}.txt", drawn.get())), "x").unwrap();
            shell_gone = shell_gone || a.child.try_wait().unwrap().is_some();
            shell_gone && !alive(pid)
        },
        || format!("{} files added", drawn.get()),
    );
    a.exit()
}

/// A terminal these tests close, kept beside them.
impl Spyc {
    /// A spyc whose terminal [`Self::close_terminal`] closes, as a user closes
    /// its window: its session's leader is a shell that holds back the
    /// `SIGHUP` a closed terminal sends it, as a login shell does until it
    /// passes it on, so spyc learns of the close only from its terminal.
    pub fn start_closable(world: &World, exe: &Path, (home, cwd): (&Path, &Path)) -> Self {
        Self::spawn(world, exe, (home, cwd), &[], &[], true)
    }

    /// Close its terminal as a user closes the window: every descriptor of
    /// the PTY's master is closed, once what spyc wrote so far is read, and
    /// nothing is typed first, so spyc has no key to draw for.
    // `_master` is named for keeping the PTY open; this closes it.
    #[allow(clippy::used_underscore_binding)]
    pub fn close_terminal(&mut self) {
        let (stop, reader) = self
            .closing
            .take()
            .expect("a spyc started with `start_closable`");
        stop.store(true, std::sync::atomic::Ordering::Release);
        reader.join().unwrap();
        *self.keys.lock().unwrap() = Box::new(std::io::sink());
        self._master.lock().unwrap().take();
    }

    /// The pid of spyc itself: the child its session's leader started, for
    /// one started with [`Self::start_closable`].
    pub fn spyc_pid(&self) -> i32 {
        if !self.led_by_shell {
            return self.pid();
        }
        let leader = self.pid();
        let mut child = None;
        eventually(
            "the shell starts spyc",
            || {
                // By name: a shell that ran spyc in its own process has no
                // spyc child, only spyc's own children.
                let out = std::process::Command::new(crate::fork_lock::tool("pgrep"))
                    .args(["-x", "-P", &leader.to_string(), "spyc"])
                    .fork_output()
                    .unwrap();
                child = String::from_utf8_lossy(&out.stdout)
                    .split_whitespace()
                    .next()
                    .and_then(|p| p.parse().ok());
                child.is_some()
            },
            || format!("no spyc child of {leader} yet"),
        );
        child.unwrap()
    }
}
