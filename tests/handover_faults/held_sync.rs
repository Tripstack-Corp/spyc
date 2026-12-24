//! A killed spyc that can't go yet: a thread of it in a sync the disk holds up
//! ends only once the sync returns. Linux shows it meanwhile as `Z` with that
//! thread counted, as it shows a program whose first thread has ended, and its
//! connections stay open. Its autosave syncs on a worker (#2101), so a crash on
//! a slow disk meets this. The session is restored whole all the same: a
//! copy would start its agents again beside the ones its jars still run.
//!
//! A quit's save and a `^d`'s, which spyc's first thread waits for, sync on
//! another thread too (#2549): held in a sync itself, the first thread would
//! show `D`, and the spyc as running, until the disk was done.
//!
//! The sync is a trace here: a thread is held as it ends, by this process,
//! which is above the spyc, as Yama's `ptrace_scope` wants.

use std::thread::JoinHandle;

use nix::errno::Errno;
use nix::sys::ptrace::{self, Options};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::Pid;

use super::dead_owner::{every_tab_started, restore_noted};
use super::detach_window::{hold, signal, spyc_r_row_in};
use super::two_restores::fifos;
use super::*;

/// The point an autosave's worker stands at before it writes.
const WRITING: &str = "autosave.writing";

/// The point any other save stands at before it writes, on the thread that
/// is to sync it.
const SAVING: &str = "session.writing";

/// A killed spyc, threads of which can't end until this drops.
struct CantEnd {
    pid: i32,
    held: Vec<i32>,
    go: Option<mpsc::Sender<()>>,
    tracer: Option<JoinHandle<()>>,
}

impl CantEnd {
    /// End spyc `pid` with `by`, each of its threads `held` held as it ends.
    fn end(pid: i32, by: rustix::process::Signal, held: Vec<i32>) -> Self {
        let (ready, traced) = mpsc::channel();
        let (go, let_go) = mpsc::channel::<()>();
        let threads = held.clone();
        // The trace is this thread's, and ends with it.
        let tracer = std::thread::spawn(move || {
            let _ = ready.send(hold_each_as_it_ends(&threads));
            // A traced thread stops at each signal but `SIGKILL` until its
            // tracer passes the signal on, and at its end, where it stays.
            while let_go.recv_timeout(Duration::from_millis(20))
                == Err(mpsc::RecvTimeoutError::Timeout)
            {
                pass_signals_on(&threads);
            }
        });
        let killed = Self {
            pid,
            held,
            go: Some(go),
            tracer: Some(tracer),
        };
        (traced.recv().expect("the tracer runs")).unwrap_or_else(|e| panic!("trace {pid}: {e}"));
        signal(pid, by);
        eventually(
            "every thread of the killed spyc ends but those held",
            || killed.is_held(),
            || format!("{:?}, held {:?}", threads_of(pid), killed.held),
        );
        killed
    }

    /// Whether every thread of it has ended but those held.
    fn is_held(&self) -> bool {
        let left = threads_of(self.pid);
        let ended = |(tid, state): &(i32, String)| *tid == self.pid && state == "Z";
        (self.held.iter()).any(|held| left.iter().any(|t| t.0 == *held && !ended(t)))
            && (left.iter()).all(|t| self.held.contains(&t.0) || ended(t))
    }
}

impl Drop for CantEnd {
    fn drop(&mut self) {
        drop(self.go.take());
        if let Some(tracer) = self.tracer.take() {
            let _ = tracer.join();
        }
    }
}

/// The threads of process `pid`, each with its state. One that ends as they
/// are read is left out; a first thread that has ended shows `Z` until the
/// others have too.
fn threads_of(pid: i32) -> Vec<(i32, String)> {
    let tasks = std::fs::read_dir(format!("/proc/{pid}/task")).into_iter();
    (tasks.flatten().flatten())
        .filter_map(|task| {
            let stat = std::fs::read_to_string(task.path().join("stat")).ok()?;
            let state = stat.rsplit_once(')')?.1.split_whitespace().next()?;
            let tid = task.file_name().to_string_lossy().parse().ok()?;
            Some((tid, state.to_owned()))
        })
        .collect()
}

/// Every thread of `pid` but its first.
fn all_but_its_first(pid: i32, _: &Path) -> Vec<i32> {
    (threads_of(pid).into_iter())
        .map(|(tid, _)| tid)
        .filter(|tid| *tid != pid)
        .collect()
}

/// The thread of `pid` that stands at a pause point, its read of `fifo`
/// under way: the call's first argument is the descriptor.
pub fn the_one_at(pid: i32, fifo: &Path) -> Vec<i32> {
    let reads = |tid: i32| {
        let call = std::fs::read_to_string(format!("/proc/{pid}/task/{tid}/syscall")).ok()?;
        let fd = call.split_whitespace().nth(1)?.strip_prefix("0x")?;
        let fd = u64::from_str_radix(fd, 16).ok()?;
        let open = std::fs::read_link(format!("/proc/{pid}/fd/{fd}")).ok()?;
        (open == fifo).then_some(tid)
    };
    let mut at = Vec::new();
    eventually(
        "a thread of the spyc reads the pause's FIFO",
        || {
            at = (threads_of(pid).into_iter())
                .filter_map(|(tid, _)| reads(tid))
                .collect();
            !at.is_empty()
        },
        || format!("{:?}", threads_of(pid)),
    );
    at
}

/// Trace each of `threads`, to be held as it ends: how many.
fn hold_each_as_it_ends(threads: &[i32]) -> Result<usize, String> {
    let mut held = 0;
    for &tid in threads {
        match ptrace::seize(Pid::from_raw(tid), Options::PTRACE_O_TRACEEXIT) {
            Ok(()) => held += 1,
            // It ended as it was listed.
            Err(Errno::ESRCH) => {}
            Err(e) => return Err(format!("thread {tid}: {e}")),
        }
    }
    if held == 0 {
        return Err("no thread to hold".into());
    }
    Ok(held)
}

/// Give each of `threads` that has stopped at a signal that signal.
fn pass_signals_on(threads: &[i32]) {
    for &tid in threads {
        let flags = WaitPidFlag::__WALL | WaitPidFlag::WNOHANG;
        if let Ok(WaitStatus::Stopped(thread, signal)) = waitpid(Pid::from_raw(tid), Some(flags)) {
            let _ = ptrace::cont(thread, signal);
        }
    }
}

/// The spyc the session in `file` was last saved by.
fn saved_by(file: &Path) -> Option<i64> {
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    saved["pid"].as_i64()
}

/// A spyc running a program and a codex is made to save its session, and
/// ended with `by` as that save stands about to write at `point`, the threads
/// `held` names, its killer's trace on them, unable to end yet. `spyc -r` of
/// its session takes it as its own and starts nothing: no second codex. Once
/// the killed spyc has gone, its two programs run on in the restoring spyc's
/// tabs, and the save it had under way hasn't replaced that spyc's.
fn restored_whole(
    point: &str,
    saves: impl FnOnce(&Spyc),
    held: impl FnOnce(i32, &Path) -> Vec<i32>,
    by: rustix::process::Signal,
) {
    let _turn = Turn::take();
    let mut world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let pauses = fifos(&world, "sp", &[]);
    world.spyc_pausing = Some(point.to_string());
    let (mut owner, name, file) = saved_since::running(&world, true);
    every_tab_started(&world, &owner);
    let jars = world.jars();
    let programs: Vec<i32> = (jars.iter())
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    let before = world.starts();
    let fifo = pauses.join(point);
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo {}", fifo.display());
    saves(&owner);
    let gate = hold(&fifo, "the save stands about to write");
    let held = held(owner.pid(), &fifo);
    let killed = CantEnd::end(owner.pid(), by, held);
    let (y, _, number) = spyc_r_row_in(&world, &name, "hy");
    y.type_keys(&[number]);
    let restored = restore_noted(&world, &y);
    assert!(
        !restored.contains("a copy"),
        "a copy, whose codex starts beside the one that runs on: {restored}"
    );
    let own = Some(i64::from(y.pid()));
    eventually(
        "the restoring spyc saves the session as its own",
        || saved_by(&file) == own,
        || format!("saved by {:?}; {}", saved_by(&file), y.tail()),
    );
    assert!(killed.is_held(), "premise: the killed spyc hadn't gone yet");
    drop(killed);
    drop(gate);
    let _ = owner.exit();
    wait_owned(&world, &jars, y.pid());
    for (socket, program) in jars.iter().zip(programs) {
        if let Err(why) = program_held(socket, program) {
            panic!("after the restore: {why}");
        }
    }
    assert_eq!(world.starts(), before, "the restore started a program");
    assert_eq!(
        saved_by(&file),
        own,
        "the killed spyc's save landed over the restoring one's"
    );
    no_check_fired(&world, "after the restore");
}

/// Killed as its autosave's worker stands about to write.
#[test]
fn a_session_whose_killed_spyc_cant_end_yet_is_restored_whole() {
    restored_whole(
        WRITING,
        |owner| owner.type_keys(b":setenv -p SPYC_HELD=1\r"),
        all_but_its_first,
        rustix::process::Signal::KILL,
    );
}

/// `:q`, answered yes.
fn quits(owner: &Spyc) {
    owner.type_keys(b":q\r");
    eventually(
        "spyc asks whether to quit",
        || squeezed(&owner.text()).contains("quitanyway?[y/N]"),
        || owner.tail(),
    );
    owner.type_keys(b"y");
}

/// #2549: killed as its `:q` saves the session.
#[test]
fn a_session_whose_spyc_is_killed_in_its_quits_save_is_restored_whole() {
    restored_whole(SAVING, quits, the_one_at, rustix::process::Signal::KILL);
}

/// #2549: its terminal closed, which sends it a `SIGHUP`, as its `:q` saves.
#[test]
fn a_session_whose_terminal_closes_in_its_quits_save_is_restored_whole() {
    restored_whole(SAVING, quits, the_one_at, rustix::process::Signal::HUP);
}

/// #2549: killed as its `^d` saves the session as no running spyc's.
#[test]
fn a_session_whose_spyc_is_killed_in_its_detachs_save_is_restored_whole() {
    restored_whole(
        SAVING,
        |owner| owner.type_keys(b"\x04"),
        the_one_at,
        rustix::process::Signal::KILL,
    );
}
