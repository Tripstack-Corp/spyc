//! `Tab` on the alias of `:remote add <host> <alias>`: the names in the user's
//! ssh configuration (`remote::ssh_names`). A worker reads them as the command
//! line `a` opens comes up, or at the first `Tab` of one typed by hand, and
//! they are forgotten once the line has gone. None of them, for whatever
//! reason, is no error.

use super::{App, Effect, Mode, PromptKind, Wake, Work, spawn_worker};
use crate::app::landing::Landing;
use crate::app::tab_completion::split_word;

/// What a command line that adds a host has to offer.
#[derive(Default)]
pub(super) struct Names {
    landing: Landing<Vec<String>>,
    /// A worker is reading: never two, however often the line is opened.
    reading: bool,
    had: Option<Vec<String>>,
    /// The line as `Tab` was pressed on it before the names were in.
    waits: Option<String>,
}

/// The word at the end of a `remote add ` line, as far as it is typed.
#[derive(Debug, PartialEq, Eq)]
struct Typed<'a> {
    /// The line before it.
    before: &'a str,
    word: &'a str,
    /// It is the host's alias. Any other is the user's to choose, and no file.
    alias: bool,
}

fn host_word(line: &str) -> Option<Typed<'_>> {
    let (before, word) = split_word(line, true);
    let words: Vec<&str> = before.split_whitespace().collect();
    matches!(words[..], ["remote", "add", ..]).then_some(Typed {
        before,
        word,
        alias: words.len() == 3,
    })
}

impl App {
    /// The command line that adds a host is open: have its names read, unless
    /// they are or are about to be.
    pub(super) fn asks_ssh_names(&mut self) -> Vec<Effect> {
        let names = &mut self.runtime.pickers.hosts.names;
        if names.reading || names.had.is_some() {
            return Vec::new();
        }
        let Some(home) = crate::config::home_dir() else {
            return Vec::new();
        };
        names.reading = true;
        vec![Effect::Remote(Work::SshNames(home))]
    }

    /// `Effect::Remote`'s executor half for the names.
    pub(in crate::app) fn spawn_ssh_names(&self, home: std::path::PathBuf) {
        let landing = &self.runtime.pickers.hosts.names.landing;
        let sender = landing.sender(self.runtime.pane_wake_tx.clone(), Wake::Remote);
        spawn_worker(
            sender,
            move || crate::remote::ssh_names::read(&home),
            |_| Vec::new(),
        );
    }

    /// Pre-recv drain: the names are in, for a line that is still open. A `Tab`
    /// that waited for them does what it does now. Whether the frame changed.
    pub(super) fn apply_ssh_names(&mut self) -> bool {
        let names = &mut self.runtime.pickers.hosts.names;
        let Some(had) = names.landing.drain().pop() else {
            return false;
        };
        names.reading = false;
        names.had = Some(had);
        let waits = names.waits.take();
        let line = self.host_line();
        if line.is_none() {
            self.forget_ssh_names();
        }
        let still = waits.is_some() && waits == line;
        if still {
            self.tab_complete_path();
        }
        still
    }

    /// The command line in view.
    fn host_line(&self) -> Option<String> {
        match &self.state.mode {
            Mode::Prompting(p) if matches!(p.kind, PromptKind::Command) => Some(p.buffer.clone()),
            _ => None,
        }
    }

    /// The command line has gone, and what was read for it goes too.
    pub(super) fn forget_ssh_names(&mut self) {
        let names = &mut self.runtime.pickers.hosts.names;
        names.had = None;
        names.waits = None;
    }

    /// `Tab` on `line`, where it adds a host: the names to offer with the text
    /// before the last word and what is typed of it, none unless that word is
    /// the alias. `None` on any other line. With the names not in yet it offers
    /// none, and does once they are.
    pub(in crate::app) fn ssh_names_for<'a>(
        &mut self,
        line: &'a str,
    ) -> Option<(&'a str, &'a str, Vec<String>)> {
        let typed = host_word(line)?;
        if !typed.alias {
            return Some((typed.before, typed.word, Vec::new()));
        }
        let names = &mut self.runtime.pickers.hosts.names;
        let Some(had) = &names.had else {
            names.waits = Some(line.to_string());
            return Some((typed.before, typed.word, Vec::new()));
        };
        let matching = had.iter().filter(|name| name.starts_with(typed.word));
        Some((typed.before, typed.word, matching.cloned().collect()))
    }

    /// `Tab` in a prompt that completes paths, with what that needs done.
    pub(in crate::app) fn tab_completes(&mut self) -> Vec<Effect> {
        self.tab_complete_path();
        let waits = self.runtime.pickers.hosts.names.waits.is_some();
        if waits {
            self.asks_ssh_names()
        } else {
            Vec::new()
        }
    }

    /// Whether the names are still being read.
    #[cfg(test)]
    pub(in crate::app) const fn names_awaited(&self) -> bool {
        self.runtime.pickers.hosts.names.reading
    }
}

#[cfg(test)]
mod tests {
    use super::host_word;

    /// The alias is completed, and no other word of the line is, not by a
    /// file's name either.
    #[test]
    fn only_the_alias_of_a_host_being_added_is_completed() {
        for (line, word, alias) in [
            ("remote add b ", "", true),
            ("remote add b g", "g", true),
            ("remote add ", "", false),
            ("remote add b", "b", false),
            ("remote add b g h", "h", false),
        ] {
            let typed = host_word(line).expect(line);
            assert_eq!((typed.word, typed.alias), (word, alias), "{line}");
            assert_eq!(format!("{}{word}", typed.before), line);
        }
        for other in ["remote add", "remote remove b g", "add b g"] {
            assert_eq!(host_word(other), None, "{other}");
        }
    }
}
