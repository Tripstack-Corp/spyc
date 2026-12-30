//! The names in the user's ssh configuration, to complete an alias with.
//!
//! They are for `app::remote_hosts::ssh_names`: the `Host` entries of
//! `~/.ssh/config` and of the files it includes, those of several hosts (`*`,
//! `?`, `!`) left out.
//!
//! Everything else in those files is passed over, and nothing of them is
//! returned but the names. No file is written. One that can't be read, isn't a
//! plain file or is past a limit gives no names, and nobody is told: the
//! alias can be typed as well.

use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use crate::config::remote::usable;

/// How deep one file includes another: as deep as `ssh` goes.
const DEEPEST: usize = 16;
/// How many files are read in all, and how much of each: far more than anyone
/// writes, and little to read.
const FILES: usize = 64;
const EACH: u64 = 1 << 20;
/// How many names are kept.
const NAMES: usize = 5000;

/// The names `ssh` knows for the user whose home directory is `home`.
pub fn read(home: &Path) -> Vec<String> {
    let mut reading = Reading {
        home,
        seen: BTreeSet::new(),
        names: BTreeSet::new(),
    };
    reading.file(&home.join(".ssh/config"), 0);
    reading.names.into_iter().collect()
}

struct Reading<'a> {
    home: &'a Path,
    seen: BTreeSet<PathBuf>,
    names: BTreeSet<String>,
}

impl Reading<'_> {
    fn file(&mut self, path: &Path, depth: usize) {
        if self.seen.len() >= FILES || !self.seen.insert(path.to_path_buf()) {
            return;
        }
        let Some(text) = text_of(path) else {
            return;
        };
        for (keyword, words) in text.lines().filter_map(directive) {
            if keyword.eq_ignore_ascii_case("host") {
                let named = words.into_iter().filter(|word| names_one_host(word));
                let room = NAMES.saturating_sub(self.names.len());
                self.names.extend(named.take(room));
            } else if keyword.eq_ignore_ascii_case("include") && depth < DEEPEST {
                let files: Vec<PathBuf> = words.iter().flat_map(|w| self.included(w)).collect();
                for path in files {
                    self.file(&path, depth + 1);
                }
            }
        }
    }

    /// The files `Include word` names, as `ssh` reads it: from `~/.ssh` when it
    /// is relative, and by its `*` and `?`. One that needs more of `ssh` than
    /// that (`%h`, `${VAR}`) names none.
    fn included(&self, word: &str) -> Vec<PathBuf> {
        if word.contains(['%', '$']) || word.contains("**") {
            return Vec::new();
        }
        let under = |dir: &Path, rest: &str| {
            let dir = glob::Pattern::escape(&dir.to_string_lossy());
            format!("{dir}/{rest}")
        };
        let pattern = match word.strip_prefix("~/") {
            Some(rest) => under(self.home, rest),
            None if word.starts_with('/') => word.to_string(),
            None if word.starts_with('~') => return Vec::new(),
            None => under(&self.home.join(".ssh"), word),
        };
        let found = glob::glob(&pattern).into_iter().flatten();
        found.filter_map(Result::ok).take(FILES).collect()
    }
}

/// What `path` holds, when it is a plain file within the limit. Opened without
/// waiting: a pipe there would have the reader wait for good.
fn text_of(path: &Path) -> Option<String> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .ok()?;
    let is = file.metadata().ok()?;
    if !is.is_file() || is.len() > EACH {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(EACH).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// A line's keyword and its words: `Host a "b"`, or `Host=a`. `None` for an
/// empty one or a comment.
fn directive(line: &str) -> Option<(&str, Vec<String>)> {
    let line = line.trim();
    let ends = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let (keyword, rest) = line.split_at(ends);
    if keyword.is_empty() || keyword.starts_with('#') {
        return None;
    }
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    Some((keyword, words(rest)))
}

/// `text` in words up to a comment, as `ssh` splits a line: quotes of either sort
/// hold spaces, in a part of a word too, and after a backslash a quote, a backslash
/// or, outside quotes, a space stands for itself. A word whose quote isn't closed is
/// none.
fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut chars = text.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        if matches!(chars.peek(), None | Some('#')) {
            return words;
        }
        let (mut word, mut quote) = (String::new(), None);
        while let Some(c) = chars.next_if(|c| quote.is_some() || !c.is_whitespace()) {
            match c {
                '\\' => {
                    let itself =
                        |c: &char| matches!(c, '\'' | '"' | '\\') || (*c == ' ' && quote.is_none());
                    word.push(chars.next_if(itself).unwrap_or(c));
                }
                '\'' | '"' if quote.is_none() => quote = Some(c),
                _ if quote == Some(c) => quote = None,
                _ => word.push(c),
            }
        }
        if quote.is_none() {
            words.push(word);
        }
    }
}

/// Whether `word` is one host's name that can be shown and handed to `ssh` as
/// it is.
fn names_one_host(word: &str) -> bool {
    !word.contains(['*', '?', '!', char::REPLACEMENT_CHARACTER])
        && usable(word, word).is_ok()
        && spyc_jar::clean::shown_name(word) == word
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork_lock::Fork as _;

    /// A home whose `.ssh` holds `files`.
    fn home(files: &[(&str, &str)]) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let path = home.path().join(".ssh").join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        home
    }

    fn named(files: &[(&str, &str)]) -> Vec<String> {
        read(home(files).path())
    }

    /// Each way `ssh` lets a `Host` line be written, and none of the lines that
    /// name something else.
    #[test]
    fn the_names_of_host_lines_are_read_and_nothing_else() {
        let config = "# Host commented\n  HOST one two # three\nhost=\"four\"\n\
                      Host = five\nHostName six\nMatch host seven\nUser eight\n\
                      IdentityFile nine\nHost\nHost * ?x a* !b -oProxyCommand=x\n\
                      Host \u{202e}odd ten\n";
        let names = named(&[("config", config)]);
        assert_eq!(names, ["five", "four", "one", "ten", "two"]);
    }

    /// Quotes of either sort, a whole word or a part of one, and a backslash are read
    /// as `ssh` reads them, in an `Include` too.
    #[test]
    fn quoted_words_are_read_as_ssh_reads_them() {
        let config = "Host 'one' t'w'o th\"re\"e 'fo\"ur' f#ive '#six' \\\"seven # eight\n\
                      Include 'my conf/a' my\\ conf/b\nHost nine 'ten\n";
        let names = named(&[
            ("config", config),
            ("my conf/a", "Host a\n"),
            ("my conf/b", "Host b\n"),
        ]);
        let read = ["\"seven", "#six", "a", "b", "f#ive", "fo\"ur", "nine"];
        assert_eq!(names, [&read[..], &["one", "three", "two"]].concat());
    }

    /// An `Include` goes from `~/.ssh`, by a pattern, from the home and into
    /// another; one that goes round ends.
    #[test]
    fn included_files_are_read_once_each() {
        let names = named(&[
            ("config", "Include conf.d/* ~/.ssh/more\nHost own\n"),
            ("conf.d/a", "Host a\nInclude config\nInclude deep\n"),
            ("conf.d/b", "Host b\n"),
            ("more", "Host more\nInclude %d/x ${HOME}/y ~other/z /**\n"),
            ("deep", "Host deep\n"),
        ]);
        assert_eq!(names, ["a", "b", "deep", "more", "own"]);
    }

    /// The limits hold: on depth, on how many files and on how long one is.
    #[test]
    fn a_configuration_past_the_limits_is_read_as_far_as_they_go() {
        let chain: Vec<(String, String)> = (0..40)
            .map(|n| (format!("c{n}"), format!("Host n{n}\nInclude c{}\n", n + 1)))
            .collect();
        let mut files = vec![("config", "Include c0\n")];
        files.extend(chain.iter().map(|(n, t)| (n.as_str(), t.as_str())));
        assert_eq!(named(&files).len(), DEEPEST);

        let many: Vec<String> = (0..200).map(|n| format!("m/{n:03}")).collect();
        let mut files = vec![("config", "Include m/0* m/1*\n")];
        files.extend(many.iter().map(|n| (n.as_str(), "Host same\n")));
        let home = home(&files);
        let mut reading = Reading {
            home: home.path(),
            seen: BTreeSet::new(),
            names: BTreeSet::new(),
        };
        reading.file(&home.path().join(".ssh/config"), 0);
        assert_eq!(reading.seen.len(), FILES);

        let long = format!("Host long\n#{}\n", "x".repeat(1 << 20));
        let files = [("config", "Host ok\nInclude long\n"), ("long", &long)];
        assert_eq!(named(&files), ["ok"]);
    }

    /// A pipe in a file's place isn't waited for.
    #[test]
    fn a_pipe_in_its_place_gives_no_names() {
        let home = home(&[]);
        std::fs::create_dir(home.path().join(".ssh")).unwrap();
        let path = home.path().join(".ssh/config");
        let made = std::process::Command::new("mkfifo")
            .arg(&path)
            .fork_status()
            .unwrap();
        assert!(made.success());
        assert_eq!(read(home.path()), [""; 0]);
    }
}
