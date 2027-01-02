//! Tab completion in the prompts: filesystem paths, `:` command names, and
//! `J`'s visited directories, plus the cycle a repeated Tab steps through.
//!
//! The path decision is pure: [`split_word`] picks the word Tab completes,
//! [`locate`] says where that word is looked up, [`implied_names`] adds the
//! completions no directory lists, and [`complete`] says what Tab
//! does with the names found there. `App::tab_complete_path` reads the
//! directory and writes the result into the prompt.
//!
//! A line that runs in a shell ([`runs_in_a_shell`]) is read as the shell
//! reads it: [`split_shell_word`] finds its last word past quotes and
//! escapes, and a completed name goes in through [`shell_escape`], so it
//! stays one word whatever it holds (#2096).

use std::path::{Path, PathBuf};

use super::{App, Mode, PromptKind, TabState};
use crate::remote::far_path;

mod far;

/// Whether a prompt's line runs in a shell: `;`, `!`, and a `:` line that
/// starts with `!` or `;` (`:!`, `:!!`, `:;`).
pub(super) fn runs_in_a_shell(kind: &PromptKind, line: &str) -> bool {
    match kind {
        PromptKind::ShellCmd | PromptKind::ShellCmdCaptured => true,
        PromptKind::Command => line.trim_start().starts_with(['!', ';']),
        _ => false,
    }
}

/// A shell line's last word: the text before it, the word as typed, and the
/// word as the shell reads it, with backslashes, quotes and spyc's own `%%`
/// resolved. The word starts after the last space outside quotes and
/// escapes; a quote left open runs to the end of the line.
pub(super) fn split_shell_word(line: &str) -> (&str, &str, String) {
    #[derive(Clone, Copy)]
    enum In {
        Bare,
        Single,
        Double,
    }
    let mut start = 0;
    let mut text = String::new();
    let mut state = In::Bare;
    let mut chars = line.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match (state, c) {
            (In::Bare, ' ' | '\t') => {
                start = i + 1;
                text.clear();
            }
            (In::Bare, '\\') => text.extend(chars.next().map(|(_, next)| next)),
            (In::Double, '\\') => match chars.peek() {
                Some(&(_, next @ ('$' | '`' | '"' | '\\'))) => {
                    chars.next();
                    text.push(next);
                }
                _ => text.push('\\'),
            },
            (In::Bare, '\'') => state = In::Single,
            (In::Bare, '"') => state = In::Double,
            (In::Single, '\'') | (In::Double, '"') => state = In::Bare,
            (_, '%') if chars.peek().is_some_and(|&(_, next)| next == '%') => {
                chars.next();
                text.push('%');
            }
            (_, c) => text.push(c),
        }
    }
    (&line[..start], &line[start..], text)
}

/// `name` as a shell line names it: a backslash before each character a shell
/// treats specially, a newline in single quotes, and `%` doubled for spyc's
/// own `%` expansion. Backslashes rather than one pair of quotes, as a shell's
/// own completion writes it: each character is written alone, so a name's
/// prefix escapes to a prefix of the name's escape, and the text Tab fills in
/// can be typed on or completed again.
pub(super) fn shell_escape(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '%' => out.push_str("%%"),
            '\n' => out.push_str("'\n'"),
            c if !c.is_ascii() || c.is_ascii_alphanumeric() || "_-./,+@:".contains(c) => {
                out.push(c);
            }
            c => {
                out.push('\\');
                out.push(c);
            }
        }
    }
    out
}

/// A bare leading `~` (or `~/`) of a shell word, as the shell would expand it:
/// the rest of the directory after it. `None` for any other word.
fn bare_tilde<'a>(raw: &str, dir: &'a str) -> Option<&'a str> {
    let rest = dir.strip_prefix('~')?;
    (raw.starts_with('~') && (rest.is_empty() || rest.starts_with('/'))).then_some(rest)
}

/// Where a shell word's directory `dir` is read: expanded as any prompt's is
/// when the shell reads the word as typed (`raw == text`), else literally, but
/// for a bare leading `~`.
fn shell_lookup(raw: &str, text: &str, dir: &str) -> PathBuf {
    if raw == text {
        return crate::paths::expand(dir);
    }
    match bare_tilde(raw, dir) {
        Some(rest) => crate::paths::expand("~").join(rest.trim_start_matches('/')),
        None => PathBuf::from(dir),
    }
}

/// The directory part of a shell word, written back ahead of the completed
/// name: as typed when the shell reads it unchanged, else escaped afresh, so
/// the name never lands inside a quote left open.
fn shell_dir_part(raw: &str, text: &str) -> String {
    if raw == text {
        return typed_dir(raw).to_string();
    }
    let dir = typed_dir(text);
    match bare_tilde(raw, dir) {
        Some(rest) => format!("~{}", shell_escape(rest)),
        None => shell_escape(dir),
    }
}

/// What Tab does with the names a word could complete to.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Completion {
    /// One name matches.
    Only(String),
    /// Several match and share more than was typed: fill in that much.
    Advance {
        common: String,
        matches: Vec<String>,
    },
    /// Several match and share nothing more: offer them.
    Choose(Vec<String>),
}

/// Where in the prompt's `line` a [`Completion`] goes.
struct Offer<'a> {
    line: &'a str,
    /// What Tab leaves alone, and the folder written ahead of the name.
    before: &'a str,
    base: &'a str,
    /// A name as the line has it.
    written: &'a dyn Fn(&str) -> String,
    /// The names are the list's own: it shows those that start so while there
    /// is a choice.
    narrows: Option<&'a str>,
}

/// The text Tab leaves alone and the word it completes: a command line's last
/// word, or a path prompt's whole text.
pub(super) fn split_word(buffer: &str, last_word_only: bool) -> (&str, &str) {
    if !last_word_only {
        return ("", buffer);
    }
    buffer.split_at(buffer.rfind(' ').map_or(0, |i| i + 1))
}

/// Where a word is looked up: the directory to read and the part of the name
/// already typed. The name is the text after the word's last `/`, as typed, so
/// `.` and `..` are names to complete rather than steps to resolve. The text
/// before it is expanded (`~`, `$VARS`) and, when relative, read from the
/// column's directory: completion never depends on the process's cwd.
pub(super) fn locate(
    word: &str,
    column_dir: &Path,
    expand: impl Fn(&str) -> PathBuf,
) -> (PathBuf, String) {
    let dir_part = typed_dir(word);
    let typed = word[dir_part.len()..].to_string();
    let dir = if dir_part.is_empty() {
        column_dir.to_path_buf()
    } else {
        column_dir.join(expand(dir_part))
    };
    (dir, typed)
}

/// The agent's name at the end of a `:skill update replace` line, as far as it
/// is typed, and the line before it.
fn agent_to_replace(line: &str) -> Option<(&str, &str)> {
    let (before, typed) = split_word(line, true);
    let words: Vec<&str> = before.split_whitespace().collect();
    matches!(words[..], ["skill", "update" | "install", "replace"]).then_some((before, typed))
}

/// Completions no directory lists: `../` for a typed `..`, and `~/` for a word
/// that is just `~`.
pub(super) fn implied_names(word: &str, typed: &str) -> Vec<String> {
    if typed == ".." {
        vec!["../".to_string()]
    } else if word == "~" {
        vec!["~/".to_string()]
    } else {
        Vec::new()
    }
}

/// The directory part of a word as the user typed it, up to and including its
/// last `/`. The completed name goes after it, so `~/` stays `~/`.
pub(super) fn typed_dir(word: &str) -> &str {
    &word[..word.rfind('/').map_or(0, |i| i + 1)]
}

/// What Tab does with `names`, each starting with the `typed` part of a name.
/// `None` when nothing matches.
pub(super) fn complete(typed: &str, mut names: Vec<String>) -> Option<Completion> {
    names.sort();
    match names.len() {
        0 => None,
        1 => names.pop().map(Completion::Only),
        _ => {
            let common = common_prefix(&names);
            Some(if common.len() > typed.len() {
                Completion::Advance {
                    common,
                    matches: names,
                }
            } else {
                Completion::Choose(names)
            })
        }
    }
}

/// The entries of `dir` whose names start with `typed`, each directory's with a
/// trailing `/`. `None` when `dir` can't be read.
fn names_starting_with(dir: &Path, typed: &str) -> Option<Vec<String>> {
    let entries = std::fs::read_dir(dir).ok()?;
    Some(
        entries
            .filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.starts_with(typed).then(|| {
                    let is_dir = e.file_type().is_ok_and(|ft| ft.is_dir());
                    format!("{name}{}", if is_dir { "/" } else { "" })
                })
            })
            .collect(),
    )
}

impl App {
    /// Tab-complete a filesystem path in the prompt buffer. For shell
    /// prompts, completes just the last whitespace-delimited word.
    pub fn tab_complete_path(&mut self) {
        let Mode::Prompting(ref prompt) = self.state.mode else {
            return;
        };
        // For the folder the prompt was opened in, as its answer is.
        let on = prompt.asked_on.clone();
        self.answering(on, Self::tab_complete_asked);
    }

    fn tab_complete_asked(&mut self) {
        let Mode::Prompting(ref prompt) = self.state.mode else {
            return;
        };
        let last_word_only = matches!(
            prompt.kind,
            PromptKind::ShellCmd | PromptKind::ShellCmdCaptured | PromptKind::Command
        );
        let is_jump = matches!(prompt.kind, PromptKind::Jump);
        let is_command = matches!(prompt.kind, PromptKind::Command);
        let shell = runs_in_a_shell(&prompt.kind, &prompt.buffer);
        let buffer = prompt.buffer.clone();
        let path = far::path_with_a_colon(&prompt.kind, &buffer);
        let there = far::typed_there(&prompt.kind, &buffer);

        if self.cycle_tab_completion(&buffer) {
            return;
        }

        if is_command && self.completes_a_command_word(&buffer) {
            return;
        }

        if self.tab_completes_there(there, &buffer) {
            return;
        }
        let far = far_path::is_far(self.state.asked_dir());
        let here = path.and_then(|(_, path)| far::after_a_colon(path, &buffer, far));
        // Nothing after the colon is the home here, and in a list that is here
        // its names don't follow a colon.
        if !far && let Some((before, "")) = here {
            self.set_prompt_text(format!("{before}~/"));
            return;
        }
        let (before, raw, word) = if let Some((before, path)) = here {
            (before, path, path.to_string())
        } else if shell {
            split_shell_word(&buffer)
        } else {
            let (before, word) = split_word(&buffer, last_word_only);
            (before, word, word.to_string())
        };
        let column_dir = if far && here.is_some() {
            self.state.asked_local_dir()
        } else {
            self.state.asked_dir()
        };
        let column_dir = column_dir.to_path_buf();
        let (dir, typed) = locate(&word, &column_dir, |d| {
            if shell {
                shell_lookup(raw, &word, d)
            } else {
                crate::paths::expand(d)
            }
        });
        let Some(mut names) = names_starting_with(&dir, &typed) else {
            return;
        };
        let implied = implied_names(&word, &typed);
        names.extend(implied.iter().cloned());
        let base = if shell {
            shell_dir_part(raw, &word)
        } else {
            typed_dir(&word).to_string()
        };
        // `~/` and `../` go in as they are: a bare `~` must stay bare.
        let written = |name: &str| {
            if shell && !implied.iter().any(|i| i == name) {
                shell_escape(name)
            } else {
                name.to_string()
            }
        };
        match complete(&typed, names) {
            // No filesystem matches — try frecency for Jump prompts.
            None if is_jump => self.frecency_complete(&word, before),
            None => {}
            Some(found) => self.offer(
                found,
                &Offer {
                    line: &buffer,
                    before,
                    base: &base,
                    written: &written,
                    narrows: (dir == column_dir && !far).then_some(typed.as_str()),
                },
            ),
        }
    }

    /// Fill in what was `found`, or offer the choice there is.
    fn offer(&mut self, found: Completion, at: &Offer) {
        let Offer { before, base, .. } = at;
        let cycle = |matches: &[String]| TabState {
            original_buf: String::new(),
            buf_prefix: before.to_string(),
            word_base: base.to_string(),
            matches: matches.iter().map(|name| (at.written)(name)).collect(),
            cycle_index: 0,
        };
        match found {
            Completion::Only(name) => {
                self.set_prompt_text(format!("{before}{base}{}", (at.written)(&name)));
                self.view.tab_state = None;
            }
            // Advanced to the common prefix, but further Tabs can still cycle.
            Completion::Advance { common, matches } => {
                self.state.flash_info(format!("{} matches", matches.len()));
                let text = format!("{before}{base}{}", (at.written)(&common));
                self.set_prompt_text(text.clone());
                self.view.tab_state = Some(TabState {
                    original_buf: text,
                    ..cycle(&matches)
                });
            }
            Completion::Choose(matches) => {
                if let Some(typed) = at.narrows {
                    self.state.cur_mut().temp_filter = Some(format!("{typed}*"));
                    self.state.rebuild_rows_keeping_cursor();
                }
                self.state.flash_info(cycle_hint(&matches));
                self.view.tab_state = Some(TabState {
                    original_buf: at.line.to_string(),
                    ..cycle(&matches)
                });
            }
        }
    }

    /// `Tab` on a word of a `:` line that no path completes: a command's name, an
    /// ssh alias or an agent. Whether it is one.
    fn completes_a_command_word(&mut self, buffer: &str) -> bool {
        // `:` prompt with no whitespace yet — complete the spyc command
        // name from the command registry (`COMMAND_TABLE`) rather than
        // falling through to filesystem completion (which would try to match
        // a file starting with "pa" in cwd, almost never useful here).
        if !buffer.contains(char::is_whitespace) {
            self.tab_complete_spyc_command(buffer);
            return true;
        }
        // The words after a host's name are for a program there.
        let to_a_host = buffer.trim_start().strip_prefix("tab ");
        let to_a_host = to_a_host.and_then(|args| args.trim_start().strip_prefix('@'));
        if let Some((host, _)) = to_a_host.and_then(|args| args.split_once(' ')) {
            let host = spyc_jar::clean::seen(host);
            self.state
                .flash_info(format!("Tab doesn't know the names on {host}"));
            return true;
        }
        if let Some((before, typed, names)) = self.ssh_names_for(buffer) {
            self.offer_words(before, typed, names, "");
            return true;
        }
        if let Some((before, typed)) = agent_to_replace(buffer) {
            let agents = crate::skill::Host::ALL.map(crate::skill::Host::label);
            let named = agents.iter().filter(|name| name.starts_with(typed));
            self.offer_words(before, typed, named.map(ToString::to_string).collect(), "");
            return true;
        }
        false
    }

    /// A repeated Tab while choices are on offer fills in the next one. `false`
    /// when there is no cycle to continue.
    fn cycle_tab_completion(&mut self, buffer: &str) -> bool {
        let Some(ts) = self.view.tab_state.as_mut() else {
            return false;
        };
        if !(ts.original_buf == buffer || ts.cycle_index > 0) || ts.matches.len() <= 1 {
            return false;
        }
        let idx = ts.cycle_index % ts.matches.len();
        let completed = format!("{}{}{}", ts.buf_prefix, ts.word_base, ts.matches[idx]);
        ts.cycle_index = idx + 1;
        let flash = format!("{} ({}/{})", ts.matches[idx], idx + 1, ts.matches.len());
        self.state.flash_info(flash);
        self.set_prompt_text(completed);
        true
    }

    /// Replace the prompt's text, keeping a vi prompt's editor in step, its
    /// cursor at the end.
    pub(super) fn set_prompt_text(&mut self, text: String) {
        let Mode::Prompting(ref mut prompt) = self.state.mode else {
            return;
        };
        if let Some(editor) = prompt.editor.as_mut() {
            editor.set_content(&text);
        }
        prompt.buffer = text;
    }

    /// Tab-complete a `:` command base name from the command registry
    /// ([`crate::app::command_table::COMMAND_TABLE`]). Single match: fill the name
    /// plus a trailing space (so the user can keep typing args, or hit Enter
    /// for the no-arg form — `dispatch_command` trims). Common-prefix advance:
    /// fill the shared prefix and flash a count. Otherwise show all matches
    /// and stage cycle state for repeated Tab.
    fn tab_complete_spyc_command(&mut self, prefix: &str) {
        // Built-in (COMMAND_TABLE) names plus any `init.lua`-registered
        // `spyc.command` names — appended at the call site, not in the static
        // table (which stays guard-tested + untouched).
        let mut matches: Vec<String> = crate::app::command_table::completion_command_names()
            .filter(|c| c.starts_with(prefix))
            .map(str::to_string)
            .collect();
        for name in self.runtime.lua_registry.commands.keys() {
            if name.starts_with(prefix) {
                matches.push(name.clone());
            }
        }
        self.offer_words("", prefix, matches, " ");
    }

    /// Complete `typed`, the prompt's last word, to one of `matches`, with the
    /// text `before` it. A single match goes in with `after` behind it; several
    /// fill in what they share, if that is more than was typed, and further
    /// Tabs rotate through them.
    fn offer_words(&mut self, before: &str, typed: &str, mut matches: Vec<String>, after: &str) {
        matches.sort_unstable();
        matches.dedup();
        let common = match &matches[..] {
            [] => return,
            [only] => {
                self.set_prompt_text(format!("{before}{only}{after}"));
                self.view.tab_state = None;
                return;
            }
            several => common_prefix(several),
        };
        self.state.flash_info(cycle_hint(&matches));
        // With nothing more in common the prompt stays as it is. The next Tab
        // finds it as `original_buf` has it, and rotates.
        let mut original_buf = format!("{before}{typed}");
        if common.len() > typed.len() {
            original_buf = format!("{before}{common}");
            self.set_prompt_text(original_buf.clone());
        }
        self.view.tab_state = Some(TabState {
            original_buf,
            buf_prefix: before.to_string(),
            word_base: String::new(),
            matches,
            cycle_index: 0,
        });
    }

    /// Frecency fallback for the J prompt: when filesystem completion finds
    /// no matches, search the frecency database for directories matching
    /// the typed fragment.
    fn frecency_complete(&mut self, word: &str, buf_prefix: &str) {
        let hits = self.state.frecency.search(word);
        if hits.is_empty() {
            return;
        }

        // Convert to display strings with trailing slash.
        let names: Vec<String> = hits
            .iter()
            .map(|p| format!("{}/", p.to_string_lossy()))
            .collect();

        if names.len() == 1 {
            // Single match — fill it in directly.
            let completed = format!("{buf_prefix}{}", names[0]);
            let Mode::Prompting(ref mut prompt) = self.state.mode else {
                return;
            };
            prompt.buffer = completed;
            if let Some(ed) = prompt.editor.as_mut() {
                ed.set_content(&prompt.buffer);
            }
            self.view.tab_state = None;
        } else {
            // Multiple frecency matches — fill best, set up cycling.
            let completed = format!("{buf_prefix}{}", names[0]);
            self.state.flash_info(format!(
                "{} (1 of {}, most used first)",
                names[0],
                names.len()
            ));
            let Mode::Prompting(ref mut prompt) = self.state.mode else {
                return;
            };
            let original = prompt.buffer.clone();
            prompt.buffer = completed;
            if let Some(ed) = prompt.editor.as_mut() {
                ed.set_content(&prompt.buffer);
            }
            self.view.tab_state = Some(TabState {
                original_buf: original,
                buf_prefix: buf_prefix.to_string(),
                word_base: String::new(),
                matches: names,
                cycle_index: 1, // already showing first match
            });
        }
    }

    /// Clear a Tab-completion preview: the cycle state (`tab_state`) **and**
    /// its paired preview filter (`temp_filter`), atomically.
    ///
    /// Only the Tab preview is paired with `tab_state`, so a user-set
    /// `=`/`:limit` filter (which has no `tab_state`) is left untouched —
    /// without this gate, cancelling any unrelated prompt wiped the active
    /// limit filter.
    ///
    /// Called wherever a Tab preview is abandoned: when a prompt is cancelled
    /// or dispatched, **and** on the first non-Tab key after a preview. Keeping
    /// the pair clear atomic is the invariant `cancel_prompt`/`dispatch_prompt`
    /// rely on: if `tab_state` were nulled alone, the preview filter would
    /// outlive the cycle and leak into the listing behind the prompt.
    pub(crate) fn clear_tab_preview(&mut self) {
        if self.view.tab_state.is_some() && self.state.cur().temp_filter.is_some() {
            self.state.cur_mut().temp_filter = None;
            self.state.rebuild_rows_keeping_cursor();
        }
        self.view.tab_state = None;
    }
}

/// Build the multi-match Tab-completion flash: candidates joined by two
/// spaces, truncated to the first 12 with a `(+N more)` tail, suffixed
/// with the cycle hint. Shared by the file / command / frecency completion
/// paths, which each reach the "no further shared prefix" branch identically.
fn cycle_hint(matches: &[String]) -> String {
    const MAX_SHOWN: usize = 12;
    let shown = if matches.len() > MAX_SHOWN {
        format!(
            "{}  (+{} more)",
            matches[..MAX_SHOWN]
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("  "),
            matches.len() - MAX_SHOWN
        )
    } else {
        matches
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("  ")
    };
    format!("{shown}  (Tab shows the next)")
}

/// Longest common prefix of a slice of strings (byte-safe for UTF-8).
fn common_prefix(strings: &[String]) -> String {
    let Some(first) = strings.first() else {
        return String::new();
    };
    let mut byte_len = first.len();
    for s in &strings[1..] {
        byte_len = byte_len.min(s.len());
        for ((i, a), b) in first.char_indices().zip(s.chars()) {
            if a != b {
                byte_len = byte_len.min(i);
                break;
            }
        }
    }
    first[..byte_len].to_string()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{
        Completion, PromptKind, complete, cycle_hint, implied_names, locate, runs_in_a_shell,
        shell_escape, split_shell_word, split_word, typed_dir,
    };

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    /// A command line completes its last word; a path prompt's text is one
    /// path, spaces and all.
    #[test]
    fn only_a_command_line_splits_at_spaces() {
        assert_eq!(split_word("cp a.txt sub/fi", true), ("cp a.txt ", "sub/fi"));
        assert_eq!(split_word("cp a.txt ", true), ("cp a.txt ", ""));
        assert_eq!(split_word("my dir/fi", false), ("", "my dir/fi"));
    }

    /// A shell line's last word starts past spaces that are quoted or escaped,
    /// and reads as the shell reads it.
    #[test]
    fn a_shell_lines_last_word_is_read_as_the_shell_reads_it() {
        for (line, before, raw, text) in [
            ("ls a b", "ls a ", "b", "b"),
            ("ls ", "ls ", "", ""),
            (r"ls my\ dir/fi", "ls ", r"my\ dir/fi", "my dir/fi"),
            ("ls 'my dir'/fi", "ls ", "'my dir'/fi", "my dir/fi"),
            ("ls 'it''s", "ls ", "'it''s", "its"),
            ("ls \"a b", "ls ", "\"a b", "a b"),
            (r#"ls "a\"b\$c\d""#, "ls ", r#""a\"b\$c\d""#, r#"a"b$c\d"#),
            ("ls 'a\\b'", "ls ", "'a\\b'", "a\\b"),
            ("ls 50%%", "ls ", "50%%", "50%"),
            ("ls a\tb", "ls a\t", "b", "b"),
        ] {
            assert_eq!(
                split_shell_word(line),
                (before, raw, text.to_string()),
                "{line:?}"
            );
        }
    }

    /// Only the characters a shell or spyc's `%` reads specially change, and a
    /// prefix escapes to a prefix of the whole.
    #[test]
    fn an_escaped_name_reads_back_as_itself() {
        assert_eq!(
            shell_escape("plain-name_1.0+x@y:z,w/"),
            "plain-name_1.0+x@y:z,w/"
        );
        assert_eq!(shell_escape("a b"), r"a\ b");
        assert_eq!(shell_escape("50%"), "50%%");
        assert_eq!(shell_escape("é ü"), r"é\ ü");
        assert_eq!(shell_escape("a\nb"), "a'\n'b");
        for name in [
            "it's $5 (est)*?[1] ~#;&|<>=\"\\`!{}^",
            "q3 notes - old/",
            "50% off",
        ] {
            let (_, _, text) = split_shell_word(&shell_escape(name));
            assert_eq!(text, name, "escaped as {}", shell_escape(name));
            for (i, _) in name.char_indices() {
                assert!(
                    shell_escape(name).starts_with(&shell_escape(&name[..i])),
                    "{name:?} at {i}"
                );
            }
        }
    }

    #[test]
    fn only_a_line_a_shell_runs_is_quoted() {
        assert!(runs_in_a_shell(&PromptKind::ShellCmd, "ls"));
        assert!(runs_in_a_shell(&PromptKind::ShellCmdCaptured, "ls"));
        assert!(runs_in_a_shell(&PromptKind::Command, "!ls"));
        assert!(runs_in_a_shell(&PromptKind::Command, " ;ls"));
        assert!(!runs_in_a_shell(&PromptKind::Command, "e ls"));
        assert!(!runs_in_a_shell(&PromptKind::CopyTo, "!ls"));
    }

    /// A pretend `paths::expand`, so `~` means the same thing on every machine.
    fn expand(text: &str) -> PathBuf {
        PathBuf::from(text.replacen('~', "/home/u", 1))
    }

    /// The name being completed is the text after the last `/`, as typed; the
    /// directory before it is expanded and, when relative, read from the
    /// column.
    #[test]
    fn a_word_is_looked_up_where_its_directory_part_says() {
        let column = Path::new("/column");
        for (word, dir, typed) in [
            ("", "/column", ""),
            ("fo", "/column", "fo"),
            (".", "/column", "."),
            ("..", "/column", ".."),
            ("sub/fi", "/column/sub", "fi"),
            ("src/.", "/column/src", "."),
            ("src/..", "/column/src", ".."),
            ("../x", "/column/..", "x"),
            ("/abs/fi", "/abs", "fi"),
            ("~/fo", "/home/u", "fo"),
            ("sub/", "/column/sub", ""),
        ] {
            let (found_dir, found_typed) = locate(word, column, expand);
            assert_eq!(
                (found_dir.as_path(), found_typed.as_str()),
                (Path::new(dir), typed),
                "{word:?}"
            );
        }
    }

    /// `~/fo` completes after the `~/` the user typed, not after its expansion.
    #[test]
    fn a_completion_keeps_the_directory_as_typed() {
        assert_eq!(typed_dir("~/fo"), "~/");
        assert_eq!(typed_dir("src/."), "src/");
        assert_eq!(typed_dir("fo"), "");
    }

    #[test]
    fn dot_dot_and_a_bare_tilde_complete_to_directories_no_listing_shows() {
        assert_eq!(implied_names("..", ".."), ["../"]);
        assert_eq!(implied_names("src/..", ".."), ["../"]);
        assert_eq!(implied_names("~", "~"), ["~/"]);
        assert_eq!(implied_names("~/", ""), [] as [String; 0]);
        assert!(implied_names(".", ".").is_empty(), "`.` completes dotfiles");
    }

    #[test]
    fn tab_fills_one_match_advances_shared_text_and_offers_the_rest() {
        assert_eq!(complete("x", Vec::new()), None);
        assert_eq!(
            complete("on", v(&["only"])),
            Some(Completion::Only("only".into()))
        );
        assert_eq!(
            complete("ca", v(&["cargo.toml", "cargo.lock"])),
            Some(Completion::Advance {
                common: "cargo.".into(),
                matches: v(&["cargo.lock", "cargo.toml"]),
            })
        );
        assert_eq!(
            complete("c", v(&["cb", "ca"])),
            Some(Completion::Choose(v(&["ca", "cb"]))),
            "offered in order"
        );
    }

    /// Shared text is measured in characters, so names that differ inside a
    /// multi-byte character never advance to half of one.
    #[test]
    fn shared_text_stops_at_a_character_boundary() {
        assert_eq!(
            complete("", v(&["éa", "éb"])),
            Some(Completion::Advance {
                common: "é".into(),
                matches: v(&["éa", "éb"]),
            })
        );
        assert_eq!(
            complete("", v(&["é", "è"])),
            Some(Completion::Choose(v(&["è", "é"])))
        );
    }

    #[test]
    fn joins_with_two_spaces_and_cycle_suffix() {
        assert_eq!(cycle_hint(&v(&["a", "b"])), "a  b  (Tab shows the next)");
    }

    #[test]
    fn shows_all_at_the_twelve_match_boundary() {
        let m = v(&[
            "m1", "m2", "m3", "m4", "m5", "m6", "m7", "m8", "m9", "m10", "m11", "m12",
        ]);
        let hint = cycle_hint(&m);
        assert!(
            !hint.contains("more"),
            "12 matches must not truncate: {hint}"
        );
        assert!(hint.ends_with("  (Tab shows the next)"));
    }

    #[test]
    fn truncates_past_twelve_with_more_count() {
        let m: Vec<String> = (0..15).map(|i| format!("m{i}")).collect();
        let hint = cycle_hint(&m);
        assert!(hint.contains("(+3 more)"), "expected +3 more: {hint}");
        assert!(hint.starts_with("m0  m1  "));
        assert!(!hint.contains("m12"), "13th+ match must be hidden: {hint}");
    }
}
