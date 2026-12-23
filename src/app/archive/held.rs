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
//! What another program saves in the new tree while it is filled is found by
//! [`Tree`], and stays there to be pending in the mount. When no mount comes,
//! the read having failed or spyc ending, it is held too
//! ([`ReadBack::hold_saved`]).
//!
//! The worker that reads and the loop share a [`ReadBack`]: whichever needs
//! the copies held first moves them, and what the loop takes as spyc ends, the
//! worker no longer touches.

use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::extracted::{Tree, files_under};
use super::kept::{self, NOTED, beside, file_state, note_of};
use super::{on_disk_stats, sibling_of};
use crate::archive::Change;
use crate::archive::index::{ArchiveIndex, IndexEntry, inner_of_staged};
use crate::archive::journal::{Journal, StagedStat, StagedStats};
use crate::archive::read::print::Origin;
use crate::archive::write::{Sums, sum_at};
use crate::state::private;

/// What the folder of an archive's held copies is called, after its staging
/// tree's name.
const HELD: &str = "held";

/// What the name of a held copy is followed by once a later save of the same
/// file is held too.
const EARLIER: &str = ".earlier";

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
    /// The written mount's staging tree, and the new one's: they are at one
    /// path.
    staging: PathBuf,
    archive: PathBuf,
    /// Whether the read extracts every member.
    streamed: bool,
    copies: Mutex<Copies>,
    /// The new tree, from when it is empty until the mount has it.
    tree: Mutex<Option<Tree>>,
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
            archive: late.index.archive.clone(),
            streamed: !late.index.format.is_seekable(),
            copies: Mutex::new(Copies {
                late: Some(Box::new(late)),
                held: None,
            }),
            tree: Mutex::new(None),
        }
    }

    fn tree(&self) -> MutexGuard<'_, Option<Tree>> {
        self.tree.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The staging tree is empty, and is filled from now on.
    pub fn start_tree(&self) {
        let (root, archive) = (self.staging.clone(), self.archive.clone());
        *self.tree() = Some(Tree::start(root, archive, self.streamed));
    }

    /// spyc put the file `rel` in the new tree, and left it as `stat` has it.
    pub fn put(&self, rel: &Path, stat: StagedStat) {
        if let Some(tree) = self.tree().as_mut() {
            tree.put(rel, stat);
        }
    }

    /// The mount has the new tree, and its journal what was saved there.
    pub fn end_tree(&self) {
        let tree = self.tree().take();
        if let Some(tree) = tree {
            tree.unlist();
        }
    }

    /// Hold what was saved in the new tree too: no mount will have it. Whether
    /// all of it is held.
    pub fn hold_saved(&self) -> bool {
        let Some(tree) = self.tree().take() else {
            return true;
        };
        let all = hold_more(&mut self.holding().held, &tree);
        if all {
            tree.unlist();
        }
        all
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

    /// Each held file, and each saved in the new tree, as it is now
    /// ([`file_state`]).
    pub fn copy_states(&self) -> Vec<String> {
        let saved = self.tree().as_ref().map_or_else(Vec::new, Tree::saved);
        let mut states: Vec<String> = (saved.iter())
            .filter_map(|rel| file_state(&self.staging.join(rel)))
            .collect();
        states.extend((self.holding().held.iter()).flat_map(Held::states));
        states
    }

    /// Put each copy whose bytes the archive now has, read again as `index`, back
    /// in the staging tree `staging` as spyc's own, leaving the edits the write
    /// didn't carry held. Tells `put` of each before it is there, with its stat
    /// from before its bytes were compared: a write to it since is a change.
    pub fn put_back_carried(
        &self,
        index: &ArchiveIndex,
        staging: &Path,
        put: &mut dyn FnMut(&Path, StagedStat),
    ) {
        let mut copies = self.holding();
        let Some(held) = copies.held.as_mut() else {
            return;
        };
        return_carried(held, index, staging, put);
        if held.copies.is_empty() {
            held.delete_copies();
            copies.held = None;
        }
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
    put: &mut dyn FnMut(&Path, StagedStat),
) {
    let mut read = Origin::of(index);
    let root = &held.root;
    held.copies.retain(|HeldCopy { inner, rel, .. }| {
        let from = root.join(rel);
        let (Some(entry), Ok(seen)) = (index.get(inner), private::look(&from)) else {
            return true;
        };
        let to = staging.join(entry.staging_rel());
        if !carried(&from, &mut read, entry, &to) {
            return true;
        }
        if seen.is_file() {
            let stat = StagedStat {
                size: seen.len(),
                mtime: seen.modified(),
                is_dir: false,
            };
            put(&entry.staging_rel(), stat);
        }
        !move_file(&from, &to)
    });
}

/// Hold what another program saved in `tree` with the copies `held` from before
/// the read. A copy of the same file is the earlier save: it gives its name to
/// the later one. Whether every one was moved.
fn hold_more(held: &mut Option<Held>, tree: &Tree) -> bool {
    let saved = tree.saved();
    if saved.is_empty() {
        return true;
    }
    let (root, mut copies) = match held.take() {
        Some(Held { root, copies }) => (root, copies),
        None => match sibling_of(&tree.root, HELD) {
            Some(root) => (root, Vec::new()),
            None => return false,
        },
    };
    let mut earlier = Vec::new();
    for copy in copies.iter_mut().filter(|copy| saved.contains(&copy.rel)) {
        let aside = beside(&copy.rel, EARLIER);
        earlier.push((std::mem::replace(&mut copy.rel, aside.clone()), aside));
    }
    let later = saved.iter().map(|rel| HeldCopy {
        inner: inner_of_staged(rel).display().to_string(),
        rel: rel.clone(),
        added: false,
        sum: None,
    });
    // The later saves first, for [`App::restore_late_edits`].
    let aside = Aside {
        archive: tree.archive.clone(),
        copies: later.chain(copies).collect(),
    };
    // Before the copies move, as in [`move_aside`].
    if let Ok(note) = serde_json::to_vec(&aside) {
        let _ = private::write(&beside(&root, NOTE), &note);
    }
    for (rel, aside) in earlier {
        move_file(&root.join(rel), &root.join(aside));
    }
    let mut all = true;
    for rel in &saved {
        all &= move_file(&tree.root.join(rel), &root.join(rel));
    }
    let there = |copy: &HeldCopy| private::look(&root.join(&copy.rel)).is_ok();
    let copies = aside.copies.into_iter().filter(there).collect();
    *held = Some(Held { root, copies });
    all
}

/// Keep what was saved in the staging tree `root` of a spyc that has gone, as
/// it read the archive again: its list of the files it had put there is at
/// `list`. The tree and the list go, unless a save can't be moved: the next
/// start tries again.
pub fn keep_saved(root: &Path, list: &Path) {
    if let Some(tree) = Tree::left(root.to_path_buf(), list) {
        let at = beside(root, &format!(".{HELD}-saved"));
        let mut held = Some(Held {
            root: at.clone(),
            copies: Vec::new(),
        });
        let all = hold_more(&mut held, &tree);
        // What can't be kept now is held for the next start.
        let _ = keep_aside(&at);
        if !all {
            return;
        }
    }
    let _ = private::remove_tree(root);
    let _ = private::remove(list);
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
    let copy = |rel: PathBuf| HeldCopy {
        inner: rel.display().to_string(),
        rel,
        added: false,
        sum: None,
    };
    files_under(root).into_iter().map(copy).collect()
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
