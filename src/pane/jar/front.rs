//! Which process group is in front of a jarred program's terminal now, had of
//! its jar over the tab's own connection. What the jar last reported
//! (`Link::fg`) can be behind: a job that starts without printing shows only at
//! the owner's next word.
//!
//! So two pings are sent, the second once the first is answered. The jar reads
//! the terminal's front group at each word of its owner's before it answers,
//! and writes a change no later than with that answer: by the second pong it
//! has come. A jar on another host does the same. Its description would say
//! it too, but reads files and other processes first, which can hang, and the
//! signals that end the program would wait behind it.

use std::sync::PoisonError;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use spyc_jar::proto::Msg;

use super::link::Link;

/// These pings' numbers, apart from the reader's (counted up from 1), the
/// input's (from `1 << 62`) and the restart's (`u64::MAX`).
const FRONT_PINGS: u64 = 1 << 61;

/// The pings sent and the latest answered. Each has its own number, so an
/// answer that comes after its wait ran out is never taken for a later one's.
#[derive(Default)]
pub(super) struct Front {
    asked: AtomicU64,
    heard: AtomicU64,
}

impl Link {
    /// The group in front now, or `None` when the jar doesn't say within
    /// `wait`, the program has ended or the connection has.
    pub(super) fn front_now(&self, wait: Duration) -> Option<u32> {
        let until = Instant::now() + wait;
        let answered = self.answers_a_ping(until) && self.answers_a_ping(until);
        answered
            .then(|| self.fg.load(Ordering::Acquire))
            .filter(|group| *group != 0)
    }

    fn answers_a_ping(&self, until: Instant) -> bool {
        let front = &self.front;
        let asked = front.asked.fetch_add(1, Ordering::AcqRel) + 1;
        let n = FRONT_PINGS + asked;
        if self.out.send(&Msg::Ping { n }).is_err() {
            return false;
        }
        let heard = || front.heard.load(Ordering::Acquire) >= asked;
        self.exited
            .wait_timeout_while(
                self.exit.lock().unwrap_or_else(PoisonError::into_inner),
                until.saturating_duration_since(Instant::now()),
                |exit| exit.is_none() && !heard(),
            )
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .is_none()
            && heard()
    }

    /// A pong came: told, if it is one of these, under the exit's lock, which
    /// [`Self::front_now`] waits on.
    pub(super) fn heard_front_pong(&self, n: u64) {
        if !(FRONT_PINGS..FRONT_PINGS << 1).contains(&n) {
            return;
        }
        let _exit = self.exit.lock().unwrap_or_else(PoisonError::into_inner);
        self.front
            .heard
            .fetch_max(n - FRONT_PINGS, Ordering::AcqRel);
        self.exited.notify_all();
    }

    /// Whether the group the jar's program leads is in front, as
    /// [`Self::front_now`] has it. "Can't tell" is no.
    pub(super) fn program_is_in_front(&self, wait: Duration) -> bool {
        self.front_now(wait) == Some(self.leads)
    }
}

impl super::Signals {
    /// Whether the program's own group is in front of its terminal, its jar
    /// asked for at most `wait`: no job of another group is, that a hangup of
    /// the program would leave running.
    pub fn program_is_in_front(&self, wait: Duration) -> bool {
        self.0.program_is_in_front(wait)
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::host_in_fake_jar;
    use super::*;
    use crate::patience::HANG_GUARD;
    use spyc_jar::proto::JarSignal::{self, Hangup, Kill, Terminate};

    /// The program's pid, as the fake jar reports it, and so its group.
    const PROGRAM: u32 = 4242;

    /// What a shell's jar is sent as its tab ends, having said that `front` is
    /// in front. This jar's program ends at a `TERM` and ignores a hangup.
    fn ended_with(front: u32) -> Vec<JarSignal> {
        let (mut jar, mut host) = host_in_fake_jar(PROGRAM);
        host.at_prompt = &[Hangup];
        host.end_grace = Some(Duration::from_secs(5));
        jar.send(&Msg::Foreground { pgid: front });
        host.shutdown(HANG_GUARD);
        drop(host);
        let sent = |m: &Msg| match m {
            Msg::Signal { signal } => JarSignal::from_wire(*signal),
            _ => None,
        };
        jar.rest().iter().filter_map(sent).collect()
    }

    /// A shell is hung up on only where its jar says that it is in front, and
    /// killed then too if it stays.
    #[test]
    fn a_shell_is_hung_up_on_only_where_its_jar_says_it_is_in_front() {
        assert_eq!(ended_with(PROGRAM), [Hangup, Kill], "itself in front");
        for (front, what) in [
            (977, "another group in front"),
            (0, "a jar that can't tell"),
        ] {
            assert_eq!(ended_with(front).first(), Some(&Terminate), "{what}");
        }
    }

    /// A jar that doesn't answer can't tell, whatever it said last.
    #[test]
    fn a_jar_that_answers_nothing_cant_tell() {
        let (mut jar, host) = host_in_fake_jar(PROGRAM);
        let signals = host.jar_signals().expect("premise: the host is jarred");
        jar.send(&Msg::Foreground { pgid: PROGRAM });
        assert!(signals.program_is_in_front(HANG_GUARD), "premise: it says");
        let reading = jar.hold();
        assert!(!signals.program_is_in_front(Duration::from_millis(50)));
        reading.go_on();
        assert!(signals.program_is_in_front(HANG_GUARD), "it reads again");
    }
}
