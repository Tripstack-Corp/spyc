//! A claim on a linked worktree (#2858): git's own lock file,
//! `<admin>/locked`, which `git worktree remove` and spyc's removal refuse.
//!
//! The file is made only where there is none (`O_EXCL`), so of two claims at
//! one moment one is refused, and a claim is never written over. Its text is
//! the reason, then, on a last line of its own, who holds it: the tab of the
//! agent's connection, by the key its file scopes are held by
//! (`TabInfo::claim_owner`), which the tab keeps when `^a R` starts its agent
//! again in its conversation and when another spyc restores it. A file git or an
//! older spyc wrote has no such line, and its holder can't be known. Every reader of the lock
//! (the listing, the removal, `W d`) takes the reason alone.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Starts the line that says who holds a claim.
const HOLDER: &str = "claimed by ";

/// What a lock file says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    /// Why it was claimed; empty when no reason was written.
    pub reason: String,
    /// Who holds it, as [`holder`] wrote it; `None` when the file doesn't say.
    pub holder: Option<String>,
}

impl Claim {
    fn parse(text: &str) -> Self {
        let text = text.trim();
        if let Some((reason, last)) = text.rsplit_once('\n')
            && let Some(holder) = last.strip_prefix(HOLDER)
        {
            return Self {
                reason: reason.trim().to_string(),
                holder: Some(holder.to_string()),
            };
        }
        Self {
            reason: text.to_string(),
            holder: None,
        }
    }

    /// The claim in the lock file at `locked`; `None` where there is none.
    fn read(locked: &Path) -> Option<Self> {
        locked
            .is_file()
            .then(|| Self::parse(&std::fs::read_to_string(locked).unwrap_or_default()))
    }

    /// The claim of the worktree whose admin dir is `admin_dir`.
    pub fn of_admin_dir(admin_dir: &Path) -> Option<Self> {
        Self::read(&admin_dir.join("locked"))
    }
}

/// Who an agent is, as a claim names it, `owner` being the key its tab's
/// claims are held by.
pub fn holder(owner: &str) -> String {
    format!("tab {owner}")
}

/// What [`claim`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum Claimed {
    /// The claim was made.
    Made,
    /// The worktree was claimed already, as this says; nothing was written.
    Held(Claim),
}

fn locked_file(path: &Path) -> io::Result<PathBuf> {
    Ok(super::worktree::admin_dir_of(path)?.join("locked"))
}

/// Claim the linked worktree at `path` for `holder`, with `reason`, where it
/// isn't claimed. Errors if `path` isn't a linked worktree (the main
/// worktree can't be locked, as in git).
pub fn claim(path: &Path, reason: &str, holder: Option<&str>) -> io::Result<Claimed> {
    let locked = locked_file(path)?;
    // One line, so no reason can pass for the holder's line.
    let mut text = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(holder) = holder {
        text = format!("{text}\n{HOLDER}{holder}");
    }
    let made = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&locked);
    match made {
        Ok(mut file) => match file.write_all(text.as_bytes()) {
            Ok(()) => Ok(Claimed::Made),
            Err(e) => {
                // An empty lock would be a claim nobody holds.
                let _ = std::fs::remove_file(&locked);
                Err(e)
            }
        },
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            // A claim made and ended since the open reads as an empty one.
            Ok(Claimed::Held(Claim::read(&locked).unwrap_or(Claim {
                reason: String::new(),
                holder: None,
            })))
        }
        Err(e) => Err(e),
    }
}

/// Take away whatever claim the worktree at `path` has, and say what it was;
/// `None` when it had none.
pub fn release(path: &Path) -> io::Result<Option<Claim>> {
    let locked = locked_file(path)?;
    let Some(claim) = Claim::read(&locked) else {
        return Ok(None);
    };
    match std::fs::remove_file(&locked) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        done => done.map(|()| Some(claim)),
    }
}

/// The claim of the worktree at `path`; `None` when it has none, or `path`
/// isn't a linked worktree.
pub fn claim_of(path: &Path) -> Option<Claim> {
    Claim::read(&locked_file(path).ok()?)
}

#[cfg(test)]
mod tests {
    use super::Claim;

    #[test]
    fn a_lock_file_reads_as_its_reason_and_its_holder() {
        let written = Claim::parse("agent A: merging\nclaimed by tab t\n");
        assert_eq!(written.reason, "agent A: merging");
        assert_eq!(written.holder.as_deref(), Some("tab t"));
        let by_git = Claim::parse("claimed by hand\n");
        assert_eq!(
            (by_git.reason.as_str(), by_git.holder),
            ("claimed by hand", None)
        );
    }
}
