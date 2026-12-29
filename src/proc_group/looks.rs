//! The looks for what still runs under the ids of a program that led its own
//! session and group: as many as it takes for the last to say for certain that
//! nothing does (#2659).

#[cfg(target_os = "macos")]
use super::group_pids;
#[cfg(test)]
use super::{AS_LISTED, NONE_LISTED};

/// The processes in the session and the group `leader` led that `counts`, each
/// read once listed.
///
/// SPYC-TRAP(nothing-left-takes-two-looks): one that forks as it is looked at,
/// and exits before it is read, leaves a child in no list made before the
/// fork. So a look that finds nothing is followed by another, until one lists
/// no process that the look before it hadn't: each of those had ended by then,
/// and one that has ended forks no more. No wait and no count of looks says
/// that nothing runs: past [`LOOKS`] of them the leader is counted, as what
/// may run on under its ids.
pub(super) fn running_under(leader: u32, counts: impl Fn(u32) -> bool) -> Vec<u32> {
    let mut before: Option<Vec<u32>> = None;
    for _ in 0..LOOKS {
        let Listed { members, unread } = look(leader);
        #[cfg(test)]
        as_listed();
        let left: Vec<u32> = (members.iter().copied())
            .filter(|p| *p != std::process::id())
            .filter(|p| counts(*p))
            .collect();
        if !left.is_empty() {
            return left;
        }
        let unlisted = members.is_empty() && unlisted_group(leader);
        let listed = [members, unread].concat();
        let known = |before: Vec<u32>| listed.iter().all(|p| before.contains(p));
        if !unlisted && before.is_some_and(known) {
            return left;
        }
        before = Some(listed);
    }
    vec![leader]
}

/// How many looks in a row may each list a process the one before hadn't,
/// before [`running_under`] gives up on finding that nothing runs.
const LOOKS: usize = 64;

fn look(leader: u32) -> Listed {
    #[cfg(test)]
    if NONE_LISTED.get() {
        return Listed::default();
    }
    listed_under(leader)
}

/// The next step of [`AS_LISTED`], if a test left one.
#[cfg(test)]
fn as_listed() {
    let step = AS_LISTED.with_borrow_mut(std::collections::VecDeque::pop_front);
    if let Some(step) = step {
        step();
    }
}

/// The processes a look lists for a program that led its own session and
/// group.
#[derive(Default)]
struct Listed {
    /// Those in either.
    members: Vec<u32>,
    /// Those that had gone, or didn't read, once their session was asked for:
    /// one may have been a member, and have forked first (#2659).
    unread: Vec<u32>,
}

/// List the processes in the group and the session `leader` led. A session read
/// as 0 (a kernel thread's, or one outside this pid namespace) is none that it
/// names.
#[cfg(target_os = "macos")]
fn listed_under(leader: u32) -> Listed {
    use libproc::processes::{ProcFilter, pids_by_type};
    let mut listed = Listed {
        members: group_pids(leader),
        unread: Vec::new(),
    };
    let Ok(sid) = i32::try_from(leader) else {
        return listed;
    };
    for pid in pids_by_type(ProcFilter::All).unwrap_or_default() {
        let session = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .and_then(spyc_jar::process::session_of);
        match session {
            Some(s) if s != 0 && s == sid => listed.members.push(pid),
            Some(_) => {}
            None => listed.unread.push(pid),
        }
    }
    listed
}

/// The pids are all listed, then read from the last: the newest are those
/// most likely to go before they are read.
#[cfg(target_os = "linux")]
fn listed_under(leader: u32) -> Listed {
    let mut listed = Listed::default();
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return listed;
    };
    let pids: Vec<u32> = dir
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .collect();
    for pid in pids.into_iter().rev() {
        match group_and_session(pid) {
            Some(ids) if ids.contains(&leader) => listed.members.push(pid),
            Some(_) => {}
            None => listed.unread.push(pid),
        }
    }
    listed
}

/// The group and the session in one read of `/proc/<pid>/stat`, the third and
/// the fourth field after the `comm`.
#[cfg(target_os = "linux")]
fn group_and_session(pid: u32) -> Option<[u32; 2]> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut ids = stat[stat.rfind(')')? + 1..].split_whitespace().skip(2);
    Some([ids.next()?.parse().ok()?, ids.next()?.parse().ok()?])
}

/// Whether a signal finds the group `leader` led though a look listed no
/// process of it: `/proc` is listed a part at a time, and one forked meanwhile
/// with a pid lower than the part already listed, once pids wrap, is in none.
/// macOS lists a group in one step.
#[cfg(target_os = "linux")]
fn unlisted_group(leader: u32) -> bool {
    i32::try_from(leader)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .is_some_and(|group| rustix::process::test_kill_process_group(group).is_ok())
}

#[cfg(not(target_os = "linux"))]
const fn unlisted_group(_leader: u32) -> bool {
    false
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn listed_under(_leader: u32) -> Listed {
    Listed::default()
}
