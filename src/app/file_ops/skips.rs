//! What a copy or a move went on without, in words. The message names a few, and the
//! event log has the whole list.

use std::path::{Path, PathBuf};

use super::FileOutcome;
use crate::archive::taking::Left;
use crate::fs::ops::{Copies, InTheWay, NotKept, Skipped, Why};

/// The most files a message names.
const NAMED: usize = 3;

/// The most files one event of the log names: its lines are read whole.
const NOTED: usize = 100;

#[derive(Debug, Default)]
pub struct Skips {
    /// Those that weren't brought, and those a move left where they were.
    taken: Vec<Skipped>,
    /// The sources that a move left where they are, all of each.
    kept: Vec<PathBuf>,
    /// The members of an archive that didn't come out.
    pub(in crate::app) left: Vec<Left>,
    /// The hidden folders of the copies that couldn't be removed, each with why.
    stays: Vec<(PathBuf, std::io::Error)>,
    /// What it couldn't give its copies, which it brought all the same.
    pub(super) not_kept: NotKept,
    /// What it was refused for, when that is what is where it was to go.
    pub(super) in_the_way: Option<InTheWay>,
    /// How many files there were to come out of an archive.
    pub(in crate::app) of: usize,
}

impl Skips {
    /// What `copies` skipped.
    pub(super) fn of(copies: &mut Copies) -> Self {
        Self {
            taken: copies.take_skipped(),
            kept: copies.take_kept(),
            stays: copies.take_stays(),
            not_kept: copies.take_not_kept(),
            ..Self::default()
        }
    }

    /// The same of one that failed with `e`.
    pub(super) fn refused(mut self, e: Option<&std::io::Error>) -> Self {
        self.in_the_way = e.and_then(InTheWay::in_error).cloned();
        self
    }

    /// The same, each path as `named` says.
    pub(in crate::app) fn named(mut self, named: impl Fn(&Path) -> PathBuf) -> Self {
        for skipped in &mut self.taken {
            skipped.at = named(&skipped.at);
            if let Why::TakenBy(at) | Why::ThereAs(at) = &mut skipped.because {
                *at = named(at);
            }
        }
        self
    }

    /// Each by its path and why.
    fn all(&self) -> Vec<(String, String)> {
        let left = self.left.iter();
        let left = left.map(|one| (one.at.clone(), one.why.clone()));
        let taken = self.taken.iter().map(|one| {
            let at = one.at.display().to_string();
            (at, one.why())
        });
        left.chain(taken).collect()
    }

    /// The path `at` in a message.
    fn shown(at: &str) -> String {
        spyc_jar::clean::shown_path(at, 60)
    }

    /// Those a message may name that were skipped for a file there before, each with that
    /// file and as the message says it.
    pub(super) fn places(&self) -> impl Iterator<Item = (&Skipped, &Path, String)> {
        self.taken.iter().take(NAMED).filter_map(|one| {
            let Why::ThereAs(there) = &one.because else {
                return None;
            };
            let at = Self::shown(&one.at.display().to_string());
            Some((one, &**there, Self::with_why(&at, &one.why())))
        })
    }

    /// One in a list of them.
    pub(super) fn with_why(at: &str, why: &str) -> String {
        format!("{at} ({why})")
    }

    /// How many and which, the first few by name. `None` for none.
    fn in_words(&self, verb: &str) -> Option<String> {
        let all = self.all();
        let mut names: Vec<String> = (all.iter().take(NAMED))
            .map(|(at, why)| Self::with_why(&Self::shown(at), why))
            .collect();
        if all.len() > NAMED {
            names.push(format!("{} more", all.len() - NAMED));
        }
        let last = names.pop()?;
        let names = if names.is_empty() {
            last
        } else {
            format!("{} and {last}", names.join(", "))
        };
        let said = match &all[..] {
            [(at, why)] if self.of == 1 => format!("{} not {verb}: {why}", Self::shown(at)),
            // A folder whose place was taken is one, however many files it has.
            _ if self.taken.is_empty() => {
                format!("{} of {} files not {verb}: {names}", all.len(), self.of)
            }
            _ => format!("{} not {verb}: {names}", all.len()),
        };
        let mut kept = self.kept.iter();
        let Some(first) = kept.next() else {
            return Some(said);
        };
        let first = first.file_name().unwrap_or_default().to_string_lossy();
        let first = spyc_jar::clean::shown_path(&first, 36);
        Some(match kept.len() {
            0 => format!("{said}; all of {first} is kept"),
            n => format!("{said}; all of {first} and {n} more is kept"),
        })
    }

    /// Every one of them by its whole path, where a message has no room for that.
    fn in_full(&self, verb: &str) -> Vec<String> {
        let all = self.all();
        if all.len() <= NAMED && all.iter().all(|(at, _)| Self::shown(at) == *at) {
            return Vec::new();
        }
        let some = |(n, some): (usize, &[(String, String)])| {
            let names: Vec<_> = (some.iter())
                .map(|(at, why)| format!("{at} ({why})"))
                .collect();
            let first = n * NOTED + 1;
            let (last, of) = (first + some.len() - 1, all.len());
            let names = names.join(", ");
            format!("not {verb}, {first} to {last} of {of}: {names}")
        };
        all.chunks(NOTED).enumerate().map(some).collect()
    }
}

impl FileOutcome {
    /// What it went on without, and what it did with the others.
    const fn skips(&self) -> Option<(&Skips, &'static str)> {
        match self {
            Self::Copied { skips, .. }
            | Self::RenamedEach {
                skips,
                is_move: false,
                ..
            } => Some((skips, "copied")),
            Self::Moved { skips, .. } | Self::RenamedEach { skips, .. } => Some((skips, "moved")),
            _ => None,
        }
    }

    /// The same, one that failed when it went on without something: its result says so.
    pub(in crate::app) fn with_skips_said(mut self) -> Self {
        let said = (self.skips()).and_then(|(skips, verb)| skips.in_words(verb));
        if let Some(said) = said
            && let Self::Copied { result, .. }
            | Self::Moved { result, .. }
            | Self::RenamedEach { result, .. } = &mut self
        {
            *result = Err(match std::mem::replace(result, Ok(())) {
                Ok(()) => said,
                Err(e) => format!("{e}; {said}"),
            });
        }
        self
    }

    /// The lines for the event log, where its message doesn't name all it went on without,
    /// and what it left beside the user's files, which its message doesn't say.
    pub(super) fn skipped_in_full(&self) -> Vec<String> {
        (self.skips()).map_or_else(Vec::new, |(skips, verb)| {
            let stays = skips.stays.iter();
            let stays = stays.map(|(at, e)| format!("not removed: {}: {e}", at.display()));
            skips.in_full(verb).into_iter().chain(stays).collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::ops::May;

    fn taken(n: usize) -> Skips {
        let one = |n| Skipped {
            at: PathBuf::from(format!("/from/F{n}")),
            because: Why::TakenBy(PathBuf::from(format!("/from/f{n}"))),
        };
        Skips {
            taken: (0..n).map(one).collect(),
            ..Skips::default()
        }
    }

    #[test]
    fn a_few_are_named_and_the_rest_counted() {
        assert_eq!(taken(0).in_words("copied"), None);
        let one = "1 not copied: /from/F0 (f0 is in its place)";
        assert_eq!(taken(1).in_words("copied").as_deref(), Some(one));
        assert_eq!(taken(3).in_full("moved"), Vec::<String>::new());
        let said = taken(250).in_words("moved").unwrap();
        assert!(said.starts_with("250 not moved: /from/F0 ("), "{said}");
        assert!(said.ends_with(" and 247 more"), "{said}");
    }

    /// The copy itself went well, and says so.
    #[test]
    fn a_folder_of_the_copys_own_that_stays_is_in_the_log_alone() {
        let work = tempfile::tempdir().unwrap();
        let [from, dest] = ["a", "to"].map(|name| work.path().join(name));
        std::fs::write(&from, "1").unwrap();
        std::fs::create_dir(&dest).unwrap();
        let (own_at, theirs) = std::sync::mpsc::channel();
        crate::fs::ops::halfway({
            let dest = dest.clone();
            move || {
                let own = std::fs::read_dir(&dest)?.next().unwrap()?.path();
                std::fs::write(own.join("theirs"), "1")?;
                own_at.send(own).map_err(std::io::Error::other)
            }
        });
        let done = super::super::copying::copy(&[from], dest, &[], May::default());
        let own = theirs.recv().unwrap();
        let lines = done.skipped_in_full();
        let named = format!("not removed: {}: ", own.display());
        assert!(
            lines.len() == 1 && lines[0].starts_with(&named),
            "{lines:?}"
        );
        assert!(own.join("theirs").exists(), "it isn't the copy's to remove");
        let FileOutcome::Copied { result, .. } = done.with_skips_said() else {
            unreachable!("it was made above")
        };
        assert_eq!(result, Ok(()));
    }

    #[test]
    fn what_a_move_kept_whole_is_said() {
        let mut skips = taken(1);
        skips.kept = vec![PathBuf::from("/from/d"), PathBuf::from("/from/e")];
        let said = skips.in_words("moved").unwrap();
        assert!(said.ends_with("; all of d and 1 more is kept"), "{said}");
    }

    #[test]
    fn a_path_a_message_cuts_is_whole_in_the_log() {
        let mut skips = taken(1);
        let long = format!("/{}/F", "a-folder/".repeat(12));
        skips.taken[0].at = PathBuf::from(&long);
        assert!(!skips.in_words("copied").unwrap().contains(&long));
        let lines = skips.in_full("copied");
        assert!(lines.len() == 1 && lines[0].contains(&long), "{lines:?}");
    }

    #[test]
    fn the_log_has_every_one_once() {
        let lines = taken(250).in_full("copied");
        assert_eq!(lines.len(), 3);
        assert!(lines[2].starts_with("not copied, 201 to 250 of 250: "));
        let all = lines.join(", ");
        for n in 0..250 {
            assert_eq!(all.matches(&format!("/from/F{n} (")).count(), 1, "{n}");
        }
    }
}
