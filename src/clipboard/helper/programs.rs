//! A clipboard helper and the programs it runs, stopped, continued and ended
//! together.
//!
//! The system's own helper leads a process group of its own. The user's command
//! runs in spyc's: a program that sets the terminal's modes or reads from it, as
//! `kitten clipboard` does, is stopped in any other group than the terminal's.
//! spyc is in that group, so it is never signalled as one. The command's programs
//! are found by their parents, each stopped before its children are looked for: it
//! starts no other then, and a child that ends keeps its pid. One whose parent has
//! ended, or that has left the group, isn't found.

use std::process::Child;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process, kill_process_group};

use crate::proc_group;

/// Whose process group a helper runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Its,
    Spycs,
}

/// How often, and how many times, a stopped program is looked at until it is.
const LOOK: Duration = Duration::from_millis(1);
const LOOKS: usize = 200;

pub struct Programs {
    helper: Pid,
    group: Group,
    /// Those found in spyc's group, the helper first.
    found: Vec<Pid>,
}

impl Programs {
    pub fn of(helper: &Child, group: Group) -> Self {
        Self {
            helper: Pid::from_child(helper),
            group,
            found: Vec::new(),
        }
    }

    /// Stop them. Whether they all have.
    pub fn stop(&mut self) -> bool {
        if self.group == Group::Its {
            let _ = kill_process_group(self.helper, Signal::STOP);
            return stops(|| proc_group::has_stopped_group(number(self.helper)));
        }
        let mut all = true;
        let mut looked_at = 0;
        self.found = vec![self.helper];
        while let Some(&program) = self.found.get(looked_at) {
            let _ = kill_process(program, Signal::STOP);
            all &= stops(|| proc_group::has_stopped(number(program)));
            let children = proc_group::children_in_spycs_group(number(program));
            let pids = children.into_iter().map(i32::try_from);
            self.found.extend(pids.flatten().filter_map(Pid::from_raw));
            looked_at += 1;
        }
        all
    }

    /// Continue what [`Self::stop`] stopped.
    pub fn go_on(&self) {
        self.signal(Signal::CONT);
    }

    /// End them, stopped or not. The helper isn't reaped yet.
    pub fn end(&mut self) {
        if self.group == Group::Spycs {
            self.stop();
        }
        self.signal(Signal::KILL);
    }

    fn signal(&self, signal: Signal) {
        if self.group == Group::Its {
            let _ = kill_process_group(self.helper, signal);
        }
        // A parent last: until then it can't reap a child, whose pid would be free.
        for program in self.found.iter().rev() {
            let _ = kill_process(*program, signal);
        }
    }
}

const fn number(pid: Pid) -> u32 {
    pid.as_raw_nonzero().get().unsigned_abs()
}

/// Wait until `have_stopped`, or for so long that they won't.
fn stops(have_stopped: impl Fn() -> bool) -> bool {
    (0..LOOKS).any(|_| {
        let stopped = have_stopped();
        if !stopped {
            std::thread::sleep(LOOK);
        }
        stopped
    })
}
