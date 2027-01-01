//! Which codex has a conversation's file open for writing. Where the
//! files' times leave a doubt ([`super::whose`]) this tells, and it needs no
//! clock. It rests on codex keeping the file it is in open, which no test here
//! can show: codex in them is a stand-in.
//!
//! A process is placed by its terminal: a tab's codex is on the tab's and in
//! front there, be it behind a wrapper or typed into a shell. A job in the
//! background there isn't it. One on another terminal is the tab's only if it
//! is in front there and what gave it that one, as `script` does, is in front
//! on the tab's; else it is in no tab here. One on no terminal says nothing:
//! codex's shared server writes for all. Nor does a file nobody has open.
//!
//! The system is asked on the scan's worker, once a look, and only while a tab
//! with no conversation yet has a file in its directory written since it
//! started. It is only read: no process is stopped or signalled.

use std::path::{Path, PathBuf};

/// A tab as a scan began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct Tab {
    pub program: u32,
    /// Since when its codex has run, where its conversation isn't known: a
    /// shell's next codex is another, though its program is the same.
    pub since: Option<u64>,
}

/// A file some terminal's process writes, and the tabs that do. In none, it is
/// written elsewhere, or by a job in a tab's background.
pub(in crate::app) struct Written {
    pub uuid: String,
    /// Those with the writer on their own terminal.
    front: Vec<Tab>,
    /// Those with it on one that a program of theirs made.
    under: Vec<Tab>,
}

/// Which of `files`, each a conversation and where it is kept, some process
/// that can be placed writes. `tabs` are those here, each with its terminal.
pub(super) fn written(files: Vec<(String, PathBuf)>, tabs: &[(Tab, u32)]) -> Vec<Written> {
    if files.is_empty() {
        return Vec::new();
    }
    let paths: Vec<&Path> = files.iter().map(|(_, path)| path.as_path()).collect();
    let writers = writers(&paths);
    let named = files.into_iter().zip(writers);
    named
        .filter_map(|((uuid, _), pids)| {
            let places: Vec<Place> = pids
                .into_iter()
                .filter_map(|pid| place(pid, tabs))
                .collect();
            let on = |of: fn(u32) -> Place| {
                let on = tabs.iter().filter(|(_, own)| places.contains(&of(*own)));
                on.map(|(tab, _)| *tab).collect()
            };
            (!places.is_empty()).then(|| Written {
                uuid,
                front: on(Place::Front),
                under: on(Place::Under),
            })
        })
        .collect()
}

/// Where a process is.
#[derive(Debug, PartialEq, Eq)]
enum Place {
    /// In front on this terminal, a tab's.
    Front(u32),
    /// On a terminal made by what is in front on this one, a tab's.
    Under(u32),
    /// On any other, or in a tab's background.
    Elsewhere,
}

/// Where process `pid` is, `None` for one on no terminal.
fn place(pid: u32, tabs: &[(Tab, u32)]) -> Option<Place> {
    place_among(pid, tabs, process)
}

/// [`place`], `process` saying what each is. Of it and those it descends from,
/// the first on each terminal has to be in front there, up to a tab's.
fn place_among(
    pid: u32,
    tabs: &[(Tab, u32)],
    process: impl Fn(u32) -> Option<Process>,
) -> Option<Place> {
    let mut at = process(pid)?;
    let own = at.terminal?;
    let mut last = None;
    loop {
        if let Some(terminal) = at.terminal.filter(|on| Some(*on) != last) {
            if !at.in_front {
                return Some(Place::Elsewhere);
            }
            if tabs.iter().any(|(_, tab)| *tab == terminal) {
                return Some(if terminal == own {
                    Place::Front(terminal)
                } else {
                    Place::Under(terminal)
                });
            }
            last = Some(terminal);
        }
        // The first process has none, and it ends the walk; another user's
        // can't be read, and no tab's program is behind it.
        match process(at.parent).filter(|_| at.parent > 1) {
            Some(parent) => at = parent,
            None => return Some(Place::Elsewhere),
        }
    }
}

/// The one conversation the tab running `program` writes, if it is just one
/// and no other tab writes it, and the codex it has run since `since` is the
/// one that was looked at. One on the tab's own terminal comes first: what its
/// codex starts on another isn't what the codex is in.
pub(super) fn told(written: &[Written], program: u32, since: u64) -> Option<&str> {
    let its = Tab {
        program,
        since: Some(since),
    };
    let front = written.iter().any(|w| has(&w.front, program));
    let mut all = written
        .iter()
        .filter(|w| has(if front { &w.front } else { &w.under }, program));
    let one = all.next()?;
    let alone = if front {
        one.front == [its]
    } else {
        one.front.is_empty() && one.under == [its]
    };
    (alone && all.next().is_none()).then_some(&one.uuid)
}

/// Whether the tab running `program` writes any of `written`.
pub(super) fn writes_any(written: &[Written], program: u32) -> bool {
    let writes = |w: &Written| has(&w.front, program) || has(&w.under, program);
    written.iter().any(writes)
}

fn has(tabs: &[Tab], program: u32) -> bool {
    tabs.iter().any(|tab| tab.program == program)
}

/// The process groups the looks of this test's process ask: those a test
/// named, so none looks into a program it didn't start.
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
static GROUPS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
fn groups() -> Vec<u32> {
    let groups = GROUPS.lock();
    groups
        .expect("no test panics while it names a group")
        .clone()
}

/// Have the looks of this test's process ask the group `group` too.
#[cfg(test)]
pub(in crate::app) fn ask(group: u32) {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    GROUPS.lock().unwrap().push(group);
    let _ = group;
}

/// Whether a test told this debug build to ask no process who writes a file:
/// `SPYC_ASKS_NO_PROCESS`, so a spyc it runs looks into none of the user's.
#[cfg(debug_assertions)]
#[cfg(all(not(test), any(target_os = "macos", target_os = "linux")))]
fn asks_none() -> bool {
    spyc_jar::knobs::var_os("SPYC_ASKS_NO_PROCESS").is_some()
}

#[cfg(all(
    not(debug_assertions),
    not(test),
    any(target_os = "macos", target_os = "linux")
))]
const fn asks_none() -> bool {
    false
}

/// What placing a process takes.
struct Process {
    parent: u32,
    terminal: Option<u32>,
    /// Whether its group is the one its terminal has in front.
    in_front: bool,
}

/// The terminal process `pid` is on.
pub(super) fn terminal_of(pid: u32) -> Option<u32> {
    process(pid)?.terminal
}

/// The processes asked: all of this user's.
#[cfg(all(target_os = "macos", not(test)))]
fn asked() -> Vec<u32> {
    if asks_none() {
        return Vec::new();
    }
    let uid = rustix::process::geteuid().as_raw();
    let all = libproc::processes::ProcFilter::ByUID { uid };
    libproc::processes::pids_by_type(all).unwrap_or_default()
}

#[cfg(all(target_os = "macos", test))]
fn asked() -> Vec<u32> {
    let of = |pgrpid| {
        let group = libproc::processes::ProcFilter::ByProgramGroup { pgrpid };
        libproc::processes::pids_by_type(group).unwrap_or_default()
    };
    groups().into_iter().flat_map(of).collect()
}

/// The processes that have each of `files` open for writing.
#[cfg(target_os = "macos")]
fn writers(files: &[&Path]) -> Vec<Vec<u32>> {
    use std::os::unix::fs::MetadataExt;
    crate::reads_here::reading();
    let id = |file: &&Path| std::fs::metadata(file).ok().map(|m| (m.dev(), m.ino()));
    let ids: Vec<_> = files.iter().map(id).collect();
    let mut found = vec![Vec::new(); files.len()];
    for pid in asked() {
        let open = open_to_write(pid);
        for (id, pids) in ids.iter().zip(&mut found) {
            if id.is_some_and(|id| open.contains(&id)) {
                pids.push(pid);
            }
        }
    }
    found
}

/// `struct vnode_fdinfo` of `sys/proc_info.h`: a descriptor of a file.
#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Default)]
struct OpenFile {
    open: libproc::net_info::ProcFileInfo,
    file: libproc::net_info::VInfoStat,
    kind: i32,
    pad: i32,
    fsid: [i32; 2],
}

#[cfg(target_os = "macos")]
impl libproc::file_info::PIDFDInfo for OpenFile {
    fn flavor() -> libproc::file_info::PIDFDInfoFlavor {
        libproc::file_info::PIDFDInfoFlavor::VNodeInfo
    }
}

/// The files process `pid` has open for writing, each its device and inode.
#[cfg(target_os = "macos")]
fn open_to_write(pid: u32) -> Vec<(u64, u64)> {
    use libproc::file_info::{ListFDs, ProcFDInfo, ProcFDType, pidfdinfo};
    use libproc::proc_pid::listpidinfo;
    /// `FWRITE` of `sys/fcntl.h`.
    const FWRITE: u32 = 2;
    let (Some(info), Ok(pid)) = (info_of(pid), i32::try_from(pid)) else {
        return Vec::new();
    };
    let fds = listpidinfo::<ListFDs>(pid, info.pbi_nfiles as usize).unwrap_or_default();
    let file = |fd: &ProcFDInfo| matches!(fd.proc_fdtype.into(), ProcFDType::VNode);
    let fds = fds.iter().filter(|fd| file(fd));
    fds.filter_map(|fd| pidfdinfo::<OpenFile>(pid, fd.proc_fd).ok())
        .filter(|fd| fd.open.fi_openflags & FWRITE != 0)
        .map(|fd| (u64::from(fd.file.vst_dev), fd.file.vst_ino))
        .collect()
}

#[cfg(target_os = "macos")]
fn info_of(pid: u32) -> Option<libproc::bsd_info::BSDInfo> {
    let pid = i32::try_from(pid).ok()?;
    libproc::proc_pid::pidinfo::<libproc::bsd_info::BSDInfo>(pid, 0).ok()
}

#[cfg(target_os = "macos")]
fn process(pid: u32) -> Option<Process> {
    let info = info_of(pid)?;
    // `NODEV` is all ones.
    let on = info.e_tdev != 0 && info.e_tdev != u32::MAX;
    Some(Process {
        parent: info.pbi_ppid,
        terminal: on.then_some(info.e_tdev),
        in_front: info.pbi_pgid == info.e_tpgid,
    })
}

/// The processes asked: every one, and another user's can't be read.
#[cfg(all(target_os = "linux", not(test)))]
fn asked() -> Vec<u32> {
    if asks_none() {
        return Vec::new();
    }
    every_process()
}

#[cfg(all(target_os = "linux", test))]
fn asked() -> Vec<u32> {
    let groups = groups();
    let mut all = every_process();
    all.retain(|pid| stat(*pid).is_some_and(|stat| groups.contains(&stat.group)));
    all
}

#[cfg(target_os = "linux")]
fn every_process() -> Vec<u32> {
    let all = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    all.filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .collect()
}

/// The processes that have each of `files` open for writing.
#[cfg(target_os = "linux")]
fn writers(files: &[&Path]) -> Vec<Vec<u32>> {
    crate::reads_here::reading();
    let files: Vec<_> = files.iter().map(std::fs::canonicalize).collect();
    let mut found = vec![Vec::new(); files.len()];
    for pid in asked() {
        let fds = std::fs::read_dir(format!("/proc/{pid}/fd"));
        for fd in fds.into_iter().flatten().flatten() {
            let Ok(open) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let at = files
                .iter()
                .position(|file| file.as_ref().is_ok_and(|file| *file == open));
            if let Some(at) = at
                && !found[at].contains(&pid)
                && opened_to_write(pid, &fd.file_name())
            {
                found[at].push(pid);
            }
        }
    }
    found
}

/// Whether descriptor `fd` of process `pid` was opened for writing: the last
/// octal digit of its `flags` is the access mode.
#[cfg(target_os = "linux")]
fn opened_to_write(pid: u32, fd: &std::ffi::OsStr) -> bool {
    let info = Path::new("/proc")
        .join(pid.to_string())
        .join("fdinfo")
        .join(fd);
    let info = std::fs::read_to_string(info).unwrap_or_default();
    let flags = info.lines().find_map(|line| line.strip_prefix("flags:"));
    let flags = flags.and_then(|flags| u32::from_str_radix(flags.trim(), 8).ok());
    flags.is_some_and(|flags| flags & 3 != 0)
}

/// What `/proc/<pid>/stat` says of a process, as it is written there.
#[cfg(target_os = "linux")]
struct Stat {
    parent: u32,
    group: u32,
    /// 0 for none.
    terminal: i32,
    /// The group its terminal has in front, -1 for none.
    front: i32,
}

/// The fields after the name, which may hold spaces and brackets: state,
/// parent, group, session, terminal, the group in front there.
#[cfg(target_os = "linux")]
fn stat(pid: u32) -> Option<Stat> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest: Vec<&str> = stat[stat.rfind(')')? + 1..].split_whitespace().collect();
    Some(Stat {
        parent: rest.get(1)?.parse().ok()?,
        group: rest.get(2)?.parse().ok()?,
        terminal: rest.get(4)?.parse().ok()?,
        front: rest.get(5)?.parse().ok()?,
    })
}

#[cfg(target_os = "linux")]
fn process(pid: u32) -> Option<Process> {
    let stat = stat(pid)?;
    Some(Process {
        parent: stat.parent,
        terminal: (stat.terminal != 0).then_some(stat.terminal.cast_unsigned()),
        in_front: u32::try_from(stat.front) == Ok(stat.group),
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn writers(files: &[&Path]) -> Vec<Vec<u32>> {
    vec![Vec::new(); files.len()]
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const fn process(_pid: u32) -> Option<Process> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One that only reads a file, as a pager or spyc's agent strip does, isn't
    /// its writer.
    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn only_a_process_that_can_write_the_file_is_its_writer() {
        use crate::fork_lock::Fork;
        use std::os::unix::process::CommandExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        std::fs::write(&path, "a line\n").unwrap();
        let start = |file: std::fs::File| {
            let mut command = std::process::Command::new("sleep");
            command.arg("30").stdin(file).process_group(0);
            let child = command.fork_spawn().unwrap();
            ask(child.id());
            child
        };
        let mut reads = start(std::fs::File::open(&path).unwrap());
        let mut appends = start(std::fs::File::options().append(true).open(&path).unwrap());
        let found = writers(&[&path]);
        for child in [&mut reads, &mut appends] {
            child.kill().unwrap();
            child.wait().unwrap();
        }
        assert_eq!(found, [[appends.id()]]);
    }

    /// On terminal 1, a tab's, a shell has a program in front that made terminal
    /// 2, whose shell has another in front that made terminal 3. A codex is the
    /// tab's while each of those is in front, however many shells wait behind it.
    #[test]
    fn a_job_in_the_background_of_any_terminal_on_the_way_is_in_no_tab() {
        let tab = Tab {
            program: 10,
            since: None,
        };
        // Each process's parent, terminal and whether it is in front there, the
        // process `behind` being in the background.
        let placed = |pid: u32, behind: u32| {
            let process = |pid: u32| {
                let (parent, terminal, in_front) = match pid {
                    10 => (1, 1, false),
                    11 => (10, 1, true),
                    20 => (11, 2, false),
                    21 => (20, 2, true),
                    30 => (21, 3, false),
                    31 => (30, 3, true),
                    _ => return None,
                };
                Some(Process {
                    parent,
                    terminal: Some(terminal),
                    in_front: in_front && pid != behind,
                })
            };
            place_among(pid, &[(tab, 1)], process)
        };
        assert_eq!(placed(11, 0), Some(Place::Front(1)));
        assert_eq!(placed(21, 0), Some(Place::Under(1)));
        assert_eq!(placed(31, 0), Some(Place::Under(1)));
        for (pid, behind) in [(11, 11), (21, 11), (21, 21), (31, 11), (31, 21), (31, 31)] {
            let found = placed(pid, behind);
            assert_eq!(found, Some(Place::Elsewhere), "{pid} with {behind} behind");
        }
    }

    /// A tab that writes in two is told neither, nor one another tab writes
    /// too, nor what a codex wrote that it has no more. What its codex has open
    /// on the tab's terminal comes before one on a terminal made there.
    #[test]
    fn a_tab_is_told_the_one_conversation_its_codex_writes() {
        let tab = |program| Tab {
            program,
            since: Some(10),
        };
        let front = |uuid: &str, tabs: &[u32]| Written {
            uuid: uuid.into(),
            front: tabs.iter().copied().map(tab).collect(),
            under: Vec::new(),
        };
        let under = |uuid: &str, tabs: &[u32]| {
            let Written { uuid, front, .. } = front(uuid, tabs);
            Written {
                uuid,
                front: Vec::new(),
                under: front,
            }
        };
        let written = [
            front("a", &[1]),
            under("under a", &[1]),
            front("b", &[2]),
            front("c", &[2]),
            front("elsewhere", &[]),
            front("d", &[4, 5]),
            under("e", &[6]),
            under("f", &[7]),
            under("g", &[7]),
        ];
        assert_eq!(told(&written, 1, 10), Some("a"));
        assert_eq!(told(&written, 1, 11), None, "another codex since");
        assert_eq!(told(&written, 2, 10), None, "two");
        assert_eq!(told(&written, 3, 10), None, "none");
        assert_eq!(told(&written, 4, 10), None, "beside another tab");
        assert_eq!(told(&written, 6, 10), Some("e"));
        assert_eq!(told(&written, 7, 10), None, "two on others");
    }
}
