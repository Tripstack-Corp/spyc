//! `:copy-answer`: the last answer the agent in the tab in view gave, on the
//! clipboard as the agent wrote it.
//!
//! It is read from the session file that the agent has named as this tab's,
//! never from the screen, nor from a session that only began as the tab did.
//! The read runs on a worker ([`Effect::CopyAnswer`]). What it lands is copied
//! the way every other copy is, unless the user has copied something else since.

use super::{Landing, SaidIn, Wake, spawn_worker};
use crate::agent::TranscriptSpec;
use crate::app::image_ops::TranscriptImageQuery;
use crate::app::state::ProjectId;
use crate::app::{App, Effect};
use crate::state::last_answer::{LastAnswer, NoAnswer, Since};
use crate::state::sessions::AgentKind;

/// Whose answer is read, and how its file is found.
#[derive(Debug)]
pub struct AnswerAsk {
    agent: &'static str,
    spec: TranscriptSpec,
    query: Box<TranscriptImageQuery>,
    /// The tab's program and, in a shell's tab, the job it runs.
    pids: Vec<u32>,
}

/// An answer to copy with what to say of it, or why there is none.
type Read = Result<(String, String), String>;

/// The reads under way.
#[derive(Default)]
pub struct AnswerReads {
    asked: u64,
    /// The read whose answer is still to be copied, and the project it was
    /// asked in: the newest, until the user copies something else.
    wanted: Option<(u64, ProjectId)>,
    landed: Landing<(u64, Read)>,
}

#[cfg(test)]
impl AnswerReads {
    /// As if an answer were being read for `project`.
    pub const fn await_one(&mut self, project: ProjectId) {
        self.wanted = Some((self.asked, project));
    }

    pub const fn awaits_one(&self) -> bool {
        self.wanted.is_some()
    }
}

pub(in crate::app) fn cmd_copy_answer(app: &mut App, _args: &str) -> Vec<Effect> {
    match app.answer_ask() {
        Ok(ask) => vec![Effect::CopyAnswer(ask)],
        Err(why) => {
            app.state.flash_error(why);
            Vec::new()
        }
    }
}

impl App {
    /// What to read for the tab in view, or why it has no answer to read.
    fn answer_ask(&self) -> Result<AnswerAsk, String> {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let tabs = tabs.ok_or("no tab is open (^a c opens one)")?;
        let (pane, info) = (tabs.active(), tabs.active_info());
        // Its folder and its session's id are the other host's.
        if let Some(far) = &info.far {
            let host = spyc_jar::clean::seen(&far.host);
            return Err(format!(
                "can't copy an answer from {host}: spyc reads agents' files only here"
            ));
        }
        let profile = info.agent();
        if profile.kind() == AgentKind::Other {
            return Err("no agent runs in this tab".to_owned());
        }
        let agent = profile.name();
        let spec = profile
            .transcript()
            .ok_or_else(|| format!("{agent}: spyc can't read this agent's answers"))?;
        let query = Box::new(self.transcript_query(info));
        let pids = [pane.process_id(), pane.foreground_pgrp()];
        let pids = pids.into_iter().flatten().collect();
        Ok(AnswerAsk {
            agent,
            spec,
            query,
            pids,
        })
    }

    /// `Effect::CopyAnswer`'s executor half: the read, on a detached worker.
    pub(in crate::app) fn spawn_answer_read(&mut self, ask: AnswerAsk) {
        self.give_up_waiting_copies();
        let agent = ask.agent;
        self.state
            .flash_progress(format!("reading {agent}'s last answer\u{2026}"));
        let reads = &mut self.runtime.copies.answers;
        reads.asked += 1;
        reads.wanted = Some((reads.asked, self.state.active));
        let number = reads.asked;
        let sender = reads
            .landed
            .sender(self.runtime.pane_wake_tx.clone(), Wake::ClipboardCopy);
        let cooking = self.start_cooking();
        spawn_worker(
            sender,
            move || {
                let _cooking = cooking;
                (number, read(ask))
            },
            move |why| {
                let said = format!("reading {agent}'s last answer stopped: {why}");
                (number, Err(said))
            },
        );
    }

    /// Copy no answer that is being read, nor say that it is.
    pub(in crate::app) fn give_up_answer(&mut self) {
        if let Some((_, project)) = self.runtime.copies.answers.wanted.take() {
            self.state.clear_progress_flash_of(project);
        }
    }

    /// Copy the answer that landed, or say why there is none. Whether the frame
    /// is dirty.
    pub(super) fn copy_landed_answer(&mut self) -> bool {
        let mut dirty = false;
        for (number, read) in self.runtime.copies.answers.landed.drain() {
            let wanted = self.runtime.copies.answers.wanted;
            if wanted.is_none_or(|(newest, _)| newest != number) {
                continue;
            }
            self.give_up_answer();
            match read {
                Ok((text, ok)) => self.copy_and_say(text, ok, SaidIn::Status),
                Err(why) => self.state.flash_error(why),
            }
            dirty = true;
        }
        dirty
    }
}

/// Find the session file and read its last answer.
fn read(ask: AnswerAsk) -> Read {
    let AnswerAsk {
        agent,
        spec,
        mut query,
        pids,
    } = ask;
    let claude_home = query.claude_home.resolve();
    // Its hooks tell of a `/clear` or `/resume` with the next prompt only.
    if let (Some(session), Some(home)) = (spec.running_session, &claude_home) {
        let since = query.spawn_epoch_secs;
        let now = pids.iter().find_map(|pid| session(home, *pid, since));
        query.session_id = now.or(query.session_id);
    }
    let query = query.borrowed(claude_home.as_deref());
    let found = (spec.known)(query)
        .ok_or(NoAnswer::NoFile)
        .and_then(|path| (spec.last_answer)(&path));
    let why = match found {
        Ok(answer) => {
            let said = copied(agent, &answer);
            return Ok((answer.text, said));
        }
        Err(why) => why,
    };
    Err(match why {
        // What `^a v` would show is a guess: it can be another tab's.
        NoAnswer::NoFile if query.session_id.is_none() && (spec.resolve)(query).is_some() => {
            format!("{agent} hasn't told spyc which conversation this tab has: see :hooks")
        }
        NoAnswer::NoFile => spec.none_found(agent),
        NoAnswer::Changed => format!("{agent}'s session file changed as spyc read it: try again"),
        NoAnswer::NoneYet(Since::Nothing) => format!("{agent} has given no answer yet"),
        NoAnswer::NoneYet(Since::Works) => {
            format!("{agent} has given no answer yet: it is still working")
        }
        NoAnswer::NoneYet(Since::CutShort) => {
            format!("{agent} has no complete answer: its last was cut short")
        }
        NoAnswer::CutInFile => {
            format!("{agent}'s last answer is cut short in its session file: nothing copied")
        }
    })
}

/// What is said once `answer` is on the clipboard.
fn copied(agent: &str, answer: &LastAnswer) -> String {
    let lines = match answer.text.lines().count() {
        1 => "1 line".to_owned(),
        n => format!("{n} lines"),
    };
    match answer.since {
        Since::Nothing => format!("copied {agent}'s last answer ({lines})"),
        Since::Works => {
            format!("copied {agent}'s last complete answer ({lines}): it is still working")
        }
        Since::CutShort => {
            format!("copied {agent}'s last complete answer ({lines}): a later one was cut short")
        }
    }
}
