//! What a look at a program that was sent `SIGSTOP` shows: whether it is
//! stopped to stay so, and else whether it only waits for the processor.
//!
//! macOS says that a program is stopped as soon as the signal is sent, while a
//! thread of it can still be in a system call. An `exec` in that call loses the
//! stop: the new program runs. So there a program is stopped once each thread
//! is seen to be in no such call, and one whose call only waits with its kernel
//! stack kept never is: the two look the same. A read of a pipe, a socket or a
//! terminal, `poll`, `sigwait` and `flock` wait so, on macOS 26. A `sleep`,
//! `select`, `kevent`, `wait4` and a wait for a Mach message don't.
//!
//! Linux says so once the program is, and keeps a stop through an `exec`.

use super::alive;

/// One look at such a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    /// It is stopped, or has ended.
    pub holds: bool,
    /// The processor time it has had, if it runs or waits its turn to.
    pub ran: Option<u64>,
}

pub fn look(pid: u32) -> Look {
    #[cfg(test)]
    if let Some(look) = looks::look(pid) {
        return look;
    }
    if alive(pid) {
        look_at(pid)
    } else {
        Look {
            holds: true,
            ran: None,
        }
    }
}

#[cfg(target_os = "macos")]
fn look_at(pid: u32) -> Look {
    use libproc::proc_pid::{ListThreads, listpidinfo, pidinfo};
    use libproc::thread_info::ThreadInfo;
    // `mach/thread_info.h`.
    const TH_STATE_RUNNING: i32 = 1;
    const TH_STATE_WAITING: i32 = 3;
    /// It has no kernel stack, as one in the midst of an `exec` has.
    const TH_FLAGS_SWAPPED: i32 = 1;
    /// Far more threads than a clipboard helper has.
    const THREADS: usize = 512;
    let read = || {
        let pid = i32::try_from(pid).ok()?;
        let ids = listpidinfo::<ListThreads>(pid, THREADS).ok()?;
        let threads = ids.into_iter().map(|id| pidinfo::<ThreadInfo>(pid, id));
        threads.collect::<Result<Vec<_>, _>>().ok()
    };
    // Read before the state: a stop lost since shows there.
    let threads = read().unwrap_or_default();
    let is_in_no_call = |thread: &ThreadInfo| {
        thread.pth_run_state == TH_STATE_WAITING && thread.pth_flags & TH_FLAGS_SWAPPED != 0
    };
    let holds = !threads.is_empty() && threads.iter().all(is_in_no_call) && super::stopped(pid);
    let runs = (threads.iter()).any(|thread| thread.pth_run_state == TH_STATE_RUNNING);
    let times = threads.iter().map(|t| t.pth_user_time + t.pth_system_time);
    Look {
        holds,
        ran: (!holds && runs).then(|| times.sum()),
    }
}

/// `R` in `/proc/<pid>/stat` is a program that runs or waits its turn to; its
/// times are the 14th and 15th fields.
#[cfg(target_os = "linux")]
fn look_at(pid: u32) -> Look {
    let stat = super::read_stat(pid).unwrap_or_default();
    let fields = stat.rfind(')').map_or("", |end| &stat[end + 1..]);
    let fields: Vec<&str> = fields.split_whitespace().collect();
    let time = |n: usize| fields.get(n)?.parse::<u64>().ok();
    let runs = fields.first() == Some(&"R");
    Look {
        holds: super::stopped(pid),
        ran: runs.then(|| Some(time(11)? + time(12)?)).flatten(),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn look_at(pid: u32) -> Look {
    Look {
        holds: super::stopped(pid),
        ran: None,
    }
}

/// What a test has the looks at a program show.
#[cfg(test)]
pub mod looks {
    use super::Look;
    use std::collections::BTreeMap;
    use std::sync::{Mutex, MutexGuard, PoisonError};

    type Says = Box<dyn FnMut() -> Option<Look> + Send>;
    static SAID: Mutex<BTreeMap<u32, Says>> = Mutex::new(BTreeMap::new());

    fn said() -> MutexGuard<'static, BTreeMap<u32, Says>> {
        SAID.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Until it is dropped, a look at its program shows what the test says.
    pub struct Said(u32);

    /// A look at `pid` shows what `says` does, and what is there at `None`.
    pub fn say(pid: u32, says: impl FnMut() -> Option<Look> + Send + 'static) -> Said {
        said().insert(pid, Box::new(says));
        Said(pid)
    }

    pub(super) fn look(pid: u32) -> Option<Look> {
        said().get_mut(&pid)?()
    }

    impl Drop for Said {
        fn drop(&mut self) {
            said().remove(&self.0);
        }
    }
}
