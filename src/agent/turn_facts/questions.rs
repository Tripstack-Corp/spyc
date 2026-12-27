//! The questions a tab is red for, each tied to its own call in the session
//! file by the hash its hook sent ([`CallHash`]).
//!
//! A question is off once its call has started, ended or been refused. Calls
//! that do the same have the same hash, so for each of those still waiting one
//! question stays open, whichever of them it is about. A question whose call
//! isn't in the file, a subagent's say, or whose hook sent no hash, is ended by
//! the next hook or key alone.
//!
//! The file is read some time after it is written, so what is known of a call
//! as the question is asked counts: one that had started by then is another
//! ([`Question::others`]), and a question that Enter settled still takes its
//! own call's lines when they come.

use jiff::Timestamp;

use super::TurnFacts;
use crate::agent::call_hash::CallHash;

/// Oldest first.
#[derive(Clone, Debug, Default)]
pub struct Questions {
    asked: Vec<Question>,
    read: Read,
}

#[derive(Clone, Debug)]
struct Question {
    /// The call it is about, when its hook said.
    call: Option<CallHash>,
    /// The ids of calls that do the same and aren't the one asked about.
    others: Vec<String>,
    /// A key took the red off, and the file hasn't said so yet.
    settled: bool,
}

/// How far the file had been read when the questions were last held against it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Read {
    /// It wasn't followed.
    #[default]
    Not,
    /// As far as this call, or before any.
    To(Option<String>),
}

impl Questions {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// A key ended every open one.
    pub fn settle(&mut self) {
        for question in &mut self.asked {
            question.settled = true;
        }
    }

    /// Whether none is open.
    pub fn none_open(&self) -> bool {
        self.asked.iter().all(|question| question.settled)
    }

    /// Whether one about `call` is open.
    pub fn has(&self, call: Option<&CallHash>) -> bool {
        let same = |q: &Question| call.is_some() && !q.settled && q.call.as_ref() == call;
        self.asked.iter().any(same)
    }

    /// One more, about `call`, asked while `facts` is what has been read.
    pub fn ask(&mut self, call: Option<CallHash>, facts: Option<&TurnFacts>) {
        self.asked.push(Question {
            call,
            others: Vec::new(),
            settled: false,
        });
        match facts {
            Some(facts) if self.goes_on(facts) => {
                if let Some(question) = self.asked.last_mut() {
                    question.set_others(facts);
                }
            }
            Some(facts) => self.start_over(facts),
            None => {
                self.read = Read::Not;
                self.asked.retain(|question| !question.settled);
            }
        }
    }

    /// Take off the questions whose calls `facts` says have been answered, and
    /// return when the last of them was.
    pub fn answer(&mut self, facts: &TurnFacts) -> Option<Timestamp> {
        if !self.goes_on(facts) {
            self.start_over(facts);
            return None;
        }
        self.read = Read::To(facts.last_call());
        let mut last = None;
        for call in facts.calls.iter().filter(|call| call.is_answered()) {
            let Some(hash) = &call.hash else {
                continue;
            };
            let waiting = facts.same_as(hash).filter(|c| !c.is_answered()).count();
            let same = |question: &Question| question.call.as_ref() == Some(hash);
            if self.asked.iter().filter(|q| same(q)).count() <= waiting {
                continue;
            }
            let own = |q: &Question| same(q) && !q.others.contains(&call.id);
            // The oldest, so one that is settled comes before any open one.
            let Some(n) = self.asked.iter().position(own) else {
                continue;
            };
            if !self.asked.remove(n).settled {
                last = Some(call.at);
            }
            for question in self.asked.iter_mut().filter(|q| same(q)) {
                question.others.push(call.id.clone());
            }
        }
        last
    }

    /// Whether `facts` goes on from the last read: it doesn't when the file
    /// wasn't followed, was replaced, or had more calls since than are kept.
    fn goes_on(&self, facts: &TurnFacts) -> bool {
        match &self.read {
            Read::Not => false,
            Read::To(None) => true,
            Read::To(Some(id)) => facts.calls.iter().any(|call| call.id == *id),
        }
    }

    /// What had started by now may be older than any of the questions.
    fn start_over(&mut self, facts: &TurnFacts) {
        self.asked.retain(|question| !question.settled);
        for question in &mut self.asked {
            question.set_others(facts);
        }
        self.read = Read::To(facts.last_call());
    }
}

impl Question {
    fn set_others(&mut self, facts: &TurnFacts) {
        let same = self.call.iter().flat_map(|hash| facts.same_as(hash));
        let answered = same.filter(|call| call.is_answered());
        self.others = answered.map(|call| call.id.clone()).collect();
    }
}
