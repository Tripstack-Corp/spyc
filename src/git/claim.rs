//! A claim on a linked worktree (#2858): git's own lock file,
//! `<admin>/locked`, which `git worktree remove` and spyc's removal refuse.
//!
//! The file is made only where there is none, so of two claims at one moment
//! one is refused, and a claim is never written over. It is written beside its
//! place and moved there whole ([`whole`]), so nobody reads it without its text.
//! Only on a file system that can neither move a file where there is none nor
//! link one is it made in its place and then written ([`in_place`]). Such a
//! claim, seen or left by a crash before its text is in, is held, by whom isn't
//! known.
//!
//! Its text is the reason, then, on a last line of its own, who holds it: the
//! tab of the agent's connection, by the key its file scopes are held by
//! (`TabInfo::claim_owner`), which the tab keeps when `^a R` starts its agent
//! again in its conversation and when another spyc restores it. A file git or an
//! older spyc wrote has no such line, and its holder can't be known. Every
//! reader of the lock (the listing, the removal, `W d`) takes the reason alone.

use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt as _;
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

    /// The claim in the lock file at `locked`; `None` where there is none. One
    /// that can't be read is held all the same.
    fn read(locked: &Path) -> Option<Self> {
        if !locked.is_file() {
            return None;
        }
        match std::fs::read_to_string(locked) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            read => Some(Self::parse(&read.unwrap_or_default())),
        }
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
    let exists = |e: &io::Error| e.kind() == io::ErrorKind::AlreadyExists;
    let made = match whole(&locked, &text) {
        Err(e) if !exists(&e) => in_place(&locked, &text),
        made => made,
    };
    match made {
        Ok(()) => Ok(Claimed::Made),
        // A claim made and ended since then reads as an empty one.
        Err(e) if exists(&e) => Ok(Claimed::Held(Claim::read(&locked).unwrap_or(Claim {
            reason: String::new(),
            holder: None,
        }))),
        Err(e) => Err(e),
    }
}

/// Make the lock file at `locked` with `text` in it from the first: written
/// under another name, then moved or linked to its own. `AlreadyExists` where
/// there is one.
fn whole(locked: &Path, text: &str) -> io::Result<()> {
    let beside = locked.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut file = tempfile::Builder::new()
        .prefix(".locked.")
        // Less the umask, as git makes it.
        .permissions(std::fs::Permissions::from_mode(0o666))
        .tempfile_in(beside)?;
    file.write_all(text.as_bytes())?;
    match file.persist_noclobber(locked) {
        Ok(_) => Ok(()),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => Err(e.error),
        // The other name goes as the file drops.
        Err(e) => std::fs::hard_link(e.file.path(), locked),
    }
}

/// Make the lock file at `locked`, then write `text` in it. `AlreadyExists`
/// where there is one.
fn in_place(locked: &Path, text: &str) -> io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(locked)?;
    file.write_all(text.as_bytes()).inspect_err(|_| {
        // An empty lock would be a claim nobody holds.
        let _ = std::fs::remove_file(locked);
    })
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
    use super::{Claim, Claimed, claim, claim_of, in_place, whole};
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};

    /// What a claim needs of a linked worktree: its `.git` file and the admin
    /// dir that names. The worktree, in `dir`.
    fn worktree(dir: &Path) -> PathBuf {
        let (admin, tree) = (dir.join("admin"), dir.join("tree"));
        std::fs::create_dir(&admin).unwrap();
        std::fs::create_dir(&tree).unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
        tree
    }

    /// The names in the admin dir.
    fn files(dir: &Path) -> Vec<std::ffi::OsString> {
        let files = std::fs::read_dir(dir.join("admin")).unwrap();
        files.map(|file| file.unwrap().file_name()).collect()
    }

    /// Whoever looks at a claim as it is made sees none or all of it.
    #[test]
    fn a_claim_is_never_seen_without_its_reason_and_holder() {
        for round in 0..400 {
            let dir = tempfile::tempdir().unwrap();
            let tree = worktree(dir.path());
            let looks = {
                let tree = tree.clone();
                std::thread::spawn(move || {
                    let mut patience = crate::patience::Patience::new("the claim");
                    loop {
                        if let Some(seen) = claim_of(&tree) {
                            return seen;
                        }
                        patience.tick(String::new);
                    }
                })
            };
            let made = claim(&tree, "merging", Some("tab t"));
            let seen = looks.join().unwrap();
            assert_eq!(made.unwrap(), Claimed::Made);
            assert_eq!(seen.reason, "merging", "round {round}");
            assert_eq!(seen.holder.as_deref(), Some("tab t"), "round {round}");
            assert_eq!(files(dir.path()), ["locked"]);
        }
    }

    /// Of many at one moment one has the claim, and the others are told whose it
    /// is.
    #[test]
    fn of_claims_at_one_moment_one_is_made() {
        for _ in 0..40 {
            let dir = tempfile::tempdir().unwrap();
            let tree = worktree(dir.path());
            let start = std::sync::Barrier::new(8);
            let found: Vec<(String, Claimed)> = std::thread::scope(|scope| {
                let claims: Vec<_> = (0..8)
                    .map(|n| {
                        let (tree, start) = (&tree, &start);
                        scope.spawn(move || {
                            let who = format!("tab {n}");
                            start.wait();
                            let found = claim(tree, "mine", Some(&who)).unwrap();
                            (who, found)
                        })
                    })
                    .collect();
                claims.into_iter().map(|c| c.join().unwrap()).collect()
            });
            let made: Vec<_> = found.iter().filter(|(_, f)| *f == Claimed::Made).collect();
            assert_eq!(made.len(), 1, "{found:?}");
            let holds = Claim {
                reason: "mine".into(),
                holder: Some(made[0].0.clone()),
            };
            for (_, other) in found.iter().filter(|(_, f)| *f != Claimed::Made) {
                assert_eq!(*other, Claimed::Held(holds.clone()));
            }
            assert_eq!(claim_of(&tree), Some(holds));
            assert_eq!(files(dir.path()), ["locked"]);
        }
    }

    /// A claim a crash left with no text, or with a part of it, is one that
    /// somebody holds, and no other is written over it.
    #[test]
    fn a_claim_left_half_written_is_held() {
        for left in ["", "merg"] {
            let dir = tempfile::tempdir().unwrap();
            let tree = worktree(dir.path());
            let locked = dir.path().join("admin/locked");
            std::fs::write(&locked, left).unwrap();
            let held = Claim {
                reason: left.into(),
                holder: None,
            };
            assert_eq!(claim_of(&tree), Some(held.clone()));
            let found = claim(&tree, "mine", Some("tab t")).unwrap();
            assert_eq!(found, Claimed::Held(held));
            assert_eq!(std::fs::read_to_string(&locked).unwrap(), left);
            assert_eq!(files(dir.path()), ["locked"]);
        }
    }

    /// Either way of making the file leaves one that is there as it is, and makes
    /// one with the same text and the same mode.
    #[test]
    fn neither_way_of_making_a_claim_writes_over_one() {
        type Way = fn(&Path, &str) -> std::io::Result<()>;
        let dir = tempfile::tempdir().unwrap();
        let mode = |file: &Path| std::fs::metadata(file).unwrap().permissions().mode();
        let as_git = dir.path().join("as-git");
        std::fs::write(&as_git, "").unwrap();
        for (name, way) in [("whole", whole as Way), ("in place", in_place as Way)] {
            let locked = dir.path().join(name);
            way(&locked, "mine").unwrap();
            assert_eq!(mode(&locked), mode(&as_git), "{name}");
            let again = way(&locked, "another's").unwrap_err();
            assert_eq!(again.kind(), std::io::ErrorKind::AlreadyExists, "{name}");
            assert_eq!(std::fs::read_to_string(&locked).unwrap(), "mine", "{name}");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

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
