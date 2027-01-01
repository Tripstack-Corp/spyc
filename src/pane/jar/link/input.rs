//! A jarred tab's input: `Input` frames the jar takes whole, in order, or
//! not at all (#2073).
//!
//! A jar refuses an `Input` frame while its inbox holds more than
//! `INBOX_CAP` its program hasn't read, and takes the next once the program
//! has read below it. No frame says what the program has read, so a frame
//! sent behind a refused one can be taken, and the program reads input with
//! a hole in it: a paste whose start went missing has its lines run as
//! commands. So each frame goes between two pings of the writer's own, the
//! three queued with no other frame between them, and the next frame waits
//! for the jar's answers: a jar answers a connection's frames in order, so a
//! refusal between the two pongs is the frame's, but for an upgrade's
//! answer, which the jar's upgrade thread sends out of that order
//! (`Link::heard_refusal`). A frame refused while the inbox is full goes
//! again once the jar takes an empty one, and nothing behind it goes first.
//! The jar's answers decide; a clock only spaces the looks for room.
//!
//! A connection can end with a frame unanswered, as when spyc is stopped past
//! its lease. A frame that never went whole, or that the jar refused, was
//! surely never taken: it can go again to the jar once the tab is taken back
//! (#2535). One that went whole and unanswered may have been taken, and no jar
//! says how much input it took: it never goes again, or the program could read
//! a key or a paste twice, and the tab says that it was held back (#2608).
//! So does one that only may have gone whole: macOS ends a write cut off with an
//! error alone, not how far it got ([`spyc_jar::client::Outbox::input_never_went`]).

use std::io::{self, Write};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use spyc_jar::proto::{Msg, reason};

use super::Link;

/// The most input one `Input` frame carries: well under the jar's frame
/// limit, so a confirmed pipe of any size goes as frames in order (#1430). A
/// pipe is a bracketed paste, so the split changes nothing the program reads.
const INPUT_CHUNK: usize = 1 << 20;
const _: () = assert!(INPUT_CHUNK < spyc_jar::proto::MAX_FRAME / 2);

/// The writer's pings, apart from the reader's (counted up from 1) and the
/// restart's (`u64::MAX`): a frame's pair is an even one and the next.
const INPUT_PINGS: u64 = 1 << 62;

/// How often a jarred tab's input looks for room on its connection.
const ROOM_POLL: Duration = Duration::from_millis(10);

/// How often input the jar refused, its inbox full, looks for room there
/// again: each look is an empty frame between a pair of pings.
const INBOX_POLL: Duration = Duration::from_millis(20);

/// The jar's answers to the frames the writer sent between its pings.
#[derive(Default)]
pub(in crate::pane::jar) struct Answers {
    state: Mutex<Answered>,
    changed: Condvar,
}

#[derive(Default)]
struct Answered {
    /// How many pairs of pings have been sent.
    pairs: u64,
    /// Between a pair's pongs.
    open: bool,
    /// The refusal heard between the open pair's pongs, if any: its reason
    /// and the jar's text, as a client shows it.
    refused: Option<(u16, String)>,
    /// The last pair answered: its second ping, and the refusal between.
    last: Option<(u64, Option<(u16, String)>)>,
    /// How many pairs have been answered.
    #[cfg(test)]
    done: u64,
    /// No answer will come: the connection, or the program, has ended.
    ended: bool,
}

impl Answered {
    /// Whether the writer that sent the pair whose second ping is `second`
    /// still waits: until the jar answers it, or no answer can come.
    fn waits_for(&self, second: u64) -> bool {
        !self.ended && self.last.as_ref().is_none_or(|(n, _)| *n != second)
    }
}

impl Answers {
    fn lock(&self) -> std::sync::MutexGuard<'_, Answered> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The jar's pong `n`, when it is one of the writer's: the first of a
    /// pair opens it, the second answers it.
    pub(in crate::pane::jar) fn pong(&self, n: u64) {
        if !(INPUT_PINGS..INPUT_PINGS << 1).contains(&n) {
            return;
        }
        let second = !n.is_multiple_of(2);
        {
            let mut answered = self.lock();
            if second {
                answered.open = false;
                let refused = answered.refused.take();
                answered.last = Some((n, refused));
                #[cfg(test)]
                {
                    answered.done += 1;
                }
            } else {
                answered.open = true;
                answered.refused = None;
            }
        }
        if second {
            self.changed.notify_all();
        }
    }

    /// A refusal the jar sent, `why` as a client shows it: whether it
    /// answers the frame between a pair's pongs, which the writer acts on.
    pub(in crate::pane::jar) fn refusal(&self, reason: u16, why: &str) -> bool {
        let mut answered = self.lock();
        if answered.open && answered.refused.is_none() {
            answered.refused = Some((reason, why.to_owned()));
        }
        answered.open
    }

    /// How many pairs the jar has answered.
    #[cfg(test)]
    pub(in crate::pane::jar) fn pairs_answered(&self) -> u64 {
        self.lock().done
    }

    /// No more answers will come.
    pub(in crate::pane::jar) fn end(&self) {
        self.lock().ended = true;
        self.changed.notify_all();
    }
}

/// How long a frame whose connection has ended waits for a write of it still
/// in hand: the write fails as the connection is found ended, or once this end
/// is shut too, so it is waited for twice ([`JarWriter::never_went`]).
const WRITE_OVER: Duration = Duration::from_millis(250);

/// Why no more of a write goes.
#[derive(Clone, Copy)]
enum Stop {
    /// The connection has ended, the frame never taken.
    Ended,
    /// It has ended, or the program has, and the frame may have been taken.
    Unsaid,
    /// The jar refused a frame otherwise than for a full inbox.
    NotTaken,
}

impl Stop {
    const fn why(self) -> &'static str {
        match self {
            Self::Ended | Self::Unsaid => "its jar's connection ended",
            Self::NotTaken => "its jar no longer takes this tab's input",
        }
    }
}

/// What the jar did with a frame.
enum Took {
    Yes,
    /// Refused, its inbox full: the program hasn't read enough of it yet.
    /// The jar's text, as a client shows it.
    Full(String),
    No(Stop),
}

/// Input, as `Input` frames of at most [`INPUT_CHUNK`] bytes each, each
/// taken by the jar before the next goes.
pub(super) struct JarWriter(pub Arc<Link>);

impl JarWriter {
    /// Wait while the connection holds more unwritten than a tab's input
    /// queue may: the input worker's batch stays in flight meanwhile, so its
    /// bound counts what waits here, as a PTY's blocked write does. Over once
    /// the connection ends.
    fn room(&self) -> io::Result<()> {
        while self.0.out.queued() > crate::pane::pty_host::MAX_INPUT_BYTES {
            if self
                .0
                .exit
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some()
            {
                return Err(io::Error::from(io::ErrorKind::BrokenPipe));
            }
            std::thread::sleep(ROOM_POLL);
        }
        Ok(())
    }

    /// Send `bytes` as one frame between a pair of pings, and wait for the
    /// jar's answers to them: as long as the jar takes to answer, as a
    /// PTY's blocked write waits, and over once no answer can come.
    fn offer(&self, bytes: &[u8]) -> Took {
        if self.room().is_err() {
            return Took::No(Stop::Ended);
        }
        let answers = &self.0.input;
        let first = {
            let mut answered = answers.lock();
            answered.pairs += 1;
            INPUT_PINGS + 2 * (answered.pairs - 1)
        };
        let second = first + 1;
        let frames = [
            Msg::Ping { n: first },
            Msg::Input {
                bytes: bytes.to_vec(),
            },
            Msg::Ping { n: second },
        ];
        if self.0.out.send_all(&frames).is_err() {
            return Took::No(Stop::Ended);
        }
        let (last, refused) = {
            let mut answered = answers
                .changed
                .wait_while(answers.lock(), |a| a.waits_for(second))
                .unwrap_or_else(PoisonError::into_inner);
            (answered.last.take(), answered.refused.take())
        };
        let answer = match last {
            Some((n, answer)) if n == second => answer,
            // The connection ended first.
            _ if refused.is_some() || (self.jar_runs_on() && self.never_went()) => {
                return Took::No(Stop::Ended);
            }
            _ => return Took::No(Stop::Unsaid),
        };
        match answer {
            None => Took::Yes,
            Some((reason::INVALID, shown)) => Took::Full(shown),
            Some(_) => Took::No(Stop::NotTaken),
        }
    }

    /// Whether the frame sent last surely never went whole, its connection
    /// ended. The first look gives a write in hand its time, then shuts this
    /// end too. A write can wait past that where the jar shut its writing half
    /// alone, as one that ends a lease does, or hasn't closed its end yet; shut
    /// here it ends at once, and the second look says how far it got.
    fn never_went(&self) -> bool {
        let never = || self.0.out.input_never_went(WRITE_OVER);
        never() || never()
    }

    /// Wait for room in the jar's inbox: until it takes an empty frame,
    /// which it does once the program has read below its cap.
    fn inbox_room(&self) -> Result<(), Stop> {
        loop {
            std::thread::sleep(INBOX_POLL);
            match self.offer(&[]) {
                Took::Yes => return Ok(()),
                Took::Full(_) => {}
                // What waits for room was refused.
                Took::No(Stop::Unsaid) => return Err(Stop::Ended),
                Took::No(stop) => return Err(stop),
            }
        }
    }

    /// Whether the connection ended with the jar running on, its program with
    /// it: the tab is taken back, and what may have been lost matters.
    fn jar_runs_on(&self) -> bool {
        let exit = self.0.exit.lock().unwrap_or_else(PoisonError::into_inner);
        exit.as_ref()
            .is_some_and(|status| status.signal() == Some(super::Lost::Held.label()))
    }

    /// No more of a write of `len` bytes goes, `taken` of it gone: the tab
    /// says so when some went, or may have, or the jar refused it, and the
    /// input's worker gets the error. A far tab's is counted.
    fn cut(&self, taken: usize, len: usize, stop: Stop) -> io::Error {
        let why = stop.why();
        if self.0.far.is_some() && !matches!(stop, Stop::NotTaken) {
            self.0.undelivered.add(len - taken);
        }
        if matches!(stop, Stop::Unsaid) && self.jar_runs_on() {
            let bytes = if len == 1 { "byte" } else { "bytes" };
            self.0.say(format!(
                "{} of {len} {bytes} of input may not have reached the program: \
                 {why} as they went, and they aren't sent again",
                len - taken
            ));
        } else if taken > 0 {
            self.0.say(format!(
                "input cut: {taken} of {len} bytes went, then {why}"
            ));
        } else if matches!(stop, Stop::NotTaken) {
            self.0.say(format!("input not sent: {why}"));
        }
        if taken == 0 && matches!(stop, Stop::Ended) {
            return crate::pane::pty_host::never_went(why);
        }
        io::Error::new(io::ErrorKind::BrokenPipe, why)
    }
}

impl Write for JarWriter {
    /// Every frame of `buf`, each taken before the next goes, or an error
    /// once one can't be: nothing after it goes, so the program never reads
    /// a write with a hole in it.
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut taken = 0;
        for chunk in buf.chunks(INPUT_CHUNK) {
            let mut said = false;
            loop {
                match self.offer(chunk) {
                    Took::Yes => break,
                    Took::Full(why) => {
                        if !said {
                            said = true;
                            let held = buf.len() - taken;
                            self.0.say(format!("input waits: {why}; {held} bytes held"));
                        }
                        if let Err(stop) = self.inbox_room() {
                            return Err(self.cut(taken, buf.len(), stop));
                        }
                    }
                    Took::No(stop) => return Err(self.cut(taken, buf.len(), stop)),
                }
            }
            taken += chunk.len();
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use spyc_jar::proto::reason;

    use super::{Answers, INPUT_PINGS};

    /// A pair's two pings.
    const FIRST: u64 = INPUT_PINGS;
    const SECOND: u64 = INPUT_PINGS + 1;

    /// A writer waits for the jar's answer to its pair, and no longer once
    /// its connection or its program has ended: no answer can come then.
    #[test]
    fn a_wait_for_the_jars_answer_ends_when_no_answer_can_come() {
        let answers = Answers::default();
        answers.pong(FIRST);
        assert!(
            answers.lock().waits_for(SECOND),
            "premise: the pair is open, its answer to come"
        );
        answers.end();
        assert!(
            !answers.lock().waits_for(SECOND),
            "the writer still waits on a connection that has ended"
        );
    }

    /// A refusal heard between a pair's pongs is the pair's answer; one heard
    /// outside every pair is no frame's, and goes back to the link to say.
    #[test]
    fn a_refusal_answers_a_frame_only_between_its_pongs() {
        let answers = Answers::default();
        assert!(
            !answers.refusal(reason::ROLE_NOT_PERMITTED, "outside"),
            "a refusal heard outside every pair was taken as a frame's"
        );
        answers.pong(FIRST);
        assert!(
            answers.refusal(reason::INVALID, "full"),
            "premise: the pair is open"
        );
        answers.pong(SECOND);
        let answered = answers.lock();
        assert!(!answered.waits_for(SECOND), "the pair is answered");
        assert_eq!(
            answered.last,
            Some((SECOND, Some((reason::INVALID, "full".to_owned())))),
            "the pair's answer is the refusal between its pongs, the one outside left out"
        );
    }
}
