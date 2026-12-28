//! The questions a tab is red for, each kept by the agent that asked it and
//! tied to its own call in that agent's file by the hash its hook sent
//! ([`CallHash`]).
//!
//! A question is off once its call has started, ended or been refused. Calls
//! that do the same have the same hash, so for each of an agent's still waiting
//! one of its questions stays open, whichever of them it is about. A question
//! whose call isn't in the file, or whose hook sent no hash, is ended by the
//! next hook or key alone.
//!
//! What the main agent does next ends its own questions, never a subagent's
//! that may still wait ([`Questions::main_went_on`]). A hook that names no
//! subagent is the main agent's, though an older Claude Code's may be from one.
//!
//! A file is read some time after it is written, so what is known of a call
//! as the question is asked counts: one that had started by then is another
//! ([`Question::others`]), and a question that Enter settled still takes its
//! own call's lines when they come.

use std::collections::BTreeMap;

use jiff::Timestamp;

use super::{Followed, TurnFacts};
use crate::agent::call_hash::CallHash;
use crate::pane::ReportedStatus;

/// What a hook says of the question it asks.
#[derive(Clone, Debug, Default)]
pub struct Asking {
    /// The subagent that asks; `None` for the main agent.
    pub agent: Option<String>,
    /// The call it is about, when the hook said.
    pub call: Option<CallHash>,
    /// The report the tab shows for it.
    pub report: Option<ReportedStatus>,
}

/// By the agent that asked.
#[derive(Clone, Debug, Default)]
pub struct Questions {
    main: Asked,
    subagents: BTreeMap<String, Asked>,
    count: u64,
}

/// One agent's, oldest first.
#[derive(Clone, Debug, Default)]
struct Asked {
    list: Vec<Question>,
    read: Read,
    /// The subagent was seen running since it asked.
    ran: bool,
}

#[derive(Clone, Debug)]
struct Question {
    /// Its place among all agents' questions.
    n: u64,
    call: Option<CallHash>,
    /// The ids of calls that do the same and aren't the one asked about.
    others: Vec<String>,
    /// A key took the red off, and the file hasn't said so yet.
    settled: bool,
    /// Something was typed since it was asked, which may have answered it.
    typed_at: bool,
    report: Option<ReportedStatus>,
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

    fn all(&mut self) -> impl Iterator<Item = &mut Asked> {
        std::iter::once(&mut self.main).chain(self.subagents.values_mut())
    }

    fn open(&self) -> impl Iterator<Item = &Question> {
        std::iter::once(&self.main)
            .chain(self.subagents.values())
            .flat_map(|asked| &asked.list)
            .filter(|question| !question.settled)
    }

    /// Every open one is over.
    pub fn settle(&mut self) {
        for asked in self.all() {
            for question in &mut asked.list {
                question.settled = true;
            }
        }
    }

    /// Something was typed that settles nothing by itself, a number, say: it
    /// may have answered the first question that nothing was typed at yet.
    pub fn typed(&mut self) {
        let open = self.all().flat_map(|asked| &mut asked.list);
        let first = open
            .filter(|q| !q.settled && !q.typed_at)
            .min_by_key(|q| q.n);
        if let Some(question) = first {
            question.typed_at = true;
        }
    }

    /// Enter, Esc or `^c` ended the question in front, the first asked, and
    /// with one that names no call the others of its agent that don't, which
    /// may be the same. First go those that something typed may have answered,
    /// where no file says so. A main agent's question that is dismissed
    /// (`interrupts`) ends its turn, and so every other of its own: whether
    /// that is so.
    pub fn settle_front(&mut self, interrupts: bool) -> bool {
        for asked in self.all().filter(|asked| asked.read == Read::Not) {
            for question in asked.list.iter_mut().filter(|q| q.typed_at) {
                question.settled = true;
            }
        }
        let Some((n, no_call)) = (self.open())
            .min_by_key(|q| q.n)
            .map(|q| (q.n, q.call.is_none()))
        else {
            return false;
        };
        let dismissed = interrupts && self.main.list.iter().any(|q| q.n == n);
        let own = |asked: &&mut Asked| asked.list.iter().any(|q| q.n == n);
        for question in self.all().filter(own).flat_map(|asked| &mut asked.list) {
            question.settled |=
                question.n == n || dismissed || (no_call && question.call.is_none());
        }
        dismissed
    }

    /// Whether a subagent's is open.
    pub fn a_subagent_waits(&self) -> bool {
        let mut asked = self.subagents.values().flat_map(|asked| &asked.list);
        asked.any(|question| !question.settled)
    }

    /// Whether none is open.
    pub fn none_open(&self) -> bool {
        self.open().next().is_none()
    }

    /// The report of the open question in front.
    pub fn front(&self) -> Option<&ReportedStatus> {
        self.open().min_by_key(|q| q.n)?.report.as_ref()
    }

    /// Whether `agent` has one open about `call`.
    pub fn has(&self, agent: Option<&str>, call: Option<&CallHash>) -> bool {
        let asked = agent.map_or(Some(&self.main), |agent| self.subagents.get(agent));
        let same = |q: &Question| call.is_some() && !q.settled && q.call.as_ref() == call;
        asked.is_some_and(|asked| asked.list.iter().any(same))
    }

    /// One more, while `read` is what has been read of the session.
    pub fn ask(&mut self, asking: Asking, read: Option<Followed<'_>>) {
        let agent = asking.agent;
        let facts = read.and_then(|read| read.calls_of(agent.as_deref()));
        self.count += 1;
        let question = Question {
            n: self.count,
            call: asking.call,
            others: Vec::new(),
            settled: false,
            typed_at: false,
            report: asking.report,
        };
        match agent {
            None => self.main.ask(question, facts),
            Some(agent) => {
                let asked = self.subagents.entry(agent).or_default();
                asked.ask(question, facts);
            }
        }
    }

    /// Take off the questions that `read` says are over, and return when the
    /// last of them was. A subagent's go with it, too, once it is seen to
    /// finish: one that had finished as it asked was sent more since.
    pub fn answer(&mut self, read: Followed<'_>) -> Option<Timestamp> {
        let mut last = self.main.answer(read.main);
        for subagent in read.subagents {
            let Some(asked) = self.subagents.get_mut(&subagent.id) else {
                continue;
            };
            let mut over = asked.answer(&subagent.calls);
            match subagent.ended {
                None => asked.ran = true,
                Some(end) if asked.ran => {
                    if asked.list.iter().any(|question| !question.settled) {
                        over = Some(end);
                    }
                    asked.list.clear();
                }
                Some(_) => {}
            }
            last = last.max(over);
        }
        self.subagents.retain(|_, asked| !asked.list.is_empty());
        last
    }

    /// The main agent's turn began, went on or ended, so none of its own waits.
    /// Nor does one of a subagent that isn't in `running`, those its `Stop`
    /// lists. The others wait on, but for those a number may have answered and
    /// no file will say so: none does while the session isn't `followed`.
    pub fn main_went_on(&mut self, running: Option<&[String]>, followed: bool) {
        self.main = Asked::default();
        self.subagents.retain(|agent, asked| {
            if running.is_some_and(|ids| !ids.contains(agent)) {
                return false;
            }
            let followed = followed && asked.read != Read::Not;
            let waits = |q: &Question| !q.typed_at || (followed && q.call.is_some());
            asked.list.retain(waits);
            !asked.list.is_empty()
        });
    }
}

impl Asked {
    fn ask(&mut self, question: Question, facts: Option<&TurnFacts>) {
        self.list.push(question);
        match facts {
            Some(facts) if self.goes_on(facts) => {
                if let Some(question) = self.list.last_mut() {
                    question.set_others(facts);
                }
            }
            Some(facts) => self.start_over(facts),
            None => {
                self.read = Read::Not;
                self.list.retain(|question| !question.settled);
            }
        }
    }

    fn answer(&mut self, facts: &TurnFacts) -> Option<Timestamp> {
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
            if self.list.iter().filter(|q| same(q)).count() <= waiting {
                continue;
            }
            let own = |q: &Question| same(q) && !q.others.contains(&call.id);
            // The oldest, so one that is settled comes before any open one.
            let Some(n) = self.list.iter().position(own) else {
                continue;
            };
            if !self.list.remove(n).settled {
                last = Some(call.at);
            }
            for question in self.list.iter_mut().filter(|q| same(q)) {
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
        self.list.retain(|question| !question.settled);
        for question in &mut self.list {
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
