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

    /// The shell is found behind the words in front, in quotes, and where a
    /// program runs it for the user elsewhere.
    #[test]
    fn a_shell_is_found_behind_the_words_in_front() {
        let runs = "exec zsh|exec -a name zsh|exec $SHELL|env zsh|env -u A B=1 zsh|nice zsh|\
                    nice -n 5 zsh|arch -arm64 zsh|arch -arch arm64 zsh|time caffeinate -i zsh|\
                    sudo -s|sudo -i|sudo -u me -i|sudo su -|sudo zsh|doas zsh|doas -s|\
                    cd /tmp && zsh|cd '/a && b'; exec zsh|FOO='a b' zsh|'/bin/zsh'|\
                    \"/opt/my shells/zsh\" -l|bash -s one|bash -eo pipefail|bash --rcfile=x|\
                    zsh -o vi|zsh --emulate sh|fish -C 'set x 1'|fish --init-command 'set x 1'|\
                    bash -ic 'x; exec bash'|rbash|nu|pwsh -NoLogo|xonsh|tmux|\
                    docker exec -it box bash|podman run -it --rm box sh|\
                    docker compose exec web sh|kubectl exec -it pod -- bash|\
                    ssh -p 22 -t host|/usr/bin/ssh host|ssh host zsh|autossh -M 0 host|\
                    mosh host|et host|su - me|su me -c zsh|exec claude|env A=1 codex";
        let doesnt = "ssh host 'cat > file'|ssh host vim x|ssh -N host|ssh -L 1:h:2 -N host|\
                      su me -c vim|sudo vim x|sudo -u me cat|zsh run.zsh|bash -x run.sh|\
                      bash < run.sh|env|env FOO=1|env vim|exec cat|cd /tmp && vim x|\
                      echo zsh|vim zsh|claude -p hello|claude --print hi|codex exec hi|\
                      codex -m o3 exec hi|docker exec box ls|docker exec -it box vim x|\
                      pwsh -Command ls|nu -c ls|mosh host -- vim";
        let mut wrong = Vec::new();
        for (wanted, commands) in [(true, runs), (false, doesnt)] {
            let commands = commands.split('|').map(str::trim);
            wrong.extend(commands.filter(|c| runs_its_input(c) != wanted));
        }
        // What a pipe feeds reads that, not the pane.
        let piped = ["cat notes | sh", "FOO=1 cat notes | zsh"];
        wrong.extend(piped.into_iter().filter(|c| runs_its_input(c)));
        assert_eq!(wrong, Vec::<&str>::new(), "each read the other way");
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
