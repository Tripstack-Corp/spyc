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
use std::task::Poll;
use std::time::{Duration, Instant};

use spyc_jar::proto::Msg;

use super::link::Link;

/// These pings' numbers, apart from the reader's (counted up from 1), the
/// input's (from `1 << 62`), the snapshots' (from `1 << 60`) and the
/// restart's (`u64::MAX`).
pub(super) const FRONT_PINGS: u64 = 1 << 61;

/// The pings sent and the latest answered. Each has its own number, so an
/// answer that comes after its wait ran out is never taken for a later one's.
#[derive(Default)]
pub(super) struct Front {
    asked: AtomicU64,
    heard: AtomicU64,
}

/// The question who is in front, under way ([`super::Signals::ask_front`]).
pub struct FrontAsked {
    /// The ping whose answer is waited for; `None` when it couldn't be sent.
    ping: Option<u64>,
    /// Whether it is the second of the two.
    is_last: bool,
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
        let Some(asked) = self.ping_front() else {
            return false;
        };
        self.exited
            .wait_timeout_while(
                self.exit.lock().unwrap_or_else(PoisonError::into_inner),
                until.saturating_duration_since(Instant::now()),
                |exit| exit.is_none() && !self.front_heard(asked),
            )
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .is_none()
            && self.front_heard(asked)
    }

    /// Send one of these pings: its number, unless the connection takes none.
    fn ping_front(&self) -> Option<u64> {
        let asked = self.front.asked.fetch_add(1, Ordering::AcqRel) + 1;
        let n = FRONT_PINGS + asked;
        self.out.send(&Msg::Ping { n }).is_ok().then_some(asked)
    }

    fn front_heard(&self, asked: u64) -> bool {
        self.front.heard.load(Ordering::Acquire) >= asked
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
    /// [`Self::front_now`] has it.
    pub(super) fn itself_in_front(&self, wait: Duration) -> Option<bool> {
        self.front_now(wait).map(|group| group == self.leads)
    }
}

impl super::Signals {
    /// Whether the program's own group is in front of its terminal, its jar
    /// asked for at most `wait`: no job of another group is, that a hangup of
    /// the program would leave running. `None` when the jar doesn't say.
    pub fn itself_in_front(&self, wait: Duration) -> Option<bool> {
        self.0.itself_in_front(wait)
    }

    /// Ask what [`Self::itself_in_front`] does and wait for nothing:
    /// [`Self::front_answer`] has the answer.
    pub fn ask_front(&self) -> FrontAsked {
        FrontAsked {
            ping: self.0.ping_front(),
            is_last: false,
        }
    }

    /// Whether the program's own group is in front, by the jar's answer to
    /// `asked`, pending until that is in. `None` when the jar can't tell.
    pub fn front_answer(&self, asked: &mut FrontAsked) -> Poll<Option<bool>> {
        if self.0.has_ended() {
            return Poll::Ready(None);
        }
        let Some(ping) = asked.ping else {
            return Poll::Ready(None);
        };
        if !self.0.front_heard(ping) {
            return Poll::Pending;
        }
        if asked.is_last {
            let front = self.0.fg.load(Ordering::Acquire);
            return Poll::Ready((front != 0).then_some(front == self.0.leads));
        }
        *asked = FrontAsked {
            ping: self.0.ping_front(),
            is_last: true,
        };
        if asked.ping.is_none() {
            return Poll::Ready(None);
        }
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::{host_in_fake_jar, host_in_far_jar};
    use super::*;
    use crate::patience::HANG_GUARD;
    use spyc_jar::proto::JarSignal::{self, Hangup, Kill, Stop, Terminate};

    /// The program's pid, as the fake jar reports it, and so its group.
    const PROGRAM: u32 = 4242;

    /// What the jar of a tab running `command` is sent as the tab ends, having
    /// said that `front` is in front. This jar's program ends at a `TERM` and
    /// ignores a hangup.
    fn ended_with(command: &str, front: u32) -> Vec<JarSignal> {
        let (mut jar, mut host) = host_in_fake_jar(PROGRAM);
        host.asks = crate::pane::pty_host::Asks::of(command);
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
        assert_eq!(
            ended_with("fish", PROGRAM),
            [Hangup, Kill],
            "itself in front"
        );
        for (front, what) in [
            (977, "another group in front"),
            (0, "a jar that can't tell"),
        ] {
            assert_eq!(
                ended_with("fish", front).first(),
                Some(&Terminate),
                "{what}"
            );
        }
    }

    /// The shell of a line of several is stopped before what it runs is asked,
    /// never where that has the shell's place, nor where the jar can't tell.
    #[test]
    fn a_lines_shell_is_stopped_only_where_another_group_is_in_front() {
        let line = "a; b";
        assert_eq!(ended_with(line, 977), [Stop, Terminate]);
        assert_eq!(ended_with(line, PROGRAM), [Terminate], "itself in front");
        assert_eq!(ended_with(line, 0), [Terminate], "a jar that can't tell");
        assert_eq!(ended_with("a x", 977), [Terminate], "one program");
    }

    /// The stop goes with its terminate, in one write: a spyc that died between the two
    /// would leave the shell stopped for good.
    #[test]
    fn a_lines_shell_is_never_sent_its_stop_alone() {
        let (mut jar, mut host) = host_in_fake_jar(PROGRAM);
        host.asks = crate::pane::pty_host::Asks::of("a; b");
        jar.send(&Msg::Foreground { pgid: 977 });
        let signals = host.jar_signals().expect("premise: the host is jarred");
        host.shutdown(HANG_GUARD);
        let signal = JarSignal::Stop as i32;
        let kind = spyc_jar::proto::encode(&Msg::Signal { signal })[4];
        let together = signals.0.out.sent_together();
        assert!(together.contains(&vec![kind; 2]), "{together:?}");
    }

    /// A jar that doesn't answer can't tell, whatever it said last.
    #[test]
    fn a_jar_that_answers_nothing_cant_tell() {
        let (mut jar, host) = host_in_fake_jar(PROGRAM);
        let signals = host.jar_signals().expect("premise: the host is jarred");
        jar.send(&Msg::Foreground { pgid: PROGRAM });
        assert_eq!(signals.itself_in_front(HANG_GUARD), Some(true), "premise");
        let reading = jar.hold();
        assert_eq!(signals.itself_in_front(Duration::from_millis(50)), None);
        reading.go_on();
        assert_eq!(signals.itself_in_front(HANG_GUARD), Some(true), "it reads");
    }

    /// The answers behind a far tab's snapshots say nothing of who is in
    /// front: a jar that then answers nothing can't tell, however many
    /// snapshots it took.
    #[test]
    fn a_far_jar_that_took_snapshots_and_answers_nothing_cant_tell() {
        let (mut jar, host) = host_in_far_jar(PROGRAM);
        let signals = host.jar_signals().expect("premise: the host is jarred");
        let sink = host.snapshot_sink().expect("premise: it is snapshotted");
        jar.send(&Msg::Foreground { pgid: PROGRAM });
        assert_eq!(signals.itself_in_front(HANG_GUARD), Some(true), "premise");
        // One goes at a time, so each says that the last was answered.
        let look = Duration::from_millis(5);
        for _ in 0..8 {
            crate::patience::until("the snapshot before to be answered", look, || {
                sink.store(0, (24, 80), b"a screen", None)
            });
        }
        let reading = jar.hold();
        assert_eq!(signals.itself_in_front(Duration::from_millis(50)), None);
        reading.go_on();
    }
}
