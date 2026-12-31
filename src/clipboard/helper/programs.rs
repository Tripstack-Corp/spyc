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
//!
//! A stop can be late, on a machine that is busy, and it can be lost, to a program
//! that starts another in its place on macOS ([`proc_group::stopping`]). So it is
//! sent again at each look. A program that waits its turn for the processor is
//! waited for: ending it would take that turn too. One that has the processor, or
//! waits for something else, and still isn't stopped after [`LOOKS`] is given up:
//! the next copy matters more than that this one may go on if that fails.

use std::cell::Cell;
use std::process::Child;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process, kill_process_group};

use crate::proc_group::{self, stopping::look};

/// Whose process group a helper runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Its,
    Spycs,
}

/// Between two looks at a program that is to stop, and at one that waits its turn.
const LOOK: Duration = Duration::from_millis(1);
const LOOK_AT_ONE_THAT_WAITS: Duration = Duration::from_millis(5);
/// How many looks may find programs that could have stopped and haven't.
const LOOKS: usize = 200;
/// How many looks all the programs of a command get before they are ended. The end
/// of spyc waits 0.3 s for that, and an `exec` in place of spyc leaves an older
/// helper stopped for good if it comes first.
const LOOKS_AT_THE_END: usize = 40;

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

    /// Stop them, for as long as that `is_wanted`. Whether they all have.
    pub fn stop(&mut self, is_wanted: &dyn Fn() -> bool) -> bool {
        if self.group == Group::Its {
            let stop = || {
                let _ = kill_process_group(self.helper, Signal::STOP);
                proc_group::group_pids(number(self.helper))
            };
            return stops(stop, is_wanted);
        }
        let mut all = true;
        let mut looked_at = 0;
        self.found = vec![self.helper];
        while let Some(&program) = self.found.get(looked_at) {
            let stop = || {
                let _ = kill_process(program, Signal::STOP);
                vec![number(program)]
            };
            // Once one is given up they all are: the others get a look each.
            all = stops(stop, &|| all && is_wanted()) && all;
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
            // Its end is waited for next, so not here for its turn to stop.
            let left = Cell::new(LOOKS_AT_THE_END);
            self.stop(&|| left.replace(left.get().saturating_sub(1)) > 0);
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

/// Have `stop` stop the programs it answers with, until all of them are stopped
/// and none is new. `false` once it isn't wanted, or they won't.
fn stops(stop: impl Fn() -> Vec<u32>, is_wanted: &dyn Fn() -> bool) -> bool {
    let mut left = LOOKS;
    let mut had_run = None;
    loop {
        let pids = stop();
        let looks = pids.iter().map(|pid| (*pid, look(*pid)));
        let not_yet: Vec<_> = looks.filter(|(_, look)| !look.holds).collect();
        // One started as the others were being stopped is in the next list.
        if not_yet.is_empty() && stop() == pids {
            return true;
        }
        // Those that ran, or wait their turn to, by the time each has had.
        let runs = not_yet.iter().map(|(pid, look)| Some((*pid, look.ran?)));
        let have_run: Option<Vec<_>> = runs.collect();
        let as_before = |run: &Vec<_>| !run.is_empty() && had_run.as_ref() == Some(run);
        let wait_their_turn = have_run.as_ref().is_some_and(as_before);
        had_run = have_run;
        if !wait_their_turn {
            left -= 1;
        }
        if left == 0 || !is_wanted() {
            return false;
        }
        std::thread::sleep(if wait_their_turn {
            LOOK_AT_ONE_THAT_WAITS
        } else {
            LOOK
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork_lock::Fork as _;
    use std::io::{BufRead as _, BufReader};
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};

    /// The next copy waits for the stop, so a command of several programs that can't
    /// be stopped is given up as soon as one is.
    #[test]
    fn a_command_is_given_up_once_for_all_its_programs() {
        use crate::proc_group::stopping::{Look, looks};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mut command = Command::new("/bin/sh");
        let starts = "sleep 1000 & echo $!; sleep 1000 & echo $!; sleep 1000 & echo $!; wait";
        command.args(["-c", starts]).stdout(Stdio::piped());
        let mut sh = command.fork_spawn().unwrap();
        let says = BufReader::new(sh.stdout.take().unwrap());
        let mut pids: Vec<u32> = (says.lines().take(3))
            .map(|line| line.unwrap().parse().unwrap())
            .collect();
        pids.push(sh.id());
        let looked = Arc::new(AtomicUsize::new(0));
        let never_stop = pids.iter().map(|pid| {
            let looked = Arc::clone(&looked);
            looks::say(*pid, move || {
                looked.fetch_add(1, Ordering::Relaxed);
                Some(Look {
                    holds: false,
                    ran: None,
                })
            })
        });
        let never_stop: Vec<_> = never_stop.collect();
        let mut programs = Programs::of(&sh, Group::Spycs);
        let stopped = programs.stop(&|| true);
        let (found, looks) = (programs.found.len(), looked.load(Ordering::Relaxed));
        programs.end();
        sh.wait().unwrap();
        drop(never_stop);
        assert!(!stopped);
        assert_eq!(found, pids.len(), "each is found, to be ended");
        assert!(looks < LOOKS + pids.len(), "{looks} looks");
    }

    /// macOS loses a stop that comes as a program starts another in its place
    /// (`exec`): the new one runs, though the old one was seen stopped.
    #[test]
    fn what_stops_as_it_starts_another_program_stays_stopped() {
        for i in 0..200 {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "sleep 1000 & echo $!; wait"]);
            command.stdout(Stdio::piped()).process_group(0);
            let mut sh = command.fork_spawn().unwrap();
            let mut sleeps = String::new();
            let mut says = BufReader::new(sh.stdout.take().unwrap());
            says.read_line(&mut sleeps).unwrap();
            let sleeps = sleeps.trim().parse().unwrap();
            // Another moment of its start each time.
            std::thread::sleep(Duration::from_micros(50) * (i % 30));
            let mut programs = Programs::of(&sh, Group::Its);
            let stopped = programs.stop(&|| true);
            let stays = (0..10).all(|_| {
                std::thread::sleep(Duration::from_millis(1));
                proc_group::has_stopped(sleeps)
            });
            programs.end();
            sh.wait().unwrap();
            assert!(stopped, "start {i}: it couldn't be stopped");
            assert!(
                stays,
                "start {i}: it went on once it was said to be stopped"
            );
        }
    }
}
