//! What a tab's start is doing, step by step, for its tab to show while it
//! waits (#2874): the start's own steps, kept in its stand-in
//! ([`super::Watch::steps`]), and those of the connection to its host, kept by
//! that connection for every tab that waits for it (`remote::ssh::Master`).
//!
//! The worker says each step as it begins it and ends it as its answer comes,
//! so nothing here is an estimate: the bytes of a copy are read from the place
//! `ssh` has read its file to.

use std::fs::File;
use std::io::Seek as _;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How a step went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Runs,
    /// Its answer came after so long.
    Done(Duration),
    /// It ended with no answer, or a refusal, after so long.
    Failed(Duration),
}

/// One step as it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub what: String,
    /// What its answer said.
    pub found: Option<String>,
    pub began: Instant,
    /// The longest it lasts before spyc, or what it waits for, gives up.
    pub at_most: Option<Duration>,
    pub state: State,
    /// How often it was made.
    pub tries: u32,
    /// The bytes sent, of how many.
    pub sent: Option<(u64, u64)>,
}

impl Step {
    pub fn runs(&self) -> bool {
        self.state == State::Runs
    }

    /// When it ended; `None` while it runs.
    pub fn ended(&self) -> Option<Instant> {
        match self.state {
            State::Runs => None,
            State::Done(took) | State::Failed(took) => Some(self.began + took),
        }
    }
}

/// A copy under way: the file `ssh` reads, whose offset it shares, its size,
/// and how far it was at the last look.
#[derive(Debug)]
struct Sending {
    file: File,
    size: u64,
    seen: u64,
}

impl Sending {
    fn has_read(&mut self) -> (u64, bool) {
        let at = self.file.stream_position().unwrap_or(self.seen);
        let moved = at != self.seen;
        self.seen = at;
        (at.min(self.size), moved)
    }
}

#[derive(Debug, Default)]
struct List {
    steps: Vec<(u64, Step, Option<Sending>)>,
    next: u64,
    /// When the other side last answered.
    answered: Option<Instant>,
    /// The step that lasts until it is let go ([`Steps::holds`]).
    held: Option<u64>,
    /// When the next step begins, where the start pauses before it.
    next_try: Option<Instant>,
    /// What the start is for, or what it said last.
    said: String,
}

/// How the steps stand at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    /// The oldest first.
    pub steps: Vec<Step>,
    /// When the other side last answered or, in a copy, took more of it.
    pub answered: Option<Instant>,
    /// When the next step begins, while the start pauses before it.
    pub next_try: Option<Instant>,
}

/// The most steps kept: the oldest go first.
const MOST: usize = 16;

/// The steps of one start, or of one connection.
#[derive(Debug)]
pub struct Steps {
    /// When the start, or the connection, began.
    pub began: Instant,
    list: Mutex<List>,
}

impl Default for Steps {
    fn default() -> Self {
        Self {
            began: Instant::now(),
            list: Mutex::default(),
        }
    }
}

impl Steps {
    fn lock(&self) -> MutexGuard<'_, List> {
        self.list.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Nothing is asked until `at`.
    pub fn tries_again(&self, at: Instant) {
        self.lock().next_try = Some(at);
    }

    /// The start says `line`, in place of what it said before.
    pub fn say(&self, line: &str) {
        self.lock().said = line.to_string();
    }

    /// What it said last.
    pub fn said(&self) -> String {
        self.lock().said.clone()
    }

    /// `what` begins, given up after `at_most`. It has failed unless what this
    /// returns is told of its answer. While something holds the start
    /// ([`Self::holds`]) it isn't listed, and only its answer counts.
    pub fn begin(&self, what: impl Into<String>, at_most: Option<Duration>) -> Doing<'_> {
        self.begins(what.into(), at_most, None)
    }

    /// `what` begins: the copy of `file`, which holds `size` bytes and is read
    /// through another handle on the same open file.
    pub fn begin_copy(&self, what: impl Into<String>, file: File, size: u64) -> Doing<'_> {
        let sending = Sending {
            file,
            size,
            seen: 0,
        };
        self.begins(what.into(), None, Some(sending))
    }

    fn begins(
        &self,
        what: String,
        at_most: Option<Duration>,
        sending: Option<Sending>,
    ) -> Doing<'_> {
        let mut list = self.lock();
        let id = (list.held.is_none()).then(|| list.adds(what, at_most, sending));
        drop(list);
        Doing { steps: self, id }
    }

    /// The start waits for `what`, at most `at_most`, until [`Self::is_free`]:
    /// one step, however often it asks meanwhile.
    pub fn holds(&self, what: &str, at_most: Option<Duration>) {
        let mut list = self.lock();
        let same = list.held.is_some_and(|held| {
            (list.steps.iter()).any(|(id, step, _)| *id == held && step.what == what)
        });
        if !same {
            list.holds_no_more();
            list.held = Some(list.adds(what.to_string(), at_most, None));
        }
    }

    /// The other side has answered, whatever it said.
    pub fn answered(&self) {
        self.lock().answered = Some(Instant::now());
    }

    /// What the start waited for has let go, if anything held it.
    pub fn is_free(&self) {
        self.lock().holds_no_more();
    }

    /// Nothing is heard any more of what holds the start, if anything does: it may
    /// have let go or not.
    pub fn is_unheard(&self) {
        let mut list = self.lock();
        if let Some(id) = list.held.take() {
            list.end(id, State::Failed);
        }
    }

    /// How the start stands now.
    pub fn so_far(&self) -> Look {
        let mut list = self.lock();
        let mut moved = false;
        for (_, step, sending) in &mut list.steps {
            if let Some(sending) = sending.as_mut().filter(|_| step.runs()) {
                let (at, on) = sending.has_read();
                step.sent = Some((at, sending.size));
                moved |= on;
            }
        }
        if moved {
            list.answered = Some(Instant::now());
        }
        let steps = list.steps.iter().map(|(_, step, _)| step.clone()).collect();
        let look = Look {
            steps,
            answered: list.answered,
            next_try: list.next_try,
        };
        drop(list);
        look
    }
}

impl List {
    /// A step made before is the same step, made again.
    fn adds(&mut self, what: String, at_most: Option<Duration>, sends: Option<Sending>) -> u64 {
        let before = (self.steps.iter()).position(|(_, step, _)| step.what == what);
        let tries = before.map_or(0, |at| self.steps.remove(at).1.tries);
        if self.steps.len() >= MOST {
            self.steps.remove(0);
        }
        self.next += 1;
        self.next_try = None;
        let step = Step {
            what,
            found: None,
            began: Instant::now(),
            at_most,
            state: State::Runs,
            tries: tries + 1,
            sent: sends.as_ref().map(|s| (0, s.size)),
        };
        self.steps.push((self.next, step, sends));
        self.next
    }

    fn holds_no_more(&mut self) {
        if let Some(id) = self.held.take() {
            self.end(id, State::Done);
        }
    }

    fn end(&mut self, id: u64, how: impl FnOnce(Duration) -> State) -> Option<&mut Step> {
        let (_, step, sending) = self.steps.iter_mut().find(|(at, ..)| *at == id)?;
        if step.runs() {
            step.state = how(step.began.elapsed());
        }
        // The file isn't held open past its copy.
        if let Some(mut sending) = sending.take() {
            step.sent = Some((sending.has_read().0, sending.size));
        }
        Some(step)
    }
}

/// A step under way.
#[must_use]
pub struct Doing<'a> {
    steps: &'a Steps,
    id: Option<u64>,
}

impl Doing<'_> {
    /// Its answer came.
    pub fn done(self) {
        self.ends(None);
    }

    /// It is done; nothing on the other side was asked.
    pub fn done_here(mut self) {
        if let Some(id) = self.id.take() {
            self.steps.lock().end(id, State::Done);
        }
    }

    /// Its answer came, and says `what`.
    pub fn found(self, what: impl Into<String>) {
        self.ends(Some(what.into()));
    }

    /// Whatever its answer says, the other side gave one.
    pub fn answered(&self) {
        self.steps.answered();
    }

    fn ends(mut self, found: Option<String>) {
        self.answered();
        if let Some(id) = self.id.take() {
            let mut list = self.steps.lock();
            if let Some(step) = list.end(id, State::Done) {
                step.found = found;
            }
        }
    }
}

impl Drop for Doing<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            self.steps.lock().end(id, State::Failed);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;

    use super::*;

    fn listed(steps: &Steps) -> Vec<(String, bool, u32)> {
        (steps.so_far().steps.into_iter())
            .map(|s| (s.what.clone(), s.runs(), s.tries))
            .collect()
    }

    #[test]
    fn a_step_dropped_with_no_answer_has_failed_and_one_made_again_is_the_same() {
        let steps = Steps::default();
        drop(steps.begin("ask", None));
        let Look {
            steps: seen,
            answered,
            ..
        } = steps.so_far();
        assert!(matches!(seen[0].state, State::Failed(_)), "{seen:?}");
        assert_eq!(answered, None, "nothing answered");
        steps.begin("ask", None).found("yes");
        let Look {
            steps: seen,
            answered,
            ..
        } = steps.so_far();
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert_eq!(seen[0].tries, 2);
        assert_eq!(seen[0].found.as_deref(), Some("yes"));
        assert!(matches!(seen[0].state, State::Done(_)), "{seen:?}");
        assert!(answered.is_some());
    }

    /// While a jar is held, the tries at it are one step.
    #[test]
    fn what_is_asked_while_something_holds_the_start_is_not_listed() {
        let steps = Steps::default();
        steps.holds("held by another", None);
        steps.begin("ask", None).done();
        steps.holds("held by another", None);
        assert_eq!(listed(&steps), [("held by another".into(), true, 1)]);
        steps.is_free();
        steps.begin("take", None).done();
        let held = ("held by another".into(), false, 1);
        assert_eq!(listed(&steps), [held, ("take".into(), false, 1)]);
    }

    /// The bytes are the reader's own: what it has read, and no more.
    #[test]
    fn a_copy_says_how_far_its_reader_has_read() {
        let mut file = tempfile::tempfile().unwrap();
        std::io::Write::write_all(&mut file, &[7; 100]).unwrap();
        file.rewind().unwrap();
        let steps = Steps::default();
        let copy = steps.begin_copy("send", file.try_clone().unwrap(), 100);
        assert_eq!(steps.so_far().steps[0].sent, Some((0, 100)));
        assert_eq!(steps.so_far().answered, None, "nothing was taken yet");
        file.read_exact(&mut [0; 30]).unwrap();
        let Look {
            steps: seen,
            answered,
            ..
        } = steps.so_far();
        assert_eq!(seen[0].sent, Some((30, 100)));
        assert!(answered.is_some(), "it took some");
        file.read_exact(&mut [0; 70]).unwrap();
        copy.done();
        assert_eq!(steps.so_far().steps[0].sent, Some((100, 100)));
    }

    #[test]
    fn the_steps_kept_are_bounded() {
        let steps = Steps::default();
        for n in 0..MOST + 3 {
            steps.begin(format!("step {n}"), None).done();
        }
        let listed = listed(&steps);
        assert_eq!(listed.len(), MOST);
        assert_eq!(listed[MOST - 1].0, format!("step {}", MOST + 2));
    }
}
