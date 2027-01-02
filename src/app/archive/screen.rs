//! The App half of the archive screen. `run_effects` passes every outgoing
//! effect through [`App::screen_archive_effect`], which mounts what the effect
//! needs and then acts on `archive_route::route_archive_effect`'s verdict: pass
//! it through, extract first, refuse, unmount, or record a pending change.

use std::path::{Path, PathBuf};

use super::edits::let_changes_go;
use super::extracted::Tree;
use super::{archive_ancestor_of, display_name, set_aside};
use crate::app::archive_ops::{ArchiveOp, MaterializeThen, Unread};
use crate::app::archive_route::{PendingChange, rewrite_paths, taken_away, told_of_unread};
use crate::app::file_ops::{FileOp, with_yes, without_yes};
use crate::app::graveyard_ops::GraveyardOp;
use crate::app::inventory_ops::InventoryOp;
use crate::app::state::worked_on::WorkedOn;
use crate::app::{App, Effect};
use crate::archive::read::print::Origin;
use crate::fs::ops::May;

impl App {
    /// Run an outgoing effect past the archive screen.
    ///
    /// `Some` means execute it; `None` means it was held back for extraction (or
    /// refused), and the drain will bring it round again once the bytes exist.
    /// Two questions, in order: does this effect want an archive mounted before it
    /// can run at all, and does it name something inside one that already is?
    pub(in crate::app) fn screen_archive_effect(&mut self, effect: Effect) -> Option<Effect> {
        self.state.folders.screened = self.take_work_of(&effect);
        let (effect, may) = without_yes(effect);
        let screened = self.mount_and_retry(effect, may.as_ref());
        let screened = screened.map(|effect| with_yes(effect, may));
        let Some(on) = self.state.folders.screened.take() else {
            return screened;
        };
        match &screened {
            // Its picks go as it starts (`App::spawn_file_op`), or have gone for a removal,
            // and come back if it fails.
            Some(effect) => match works_on(effect) {
                Some(files) => self.state.folders.work.expect(&files, on),
                None => {
                    self.state.unpick_worked_on(on);
                }
            },
            // Refused.
            None => self.pick_again(&on),
        }
        screened
    }

    /// What `effect` works on, if it is a copy, a move or a removal of picks.
    fn take_work_of(&mut self, effect: &Effect) -> Option<WorkedOn> {
        self.state.folders.work.take(&works_on(effect)?)
    }

    /// `effect` won't run: what it was of is picked as before.
    pub(in crate::app) fn drop_effect(&mut self, effect: &Effect) {
        if let Some(on) = self.take_work_of(effect) {
            self.pick_again(&on);
        }
    }

    /// The archive nobody has mounted that `path` is, or is a place in.
    pub(in crate::app) fn unmounted_archive_of(&self, path: &Path) -> Option<PathBuf> {
        // An already-mounted path is served from the index by `chdir_into_mount`.
        if !self.state.active_project().config.archive.enable
            || self.state.mounts.contains(path)
            || crate::remote::far_path::is_far(path)
        {
            return None;
        }
        // The names in the path are looked at before the disk is, which a slow
        // folder may be on. A real directory is a real directory.
        let (archive, _inner) = archive_ancestor_of(path).filter(|_| !path.is_dir())?;
        Some(archive)
    }

    /// Hold back a `ChangeDir` that names a place inside an archive nobody has
    /// mounted, and mount it first.
    ///
    /// Every way of landing on a path goes through this effect — a mark, a harpoon
    /// slot, a restored session, `navigate_to`, `J` — so doing it here means none
    /// of them has to know that a path can name a place inside a file. The mount
    /// carries the original effect and re-issues it, which is how the cursor
    /// target and the message survive the round trip.
    pub(super) fn mount_and_retry(&mut self, effect: Effect, may: Option<&May>) -> Option<Effect> {
        let Effect::ChangeDir { path, .. } = &effect else {
            return self.screen_mount_paths(effect, may);
        };
        let Some(archive) = self.unmounted_archive_of(path) else {
            return self.screen_mount_paths(effect, may);
        };
        self.request_mount_then(&archive, false, Some(Box::new(effect)))
            .into_iter()
            .next()
    }

    /// The member/container screen proper: [`route_archive_effect`]'s verdict. The user
    /// said yes to replacing what `may` has.
    fn screen_mount_paths(&mut self, effect: Effect, may: Option<&May>) -> Option<Effect> {
        use crate::app::archive_route::{ArchiveSink, route_archive_effect};
        if self.refuse_taking_copied(&effect)
            || self.refuse_taking_changes(&effect)
            || self.refuse_in_closed(&self.folders_of(&effect))
        {
            return None;
        }
        let staged_check = |p: &Path| {
            self.state
                .mounts
                .lister_of(p)
                .and_then(|(mount, _)| mount.bytes_at(p))
                .is_some_and(|bytes| bytes.exists())
        };
        let inventory_names = |ids: &[String]| -> Vec<String> {
            self.state
                .inventory
                .items()
                .filter(|item| ids.contains(&item.id))
                .map(|item| item.filename.clone())
                .collect()
        };
        // The one fs question the pure router can't answer for itself: a copy-in
        // source that is a directory can't round-trip through the journal.
        let is_dir = |p: &Path| p.is_dir();
        let asked = match &effect {
            Effect::FileOp(op @ FileOp::Copy { dest, .. }) if self.state.mounts.contains(dest) => {
                op.as_asked()
            }
            _ => None,
        };
        match route_archive_effect(
            effect,
            &self.state.mounts,
            &staged_check,
            &inventory_names,
            &is_dir,
        ) {
            ArchiveSink::PassThrough(effect) => Some(effect),
            ArchiveSink::TakeOut(effect) => Some(self.copy_out(effect)),
            ArchiveSink::Refuse(why) => {
                self.state.flash_error(why);
                None
            }
            // Replaced, not spawned: the op goes back into the same effect list
            // the executor is already walking, so there is one path to the worker
            // and the screen stays a rewriter.
            ArchiveSink::Materialize { members, then } => {
                self.extraction_effect(&members, MaterializeThen::Retry(then))
            }
            // The archive file itself is going away, and its mount has to go with it.
            ArchiveSink::UnmountFirst { archives, effect } => {
                self.unmount_first(&archives, *effect, may)
            }
            ArchiveSink::Record(changes) => {
                if !self.refuse_changes_while_written(&changes) {
                    // An edit from before a removal goes with the member.
                    self.scan_archive_edits();
                    self.record_pending(changes);
                    if let Some(on) = self.state.folders.screened.take() {
                        self.state.unpick_worked_on(on);
                    }
                }
                None
            }
            // Bringing a file in needs its bytes somewhere before the repack can
            // read them, so the rewritten op runs *and* the change is recorded.
            ArchiveSink::RewriteAndRecord { effect, changes } => {
                if self.refuse_changes_while_written(&changes)
                    || self.asks_of_members(asked, may, &changes)
                {
                    return None;
                }
                for dir in self.staged_dirs(&changes) {
                    if let Err(e) = crate::state::private::make_dir(&dir) {
                        self.state
                            .flash_error(format!("archive: staging {}: {e:#}", dir.display()));
                        return None;
                    }
                }
                self.record_pending(changes);
                Some(*effect)
            }
        }
    }

    /// `effect` takes `archives` away: their mounts go first. A move on disk asks before
    /// that where it would replace a file, as a no leaves them open. One of an archive open
    /// in another is a change to that one, and replaces no file.
    fn unmount_first(
        &mut self,
        archives: &[PathBuf],
        effect: Effect,
        may: Option<&May>,
    ) -> Option<Effect> {
        let mut taken = taken_away(&effect).into_iter();
        let is_inside = taken.any(|at| self.state.mounts.lists(at));
        if may.is_none() && !is_inside && matches!(effect, Effect::FileOp(_)) {
            let read_inside = archives.iter().any(|at| self.refuse_while_read_inside(at));
            return (!read_inside).then_some(effect);
        }
        if !self.unmount_taken(archives) {
            return None;
        }
        // One open in another archive is now a plain member of it.
        self.screen_mount_paths(effect, may)
    }

    /// The folders a copy, a move or a put reads from and writes in. A place to write
    /// at may be a folder itself, which is what one being read again is.
    fn folders_of(&self, effect: &Effect) -> Vec<PathBuf> {
        let (read, written) = match effect {
            Effect::FileOp(op) => {
                let written = match op {
                    FileOp::Copy { dest, .. } | FileOp::Move { dest, .. } => vec![dest.as_path()],
                    FileOp::RenameEach { pairs, .. } => {
                        pairs.iter().map(|(_, dest)| dest.as_path()).collect()
                    }
                    _ => return Vec::new(),
                };
                (op.reads().unwrap_or_default(), written)
            }
            Effect::Inventory(InventoryOp::Put { dest_dir, .. }) => return vec![dest_dir.clone()],
            _ => return Vec::new(),
        };
        let again = |at: &&&Path| self.state.mounts.read_again_at(at).is_some();
        let folders = written.iter().filter(again).copied();
        let above = read.iter().chain(&written).filter_map(|at| at.parent());
        let mut folders: Vec<PathBuf> = folders.chain(above).map(Path::to_path_buf).collect();
        folders.dedup();
        folders
    }

    /// Whether `effect` takes away an archive that files are still copied out of, or a
    /// folder or an archive one is in, saying so when it does: the copy reads it there.
    fn refuse_taking_copied(&mut self, effect: &Effect) -> bool {
        let taken = taken_away(effect);
        let copies = &self.runtime.archive_shared.copied_out;
        let Some(archive) = copies.running(|at| taken.iter().any(|p| at.starts_with(p))) else {
            return false;
        };
        self.state.flash_error(format!(
            "{}: try again once the copy out of it has ended",
            display_name(&archive)
        ));
        true
    }

    /// Whether `effect` takes away an archive with unwritten changes, or a folder or
    /// an archive one is in, saying so when it does: the changes would have nothing
    /// to be written into. The innermost is named, which has to be written first.
    fn refuse_taking_changes(&mut self, effect: &Effect) -> bool {
        let taken = taken_away(effect);
        let goes = |at: &Path| taken.iter().any(|p| at.starts_with(p));
        if !self.state.mounts.iter().any(|m| goes(m.archive())) {
            return false;
        }
        self.scan_archive_edits();
        let changed = (self.state.mounts.iter())
            .filter(|m| goes(m.archive()) && self.mount_is_dirty(m.archive()))
            .max_by_key(|m| m.depth)
            .map(|m| display_name(m.archive()));
        let Some(changed) = changed else {
            return false;
        };
        self.state.flash_error(format!(
            "{changed}: unwritten changes; :archive write or :archive discard first"
        ));
        true
    }

    /// Drop the mounts of `archives`, none of which has changes. Returns false, saying
    /// so, while one inside them is being read: it would open without its outer one.
    fn unmount_taken(&mut self, archives: &[PathBuf]) -> bool {
        if archives.iter().any(|at| self.refuse_while_read_inside(at)) {
            return false;
        }
        for archive in archives {
            // Cleaning its tree is an effect, and the one effect the screen returns is
            // the user's: teardown collects it. A yank or a pipe that still runs reads
            // from it, so it stays in place until that has to be free
            // ([`Self::free_place`]).
            if let Some(mount) = self.state.mounts.take(archive) {
                let left = &mut self.runtime.archive_shared.left;
                left.in_place.push(Tree::of_taken(&mount));
                self.state.mounts.defer_cleanup(mount.staging_root);
            }
        }
        true
    }

    /// Another archive is to be read into the staging tree `root`: one that an archive
    /// taken from that path left there is moved aside, or it would be read as the new
    /// one's. It goes once that has opened ([`Self::clean_left`]).
    pub(super) fn free_place(&mut self, root: &Path) {
        if !self.state.mounts.take_cleanup(root) {
            return;
        }
        let left = &mut self.runtime.archive_shared.left;
        let mut tree = left
            .in_place
            .extract_if(.., |tree| tree.root == root)
            .last();
        let Some(aside) = set_aside(root.to_path_buf()) else {
            return;
        };
        // One that can't be moved is where the new one's files go too.
        if aside != root
            && let Some(mut tree) = tree.take()
        {
            tree.root.clone_from(&aside);
            left.aside.push(tree);
        }
        // Whatever stays goes as spyc quits.
        self.state.mounts.defer_cleanup(aside);
    }

    /// Clean up the trees that were moved out of a new archive's place.
    pub(super) fn clean_left(&mut self) -> Option<Effect> {
        let trees = std::mem::take(&mut self.runtime.archive_shared.left.aside);
        (!trees.is_empty()).then_some(Effect::Archive(ArchiveOp::CleanLeft { trees }))
    }

    /// The extraction op for a batch of members, to run in place of the effect
    /// that wanted them.
    fn extraction_effect(&mut self, members: &[PathBuf], then: MaterializeThen) -> Option<Effect> {
        let (mount, _) = (members.first()).and_then(|p| self.state.mounts.lister_of(p))?;
        let from = Origin::of(&mount.index);
        let staging_root = mount.staging_root.clone();
        let entries: Vec<(PathBuf, crate::archive::IndexEntry)> = members
            .iter()
            .filter_map(|p| mount.entry_at(p).map(|e| (p.clone(), e.clone())))
            .collect();
        let readable = entries.iter().any(|(_, entry)| entry.readable);
        if entries.is_empty() || !(readable || then.goes_on_without(entries.len())) {
            self.state
                .flash_error("archive: nothing readable in the selection");
            return None;
        }
        self.state.flash_progress(format!(
            "extracting {}…",
            crate::words::counted(entries.len(), "item")
        ));
        Some(Effect::Archive(ArchiveOp::MaterializeMany {
            from,
            entries,
            staging_root,
            then,
            placed: self.runtime.archive_shared.placed.clone(),
        }))
    }

    /// The work on the user's files that waits for `op`, in words.
    pub(super) fn named_wait(&self, op: &ArchiveOp) -> Option<String> {
        let ArchiveOp::MaterializeMany { then, .. } = op else {
            return None;
        };
        match then {
            MaterializeThen::Retry(effect) => match &**effect {
                Effect::Inventory(op) => Some(self.named_inventory_op(op)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Do `then` with the members that were extracted.
    pub(super) fn do_after_extraction(
        &mut self,
        staged: Vec<(PathBuf, PathBuf)>,
        unread: Vec<Unread>,
        then: MaterializeThen,
    ) -> Vec<Effect> {
        for (_, real) in &staged {
            self.record_staged(real);
        }
        match then {
            MaterializeThen::Retry(effect) => {
                let nowhere = unread.iter().map(|un| (un.member.clone(), un.at.clone()));
                let at = staged.into_iter().chain(nowhere).collect();
                vec![told_of_unread(rewrite_paths(*effect, &at), &unread)]
            }
            // Opening and editing act on one member, so a batch acts on the
            // first: the paths that produce these carry exactly one.
            then => match staged.first() {
                Some((_, real)) => self.do_after_materialize(then, real),
                None => Vec::new(),
            },
        }
    }

    /// The directories the additions and replacements among `changes` are
    /// staged in, to create before the op that writes them runs: the copy and
    /// inventory workers write into a directory, they don't make one, and a
    /// member never read has no directory in staging yet.
    fn staged_dirs(&self, changes: &[PendingChange]) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = changes
            .iter()
            .filter_map(|change| match change {
                PendingChange::Add { archive, place, .. } => {
                    let mount = self.state.mounts.get(archive)?;
                    let bytes = mount.staging_root.join(place);
                    bytes.parent().map(Path::to_path_buf)
                }
                PendingChange::Replace { archive, inner } => {
                    let mount = self.state.mounts.get(archive)?;
                    let bytes = mount.staging_root.join(mount.place_of(inner));
                    bytes.parent().map(Path::to_path_buf)
                }
                PendingChange::Delete { .. } | PendingChange::Rename { .. } => None,
            })
            .collect();
        dirs.sort_unstable();
        dirs.dedup();
        dirs
    }

    /// Fold recorded changes into the mounts' journals.
    fn record_pending(&mut self, changes: Vec<PendingChange>) {
        let mut deleted = 0usize;
        let mut renamed = 0usize;
        let mut added = 0usize;
        let mut replaced = 0usize;
        for change in changes {
            match change {
                PendingChange::Delete { archive, inner } => {
                    // Deleting a file the user brought in un-adds it: the archive
                    // never held it, so its staged bytes are the only copy and
                    // leaving them behind would collide with a second put.
                    let staged = self
                        .state
                        .mounts
                        .get(&archive)
                        .filter(|mount| mount.journal.is_addition(&inner))
                        .map(|mount| mount.staging_root.join(mount.journal.place_of(&inner)));
                    if let Some(mount) = self.state.mounts.get_mut(&archive) {
                        let at = mount.staging_root.join(mount.place_of(&inner));
                        self.runtime.archive_shared.copies.let_go(&at);
                        if staged.is_some() {
                            mount.forget_addition(&inner);
                        } else {
                            let_changes_go(mount, &inner);
                            mount.journal.delete(inner);
                        }
                        deleted += 1;
                    }
                    if let Some(staged) = staged {
                        let _ = crate::state::private::remove(&staged);
                    }
                }
                PendingChange::Rename { archive, from, to } => {
                    if let Some(mount) = self.state.mounts.get_mut(&archive) {
                        mount.journal.rename(from, to);
                        renamed += 1;
                    }
                }
                // A file copied in over one copied in before, or over a member
                // replaced before, is still the one change.
                PendingChange::Add {
                    archive,
                    inner,
                    place,
                } => {
                    if let Some(mount) = self.state.mounts.get_mut(&archive) {
                        if mount.journal.is_addition(&inner) {
                            replaced += 1;
                        } else {
                            mount.journal.add_at(inner, place);
                            added += 1;
                        }
                    }
                }
                PendingChange::Replace { archive, inner } => {
                    if let Some(mount) = self.state.mounts.get_mut(&archive) {
                        if !mount.journal.is_replaced(&inner) {
                            mount.journal.replace(inner);
                        }
                        replaced += 1;
                    }
                }
            }
        }
        if deleted + renamed + added + replaced == 0 {
            return;
        }
        self.state.refresh_listing();
        self.state.show_mounts();
        let what = [
            (deleted, "removed"),
            (renamed, "renamed"),
            (added, "added"),
            (replaced, "replaced"),
        ]
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, verb)| format!("{n} {verb}"))
        .collect::<Vec<_>>()
        .join(", ");
        // Un-adding the last pending addition leaves nothing to write back, so
        // pointing at `:archive write` would name a no-op.
        let touched: Vec<PathBuf> = self
            .state
            .mounts
            .iter()
            .map(|m| m.archive().to_path_buf())
            .collect();
        let still_dirty = touched.iter().any(|a| self.mount_is_dirty(a));
        self.state.flash_info(if still_dirty {
            format!("{what}; :archive write applies it")
        } else {
            what
        });
    }
}

/// The files `effect` copies, moves or removes; `None` for any other.
fn works_on(effect: &Effect) -> Option<Vec<&Path>> {
    match effect {
        Effect::FileOp(op) => op.reads(),
        Effect::Graveyard(GraveyardOp::Archive { paths }) => {
            Some(paths.iter().map(PathBuf::as_path).collect())
        }
        _ => None,
    }
}
