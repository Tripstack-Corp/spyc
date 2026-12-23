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

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::display_name;
use super::held::{HeldCopy, LateEdits, ReadBack, move_file, same_bytes};
use crate::app::App;
use crate::app::archive_ops::ArchiveOutcome;
use crate::app::archive_route::PendingChange;
use crate::archive::Change;
use crate::archive::index::staging_rel_for;
use crate::archive::journal::StagedStats;
use crate::archive::write::Sums;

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

    /// The write of `archive` landed, having taken `sums`: it is over, and its
    /// mount is dropped for the re-read, which is handed what it needs to hold
    /// the changed copies aside. Until the mount has them back they count as
    /// unwritten (`Runtime::archive_held`).
    pub(super) fn end_write(&mut self, archive: &Path, sums: Sums) -> Option<Arc<ReadBack>> {
        let planned = self.runtime.archive_writes.remove(archive);
        self.runtime.staging_watches.remove(archive);
        let mut mount = self.state.mounts.take(archive)?;
        let mut editing = std::mem::take(&mut mount.editing);
        editing.extend(self.in_editors(archive));
        self.part_editor_copies(&mount);
        let late = LateEdits {
            index: mount.index,
            journal: mount.journal,
            planned: planned?,
            recorded: mount.staged,
            editing,
            sums,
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
        *outcome
    }

    /// Put back the edits held aside for `archive` now that it has been read
    /// again, each pending as a change to it, and say so. After a re-read that
    /// failed they waited for a later mount, which compared nothing: one that
    /// matches what that mount extracted is dropped. The new tree's list of
    /// unwritten changes is written before they are in it, so that a spyc
    /// killed here leaves each to the next start, held or in a listed tree.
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
        let place = |copy: &HeldCopy| {
            let entry = mount.index.entries.iter().find(|e| e.inner == copy.inner);
            let to = entry.map_or_else(
                || mount.staging_root.join(staging_rel_for(&copy.inner, 0)),
                |e| mount.staging_path(e),
            );
            (entry.is_some(), to)
        };
        let back: Vec<(HeldCopy, bool, PathBuf)> = (held.copies.drain(..))
            .map(|copy| {
                let (member, to) = place(&copy);
                (copy, member, to)
            })
            .filter(|(copy, _, to)| !same_bytes(&held.root.join(&copy.rel), to))
            .collect();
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
                mount.journal.add(&copy.inner);
            }
            pending.push(copy.inner);
        }
        if let Some(copy) = held.copies.first() {
            self.state.flash_error(format!(
                "{} changed while it was written, and couldn't be put back: it is at {}",
                display_name(archive),
                held.root.join(&copy.rel).display()
            ));
            reading.give_back(held);
            self.runtime
                .archive_held
                .insert(archive.to_path_buf(), reading);
            return;
        }
        held.delete_copies();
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
