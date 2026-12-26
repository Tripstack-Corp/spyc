//! A paste that would run by itself, held for the program or the user to say
//! how it goes (#2635); and what a tab drops while it starts, said.
//!
//! A shell that has asked for pastes to be marked takes one as text to edit.
//! One that hasn't runs each line as it comes, and a shell still reading its
//! startup file hasn't asked *yet*: the terminal keeps the lines for it, so
//! the marks can't be added once it asks. No answer from a program says that
//! it never will ask, and no wait proves it, so spyc does as Ghostty and
//! `kitty` do with a paste that isn't safe: the user is asked. The paste goes marked
//! if the program asks for marks first; a clock says only when to ask the
//! user, never that the program won't.
//!
//! Only a program that runs what it reads is waited for ([`runs_its_input`]):
//! `cat` never asks and gets its paste at once. Once the program has asked,
//! its pastes go by its mode, on or off, as in any terminal: what a shell runs
//! turns the marks off and reads its own input.

use std::path::Path;
use std::time::Instant;

use super::Pane;
use super::pty_host::ProgramEnd;
use super::send::Held;

/// What a tab still starting says of what is typed at it.
const DROPPED: &str =
    "the tab is still starting: what was typed or pasted didn't reach its program";
/// The same, once it has started: the start's own line covered the first.
const DROPPED_BEFORE: &str =
    "the tab has started: what was typed or pasted before that didn't reach its program";
const ENDED: &str = "not pasted: the program ended before it asked for pastes to be marked";

/// What a pane knows of the pastes it may hold.
#[derive(Default)]
pub(super) struct Pastes {
    /// The program runs what it reads.
    guarded: bool,
    /// The user has said to send its pastes as they are.
    allowed: bool,
    /// When the last input was held.
    held_at: Option<Instant>,
    /// What the user is to be told ([`Pane::take_input_notes`]).
    notes: Vec<String>,
}

/// The paste a pane asks the user about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PasteQuestion {
    /// When the last of what is held came: nobody types at the pane since.
    pub since: Instant,
    /// The lines held.
    pub lines: usize,
}

/// Whether what `command` starts runs the lines it reads: a shell with no
/// command of its own, one on another machine or as another user, or an
/// agent, which takes each line as a prompt.
pub(super) fn runs_its_input(command: &str) -> bool {
    if crate::shell::command_is_shell(command) {
        return !given_a_command(command);
    }
    let program = crate::shell::program_word(command)
        .and_then(|word| Path::new(word).file_name())
        .and_then(|name| name.to_str());
    program.is_some_and(|name| matches!(name, "mosh" | "su") || crate::remote::ssh::is_ssh(name))
        || crate::agent::detect(command).kind() != crate::state::sessions::AgentKind::Other
}

/// Whether a shell's `command` hands it what to run (`sh -c '…'`, `bash -lc`,
/// `sh run.sh`), so that it runs none of the pane's input itself.
fn given_a_command(command: &str) -> bool {
    let program = crate::shell::program_word(command);
    let mut words = (command.split_whitespace()).skip_while(|word| Some(*word) != program);
    words.next();
    while let Some(word) = words.next() {
        match word {
            // The option's own value, no script.
            "--rcfile" | "--init-file" | "-o" | "+o" | "-O" | "+O" => drop(words.next()),
            _ if word.starts_with("--") || word.starts_with('+') => {}
            _ if word.starts_with('-') && !word.contains('c') => {}
            _ => return true,
        }
    }
    false
}

/// The lines in `text`, however they end.
fn lines_of(text: &str) -> usize {
    let text = text.replace("\r\n", "\n");
    (text.trim_end_matches(['\n', '\r']).split(['\n', '\r'])).count()
}

impl Pane {
    /// Note what `command`, just started here or taken back, does with a paste.
    pub(super) fn guard_pastes(&mut self, command: &str) {
        self.pastes.guarded = runs_its_input(command);
    }

    /// Whether the paste `text` would run by itself, as things are: its
    /// program has never asked for marks, and the user hasn't said to send it.
    pub(super) fn would_run(&self, text: &str) -> bool {
        self.pastes.guarded
            && !self.pastes.allowed
            && text.contains(['\n', '\r'])
            && !self.modes.asked_for_marks()
    }

    /// Whether `held` is a paste that waits for marks.
    pub(super) fn waits_for_marks(&self, held: &Held) -> bool {
        matches!(held, Held::Paste(text) if self.would_run(text))
    }

    /// Hold `held` behind what is held already.
    pub(super) fn hold(&mut self, held: Held) {
        self.held_input.0.push(held);
        self.pastes.held_at = Some(Instant::now());
    }

    /// Whether what is sent now goes nowhere: a stand-in's program is still to
    /// start, and keys held for it would answer a prompt they weren't typed
    /// for.
    pub(super) const fn drops_input(&self) -> bool {
        self.starting && !self.holds_input
    }

    /// Say that input was dropped, once here and once by the pane that takes
    /// this one's place.
    pub(super) fn note_dropped(&mut self) {
        let noted = |held: &Held| matches!(held, Held::Dropped);
        if !self.held_input.0.iter().any(noted) {
            self.held_input.0.push(Held::Dropped);
            self.pastes.notes.push(DROPPED.into());
        }
    }

    /// The pane that took a stand-in's place says what that dropped.
    pub(super) fn say_dropped_before(&mut self) {
        self.pastes.notes.push(DROPPED_BEFORE.into());
    }

    /// The paste to ask the user about, if one waits for marks alone.
    pub fn paste_question(&self) -> Option<PasteQuestion> {
        if self.starting || self.host.closed || !self.host.replay_ended() {
            return None;
        }
        let waiting = (self.held_input.0.iter()).filter(|h| self.waits_for_marks(h));
        let lines = waiting.map(|held| match held {
            Held::Paste(text) => lines_of(text),
            _ => 0,
        });
        Some(PasteQuestion {
            since: self.pastes.held_at?,
            lines: Some(lines.sum()).filter(|n| *n > 0)?,
        })
    }

    /// Whether this pane holds a paste its program hasn't been sent.
    pub fn holds_a_paste(&self) -> bool {
        (self.held_input.0.iter()).any(|held| matches!(held, Held::Paste(_)))
    }

    /// The user's yes: send this program's pastes as they are, from now on.
    pub fn allow_pastes(&mut self) {
        self.pastes.allowed = true;
        self.settle_kitty_answer();
    }

    /// The user's no: forget the paste, and what was typed after it.
    pub fn drop_held_pastes(&mut self) {
        let from = (self.held_input.0.iter()).position(|h| self.waits_for_marks(h));
        if let Some(from) = from {
            self.held_input.0.truncate(from);
        }
    }

    /// A paste whose program has ended goes nowhere: say so.
    pub(super) fn drop_pastes_of_the_ended(&mut self) {
        let ended = (self.exit_status())
            .is_some_and(|status| !matches!(ProgramEnd::of(status), ProgramEnd::Lost(_)));
        if ended && (self.held_input.0.iter()).any(|h| self.waits_for_marks(h)) {
            self.drop_held_pastes();
            self.pastes.notes.push(ENDED.into());
        }
    }

    /// What became of input that never reached the program, since last asked:
    /// each a sentence for the user.
    pub fn take_input_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pastes.notes)
    }
}

#[cfg(test)]
mod tests {
    use super::{lines_of, runs_its_input};

    #[test]
    fn a_shell_runs_what_it_reads_unless_it_is_given_a_command() {
        for command in [
            "",
            "zsh",
            "/bin/sh",
            "bash -l",
            "FOO=1 zsh -i",
            "bash --rcfile notes -o noclobber",
            "ssh host",
            "claude",
        ] {
            assert!(runs_its_input(command), "{command:?}");
        }
        for command in [
            "cat",
            "sh -c 'exec cat'",
            "FOO=1 bash -lc cat",
            "sh run.sh",
            "vim notes.txt",
        ] {
            assert!(!runs_its_input(command), "{command:?}");
        }
    }

    #[test]
    fn lines_are_counted_however_they_end() {
        for (text, lines) in [
            ("ls\n", 1),
            ("one\ntwo", 2),
            ("one\r\ntwo\r\n", 2),
            ("one\rtwo\r", 2),
        ] {
            assert_eq!(lines_of(text), lines, "{text:?}");
        }
    }
}
