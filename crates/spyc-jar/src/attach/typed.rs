//! What is typed into an attach client, sent so that the jar takes all of it,
//! in order (#2118).
//!
//! A jar refuses an `Input` frame while its program has left more than
//! `INBOX_CAP` unread, and takes the next once the program has read below it.
//! A frame sent behind a refused one could so be taken, and the program would
//! read a paste with a hole in it.
//!
//! An inbox holds nothing of an earlier owner's but the end of a paste it left
//! open, so a connection's first [`NEVER_REFUSED`] bytes can't be refused, and
//! go as they are typed. Past them one frame goes at a time, between two pings
//! of its own with no other frame between them: a jar answers a connection's
//! frames in order, so a refusal between the two pongs is that frame's. A
//! refused one goes again until the jar takes it, and what is typed meanwhile
//! waits behind it. The terminal is read all the while, so `^\` still detaches
//! from a program that reads nothing.
//!
//! The answers come behind the program's output, which a terminal that has
//! stopped reading holds up: another reason not to wait for them before there
//! is need, or a `^C` typed at a flood would wait for the flood.
//!
//! What waits belongs to its connection and goes with it, as keys typed under
//! a connection the client lost never go out on the next (#1459). Nor could it
//! go on there whole: a jar drops what it holds unread of an owner that left, up to
//! `INBOX_CAP` of what came before, so the program would read the rest behind a
//! hole. How much was left is said instead ([`Typed::left`], #2602).

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::client::Outbox;
use crate::limits::INBOX_CAP;
use crate::proto::{Msg, reason};

/// What a connection sends before a frame could be refused: well under what
/// its jar holds unread.
const NEVER_REFUSED: usize = INBOX_CAP / 2;

/// The most one frame carries: a refused one goes again each
/// [`INPUT_RETRY`], whole.
const CHUNK: usize = 16 << 10;

/// The first of these pings, apart from an outbox's own, counted up from 1. A
/// frame's pair is an even one and the next.
const PINGS: u64 = 1 << 62;

/// How often a frame the jar refused, its inbox full, goes again.
const INPUT_RETRY: Duration = Duration::from_millis(20);

/// What was typed under one connection and the jar hasn't taken yet.
#[derive(Default)]
pub struct Typed {
    state: Mutex<State>,
    changed: Condvar,
}

/// What the jar did with a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Taken,
    /// Refused, its inbox full: the program hasn't read enough of it yet.
    Full,
    /// Refused otherwise, as once this connection's lease has gone.
    No,
}

#[derive(Default)]
struct State {
    /// How many went before any answer was waited for: past
    /// [`NEVER_REFUSED`], no more do.
    sent: usize,
    /// The rest, oldest first; the frame sent and not yet answered is its
    /// start.
    held: VecDeque<u8>,
    /// How long that frame is, 0 with none.
    going: usize,
    /// The refusal heard since the last of these pongs, if any.
    refused: Option<u16>,
    /// The jar's answer to the frame, once its second pong is in.
    answer: Option<Answer>,
    /// The jar's last answer was that its inbox is full.
    full: bool,
    /// Nothing more goes.
    ended: bool,
}

impl State {
    /// Take the jar's answer to a frame of the first `len` bytes held, those
    /// gone once it took them. None once no answer can come.
    fn answered(&mut self, len: usize) -> Option<Answer> {
        let answer = self.answer.take()?;
        self.going = 0;
        if answer == Answer::Taken {
            self.held.drain(..len);
        }
        self.full = answer == Answer::Full;
        Some(answer)
    }
}

impl Typed {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Make a change under the lock, and wake whoever waits for it.
    fn change<T>(&self, make: impl FnOnce(&mut State) -> T) -> T {
        let result = make(&mut self.lock());
        self.changed.notify_all();
        result
    }

    /// Wait for as long as `waits` says.
    fn wait_while(&self, waits: impl Fn(&State) -> bool) -> MutexGuard<'_, State> {
        self.changed
            .wait_while(self.lock(), |st| waits(st))
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// `keys` were typed: sent on `tx` at once, or held for [`Self::send_on`].
    /// Never waits.
    pub fn push(&self, tx: &Outbox, keys: &[u8]) {
        self.change(|st| {
            if st.sent + keys.len() <= NEVER_REFUSED {
                st.sent += keys.len();
                let _ = tx.send(&Msg::Input {
                    bytes: keys.to_vec(),
                });
            } else {
                // From here on all is held, so no later key goes before it.
                st.sent = NEVER_REFUSED + 1;
                st.held.extend(keys);
            }
        });
    }

    /// The jar's pong `n`.
    pub fn pong(&self, n: u64) {
        if !(PINGS..PINGS << 1).contains(&n) {
            return;
        }
        self.change(|st| {
            let refused = st.refused.take();
            if !n.is_multiple_of(2) {
                st.answer = Some(match refused {
                    None => Answer::Taken,
                    Some(reason::INVALID) => Answer::Full,
                    Some(_) => Answer::No,
                });
            }
        });
    }

    /// The jar refused a frame, for `reason`. One refused outside a pair of
    /// pongs is no input's, and the next pair's first pong forgets it.
    pub fn refused(&self, reason: u16) {
        self.lock().refused.get_or_insert(reason);
    }

    /// No more answers will come, so no more goes.
    pub fn end(&self) {
        self.change(|st| st.ended = true);
    }

    /// Send what is held on `tx`, each frame taken before the next goes, until
    /// [`Self::end`]: a thread's whole work.
    pub fn send_on(&self, tx: &Outbox) {
        let _ended = EndsWith(self);
        for first in (PINGS..).step_by(2) {
            let mut st = self.wait_while(|st| st.held.is_empty() && !st.ended);
            if st.ended {
                return;
            }
            let bytes: Vec<u8> = st.held.iter().take(CHUNK).copied().collect();
            let len = bytes.len();
            let frames = [
                Msg::Ping { n: first },
                Msg::Input { bytes },
                Msg::Ping { n: first + 1 },
            ];
            // Under the lock, so none goes once `ended`, and what is counted
            // then is all there is.
            st.going = len;
            let sent = tx.send_all(&frames);
            drop(st);
            if sent.is_err() {
                return;
            }
            drop(self.wait_while(|st| st.answer.is_none() && !st.ended));
            match self.change(|st| st.answered(len)) {
                Some(Answer::Taken) => {}
                Some(Answer::Full) => std::thread::sleep(INPUT_RETRY),
                Some(Answer::No) | None => return,
            }
        }
    }

    /// The client leaves: wait up to `bound` for the jar to take what is
    /// left, but not for a program that isn't reading, then send no more. How
    /// many bytes the jar hasn't said it took.
    pub fn finish(&self, bound: Duration) -> usize {
        drop(
            self.changed
                .wait_timeout_while(self.lock(), bound, |st| {
                    !st.held.is_empty() && !st.full && !st.ended
                })
                .unwrap_or_else(PoisonError::into_inner),
        );
        self.change(|st| {
            st.ended = true;
            st.held.len()
        })
    }

    /// After [`Self::finish`], how many bytes typed under a connection that was
    /// lost its jar hasn't said it took, `unsent` of them in frames its outbox
    /// never wrote: the frame that was going is among those held, and may be
    /// among those too.
    ///
    /// At least these: what the jar did take and its program hadn't read, the
    /// jar drops as its owner leaves, and no frame says how much.
    pub fn left(&self, unsent: usize) -> usize {
        let st = self.lock();
        st.held.len() + unsent.saturating_sub(st.going)
    }
}

/// Ends [`Typed`] as this drops: the thread that sends, or that hears the
/// answers, is over, a panic included.
pub struct EndsWith<'a>(pub &'a Typed);

impl Drop for EndsWith<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{next, pair};

    /// A refusal heard before a pair's first pong is no input's; one between
    /// its pongs is the frame's answer.
    #[test]
    fn only_a_refusal_between_the_pongs_answers_the_frame() {
        let typed = Typed::default();
        typed.refused(reason::ROLE_NOT_PERMITTED);
        typed.pong(PINGS);
        typed.pong(7);
        assert_eq!(typed.lock().answer, None, "answered before its second pong");
        typed.pong(PINGS + 1);
        assert_eq!(typed.lock().answer.take(), Some(Answer::Taken));
        typed.pong(PINGS + 2);
        typed.refused(reason::INVALID);
        typed.pong(PINGS + 3);
        assert_eq!(typed.lock().answer, Some(Answer::Full));
    }

    /// A frame refused while the jar's inbox is full goes again, the same,
    /// until the jar takes it, and what is typed meanwhile goes behind it.
    #[test]
    fn a_refused_frame_goes_again_before_what_was_typed_after_it() {
        const NEVER: Duration = Duration::from_secs(3600);
        let (client, mut jar) = pair();
        let (_rx, tx) = client.split_queued(NEVER, NEVER).unwrap();
        let typed = Typed::default();
        typed.lock().sent = NEVER_REFUSED;
        let first = vec![b'a'; CHUNK];
        typed.push(&tx, &first);
        std::thread::scope(|threads| {
            // Ended as this scope is left, a failed assertion included.
            let _ended = EndsWith(&typed);
            threads.spawn(|| typed.send_on(&tx));
            let mut answer = |refusal: Option<u16>| {
                let Some(Msg::Ping { n }) = next(&mut jar) else {
                    panic!("no ping before the frame");
                };
                let Some(Msg::Input { bytes }) = next(&mut jar) else {
                    panic!("no frame after its ping");
                };
                assert_eq!(next(&mut jar), Some(Msg::Ping { n: n + 1 }));
                typed.pong(n);
                if let Some(reason) = refusal {
                    typed.refused(reason);
                }
                typed.pong(n + 1);
                bytes
            };
            assert!(answer(Some(reason::INVALID)) == first);
            typed.push(&tx, b"after");
            assert!(answer(Some(reason::INVALID)) == first, "sent again");
            assert!(answer(None) == first, "sent until it is taken");
            assert_eq!(answer(None), b"after");
        });
        assert_eq!(typed.finish(NEVER), 0);
    }

    /// Once anything is held, a key small enough to go at once waits behind it.
    #[test]
    fn a_key_that_could_go_at_once_waits_behind_what_is_held() {
        const NEVER: Duration = Duration::from_secs(3600);
        let (client, _jar) = pair();
        let (_rx, tx) = client.split_queued(NEVER, NEVER).unwrap();
        let typed = Typed::default();
        typed.lock().sent = NEVER_REFUSED - 2;
        for keys in [&b"abc"[..], b"d"] {
            typed.push(&tx, keys);
        }
        assert_eq!(typed.lock().held, b"abcd");
    }

    /// A frame both held for its answer and never written is counted once, with
    /// what was typed ahead of it and never written, and what waits behind it.
    #[test]
    fn what_a_lost_connection_left_is_counted_once() {
        const NEVER: Duration = Duration::from_secs(3600);
        let (client, _jar) = pair();
        let (_rx, tx) = client.split_queued(NEVER, NEVER).unwrap();
        let typed = Typed::default();
        // More than a socket holds, so its writer waits in the write of it.
        let ahead = vec![b'a'; NEVER_REFUSED];
        typed.push(&tx, &ahead);
        typed.push(&tx, &[b'b'; CHUNK]);
        typed.push(&tx, b"behind");
        std::thread::scope(|threads| {
            let _ended = EndsWith(&typed);
            threads.spawn(|| typed.send_on(&tx));
            crate::patience::until(
                "the held frame to be sent",
                Duration::from_millis(5),
                || typed.lock().going > 0,
            );
        });
        assert_eq!(typed.lock().going, CHUNK, "premise");
        // At this end: macOS leaves a write under way waiting when its peer shuts.
        tx.cut();
        assert_eq!(typed.finish(Duration::ZERO), CHUNK + b"behind".len());
        let closes = {
            let tx = tx.clone();
            std::thread::spawn(move || tx.close_and_wait(NEVER))
        };
        crate::patience::until(
            "the writer to end on a connection that is over",
            Duration::from_millis(5),
            || closes.is_finished(),
        );
        assert_eq!(
            typed.left(tx.typed_unsent()),
            ahead.len() + CHUNK + b"behind".len()
        );
    }

    /// Leaving waits for no program that isn't reading, nor for a jar that
    /// has gone, and counts what wasn't taken.
    #[test]
    fn leaving_a_full_inbox_or_a_gone_jar_waits_for_nothing() {
        const PAST_ANY_TEST: Duration = Duration::from_secs(3600);
        let full = Typed::default();
        full.lock().held.extend(b"abc");
        full.lock().full = true;
        assert_eq!(full.finish(PAST_ANY_TEST), 3);
        let gone = Typed::default();
        gone.lock().held.extend(b"ab");
        gone.end();
        assert_eq!(gone.finish(PAST_ANY_TEST), 2);
        assert_eq!(Typed::default().finish(PAST_ANY_TEST), 0);
    }
}
