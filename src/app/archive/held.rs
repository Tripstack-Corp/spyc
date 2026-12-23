//! The changed copies of an archive's members between its write and the end of
//! the re-read that follows. The re-read moves each aside ([`ReadBack::hold_copies`])
//! before it empties the staging tree, and puts back those whose bytes the
//! archive now has ([`ReadBack::put_back_carried`]). The rest wait for the
//! mount.
//!
//! Until then they are in no journal. A spyc that ends meanwhile, or whose
//! re-read failed, counts them among its unwritten changes, and one that is
//! killed leaves them to the next start's sweep ([`keep_aside`]). A note beside
//! the folder they are in names each, with the SHA-256 the write took for its
//! member, so that the sweep keeps what the archive doesn't have and no more.
//! The staging tree's own list goes once every copy is moved, not before.
//!
//! The worker that reads and the loop share a [`ReadBack`]: whichever needs
//! the copies held first moves them, and what the loop takes as spyc ends, the
//! worker no longer touches.

use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::kept::{self, NOTED, beside, file_state, note_of};
use super::{on_disk_stats, sibling_of};
use crate::archive::Change;
use crate::archive::index::{ArchiveIndex, IndexEntry};
use crate::archive::journal::{Journal, StagedStat, StagedStats};
use crate::archive::read::print::Origin;
use crate::archive::write::{Sums, sum_at};
use crate::state::private;

/// What the folder of an archive's held copies is called, after its staging
/// tree's name.
const HELD: &str = "held";

/// The note beside that folder ([`Aside`]).
const NOTE: &str = ".note";

/// An archive's changed copies, moved aside: the archive, and each copy.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Aside {
    archive: PathBuf,
    copies: Vec<HeldCopy>,
}

/// A copy moved aside.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HeldCopy {
    /// Its path in the written archive.
    pub inner: String,
    /// Its path under the folder it is held in.
    pub rel: PathBuf,
    /// Whether the archive has no such member.
    added: bool,
    /// The SHA-256 of what the archive has for it, where that is known.
    sum: Option<Vec<u8>>,
}

/// The copies held aside, and the folder they are in.
#[derive(Debug)]
pub struct Held {
    pub root: PathBuf,
    pub copies: Vec<HeldCopy>,
}

/// What a write's re-read needs to tell a changed copy from an untouched one:
/// the written mount's index and changes, its copies' stats as the write was
/// planned from them and as spyc last recorded them, the members an editor
/// has, and what the write took for each member.
#[derive(Debug)]
pub struct LateEdits {
    pub index: ArchiveIndex,
    pub journal: Journal,
    pub planned: StagedStats,
    pub recorded: StagedStats,
    pub editing: Vec<String>,
    pub sums: Sums,
}

/// An archive being read again after its write, from the write's landing until
/// the mount has its late edits back (`Runtime::archive_held`).
#[derive(Debug)]
pub struct ReadBack {
    /// The written mount's staging tree.
    staging: PathBuf,
    copies: Mutex<Copies>,
}

#[derive(Debug)]
struct Copies {
    /// What tells a changed copy, until they are moved aside.
    late: Option<Box<LateEdits>>,
    held: Option<Held>,
}

impl ReadBack {
    pub fn of_write(staging: PathBuf, late: LateEdits) -> Self {
        Self {
            staging,
            copies: Mutex::new(Copies {
                late: Some(Box::new(late)),
                held: None,
            }),
        }
    }

    /// The staging tree the copies were in.
    pub fn old_tree(&self) -> &Path {
        &self.staging
    }

    /// Move the changed copies aside, unless that is done.
    pub fn hold_copies(&self) {
        drop(self.holding());
    }

    fn holding(&self) -> MutexGuard<'_, Copies> {
        let mut copies = self.copies.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(late) = copies.late.take() {
            copies.held = hold_edits(&late, &self.staging);
        }
        copies
    }

    /// The copies held, for the caller to do away with. None are from then on.
    pub fn take_copies(&self) -> Option<Held> {
        self.holding().held.take()
    }

    /// Whether nothing is held.
    pub fn holds_none(&self) -> bool {
        self.holding().held.is_none()
    }

    /// Hold `held` again.
    pub fn give_back(&self, held: Held) {
        self.holding().held = Some(held);
    }

    /// Each held file as it is now ([`file_state`]).
    pub fn copy_states(&self) -> Vec<String> {
        let copies = self.holding();
        copies.held.as_ref().map_or_else(Vec::new, Held::states)
    }

    /// Put each copy whose bytes the archive now has, read again as `index`, back
    /// in the staging tree `staging` as spyc's own, leaving the edits the write
    /// didn't carry held. Returns each one's stat from before its
    /// bytes were compared: a write to it since then is a change.
    pub fn put_back_carried(
        &self,
        index: &ArchiveIndex,
        staging: &Path,
    ) -> Vec<(String, StagedStat)> {
        let mut copies = self.holding();
        let Some(held) = copies.held.as_mut() else {
            return Vec::new();
        };
        let back = return_carried(held, index, staging);
        if held.copies.is_empty() {
            held.delete_copies();
            copies.held = None;
        }
        back
    }
}

impl Held {
    pub fn states(&self) -> Vec<String> {
        (self.copies.iter())
            .filter_map(|copy| file_state(&self.root.join(&copy.rel)))
            .collect()
    }

    /// Delete the copies, and the note last: one without copies says nothing.
    pub fn delete_copies(&self) {
        let _ = private::remove_tree(&self.root);
        let _ = private::remove(&beside(&self.root, NOTE));
    }
}

/// Move aside each copy in the staging tree `staging` that isn't as spyc
/// extracted it, whoever changed it and whether or not the write carried it,
/// each file brought in, and each copy an editor has: the re-read is about to
/// empty the tree. A member the write removed has only a change made since to
/// keep. Runs right before the tree is emptied, so an edit saved after the
/// write landed is held too.
fn hold_edits(late: &LateEdits, staging: &Path) -> Option<Held> {
    let held = move_aside(changed_copies(late, staging), late, staging);
    // The note beside the folder has them now.
    let _ = private::remove(&beside(staging, NOTED));
    held
}

fn move_aside(copies: Vec<HeldCopy>, late: &LateEdits, staging: &Path) -> Option<Held> {
    let root = sibling_of(staging, HELD).filter(|_| !copies.is_empty())?;
    let aside = Aside {
        archive: late.index.archive.clone(),
        copies,
    };
    // Before the copies move. Without it the sweep keeps every one.
    if let Ok(note) = serde_json::to_vec(&aside) {
        let _ = private::write(&beside(&root, NOTE), &note);
    }
    let copies = (aside.copies.into_iter())
        .filter(|copy| move_file(&staging.join(&copy.rel), &root.join(&copy.rel)))
        .collect();
    Some(Held { root, copies })
}

/// The copies [`hold_edits`] moves.
fn changed_copies(late: &LateEdits, staging: &Path) -> Vec<HeldCopy> {
    let now = on_disk_stats(&late.index, staging);
    let changed = late.index.entries.iter().filter_map(|e| {
        let stat = now.get(&e.inner)?;
        let edited = late.recorded.get(&e.inner) != Some(stat);
        let deleted = late.journal.is_deleted(&e.inner);
        let hold = if deleted {
            edited && late.planned.get(&e.inner) != Some(stat)
        } else {
            edited || late.editing.contains(&e.inner)
        };
        let rel = e.staging_rel();
        hold.then(|| {
            let inner = late.journal.effective(&e.inner);
            // One nobody changed is what the archive has.
            let sum = late.sums.get(&inner).cloned();
            let sum = sum.or_else(|| (!edited).then(|| sum_at(&staging.join(&rel))).flatten());
            HeldCopy {
                inner,
                rel,
                added: deleted,
                sum,
            }
        })
    });
    let brought = late.journal.additions().map(|a| {
        let inner = late.journal.effective(a);
        let sum = late.sums.get(&inner).cloned();
        HeldCopy {
            inner,
            rel: PathBuf::from(a),
            added: sum.is_none(),
            sum,
        }
    });
    changed.chain(brought).collect()
}

fn return_carried(
    held: &mut Held,
    index: &ArchiveIndex,
    staging: &Path,
) -> Vec<(String, StagedStat)> {
    let mut back = Vec::new();
    let mut read = Origin::of(index);
    let root = &held.root;
    held.copies.retain(|HeldCopy { inner, rel, .. }| {
        let from = root.join(rel);
        let (Some(entry), Ok(seen)) = (index.get(inner), private::look(&from)) else {
            return true;
        };
        let to = staging.join(entry.staging_rel());
        if !carried(&from, &mut read, entry, &to) || !move_file(&from, &to) {
            return true;
        }
        if seen.is_file() {
            let stat = StagedStat {
                size: seen.len(),
                mtime: seen.modified(),
                is_dir: false,
            };
            back.push((inner.clone(), stat));
        }
        false
    });
    back
}

/// Whether `name` is of the held copies of an archive, or of their note.
pub fn is_held(name: &str) -> bool {
    name.contains(&format!(".{HELD}-"))
}

/// Keep what is held in the folder `at`, or in the one `at` is the note of, by
/// a spyc that ends or has gone: the copies the archive doesn't have, in a
/// folder of kept changes that names them. The rest go. Returns the folder,
/// `None` with nothing to keep. Of two spycs starting at once one moves the
/// copies, and the other keeps nothing.
pub fn keep_aside(at: &Path) -> std::io::Result<Option<PathBuf>> {
    let name = at.file_name().unwrap_or_default().to_string_lossy();
    let root = at.with_file_name(name.strip_suffix(NOTE).unwrap_or(&name));
    let note = beside(&root, NOTE);
    let aside = private::read(&note)
        .ok()
        .and_then(|text| serde_json::from_slice::<Aside>(&text).ok());
    // Looked at after the note, which goes last.
    if private::look(&root).is_err() {
        let _ = private::remove(&note);
        return Ok(None);
    }
    let aside = aside.unwrap_or_else(|| Aside {
        archive: PathBuf::from("an archive"),
        copies: all_under(&root),
    });
    let changes = not_carried(&root, aside.copies);
    let held = Held {
        root,
        copies: Vec::new(),
    };
    if changes.is_empty() {
        held.delete_copies();
        return Ok(None);
    }
    let kept = kept::keep(&held.root, &note_of(&aside.archive, &changes))?;
    let _ = private::remove(&note);
    if private::look(&kept.join(kept::FILES)).is_err() {
        let _ = private::remove_tree(&kept);
        return Ok(None);
    }
    Ok(Some(kept))
}

/// Delete each of `copies` under `root` that is as the archive has it, and
/// return the others as changes to it.
fn not_carried(root: &Path, copies: Vec<HeldCopy>) -> Vec<Change> {
    let within = |rel: &Path| rel.components().all(|c| matches!(c, Component::Normal(_)));
    let mut changes = Vec::new();
    for copy in copies.into_iter().filter(|copy| within(&copy.rel)) {
        let at = root.join(&copy.rel);
        let Ok(found) = private::look(&at) else {
            continue;
        };
        if copy.sum.is_some() && sum_at(&at) == copy.sum {
            // A folder may have other copies in it.
            if !found.is_dir() {
                let _ = private::remove(&at);
            }
            continue;
        }
        let inner = copy.inner;
        changes.push(if copy.added {
            Change::Added { inner }
        } else {
            Change::Replaced { inner }
        });
    }
    changes
}

/// Every file under `root`, for copies whose note couldn't be written.
fn all_under(root: &Path) -> Vec<HeldCopy> {
    let (mut found, mut dirs) = (Vec::new(), vec![root.to_path_buf()]);
    while let Some(dir) = dirs.pop() {
        for entry in private::list(&dir).unwrap_or_default() {
            if entry.is_dir() {
                dirs.push(entry.path);
            } else if let Ok(rel) = entry.path.strip_prefix(root) {
                found.push(HeldCopy {
                    inner: rel.display().to_string(),
                    rel: rel.to_path_buf(),
                    added: false,
                    sum: None,
                });
            }
        }
    }
    found.sort_by(|a, b| a.rel.cmp(&b.rel));
    found
}

/// Whether the archive `read` has the bytes of the copy `from` as
/// `entry`: a compressed tar's were just extracted to `to`, and another
/// archive's are read from it, no more of them than the copy has.
fn carried(from: &Path, read: &mut Origin, entry: &IndexEntry, to: &Path) -> bool {
    use crate::state::private::{look, open_member, read_link};
    if let Ok(target) = read_link(from) {
        return entry.link_target.as_deref().map(Path::new) == Some(target.as_path());
    }
    if look(to).is_ok() {
        return same_bytes(from, to);
    }
    let mut copy = Vec::new();
    let copied = open_member(from).and_then(|mut f| std::io::Read::read_to_end(&mut f, &mut copy));
    copied.is_ok()
        && crate::archive::read::member_bytes_within(read, entry, copy.len() as u64)
            .is_ok_and(|bytes| bytes == copy)
}

/// Move the file `from` to `to`, making `to`'s directory; whether it moved.
/// Both are in the state directory, moved through their folders' handles.
pub fn move_file(from: &Path, to: &Path) -> bool {
    to.parent()
        .is_some_and(|dir| crate::state::private::make_dir(dir).is_ok())
        && crate::state::private::rename(from, to).is_ok()
}

/// Whether the staged files `a` and `b` both exist and hold the same
/// bytes, each looked at and read through the held state root.
pub fn same_bytes(a: &Path, b: &Path) -> bool {
    use crate::state::private::{look, open_member};
    let read = |p: &Path| -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut open_member(p).ok()?, &mut bytes).ok()?;
        Some(bytes)
    };
    match (look(a), look(b)) {
        (Ok(x), Ok(y)) if x.len() == y.len() => {
            matches!((read(a), read(b)), (Some(x), Some(y)) if x == y)
        }
        _ => false,
    }
}
