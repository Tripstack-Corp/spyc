//! The end of a jar this spyc can't reach, heard from the kernel (#1800). A
//! tab left `detached` because its jar's process runs while the jar's socket
//! and lock file are gone has no connection to hear the jar's end over, and
//! no file that will say it. So a thread of its own blocks on the process: a
//! pidfd on Linux, a kqueue's `NOTE_EXIT` on macOS. Nothing polls while the
//! jar runs; when it ends, the tab is taken back once more, which finds the
//! jar gone and says so (`App::retake_lapsed_tabs`).
//!
//! What a tab's program left, which keeps a restored tab `detached`, is waited
//! for in the same way, one process after another until none is left (#2815).

use std::io;
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rustix::process::Pid;

use super::{ENDING_POLL, JarProcess};
use crate::pane::PaneWake;

/// How many times, [`ENDING_POLL`] apart, a process the kernel says has
/// ended is looked at until [`super::runs`] says so too: a moment on macOS,
/// which may tell its end before it is a zombie. A bound only: the kernel's
/// word is the fact.
const GONE_LOOKS: usize = 40;

/// A watch on a process, or on all that runs of a program, on a thread that ends
/// with it.
pub struct ExitWatch {
    /// Shut down to end the thread, which reaches it whoever holds a copy.
    stop: UnixStream,
    ended: Arc<AtomicBool>,
}

impl ExitWatch {
    /// A watch with no thread yet, and what tells that thread to end.
    fn unset() -> io::Result<(Self, UnixStream)> {
        let (stop, stopped) = UnixStream::pair()?;
        let ended = Arc::new(AtomicBool::new(false));
        Ok((Self { stop, ended }, stopped))
    }

    /// Watch `process`, and call `wake` once it has ended; at once if it has
    /// already. An error where the kernel won't watch it (a Linux before 5.3,
    /// or a sandbox that refuses).
    pub fn on(process: JarProcess, wake: PaneWake) -> io::Result<Self> {
        let (watch, stopped) = Self::unset()?;
        // Taken before the process is looked at: from then on its end is told,
        // and a pid that is another's by now is read as the jar's end.
        let exit = Exit::of(process.pid, &stopped)?.filter(|_| super::runs(process));
        let Some(exit) = exit else {
            watch.ended.store(true, Ordering::Release);
            wake();
            return Ok(watch);
        };
        let told = Arc::clone(&watch.ended);
        std::thread::Builder::new()
            .name("jar-exit".into())
            .spawn(move || {
                if exit.wait(&stopped) && gone(process, &stopped) {
                    told.store(true, Ordering::Release);
                    wake();
                }
            })?;
        Ok(watch)
    }

    /// Watch what runs of `program` (`proc_group::left_of_exactly`), and call
    /// `wake` once all of it has ended, what it forks meanwhile too.
    pub fn on_all_of(program: JarProcess, wake: PaneWake) -> io::Result<Self> {
        let (watch, stopped) = Self::unset()?;
        let told = Arc::clone(&watch.ended);
        std::thread::Builder::new()
            .name("left-exit".into())
            .spawn(move || {
                if all_gone(program, &stopped) {
                    told.store(true, Ordering::Release);
                    wake();
                }
            })?;
        Ok(watch)
    }

    /// Whether what is watched has ended.
    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }
}

impl Drop for ExitWatch {
    fn drop(&mut self) {
        let _ = self.stop.shutdown(Shutdown::Both);
    }
}

/// Wait for `process`, whose end the kernel told, to read as gone; `false`
/// once the watch is `stopped`.
fn gone(process: JarProcess, stopped: &UnixStream) -> bool {
    for _ in 0..GONE_LOOKS {
        if !super::runs(process) {
            break;
        }
        if stopped_in_a_poll(stopped) {
            return false;
        }
    }
    true
}

/// Wait until a look finds nothing of `program`, from one end the kernel tells
/// to the next look. `false` once the watch is `stopped`, where the kernel can't
/// tell an end, or when something is still found that it says has gone.
fn all_gone(program: JarProcess, stopped: &UnixStream) -> bool {
    let left =
        || crate::proc_group::left_of_exactly(program.pid, program.started, program.exact).pids;
    let mut looks = 0;
    while looks < GONE_LOOKS {
        let pids = left();
        if pids.is_empty() {
            return true;
        }
        looks += 1;
        for pid in pids {
            match Exit::of(pid, stopped) {
                // Its end is told from here on. A pid taken by another before
                // that is in no look after it.
                Ok(Some(exit)) if left().contains(&pid) => {
                    if !exit.wait(stopped) {
                        return false;
                    }
                    looks = 0;
                }
                Ok(_) => {}
                Err(_) => return false,
            }
        }
        if stopped_in_a_poll(stopped) {
            return false;
        }
    }
    false
}

/// Whether the watch is `stopped` before one [`ENDING_POLL`] is over.
fn stopped_in_a_poll(stopped: &UnixStream) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let pause = Timespec {
        tv_sec: 0,
        tv_nsec: i64::from(ENDING_POLL.subsec_nanos()),
    };
    matches!(
        poll(&mut [PollFd::new(stopped, PollFlags::IN)], Some(&pause)),
        Ok(1..)
    )
}

/// `pid` as the kernel names a process; `None` for one it can't.
fn pid_of(pid: u32) -> Option<Pid> {
    i32::try_from(pid).ok().and_then(Pid::from_raw)
}

/// What a process's end is waited for on: its pidfd.
#[cfg(target_os = "linux")]
struct Exit(OwnedFd);

#[cfg(target_os = "linux")]
impl Exit {
    /// A wait for the end of `pid`; `None` when no process has it.
    fn of(pid: u32, _stopped: &UnixStream) -> io::Result<Option<Self>> {
        let Some(pid) = pid_of(pid) else {
            return Ok(None);
        };
        match rustix::process::pidfd_open(pid, rustix::process::PidfdFlags::empty()) {
            Ok(fd) => Ok(Some(Self(fd))),
            Err(rustix::io::Errno::SRCH) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Block until the process ends; `false` once `stopped`, or when the
    /// kernel can't say.
    fn wait(&self, stopped: &UnixStream) -> bool {
        use rustix::event::{PollFd, PollFlags, poll};
        loop {
            let mut fds = [
                PollFd::new(&self.0, PollFlags::IN),
                PollFd::new(stopped, PollFlags::IN),
            ];
            match poll(&mut fds, None) {
                Ok(_) if !fds[1].revents().is_empty() => return false,
                Ok(_) if fds[0].revents().contains(PollFlags::IN) => return true,
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                Err(_) => return false,
            }
        }
    }
}

/// What a process's end is waited for on: a queue its exit is posted to,
/// beside the watch's stop.
#[cfg(target_os = "macos")]
struct Exit(OwnedFd);

#[cfg(target_os = "macos")]
impl Exit {
    /// A wait for the end of `pid`; `None` when no process has it.
    fn of(pid: u32, stopped: &UnixStream) -> io::Result<Option<Self>> {
        use rustix::event::kqueue::{EventFilter, ProcessEvents, kqueue};
        use std::os::fd::AsRawFd;
        let Some(pid) = pid_of(pid) else {
            return Ok(None);
        };
        let queue = kqueue()?;
        rustix::io::fcntl_setfd(&queue, rustix::io::FdFlags::CLOEXEC)?;
        add(&queue, EventFilter::Read(stopped.as_raw_fd()))?;
        let exits = EventFilter::Proc {
            pid,
            flags: ProcessEvents::EXIT,
        };
        match add(&queue, exits) {
            Ok(()) => Ok(Some(Self(queue))),
            Err(rustix::io::Errno::SRCH) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Block until the process ends; `false` once `stopped`, or when the
    /// kernel can't say.
    fn wait(&self, _stopped: &UnixStream) -> bool {
        use rustix::event::kqueue::{Event, EventFilter, kevent};
        let mut events: Vec<Event> = Vec::with_capacity(2);
        loop {
            events.clear();
            // SAFETY: the one descriptor registered is `stopped`, which the
            // caller holds for as long as this queue is waited on.
            let got = unsafe {
                kevent(
                    &self.0,
                    &[],
                    rustix::buffer::spare_capacity(&mut events),
                    None,
                )
            };
            match got {
                Ok(_)
                    if events
                        .iter()
                        .any(|e| matches!(e.filter(), EventFilter::Read(_))) =>
                {
                    return false;
                }
                Ok(1..) => return true,
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                Err(_) => return false,
            }
        }
    }
}

/// Have `queue` tell of `filter` from now on.
#[cfg(target_os = "macos")]
fn add(queue: &OwnedFd, filter: rustix::event::kqueue::EventFilter) -> rustix::io::Result<()> {
    use rustix::event::kqueue::{Event, EventFlags, kevent};
    let change = Event::new(filter, EventFlags::ADD, std::ptr::null_mut());
    let mut none: [Event; 0] = [];
    // SAFETY: a descriptor in `filter` is the watch's `stopped`, held until
    // the queue is dropped.
    unsafe { kevent(queue, &[change], &mut none, None) }.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::ExitWatch;
    use crate::fork_lock::Fork;
    use crate::pane::PaneWake;
    use std::os::unix::process::CommandExt;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A process to watch, its group its own as a jar's program's is, ended if the
    /// test fails first.
    struct Sleeper(std::process::Child);

    impl Sleeper {
        fn new() -> Self {
            Self(
                std::process::Command::new("sleep")
                    .arg("600")
                    .process_group(0)
                    .fork_spawn()
                    .expect("a process starts"),
            )
        }

        fn process(&self) -> crate::pane::jar::JarProcess {
            crate::pane::jar::process_of(self.0.id()).expect("its start reads")
        }
    }

    impl Drop for Sleeper {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// A wake that counts its calls.
    fn counting() -> (Arc<AtomicUsize>, PaneWake) {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let wake: PaneWake = Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        (calls, wake)
    }

    fn until(what: &str, mut held: impl FnMut() -> bool) {
        let mut patience = crate::patience::Patience::new(what);
        while !held() {
            patience.tick(|| "not yet".to_string());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// #1800: the watch says nothing while the process runs, and once it is
    /// killed, unreaped as a jar's may be, says so and wakes the loop once.
    #[test]
    fn a_watched_process_wakes_the_loop_when_it_ends_and_not_before() {
        let mut sleeper = Sleeper::new();
        let (calls, wake) = counting();
        let watch = ExitWatch::on(sleeper.process(), wake).expect("the kernel watches it");
        assert!(!watch.ended(), "it runs");
        assert_eq!(calls.load(Ordering::SeqCst), 0, "woken while it runs");
        sleeper.0.kill().unwrap();
        until("the watch to say it ended", || watch.ended());
        until("the wake", || calls.load(Ordering::SeqCst) == 1);
    }

    /// #2815: the same of what runs of a program; one with nothing left has ended.
    #[test]
    fn what_a_program_left_wakes_the_loop_when_it_has_ended_and_not_before() {
        let mut sleeper = Sleeper::new();
        let (calls, wake) = counting();
        let watch = ExitWatch::on_all_of(sleeper.process(), wake).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!watch.ended(), "it runs");
        let process = sleeper.process();
        sleeper.0.kill().unwrap();
        until("the watch to say it ended", || watch.ended());
        until("the wake", || calls.load(Ordering::SeqCst) == 1);
        sleeper.0.wait().unwrap();
        let (calls, wake) = counting();
        let watch = ExitWatch::on_all_of(process, wake).unwrap();
        until("the watch to find nothing", || watch.ended());
        until("the wake", || calls.load(Ordering::SeqCst) == 1);
    }

    /// A process already gone, or whose pid a later one has, reads as ended
    /// at once.
    #[test]
    fn a_process_already_gone_is_ended_at_once() {
        let mut sleeper = Sleeper::new();
        let gone = sleeper.process();
        sleeper.0.kill().unwrap();
        sleeper.0.wait().unwrap();
        let own = crate::pane::jar::process_of(std::process::id()).unwrap();
        let later = crate::pane::jar::JarProcess {
            pid: own.pid,
            ..gone
        };
        for process in [gone, later] {
            let (calls, wake) = counting();
            let watch = ExitWatch::on(process, wake).expect("nothing to watch");
            assert!(watch.ended(), "{process:?}");
            assert_eq!(calls.load(Ordering::SeqCst), 1, "{process:?}");
        }
    }

    /// A watch dropped, its tab closed or taken back, ends its thread while
    /// the process runs on, and wakes nothing.
    #[test]
    fn a_dropped_watch_ends_its_thread() {
        let sleeper = Sleeper::new();
        let (calls, wake) = counting();
        let watch = ExitWatch::on(sleeper.process(), Arc::clone(&wake)).unwrap();
        assert_eq!(Arc::strong_count(&wake), 2, "premise: its thread holds one");
        drop(watch);
        until("its thread to end", || Arc::strong_count(&wake) == 1);
        let watch = ExitWatch::on_all_of(sleeper.process(), Arc::clone(&wake)).unwrap();
        drop(watch);
        until("its thread to end", || Arc::strong_count(&wake) == 1);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }
}
