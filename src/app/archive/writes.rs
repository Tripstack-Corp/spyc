//! A write in flight owns its archive. Each write re-reads the archive once it
//! lands, emptying the staging tree first, and clears the journal, so while
//! one runs a second write, a delete, rename or file put into that archive, a
//! discard, an unmount, and a mount of an archive inside it are refused rather
//! than lost. An edit saved to an extracted copy can't be refused, since an
//! editor or an agent saves it outside spyc's ops, at any moment of the write.
//!
//! So the re-read, on its worker, holds every changed copy aside before it
//! empties the tree ([`ReadBack::hold_copies`]), and once it has read the archive
//! compares each with the bytes the archive now has for that member
//! ([`ReadBack::put_back_carried`]). The same bytes: the write carried them,
//! and the copy goes back as spyc's own, so a later save to it is noticed.
//! Other bytes: an edit the write didn't carry, put back pending
//! ([`App::restore_late_edits`]). A copy's size and time never decide that it
//! was written.
//!
//! A copy saved in the new tree while the archive is read is held like those,
//! before the extracted members are put there ([`ReadBack::fill`]). One saved
//! once they are is told by its size and time: it isn't as spyc extracted it
//! ([`super::extracted`]). It is pending once the mount lands, and an edit held
//! from before doesn't go over it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::display_name;
use super::edits::stat_file;
use super::extracted::saved_since;
use super::given::{added_again, is_saved, named_in_another_case};
use super::held::{HeldCopy, LateEdits, ReadBack, move_file, same_bytes};
use crate::app::App;
use crate::app::archive_ops::ArchiveOutcome;
use crate::app::archive_route::PendingChange;
use crate::archive::Change;
use crate::archive::index::{STAGING_RESERVED, inner_of_staged};
use crate::archive::journal::StagedStats;
use crate::archive::mount::ArchiveMount;
use crate::archive::write::Sums;
use crate::fs::ops::{Apart, Copies, copy_tree_by};
use crate::state::private;

/// Each file being copied into an archive, or whose copy ended and is still to
/// be settled ([`App::settle_copies_in`]). A write reads what is there of a file,
/// so it is refused until then.
#[derive(Debug, Clone, Default)]
pub struct CopiesIn(Arc<Mutex<Vec<Coming>>>);

/// A file on its way to `at` in the tree `staging`, in the copy `copy`.
#[derive(Debug)]
struct Coming {
    copy: u64,
    staging: PathBuf,
    at: PathBuf,
    ended: bool,
    /// The file is at `at`: this copy brought it, or it was there before. One
    /// found there otherwise may be of a name that differs only by case.
    there: bool,
}

/// One running copy, until it drops, a panic's unwind included.
#[must_use = "the copy counts as running only while this is held"]
pub struct CopyIn {
    copies: CopiesIn,
    copy: u64,
    /// A folder in the staging tree where each file is made.
    apart: PathBuf,
    /// The archive's name.
    pub(in crate::app) archive: String,
}

impl CopiesIn {
    fn lock(&self) -> MutexGuard<'_, Vec<Coming>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn has(&self, staging: &Path) -> bool {
        self.lock().iter().any(|file| file.staging == staging)
    }

    /// The files on their way to the staging tree `staging` that aren't there whole.
    pub(super) fn coming_to(&self, staging: &Path) -> Vec<PathBuf> {
        let coming = |f: &&Coming| f.staging == staging && !f.there;
        let files = self.lock();
        let found = files.iter().filter(coming).map(|f| f.at.clone()).collect();
        drop(files);
        found
    }

    /// The user took back what is at `at` in a staging tree, a file or a folder:
    /// nothing is copied there any more.
    pub(super) fn let_go(&self, at: &Path) {
        self.lock().retain(|file| !file.at.starts_with(at));
    }

    /// The files whose copy ended, but for those another still copies. A file one
    /// copy brought is there for each other copy of it.
    fn take_ended(&self) -> Vec<Coming> {
        let mut files = self.lock();
        let there: Vec<PathBuf> = (files.iter().filter(|f| f.there))
            .map(|f| f.at.clone())
            .collect();
        for file in files.iter_mut() {
            file.there |= there.contains(&file.at);
        }
        let (mut ended, running): (Vec<_>, Vec<_>) = files.drain(..).partition(|f| f.ended);
        ended.retain(|file| !running.iter().any(|other| other.at == file.at));
        *files = running;
        ended
    }
}

impl CopyIn {
    /// Copy each file to its place in the staging tree. It is made apart and
    /// moved there whole, so a copy that fails leaves what was there. Each that is
    /// there is added to `arrived`.
    pub(in crate::app) fn copy(
        &self,
        files: &[(PathBuf, PathBuf)],
        arrived: &mut Vec<PathBuf>,
    ) -> Result<(), String> {
        let sources: Vec<&Path> = files.iter().map(|(from, _)| from.as_path()).collect();
        let mut copies = Copies::of(&sources, Apart::unlocked(), "copy");
        for (i, (from, at)) in files.iter().enumerate() {
            let name = at.file_name().unwrap_or_default();
            self.copy_one(from, at, &self.apart.join(name), &mut copies)
                .map_err(|e| {
                    let more = match files.len() - i - 1 {
                        0 => String::new(),
                        n => format!(" and {n} more"),
                    };
                    let (name, archive) = (name.to_string_lossy(), &self.archive);
                    format!("{name}{more} not copied into {archive}: {e}")
                })?;
            arrived.push(from.clone());
        }
        Ok(())
    }

    fn copy_one(
        &self,
        from: &Path,
        at: &Path,
        made: &Path,
        copies: &mut Copies,
    ) -> std::io::Result<()> {
        // An archive closed since has no staging tree, and gets none back.
        private::look(at.parent().unwrap_or(at))?;
        private::make_dir(&self.apart)?;
        copy_tree_by(from, made, copies)?;
        let mut files = self.copies.lock();
        let mut coming = files.iter_mut();
        if let Some(file) = coming.find(|f| f.copy == self.copy && f.at == at) {
            private::rename(made, at)?;
            file.there = true;
        }
        drop(files);
        Ok(())
    }

    /// The files at `places` were put there whole.
    pub(in crate::app) fn brought(&self, places: &[PathBuf]) {
        for file in self.copies.lock().iter_mut() {
            file.there |= file.copy == self.copy && places.contains(&file.at);
        }
    }
}

impl Drop for CopyIn {
    fn drop(&mut self) {
        let _ = private::remove_tree(&self.apart);
        for file in self.copies.lock().iter_mut() {
            file.ended |= file.copy == self.copy;
        }
    }
}

impl App {
    /// A copy to `dest` starts, of a file to each of `places`, and runs until what
    /// this returns drops. `None` when that is in no archive.
    pub(in crate::app) fn copy_in(
        &self,
        dest: &Path,
        places: impl FnOnce() -> Vec<PathBuf>,
    ) -> Option<CopyIn> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut mounts = self.state.mounts.iter();
        let mount = mounts.find(|mount| dest.starts_with(&mount.staging_root))?;
        let (staging, copy) = (&mount.staging_root, NEXT.fetch_add(1, Ordering::Relaxed));
        let copies = self.runtime.archive_shared.copies.clone();
        // A file brought in before has its record, and a new one gets its own only
        // once its copy landed (`App::record_staged_additions`).
        let recorded = |at: &Path| {
            let rel = at.strip_prefix(staging).ok().map(inner_of_staged);
            let inner = rel.and_then(Path::to_str);
            inner.is_some_and(|inner| mount.staged.contains_key(inner))
        };
        copies.lock().extend(places().into_iter().map(|at| Coming {
            copy,
            staging: staging.clone(),
            there: recorded(&at),
            at,
            ended: false,
        }));
        Some(CopyIn {
            copies,
            copy,
            apart: staging.join(STAGING_RESERVED).join(format!("copy-{copy}")),
            archive: display_name(mount.archive()),
        })
    }

    /// Of each copy into an archive that ended, a file it didn't bring is no
    /// longer one to add, nor a change to the member it was to go over.
    pub(in crate::app) fn settle_copies_in(&mut self) {
        let shared = &self.runtime.archive_shared;
        let ended = shared.copies.take_ended();
        if ended.is_empty() {
            return;
        }
        for file in ended {
            let Coming {
                staging, at, there, ..
            } = file;
            let mounts = &mut self.state.mounts;
            let archive = mounts.iter().find(|m| m.staging_root == staging);
            let archive = archive.map(|m| m.archive().to_path_buf());
            let Some(mount) = archive.and_then(|archive| mounts.get_mut(&archive)) else {
                continue;
            };
            let rel = at.strip_prefix(&staging).unwrap_or(&at);
            let added = mount.journal.addition_at(rel).map(str::to_string);
            let found = private::look(&at)
                .ok()
                .filter(|found| there || named_in_another_case(mount, rel, found.ino()).is_none());
            if let Some(added) = added {
                if found.is_none() {
                    mount.journal.forget_addition(&added);
                    mount.staged.remove(&added);
                }
            } else if let Some(inner) = mount.placed_at(rel).map(|entry| entry.inner.clone())
                && !found.is_some_and(|found| {
                    let now = stat_file(&at);
                    found.is_link()
                        || now.is_some_and(|now| is_saved(mount, &inner, &now, &shared.placed))
                })
            {
                mount.journal.forget_replacement(&inner);
            }
        }
        self.state.show_mounts();
    }

    /// Whether a file is still being copied into `archive`, saying so when one
    /// is.
    pub(super) fn refuse_while_copied_into(&mut self, archive: &Path) -> bool {
        self.settle_copies_in();
        let copies = &self.runtime.archive_shared.copies;
        let mount = self.state.mounts.get(archive);
        if !mount.is_some_and(|mount| copies.has(&mount.staging_root)) {
            return false;
        }
        self.state.flash_error(format!(
            "archive: a file is still being copied into {} — try again once it finishes",
            display_name(archive)
        ));
        true
    }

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

    /// The write of `archive` landed, having taken `sums`: it is over, and its
    /// mount is dropped for the re-read, which is handed what it needs to hold
    /// the changed copies aside. Until the mount has them back they count as
    /// unwritten (`Runtime::archive_held`).
    pub(super) fn end_write(&mut self, archive: &Path, sums: Sums) -> Option<Arc<ReadBack>> {
        let planned = self.runtime.archive_writes.remove(archive);
        self.runtime.staging_watches.remove(archive);
        let mut mount = self.state.mounts.take_to_read_again(archive)?;
        let mut editing = std::mem::take(&mut mount.editing);
        editing.extend(self.in_editors(archive));
        self.part_editor_copies(archive);
        let late = LateEdits {
            index: mount.index,
            journal: mount.journal,
            planned: planned?,
            recorded: mount.staged,
            editing,
            sums,
            given: mount.given,
        };
        // The list beside the tree goes once the copies are held, on the worker.
        self.runtime.handover_state.unwritten.unlist(archive);
        let reading = Arc::new(ReadBack::of_write(mount.staging_root, late));
        let before = (self.runtime.archive_held).insert(archive.to_path_buf(), reading.clone());
        // Copies an earlier re-read couldn't put back.
        if let Some(held) = before.and_then(|before| before.take_copies()) {
            self.keep_held(archive, &held);
        }
        Some(reading)
    }

    /// Unwrap the outcome of a re-read after a write. One that held nothing the
    /// archive doesn't have is over; else the edits wait in
    /// `Runtime::archive_held` for the mount it, or a later read, lands.
    pub(super) fn end_read_back(&mut self, outcome: ArchiveOutcome) -> ArchiveOutcome {
        let ArchiveOutcome::ReadBack { archive, outcome } = outcome else {
            return outcome;
        };
        let held = &mut self.runtime.archive_held;
        if held
            .get(&archive)
            .is_some_and(|reading| reading.holds_none())
        {
            held.remove(&archive);
        }
        if !matches!(*outcome, ArchiveOutcome::Mounted { .. }) {
            self.state.mounts.end_reading_again(&archive);
        }
        *outcome
    }

    /// The re-read of `reading` ended, its outcome applied: what was saved in the
    /// new tree meanwhile is entered in the mount's journal and in its list,
    /// and only then do the tree's own files go unlisted.
    pub(super) fn end_new_tree(&mut self, reading: &ReadBack) {
        self.settle_archive_edits();
        self.settle_unwritten_notes();
        reading.end_tree();
    }

    /// Put back the edits held aside for `archive` now that it has been read
    /// again, each pending as a change to it, and say so. After a re-read that
    /// failed they waited for a later mount, which compared nothing: one that
    /// matches what that mount extracted is dropped. One of a member saved again
    /// in the new tree is an earlier save, and is kept in a folder of its own.
    /// The new tree's list of unwritten changes is written before they are in
    /// it, so that a spyc killed here leaves each to the next start, held or in
    /// a listed tree.
    pub(super) fn restore_late_edits(&mut self, archive: &Path) {
        let Some(mount) = self.state.mounts.get_mut(archive) else {
            return;
        };
        let Some(reading) = self.runtime.archive_held.remove(archive) else {
            return;
        };
        let Some(mut held) = reading.take_copies() else {
            return;
        };
        let was = brought_back(mount, &mut held.copies);
        let mut places = mount.places();
        let copies = held.copies.drain(..).map(|copy| {
            let member = mount.index.get(&copy.inner).is_some_and(|_| !copy.gone);
            let to = if copy.gone && copy.earlier {
                copy.rel.clone()
            } else if member {
                mount.place_of(&copy.inner)
            } else {
                places.place(&copy.inner)
            };
            (copy, member, mount.staging_root.join(to))
        });
        let differs = |(copy, _, to): &(HeldCopy, bool, PathBuf)| {
            let at = held.root.join(&copy.rel);
            let same = same_bytes(&at, to);
            if same {
                let _ = crate::state::private::remove(&at);
            }
            !same
        };
        // Held with the later save first.
        let mut placed = std::collections::HashSet::new();
        let (earlier, back): (Vec<_>, Vec<_>) =
            copies.filter(differs).partition(|(copy, _, to)| {
                let put = mount.staged.get(&copy.inner);
                copy.earlier
                    || put.is_some_and(|put| saved_since(to, put))
                    || !placed.insert(copy.inner.clone())
            });
        let changes = back.iter().map(|(copy, member, _)| {
            let inner = copy.inner.clone();
            if *member {
                Change::Replaced { inner }
            } else {
                Change::Added { inner }
            }
        });
        super::kept::list_beside(&mount.staging_root, archive, &changes.collect::<Vec<_>>());
        let mut pending = Vec::new();
        for (copy, member, to) in back {
            if !move_file(&held.root.join(&copy.rel), &to) {
                held.copies.push(copy);
                continue;
            }
            if member {
                mount.journal.replace(&copy.inner);
            } else {
                let place = to.strip_prefix(&mount.staging_root).unwrap_or(&to);
                mount.journal.add_at(&copy.inner, place.to_path_buf());
            }
            pending.push(copy.inner);
        }
        if !pending.is_empty() {
            self.show_additions();
        }
        crate::pause::at("archive.restored");
        let stuck = held.copies.first().map(|copy| held.root.join(&copy.rel));
        held.copies
            .extend(earlier.into_iter().map(|(copy, _, _)| copy));
        if let Some(at) = stuck {
            self.state.flash_error(format!(
                "{} changed while it was written, and couldn't be put back: it is at {}",
                display_name(archive),
                at.display()
            ));
            reading.give_back(held);
            self.runtime
                .archive_held
                .insert(archive.to_path_buf(), reading);
            return;
        }
        let kept = !held.copies.is_empty() && self.keep_held(archive, &held);
        if held.copies.is_empty() {
            held.delete_copies();
        }
        let name = display_name(archive);
        if kept {
            self.state.flash_info(format!(
                "saved more than once while {name} was written: the last save is pending, \
                 an earlier one is kept (:events says where)"
            ));
        } else if let Some((was, inner)) = was.last() {
            self.state.flash_info(added_again(archive, was, inner));
        } else if !pending.is_empty() {
            self.state.flash_info(format!(
                "{} changed while {name} was written — pending again",
                pending.join(", "),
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

/// Name each of `copies` that is of a member `mount`'s archive no longer has as
/// the file to add it is now. Returns those that couldn't have the member's last
/// name, and the one they have.
fn brought_back(mount: &mut ArchiveMount, copies: &mut [HeldCopy]) -> Vec<(String, String)> {
    let mut renamed = Vec::new();
    // An earlier save is kept apart from the archive.
    for copy in copies.iter_mut().filter(|copy| copy.gone && !copy.earlier) {
        let inner = mount.bring_back(&copy.rel, &copy.inner);
        let was = std::mem::replace(&mut copy.inner, inner);
        if was != copy.inner {
            renamed.push((was, copy.inner.clone()));
        }
    }
    renamed
}
