//! A write in flight owns its archive. Each write re-reads the archive once it
//! lands, emptying the staging tree first, and clears the journal, so while
//! one runs a second write, a delete, rename or file put into that archive, a
//! discard, an unmount, and a mount of an archive inside it are refused rather
//! than lost. An edit saved to an extracted copy can't be refused, since an
//! editor or an agent saves it outside spyc's ops, at any moment of the write.
//!
//! So the re-read, on its worker, holds every changed copy aside before it
//! empties the tree ([`hold_edits`]), and once it has read the archive
//! compares each with the bytes the archive now has for that member
//! ([`put_back_carried`]). The same bytes: the write carried them, and the copy
//! goes back as spyc's own, so a later save to it is noticed. Other bytes: an
//! edit the write didn't carry, put back pending
//! ([`App::restore_late_edits`]). A copy's size and time never decide that it
//! was written.

use std::path::{Path, PathBuf};

use super::{display_name, on_disk_stats, sibling_of};
use crate::app::App;
use crate::app::archive_ops::ArchiveOutcome;
use crate::app::archive_route::PendingChange;
use crate::archive::index::{ArchiveIndex, IndexEntry, staging_rel_for};
use crate::archive::journal::{Journal, StagedStat, StagedStats};

/// An archive's changed copies, held aside from the re-read after its write
/// (`Runtime::archive_held`): the archive, the tree they are in, and each
/// one's inner path in the written archive and path under that tree.
#[derive(Debug)]
pub struct Held {
    archive: PathBuf,
    root: PathBuf,
    copies: Vec<(String, PathBuf)>,
}

impl Held {
    /// These, when any are left after [`put_back_carried`]; else the tree
    /// they were in goes.
    pub(in crate::app) fn unless_empty(self) -> Option<Self> {
        if self.copies.is_empty() {
            let _ = crate::state::private::remove_tree(&self.root);
            return None;
        }
        Some(self)
    }
}

/// What a write's re-read needs to tell a changed copy from an untouched one:
/// the written mount's index and changes, its copies' stats as the write was
/// planned from them and as spyc last recorded them, and the members an
/// editor has.
#[derive(Debug)]
pub struct LateEdits {
    index: ArchiveIndex,
    journal: Journal,
    planned: StagedStats,
    recorded: StagedStats,
    editing: Vec<String>,
}

impl App {
    /// Record that a write of `archive`, planned from the staged copies as
    /// `planned` stats them, starts.
    pub(super) fn start_write(&mut self, archive: &Path, planned: StagedStats) {
        self.runtime
            .archive_writes
            .insert(archive.to_path_buf(), planned);
    }

    /// A write that failed is over. One that landed ends in
    /// [`Self::end_write`], as its outcome is applied.
    pub(super) fn finish_write(&mut self, outcome: &ArchiveOutcome) {
        if let ArchiveOutcome::WriteFailed { archive, .. } = outcome {
            self.runtime.archive_writes.remove(archive);
        }
    }

    /// The write of `archive` landed: it is over, and its mount is dropped
    /// for the re-read, which is handed what it needs to hold the changed
    /// copies aside.
    pub(super) fn end_write(&mut self, archive: &Path) -> Option<Box<LateEdits>> {
        let planned = self.runtime.archive_writes.remove(archive);
        self.runtime.staging_watches.remove(archive);
        let mut mount = self.state.mounts.take(archive)?;
        let mut editing = std::mem::take(&mut mount.editing);
        editing.extend(self.in_editors(archive));
        self.part_editor_copies(&mount);
        Some(Box::new(LateEdits {
            index: mount.index,
            journal: mount.journal,
            planned: planned?,
            recorded: mount.staged,
            editing,
        }))
    }

    /// Unwrap a re-read that held edits aside: they wait in
    /// `Runtime::archive_held` for the mount it lands.
    pub(super) fn keep_held(&mut self, outcome: ArchiveOutcome) -> ArchiveOutcome {
        let ArchiveOutcome::HeldAside { held, outcome } = outcome else {
            return outcome;
        };
        self.runtime.archive_held.insert(held.archive.clone(), held);
        *outcome
    }

    /// Put back the edits held aside for `archive` now that it has been read
    /// again, each pending as a change to it, and say so. After a re-read that
    /// failed they waited for a later mount, which compared nothing: one that
    /// matches what that mount extracted is dropped.
    pub(super) fn restore_late_edits(&mut self, archive: &Path) {
        let Some(held) = self.runtime.archive_held.remove(archive) else {
            return;
        };
        let Some(mount) = self.state.mounts.get_mut(archive) else {
            self.runtime
                .archive_held
                .insert(archive.to_path_buf(), held);
            return;
        };
        let (mut pending, mut stranded) = (Vec::new(), Vec::new());
        for (inner, rel) in held.copies {
            let entry = mount.index.entries.iter().find(|e| e.inner == inner);
            let member = entry.is_some();
            let to = entry.map_or_else(
                || mount.staging_root.join(staging_rel_for(&inner, 0)),
                |e| mount.staging_path(e),
            );
            let from = held.root.join(rel);
            if same_bytes(&from, &to) {
                continue;
            }
            if !move_file(&from, &to) {
                stranded.push(from);
                continue;
            }
            if member {
                mount.journal.replace(&inner);
            } else {
                mount.journal.add(&inner);
            }
            pending.push(inner);
        }
        if let Some(copy) = stranded.first() {
            self.state.flash_error(format!(
                "{} changed while it was written, and couldn't be put back: it is at {}",
                display_name(archive),
                copy.display()
            ));
            return;
        }
        let _ = crate::state::private::remove_tree(&held.root);
        if !pending.is_empty() {
            self.state.flash_info(format!(
                "{} changed while {} was written — pending again",
                pending.join(", "),
                display_name(archive)
            ));
        }
    }

    /// Whether `archive` is being written, saying so when it is.
    pub(super) fn refuse_while_written(&mut self, archive: &Path) -> bool {
        if !self.runtime.archive_writes.contains_key(archive) {
            return false;
        }
        self.say_being_written(archive);
        true
    }

    /// Whether an archive `at` lives inside is being written, saying so when
    /// one is: its re-read empties the tree the copy `at` reads from is in.
    pub(super) fn refuse_inside_written(&mut self, at: &Path) -> bool {
        let Some(outer) = self
            .runtime
            .archive_writes
            .keys()
            .find(|w| at != w.as_path() && at.starts_with(w))
            .cloned()
        else {
            return false;
        };
        self.say_being_written(&outer);
        true
    }

    fn say_being_written(&mut self, archive: &Path) {
        self.state.flash_error(format!(
            "archive: {} is being written — try again once it finishes",
            display_name(archive)
        ));
    }

    /// Whether any of `changes` is to an archive being written, saying so when
    /// one is.
    pub(super) fn refuse_changes_while_written(&mut self, changes: &[PendingChange]) -> bool {
        changes
            .iter()
            .any(|change| self.refuse_while_written(change.archive()))
    }
}

/// Move aside each copy in the staging tree `staging` that isn't as spyc
/// extracted it, whoever changed it and whether or not the write carried it,
/// each file brought in, and each copy an editor has: the re-read is about to
/// empty the tree. A member the write removed has only a change made since to
/// keep. Runs on the re-read's worker right before it empties the tree, so an
/// edit saved after the write landed is held too.
pub(in crate::app) fn hold_edits(late: &LateEdits, staging: &Path) -> Option<Held> {
    let now = on_disk_stats(&late.index, staging);
    let changed = late.index.entries.iter().filter(|e| {
        now.get(&e.inner).is_some_and(|stat| {
            let edited = late.recorded.get(&e.inner) != Some(stat);
            if late.journal.is_deleted(&e.inner) {
                edited && late.planned.get(&e.inner) != Some(stat)
            } else {
                edited || late.editing.contains(&e.inner)
            }
        })
    });
    let added = late.journal.additions().map(|a| (a, PathBuf::from(a)));
    let held: Vec<(String, PathBuf)> = changed
        .map(|e| (e.inner.as_str(), e.staging_rel()))
        .chain(added)
        .map(|(inner, rel)| (late.journal.effective(inner), rel))
        .collect();
    let root = sibling_of(staging, "held").filter(|_| !held.is_empty())?;
    let copies = held
        .into_iter()
        .filter(|(_, rel)| move_file(&staging.join(rel), &root.join(rel)))
        .collect();
    Some(Held {
        archive: late.index.archive.clone(),
        root,
        copies,
    })
}

/// Put each copy `held` whose bytes the archive now has, read again at `read`
/// as `index`, back in the staging tree `staging` as spyc's own copy, leaving
/// the edits the write didn't carry held. Returns each one's stat from before
/// its bytes were compared: a write to it since then is a change.
pub(in crate::app) fn put_back_carried(
    held: &mut Held,
    read: &Path,
    index: &ArchiveIndex,
    staging: &Path,
) -> Vec<(String, StagedStat)> {
    let mut back = Vec::new();
    let root = &held.root;
    held.copies.retain(|(inner, rel)| {
        let from = root.join(rel);
        let (Some(entry), Ok(seen)) = (index.get(inner), crate::state::private::look(&from)) else {
            return true;
        };
        let to = staging.join(entry.staging_rel());
        if !carried(&from, read, entry, &to) || !move_file(&from, &to) {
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

/// Whether the archive at `read` has the bytes of the copy `from` as
/// `entry`: a compressed tar's were just extracted to `to`, and another
/// archive's are read from it, no more of them than the copy has.
fn carried(from: &Path, read: &Path, entry: &IndexEntry, to: &Path) -> bool {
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
fn move_file(from: &Path, to: &Path) -> bool {
    to.parent()
        .is_some_and(|dir| crate::state::private::make_dir(dir).is_ok())
        && crate::state::private::rename(from, to).is_ok()
}

/// Whether the staged files `a` and `b` both exist and hold the same
/// bytes, each looked at and read through the held state root.
fn same_bytes(a: &Path, b: &Path) -> bool {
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
