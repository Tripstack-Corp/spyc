#![allow(dead_code)]

//! Ending what a test started in a jar, however the test ends: a jar a test
//! drops, or unwinds past in a panic, takes with it every process group its
//! children lead, its program's among them, whether or not the test learned
//! the program's pid. A program that ignores the hangup its terminal's end
//! sends outlives its jar else. And a jar whose test was killed, so dropped
//! nothing, ends itself: [`lifeline`]. And no test process starts a jar or
//! a program before it holds the Mac's one-run slot: [`take_slot`]. One file for every test crate, as
//! `crate::patience` is: the library's tests reach it as `crate::test_jars`,
//! an integration test includes it with
//! `#[path = "../src/test_jars.rs"] mod test_jars;`. Each crate uses only
//! some of it.

use crate::fork_lock::Fork;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::OnceLock;

use rustix::process::{Pid, Signal, kill_process, kill_process_group};

/// The process groups the children of `parent` lead: a jar's program leads
/// its own, its terminal's session, and so does each helper an upgrade
/// starts.
pub fn groups_its_children_lead(parent: u32) -> Vec<Pid> {
    ps_says(&["-A", "-o", "pid=,ppid=,pgid="])
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace().map(|w| w.parse::<u32>().ok());
            let (pid, ppid, pgid) = (fields.next()??, fields.next()??, fields.next()??);
            (ppid == parent && pgid == pid)
                .then(|| i32::try_from(pid).ok().and_then(Pid::from_raw))
                .flatten()
        })
        .collect()
}

/// When process `pid` started, which names the process with its pid: a pid
/// is reused once its process has gone. `None` once no process has that
/// pid, or it is a zombie. On Linux it is the kernel's `starttime`, clock
/// ticks after boot, and not `ps`'s `lstart`: `lstart` is boot time plus
/// those ticks, so a wall-clock step (a host waking from sleep, #2266)
/// moves it while the process is the same.
pub fn started_at(pid: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        proc_started_at(pid)
    }
    #[cfg(not(target_os = "linux"))]
    {
        if !crate::running::runs(pid) {
            return None;
        }
        let said = ps_says(&["-o", "lstart=", "-p", &pid.to_string()]);
        let started = said.trim();
        (!started.is_empty()).then(|| started.to_string())
    }
}

/// Linux's `starttime` for `pid`: field 22 of `/proc/<pid>/stat`, after the
/// `(comm)` field, which may hold spaces, so the split is from its last `)`.
#[cfg(target_os = "linux")]
fn proc_started_at(pid: u32) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    if crate::running::stat_has_ended(&stat) {
        return None;
    }
    let started = stat.rsplit_once(')')?.1.split_whitespace().nth(19)?;
    Some(started.to_string())
}

/// The pids of the processes whose parent is `parent`, sorted.
pub fn children_of(parent: u32) -> Vec<u32> {
    let mut children: Vec<u32> = ps_says(&["-A", "-o", "pid=", "-o", "ppid="])
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace().map(|w| w.parse::<u32>().ok());
            let (pid, ppid) = (fields.next()??, fields.next()??);
            (ppid == parent).then_some(pid)
        })
        .collect();
    children.sort_unstable();
    children
}

/// What `ps` says given `args`, read from a file: a pipe's reader waits
/// for its end, which a child another thread spawns meanwhile can hold.
fn ps_says(args: &[&str]) -> String {
    use std::io::{Read, Seek};
    let Ok(mut out) = tempfile::tempfile() else {
        return String::new();
    };
    let Ok(to) = out.try_clone() else {
        return String::new();
    };
    let ran = Command::new(crate::fork_lock::tool("ps"))
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(to)
        .stderr(std::process::Stdio::null())
        .fork_status();
    let mut said = String::new();
    if ran.is_ok() && out.rewind().is_ok() {
        let _ = out.read_to_string(&mut said);
    }
    said
}

/// End `jar`, every process group its children lead, and `program` when
/// the test learned it. The jar goes first, with its own group, so it
/// starts nothing more: a program its `pty-child` hasn't yet made lead a
/// group of its own is in the jar's (#2201). A stopped group is continued
/// so it takes the kill. A jar already ended has no children left to find,
/// nor a group to trust its pid for, so only `program` is ended then.
pub fn end_jar(jar: &mut Child, program: Option<u32>) {
    let running = matches!(jar.try_wait(), Ok(None));
    let groups = if running {
        groups_its_children_lead(jar.id())
    } else {
        Vec::new()
    };
    if running {
        let own = i32::try_from(jar.id())
            .ok()
            .and_then(Pid::from_raw)
            .expect("a running child's pid");
        ended_or_gone(
            kill_process_group(own, Signal::KILL),
            "the jar's group",
            own,
        );
    }
    let _ = jar.kill();
    let _ = jar.wait();
    if let Some(program) = program
        .and_then(|p| i32::try_from(p).ok())
        .and_then(Pid::from_raw)
    {
        signal_program(program, Signal::CONT);
        signal_program(program, Signal::KILL);
    }
    for group in groups {
        ended_or_gone(
            kill_process_group(group, Signal::CONT),
            "a child's group",
            group,
        );
        ended_or_gone(
            kill_process_group(group, Signal::KILL),
            "a child's group",
            group,
        );
    }
}

/// Send `signal` to a jar's program `pid` and to the group it leads, for a
/// test ending it however far its start has come (or a jar, which leads its
/// own group once it runs, and the program in it). Until the jar's
/// `pty-child` calls `setsid` no group bears its number, so the group's
/// signal alone reaches nothing and the program runs on (#2201); once it
/// has, the group holds what the program started.
pub fn signal_program(pid: Pid, signal: Signal) {
    ended_or_gone(kill_process(pid, signal), "the program", pid);
    ended_or_gone(kill_process_group(pid, signal), "the program's group", pid);
}

/// Check a signal a test sent to end `what` (`pid`): it reached it, or
/// found it gone already, and either is what ending it asks for. Gone is no
/// such process or group (`ESRCH`), or, on macOS, a refusal (`EPERM`) that
/// [`refused_as_ending`] finds is for a group with no live member. Any
/// other refusal fails the test, or, in a test already failing, is said on
/// its standard error.
pub fn ended_or_gone(sent: rustix::io::Result<()>, what: &str, pid: Pid) {
    let Err(e) = sent else { return };
    let why = match e {
        rustix::io::Errno::SRCH => return,
        #[cfg(target_os = "macos")]
        rustix::io::Errno::PERM => match refused_as_ending(pid) {
            Ok(()) => return,
            Err(why) => format!(" ({why})"),
        },
        _ => String::new(),
    };
    let said = format!(
        "ending {what} ({}) was refused: {e}{why}",
        pid.as_raw_nonzero()
    );
    if std::thread::panicking() {
        eprintln!("{said}");
    } else {
        panic!("{said}");
    }
}

/// Whether macOS refused a signal to `pid`, or to the group it leads,
/// because every member is ending. Its kernel refuses (`EPERM`) a group's
/// signal when the group still exists but it counted no member: it skips a
/// zombie, and a process whose exit has gone far enough that it can no
/// longer be found by its pid, though `ps` still lists it, exiting (`E`
/// among its flags, after its state). So the refusal is of a group already
/// ending when every process `ps` lists as `pid` or in group `pid` is a
/// zombie or exiting. A member `ps` lists as live fails, as does a `ps`
/// that can't be asked.
#[cfg(target_os = "macos")]
fn refused_as_ending(pid: Pid) -> Result<(), String> {
    let said = ps_says(&["-A", "-o", "pid=,pgid=,stat="]);
    let pid = pid.as_raw_nonzero().get().unsigned_abs();
    let live = live_in_group(&said, pid, std::process::id())?;
    if live.is_empty() {
        Ok(())
    } else {
        Err(format!("`ps` lists live in it: {}", live.join("; ")))
    }
}

/// The rows of `said`, a `ps -A -o pid=,pgid=,stat=` listing, for process
/// `pid` and the members of group `pid` that are neither a zombie (`Z`, the
/// state) nor exiting (`E`, a flag after the state). A listing that doesn't
/// list `asker`, the process that asked for it, is no listing: `ps` failed
/// or wasn't run, and that is an error, not an empty group.
pub fn live_in_group(said: &str, pid: u32, asker: u32) -> Result<Vec<String>, String> {
    let rows: Vec<(u32, u32, &str)> = said
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let process = fields.next()?.parse().ok()?;
            let group = fields.next()?.parse().ok()?;
            Some((process, group, fields.next()?))
        })
        .collect();
    if !rows.iter().any(|&(process, _, _)| process == asker) {
        return Err("`ps` didn't list the processes, so none could be seen ending".to_string());
    }
    Ok(rows
        .into_iter()
        .filter(|&(process, group, stat)| {
            let ending = stat.starts_with('Z') || stat.chars().skip(1).any(|c| c == 'E');
            (process == pid || group == pid) && !ending
        })
        .map(|(process, group, stat)| format!("{process} in group {group}, {stat}"))
        .collect())
}

/// End every jar whose socket or lock is under `dir`, a folder of a test's
/// own, and its program, however the test ends. A jar that answers names its
/// program. One that doesn't, as one that stands still, is found by its lock,
/// which names the process that holds it, and its program among its children.
pub fn end_jars_in(dir: &Path) {
    for socket in jars_sockets(dir) {
        let said = spyc_jar::client::describe(&socket).unwrap_or_default();
        let pid = |key: &str| {
            said.iter()
                .find(|(k, _)| k == key)
                .and_then(|(_, v)| v.parse().ok())
                .and_then(Pid::from_raw)
        };
        let jar = pid("pid").or_else(|| holder_of(&socket));
        // Read before the jar goes, which leaves them another parent.
        let programs = pid("program_pid").map_or_else(
            || {
                let jar = jar.map(|jar| jar.as_raw_nonzero().get().unsigned_abs());
                jar.map_or_default(groups_its_children_lead)
            },
            |program| vec![program],
        );
        // The program first: a jar ended first would leave it a moment
        // to outlive its terminal. By its pid as well as its group, and
        // the jar's group with the jar: a program its `pty-child` hasn't
        // yet made lead a group is in the jar's (#2201).
        let ended = said.iter().any(|(k, _)| k == "exit");
        for program in programs {
            // The pid of one that has ended is anyone's: a process that has
            // it now leads the group, and with none the group is what the
            // program left.
            if ended && started_at(program.as_raw_nonzero().get().unsigned_abs()).is_some() {
                continue;
            }
            signal_program(program, Signal::CONT);
            signal_program(program, Signal::KILL);
        }
        if let Some(jar) = jar {
            signal_program(jar, Signal::KILL);
        }
    }
}

/// The process that holds the lock of the jar at `socket`: never this one,
/// whose own locks are no other's to it.
fn holder_of(socket: &Path) -> Option<Pid> {
    match spyc_jar::lock::holder(socket) {
        spyc_jar::lock::Holder::Held(pid) => i32::try_from(pid).ok().and_then(Pid::from_raw),
        _ => None,
    }
}

/// Every socket under `dir`, however deep, and the path of each whose lock is
/// there without it.
fn jars_sockets(dir: &Path) -> std::collections::BTreeSet<PathBuf> {
    use std::os::unix::fs::FileTypeExt;
    let mut found = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            found.extend(jars_sockets(&path));
        } else if kind.is_socket() {
            found.insert(path);
        } else if path.to_string_lossy().ends_with(".sock.lock") {
            found.insert(path.with_extension(""));
        }
    }
    found
}

/// A jar a test started itself, ended with [`end_jar`] when the test is,
/// passing or not.
pub struct Ending(pub Child);

impl Drop for Ending {
    fn drop(&mut self) {
        end_jar(&mut self.0, None);
    }
}

/// The variable that ties a jar to this test process (`spyc-jar`'s
/// `jar::lifeline`, a debug build's): it names [`lifeline`].
pub const LIFELINE: &str = "SPYC_JAR_TEST_LIFELINE";

/// The start of a lifeline's name; the test process's pid follows.
const LIFELINE_PREFIX: &str = "spyc-test-lifeline-";

/// This test process's lifeline, made the first time it is asked for: a
/// FIFO it holds open until it ends, however it ends. A jar started with
/// [`LIFELINE`] naming it ends its program and goes once nothing holds it.
/// The lifelines of test processes that have gone are removed first. When
/// none can be held, it is the empty path, which ties no jar, and that is
/// said once.
pub fn lifeline() -> &'static Path {
    static MADE: OnceLock<(PathBuf, Option<File>)> = OnceLock::new();
    &MADE
        .get_or_init(|| {
            take_slot();
            let dir = std::env::temp_dir();
            remove_gone_lifelines(&dir);
            let path = dir.join(format!("{LIFELINE_PREFIX}{}", std::process::id()));
            let _ = std::fs::remove_file(&path);
            let made = Command::new(crate::fork_lock::tool("mkfifo"))
                .arg(&path)
                .fork_status()
                .is_ok_and(|s| s.success());
            // Read and write, so opening it waits for no reader.
            let held = made
                .then(|| {
                    std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(&path)
                        .ok()
                })
                .flatten();
            if held.is_none() {
                // Left there unheld, it would end every jar that opened it.
                let _ = std::fs::remove_file(&path);
                eprintln!(
                    "no lifeline at {}: a jar this test starts outlives the test if it is killed",
                    path.display()
                );
                return (PathBuf::new(), None);
            }
            (path, held)
        })
        .0
}

/// Remove the lifelines in `dir` whose test processes have gone.
fn remove_gone_lifelines(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let gone = name
            .to_str()
            .and_then(|n| n.strip_prefix(LIFELINE_PREFIX))
            .and_then(|pid| pid.parse::<i32>().ok())
            .is_some_and(|pid| {
                crate::running::signalable(pid) == crate::running::Signalable::NoSuchProcess
            });
        if gone {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// `command`, a jar or a spyc that may start one, tied to this test
/// process by [`lifeline`].
pub fn tie(command: &mut Command) -> &mut Command {
    command.env(LIFELINE, lifeline())
}

/// The variable a run that holds the slot already names its descriptor on
/// it in, as `heavy.sh` does for a run on the Mac.
pub const SLOT_FD: &str = "SPYC_TEST_SLOT_FD";

/// The slot's file, under `home`.
fn slot_path(home: &Path) -> PathBuf {
    home.join(".cache/spyc/mac-slot.lock")
}

/// Take the Mac's one-run slot for this test process, the first time it is
/// asked, and hold it until the process ends: a kernel `flock` on
/// `$HOME/.cache/spyc/mac-slot.lock`, as `heavy.sh` takes it, so two test
/// runs never load the machine at once. In a container it is the
/// container's own, under its `HOME`. A run that holds it already says so
/// in [`SLOT_FD`], and nothing is taken; nor is it when a test process this
/// one descends from holds it (a test run again as a helper). A wait says who holds it; a slot
/// that can't be taken is said once, and the test carries on.
pub fn take_slot() {
    static TAKEN: OnceLock<Option<File>> = OnceLock::new();
    TAKEN.get_or_init(|| {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            eprintln!("no HOME, so no test slot: this test process runs beside any other");
            return None;
        };
        let path = slot_path(&home);
        if let Some(fd) = std::env::var_os(SLOT_FD) {
            let numbered = fd.to_str().is_some_and(|f| f.parse::<u32>().is_ok());
            if numbered && !names(&fd, &path) {
                eprintln!(
                    "{SLOT_FD}={} names no descriptor on {}: taken as held by the run that set it",
                    fd.to_string_lossy(),
                    path.display()
                );
            }
            return None;
        }
        match hold(&path) {
            Ok(file) => file,
            Err(e) => {
                eprintln!(
                    "the test slot {} can't be taken ({e:#}): this test process runs beside any other",
                    path.display()
                );
                None
            }
        }
    });
}

/// Whether descriptor `fd` of this process is open on the file at `path`.
fn names(fd: &std::ffi::OsStr, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(fd) = fd.to_str().and_then(|f| f.parse::<u32>().ok()) else {
        return false;
    };
    match (
        std::fs::metadata(format!("/dev/fd/{fd}")),
        std::fs::metadata(path),
    ) {
        (Ok(open), Ok(slot)) => open.dev() == slot.dev() && open.ino() == slot.ino(),
        _ => false,
    }
}

/// The slot at `path`, locked: at once when it is free, else once its
/// holder, named on standard error meanwhile, lets it go. None when its
/// holder is a test process this one descends from, a test run again as a
/// helper: the run is its ancestor's, which a wait would never end.
fn hold(path: &Path) -> anyhow::Result<Option<File>> {
    use anyhow::Context;
    use rustix::fs::{FlockOperation, flock};
    use rustix::io::Errno;
    let dir = path.parent().context("the slot's directory")?;
    std::fs::create_dir_all(dir).with_context(|| format!("make {}", dir.display()))?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;
    let holder = path.with_extension("lock.holder");
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {}
        Err(Errno::WOULDBLOCK) => {
            let said = std::fs::read_to_string(&holder).unwrap_or_default();
            if held_by_an_ancestor(&said) {
                return Ok(None);
            }
            wait_for(&file, path, &said)?;
        }
        Err(e) => return Err(e).context("lock the slot"),
    }
    let exe = std::env::current_exe().map_or_default(|e| e.display().to_string());
    let _ = std::fs::write(
        &holder,
        format!("a test process, pid {}: {exe}\n", std::process::id()),
    );
    Ok(Some(file))
}

/// Whether `said`, the slot's holder as its `.holder` file names it
/// (`... pid N ...`), is an ancestor of this process.
fn held_by_an_ancestor(said: &str) -> bool {
    let Some(holder) = said
        .split_once("pid ")
        .and_then(|(_, rest)| rest.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|n| n.parse::<u32>().ok())
    else {
        return false;
    };
    let mut at = std::process::id();
    // A helper is a test's child; a few generations more allow for a shell
    // between them.
    for _ in 0..8 {
        let Some(parent) = parent_of(at) else {
            return false;
        };
        if parent == holder {
            return true;
        }
        if parent <= 1 {
            return false;
        }
        at = parent;
    }
    false
}

/// Process `pid`'s parent, as `ps` reads it.
fn parent_of(pid: u32) -> Option<u32> {
    ps_says(&["-o", "ppid=", "-p", &pid.to_string()])
        .trim()
        .parse()
        .ok()
}

/// Lock `file`, the slot at `path`, once its holder, `said`, named on
/// standard error meanwhile, lets it go.
fn wait_for(file: &File, path: &Path, said: &str) -> anyhow::Result<()> {
    use anyhow::Context;
    use rustix::fs::{FlockOperation, flock};
    use rustix::io::Errno;
    eprintln!(
        "waiting for the test slot {}, held by: {}",
        path.display(),
        if said.trim().is_empty() {
            "(not said)"
        } else {
            said.trim()
        }
    );
    loop {
        match flock(file, FlockOperation::LockExclusive) {
            Err(Errno::INTR) => {}
            done => return done.context("lock the slot"),
        }
    }
}

/// `command`, a test process this one starts, told that it runs in this
/// one's slot, so it takes none of its own (and waits on no parent).
pub fn in_this_slot(command: &mut Command) -> &mut Command {
    command.env(SLOT_FD, "held by the test process that started this one")
}
