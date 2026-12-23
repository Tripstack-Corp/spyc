//! A killed spyc that can't go yet: a thread of it in a sync the disk holds up
//! ends only once the sync returns. Linux shows it meanwhile as `Z` with that
//! thread counted, as it shows a program whose first thread has ended, and its
//! connections stay open. Its autosave syncs on a worker (#2101), so a crash on
//! a slow disk meets this. The session is restored whole all the same: a
//! copy would start its agents again beside the ones its jars still run.
//!
//! The sync is a trace here: each thread but the first is held as it ends, by
//! this process, which is above the spyc, as Yama's `ptrace_scope` wants.

use std::thread::JoinHandle;

use nix::errno::Errno;
use nix::sys::ptrace::{self, Options};
use nix::unistd::Pid;

use super::dead_owner::restore_noted;
use super::detach_window::{hold, signal, spyc_r_row_in};
use super::two_restores::fifos;
use super::*;

/// The point an autosave's worker stands at before it writes.
const WRITING: &str = "autosave.writing";

/// A killed spyc whose threads can't end until this drops.
struct CantEnd {
    pid: i32,
    go: Option<mpsc::Sender<()>>,
    tracer: Option<JoinHandle<()>>,
}

impl CantEnd {
    /// Kill spyc `pid`, each of its threads but the first held as it ends.
    fn kill(pid: i32) -> Self {
        let (ready, traced) = mpsc::channel();
        let (go, let_go) = mpsc::channel::<()>();
        // The trace is this thread's, and ends with it.
        let tracer = std::thread::spawn(move || {
            let _ = ready.send(hold_each_as_it_ends(pid));
            let _ = let_go.recv();
        });
        let killed = Self {
            pid,
            go: Some(go),
            tracer: Some(tracer),
        };
        (traced.recv().expect("the tracer runs")).unwrap_or_else(|e| panic!("trace {pid}: {e}"));
        signal(pid, rustix::process::Signal::KILL);
        eventually(
            "the killed spyc's first thread ends, another held",
            || killed.is_held(),
            || format!("{:?}", stat(pid)),
        );
        killed
    }

    /// Whether its first thread has ended and another hasn't.
    fn is_held(&self) -> bool {
        stat(self.pid).is_some_and(|(state, threads)| state == "Z" && threads > 1)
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

/// The state and the thread count of process `pid`.
fn stat(pid: i32) -> Option<(String, u32)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    Some((fields.next()?.to_owned(), fields.nth(16)?.parse().ok()?))
}

/// Trace each thread of `pid` but its first, to be held as it ends: how many.
fn hold_each_as_it_ends(pid: i32) -> Result<usize, String> {
    let mut held = 0;
    for entry in std::fs::read_dir(format!("/proc/{pid}/task")).map_err(|e| e.to_string())? {
        let name = entry.map_err(|e| e.to_string())?.file_name();
        let tid: i32 = name.to_string_lossy().parse().expect("a thread's id");
        if tid == pid {
            continue;
        }
        match ptrace::seize(Pid::from_raw(tid), Options::PTRACE_O_TRACEEXIT) {
            Ok(()) => held += 1,
            // It ended as it was listed.
            Err(Errno::ESRCH) => {}
            Err(e) => return Err(format!("thread {tid}: {e}")),
        }
    }
    if held == 0 {
        return Err("no thread but its first".into());
    }
    Ok(held)
}

/// The spyc the session in `file` was last saved by.
fn saved_by(file: &Path) -> Option<i64> {
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    saved["pid"].as_i64()
}

/// A spyc running a program and a codex is killed as its autosave's worker
/// stands about to write, and can't end yet. `spyc -r` of its session takes
/// it as its own and starts nothing: no second codex. Once the killed spyc
/// has gone, its two programs run on in the restoring spyc's tabs, and the
/// save it had under way hasn't replaced that spyc's.
#[test]
fn a_session_whose_killed_spyc_cant_end_yet_is_restored_whole() {
    let _turn = Turn::take();
    let mut world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let pauses = fifos(&world, "sp", &[]);
    world.spyc_pausing = Some(WRITING.to_string());
    let (mut owner, name, file) = saved_since::running(&world, true);
    let jars = world.jars();
    let programs: Vec<i32> = (jars.iter())
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    let before = world.starts();
    let fifo = pauses.join(WRITING);
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo {}", fifo.display());
    owner.type_keys(b":setenv -p SPYC_HELD=1\r");
    let gate = hold(&fifo, "the autosave's worker stands about to write");
    let killed = CantEnd::kill(owner.pid());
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
