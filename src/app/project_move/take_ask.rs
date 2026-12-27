//! The question before `:attach project` or `:attach tab` takes a session a
//! terminal has (`PromptKind::TakeSession`), since it closes there. The worker
//! that would ask that session's spyc for it looks first (`super::release`): one
//! no terminal has is taken at once, and any other, or one that can't be told,
//! comes back as a [`Question`], its spyc not asked. The question comes up
//! whenever the look ends, under what is typed to an agent too, so only a key
//! read after it was drawn answers it (#2580), and it waits for an open prompt.
//! A `y` is for what was seen: the worker looks again, and a session that has
//! changed since stays where it is.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent};

use super::super::{App, Effect, Mode, Prompt, PromptKind};
use super::Taking;
use crate::pane::jar::attach::who_has::{self, Process, Terminal};
use crate::state::sessions::Manifest;

/// A session another spyc runs, as it was looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Seen {
    spyc: Process,
    terminal: Terminal,
    /// The projects and tabs it last saved.
    holds: Option<(usize, usize)>,
}

impl Seen {
    /// The session of the spyc `pid`, whose jar is at `socket` and which last
    /// saved `saved`. One not `asked_about` yet is given a moment to finish
    /// detaching (`who_has::settled`).
    pub(super) fn at(socket: &Path, pid: u32, saved: Option<&Manifest>, asked_about: bool) -> Self {
        Self {
            spyc: Process::of(pid),
            holds: saved.map(|m| {
                let tabs = m.projects.iter().map(|p| p.tabs.len()).sum();
                (m.projects.len(), tabs)
            }),
            terminal: if asked_about {
                who_has::terminal(socket)
            } else {
                who_has::settled(socket)
            },
        }
    }

    /// Whether it is taken with nothing asked.
    pub(super) fn is_free(&self) -> bool {
        self.terminal == Terminal::Gone
    }

    /// How `now` differs from this, for which the user said yes; `None` when
    /// that yes still holds, as it does once no terminal has the session and it
    /// has as many projects.
    pub(super) fn changed(&self, now: &Self) -> Option<&'static str> {
        const HOLDS: &str = "the projects or tabs it holds changed";
        let projects = |seen: &Self| seen.holds.map(|(projects, _)| projects);
        if now.spyc != self.spyc {
            Some("it ended or started again")
        } else if now.is_free() {
            (projects(now) != projects(self)).then_some(HOLDS)
        } else if now.terminal != self.terminal {
            Some("the terminal that has it changed")
        } else if now.holds != self.holds {
            Some(HOLDS)
        } else {
            None
        }
    }

    /// The question, of the session `name`.
    fn asked(&self, name: &str, taking: Taking) -> String {
        let name = spyc_jar::clean::shown_name(name);
        let has = match self.terminal {
            Terminal::Untold => format!("Whether another terminal has {name} open can't be told."),
            _ => format!("{name} is open in another terminal."),
        };
        let holds = self.holds.map_or_else(
            || "What it holds can't be told.".into(),
            |(projects, tabs)| {
                let (projects, tabs) = (counted(projects, "project"), counted(tabs, "tab"));
                format!("It holds {projects} and {tabs}.")
            },
        );
        let brings = match taking {
            Taking::Projects => "Bring its projects here?",
            Taking::Tabs => "Bring its tabs into the project in view?",
        };
        format!("{has} {holds} {brings} The session closes there, and its tabs' programs run on.")
    }
}

/// Why a session the user said yes to isn't taken: `what` happened to it.
pub(super) fn stays(what: &str) -> String {
    format!("{what} since you were asked, so it stays where it is; the same command asks again")
}

/// Why nothing is taken of a session no jar answers for since the user was
/// asked.
pub(super) const GONE: &str = "it can't be reached since you were asked, as when it ended or \
                               another spyc took it; `:attach` lists what runs";

fn counted(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// What a worker found that asks first: the session's jar, and what was seen.
pub(super) struct Question {
    pub(super) socket: PathBuf,
    pub(super) seen: Seen,
}

/// A session the user is asked about, until the answer.
pub(super) struct Asked {
    pub(super) name: String,
    pub(super) taking: Taking,
    pub(super) question: Question,
}

impl App {
    /// Ask about the first session that wants it, when nothing else is being
    /// asked. Whether it asked.
    pub(in crate::app) fn offer_take_session(&mut self) -> bool {
        if !matches!(self.state.mode, Mode::Normal) || self.session_out_of_hand() {
            return false;
        }
        let Some(asked) = self.runtime.attach_releases.questions.front() else {
            return false;
        };
        let words = asked.question.seen.asked(&asked.name, asked.taking);
        let question = Prompt::simple(PromptKind::TakeSession, words);
        self.state.mode = Mode::Prompting(question.answered_once_drawn());
        true
    }

    /// The answer: only `y` takes the session; any other key leaves it there.
    pub(in crate::app) fn handle_take_session_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        self.state.mode = Mode::Normal;
        let Some(asked) = self.runtime.attach_releases.questions.pop_front() else {
            return Vec::new();
        };
        let Asked {
            name,
            taking,
            question,
        } = asked;
        let yes = matches!(key.code, KeyCode::Char('y' | 'Y'));
        // A project may have opened here while the question waited.
        if yes && !(matches!(taking, Taking::Projects) && self.refused_as_open_here(&name)) {
            self.send_release(&name, question.socket, taking, Some(question.seen));
            return Vec::new();
        }
        self.runtime.attach_releases.answered(&name);
        if !yes {
            let word = taking.word();
            self.state
                .note_event(&format!("{name}'s {word}s stay where they are"));
            self.state
                .flash_info(format!("attach {word}: {name} stays where it is"));
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(terminal: Terminal, holds: Option<(usize, usize)>) -> Seen {
        Seen {
            spyc: Process::of(std::process::id()),
            terminal,
            holds,
        }
    }

    #[test]
    fn the_question_names_what_comes_and_that_the_session_closes_there() {
        let open = seen(Terminal::Unnamed, Some((2, 1)));
        assert_eq!(
            open.asked("SAGE", Taking::Projects),
            "SAGE is open in another terminal. It holds 2 projects and 1 tab. Bring its projects \
             here? The session closes there, and its tabs' programs run on."
        );
        let untold = seen(Terminal::Untold, None);
        assert_eq!(
            untold.asked("SA\u{1b}[2JGE", Taking::Tabs),
            format!(
                "Whether another terminal has {} open can't be told. What it holds can't be told. \
                 Bring its tabs into the project in view? The session closes there, and its tabs' \
                 programs run on.",
                spyc_jar::clean::shown_name("SA\u{1b}[2JGE")
            )
        );
        assert!(!untold.is_free(), "taken with nothing asked");
    }

    /// A yes holds for the session seen, and for it once its terminal let go.
    #[test]
    fn a_yes_holds_only_for_what_was_seen() {
        let holds = Some((1, 2));
        let asked = seen(Terminal::Unnamed, holds);
        assert_eq!(asked.changed(&asked.clone()), None);
        assert_eq!(asked.changed(&seen(Terminal::Gone, Some((1, 3)))), None);
        assert!(asked.changed(&seen(Terminal::Gone, Some((2, 2)))).is_some());
        let here = Terminal::Client(Process::of(std::process::id()));
        for now in [
            seen(here, holds),
            seen(Terminal::Untold, holds),
            seen(Terminal::Unnamed, Some((1, 3))),
            Seen {
                spyc: Process::of(1),
                ..seen(Terminal::Gone, holds)
            },
        ] {
            assert!(asked.changed(&now).is_some(), "{now:?}");
        }
    }
}
