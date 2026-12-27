//! App-layer glue for archive mounts: kicking a mount, applying what the worker
//! sends back, the staging-tree lifecycle, and the `:archive` command.
//!
//! The Model holds the mounts (`state.mounts`) and the pure `archive` crate does
//! the deciding; this is the impure half that talks to the worker and the disk.
//! Mounting and the worker's outcomes live here; the `:archive` verbs are in
//! `command`, the effect screen's App half in `screen`, and staged-edit
//! tracking in `edits`.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use crate::archive::mount::ArchiveMount;
use crate::archive::read::print::Origin;
use crate::archive::{Journal, journal::StagedStats};

use super::archive_ops::{ArchiveOp, ArchiveOutcome, MaterializeThen, mount_notes, undone};
use super::state::ProjectId;
use super::state::folder::{Seek, Want};
use super::{App, Effect, Mode, Prompt, PromptKind};

mod command;
mod copy_out;
mod edits;
mod extracted;
mod given;
mod held;
mod kept;
mod reads;
mod screen;
mod writes;

pub(super) use copy_out::CopyOut;
pub(super) use extracted::Extracted;
pub(super) use given::{Placed, Shared};
pub(super) use held::ReadBack;

use edits::differs;
pub(super) use edits::on_disk_stats;
pub(super) use edits::{EditorCopy, StagingWatch};
#[cfg(test)]
pub(super) use edits::{Seen, staged_stats_taken};
pub(super) use kept::Unwritten;

pub(super) use reads::Joined;
pub(super) use writes::CopyIn;

impl App {
    /// Kick a mount for `path`. `confirmed` is set on the second pass, after the
    /// user answered a size prompt.
    pub(super) fn request_mount(&mut self, path: &Path, confirmed: bool) -> Vec<Effect> {
        self.request_mount_then(path, confirmed, None)
    }

    /// Mount `path`, then run `then` — the held-back effect that wanted a place
    /// inside it. See [`Self::mount_and_retry`].
    pub(super) fn request_mount_then(
        &mut self,
        path: &Path,
        confirmed: bool,
        then: Option<Box<Effect>>,
    ) -> Vec<Effect> {
        // SPYC-TRAP(mount-path-canonical): the key a mount is stored by is the
        // canonical path its row has; another spelling mounts it twice.
        let canonical = crate::paths::canonical_mount_path(path);
        let path = canonical.as_path();
        // Already mounted: step back in rather than reading it again. A re-mount
        // installs a fresh journal, so it would silently discard changes the user
        // hasn't written back — and for a compressed tar it would re-stream the
        // whole archive to learn what it already knows.
        //
        // `get`, not `contains`: a nested archive's path is *inside* the mount
        // above it, so "is this path in a mount" is true before it is mounted at
        // all — and answering it would land the column on a file member's path.
        if self.state.mounts.get(path).is_some() {
            // Already mounted, so whatever was waiting on it can just run.
            if let Some(effect) = then {
                return vec![*effect];
            }
            self.enter_mount(path);
            return Vec::new();
        }
        if self.is_reading(path) {
            self.join_read(path, then);
            return Vec::new();
        }
        let Some(staging_root) = staging_root_for(path) else {
            self.state
                .flash_error("archive: no state directory to stage into");
            return Vec::new();
        };
        let cancel = self.mount_cancel();
        self.start_read(path);
        self.state
            .flash_progress(format!("reading {}…", display_name(path)));
        vec![Effect::Archive(ArchiveOp::Mount {
            path: path.to_path_buf(),
            staging_root,
            limits: self.state.active_project().config.archive.limits(),
            max_entries: self.state.active_project().config.archive.max_entries,
            confirmed,
            cancel,
            then,
            address: None,
            depth: 0,
            reset_staging: false,
            hold: None,
            given: self.state.mounts.given_before(path),
            watch: self.runtime.pane_wake_tx.clone(),
        })]
    }

    /// Mount an archive that lives *inside* another one: `at` is its member path
    /// (where the column browses it), `source` the extracted copy the bytes come
    /// from.
    ///
    /// Each level costs a full copy of that container in the level above's
    /// staging — the bytes have to be a real file before anything can read them —
    /// so `[archive] max_depth` bounds how far this can go.
    pub(super) fn request_nested_mount(
        &mut self,
        at: &Path,
        source: &Path,
        then: Option<Box<Effect>>,
    ) -> Vec<Effect> {
        if self.state.mounts.get(at).is_some() {
            if let Some(effect) = then {
                return vec![*effect];
            }
            self.enter_mount(at);
            return Vec::new();
        }
        if self.refuse_inside_written(at) {
            return Vec::new();
        }
        if self.is_reading(source) {
            self.join_read(source, then);
            return Vec::new();
        }
        // The outer one may have gone while this was extracted, and what is
        // written to this one goes nowhere without it.
        let outer = self.state.mounts.lister_of(at);
        let Some((outer, _)) = outer.filter(|(outer, _)| outer.member_at(at).is_some()) else {
            self.state.flash_error(format!(
                "{} didn't open: the archive it is in was closed meanwhile",
                display_name(at)
            ));
            return Vec::new();
        };
        let depth = outer.depth + 1;
        let max = self.state.active_project().config.archive.max_depth;
        if depth > max {
            self.state.flash_error(format!(
                "archive: {} is {depth} archives deep — [archive] max_depth is {max}",
                display_name(at)
            ));
            return Vec::new();
        }
        // Staging is keyed on the address, so re-entering a nested archive finds
        // the same tree rather than a second copy of it.
        let Some(staging_root) = staging_root_for(at) else {
            self.state
                .flash_error("archive: no state directory to stage into");
            return Vec::new();
        };
        let cancel = self.mount_cancel();
        self.start_read(source);
        self.state
            .flash_progress(format!("reading {}…", display_name(at)));
        vec![Effect::Archive(ArchiveOp::Mount {
            path: source.to_path_buf(),
            staging_root,
            limits: self.state.active_project().config.archive.limits(),
            max_entries: self.state.active_project().config.archive.max_entries,
            confirmed: false,
            cancel,
            then,
            address: Some(at.to_path_buf()),
            depth,
            reset_staging: false,
            hold: None,
            given: self.state.mounts.given_before(at),
            watch: self.runtime.pane_wake_tx.clone(),
        })]
    }

    /// Re-read an archive spyc has just rewritten.
    ///
    /// A repack renumbers a zip's entries and moves a tar's offsets, so every
    /// locator in the old index points at the wrong bytes and the mount has to be
    /// built again from the file on disk. The stale staging tree goes with it —
    /// **in the same op**, because each archive op runs on its own thread and a
    /// separate `Clean` would race the extraction refilling that directory.
    ///
    /// `nested_source` is the staged copy for an archive that lives inside
    /// another one; `None` for a file on disk. `hold` is what the re-read
    /// needs to hold the changed copies aside.
    pub(super) fn request_remount(
        &mut self,
        archive: &Path,
        nested_source: Option<PathBuf>,
        hold: Option<std::sync::Arc<ReadBack>>,
    ) -> Vec<Effect> {
        let Some(staging_root) = staging_root_for(archive) else {
            self.state
                .flash_error("archive: no state directory to stage into");
            return Vec::new();
        };
        let depth = if nested_source.is_some() {
            self.state
                .mounts
                .resolve(archive)
                .map_or(1, |(parent, _)| parent.depth + 1)
        } else {
            0
        };
        let cancel = self.mount_cancel();
        let read = nested_source.unwrap_or_else(|| archive.to_path_buf());
        self.start_read(&read);
        vec![Effect::Archive(ArchiveOp::Mount {
            path: read,
            staging_root,
            limits: self.state.active_project().config.archive.limits(),
            max_entries: self.state.active_project().config.archive.max_entries,
            // Already read once at this size — re-reading it is not a new
            // decision for the user to make.
            confirmed: true,
            cancel,
            then: None,
            address: Some(archive.to_path_buf()),
            depth,
            reset_staging: true,
            hold,
            given: self.state.mounts.given_before(archive),
            watch: self.runtime.pane_wake_tx.clone(),
        })]
    }

    /// A fresh cancel flag for one mount, so a cancel for one can't stop the
    /// next. A streamed mount can run for seconds, and `:archive cancel`
    /// stops the last one the user started; one started in the background,
    /// for a project out of view or closed, keeps its flag to itself.
    fn mount_cancel(&mut self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        if !self.state.in_background {
            self.runtime.archive_shared.cancel = std::sync::Arc::clone(&cancel);
        }
        cancel
    }

    /// Ask the in-flight streamed mount to stop. No-op when nothing is running —
    /// the flag is only read by a live extraction pass.
    pub(super) fn cancel_archive_mount(&self) {
        self.runtime
            .archive_shared
            .cancel
            .store(true, Ordering::Relaxed);
    }

    /// Get a member's bytes onto disk, then do `then`.
    ///
    /// Already staged — from a streamed mount, or a previous read — means acting
    /// immediately; otherwise the extraction rides a worker and `then` happens
    /// when it lands. Either way the caller doesn't have to know which.
    pub(super) fn open_member(&mut self, path: &Path, then: MaterializeThen) -> Vec<Effect> {
        let Some((mount, _)) = self.state.mounts.member_of(path) else {
            return Vec::new();
        };
        let entry = match mount.member_at(path) {
            Some(crate::archive::mount::MemberRef::Archived(entry)) => entry.clone(),
            // A file the user brought in: the staging tree is the only copy, so
            // there is nothing to extract and nothing to fall through to.
            Some(crate::archive::mount::MemberRef::Added { rel, .. }) => {
                let staged = mount.staging_root.join(rel);
                // Looked at through the held state root, never by its path.
                let seen = crate::state::private::look(&staged);
                if seen
                    .as_ref()
                    .is_ok_and(crate::state::private::Listed::is_dir)
                {
                    return Vec::new();
                }
                if seen.is_err() {
                    self.state
                        .flash_error("archive: the added file's staged copy is gone");
                    return Vec::new();
                }
                return self.do_after_materialize(then, &staged);
            }
            None => {
                self.state.flash_error("archive: no such member");
                return Vec::new();
            }
        };
        if entry.kind == crate::archive::index::ArchiveEntryKind::Dir {
            return Vec::new();
        }
        let staged = mount.staging_path(&entry);
        if crate::state::private::look(&staged).is_ok() {
            return self.do_after_materialize(then, &staged);
        }
        if !entry.readable {
            self.state.flash_error(format!(
                "{}: encrypted or unsupported compression",
                entry.inner
            ));
            return Vec::new();
        }
        vec![Effect::Archive(ArchiveOp::Materialize {
            // Where the bytes are, not where the mount is addressed — a nested
            // archive is read out of its staged copy.
            from: Origin::of(&mount.index),
            entry: Box::new(entry),
            staging_root: mount.staging_root.clone(),
            then,
            placed: self.runtime.archive_shared.placed.clone(),
        })]
    }

    /// Drain landed archive outcomes. Returns whether to redraw, plus any
    /// follow-on effects (a pager open after a materialize).
    pub(crate) fn apply_archive_outcomes(&mut self) -> (bool, Vec<Effect>) {
        let landed = self.runtime.archive_results.drain();
        if landed.is_empty() {
            return (false, Vec::new());
        }
        // No key follows it: an archive entered now moves the cursor itself.
        self.view.project_mut().context_dirty = true;
        let mut effects = Vec::new();
        for (origin, outcome) in landed {
            let reread = match &outcome {
                ArchiveOutcome::ReadBack { archive, .. } => {
                    self.runtime.archive_held.get(archive).cloned()
                }
                _ => None,
            };
            // First, so the write and read it ends see the re-read's own outcome.
            let outcome = self.end_read_back(outcome);
            self.finish_write(&outcome);
            let joined = self.finish_read(&outcome);
            let mounted = match &outcome {
                ArchiveOutcome::Mounted { index, .. } => Some(index.archive.clone()),
                _ => None,
            };
            if origin == self.state.active {
                effects.extend(self.apply_one_archive_outcome(outcome));
            } else {
                self.apply_archive_outcome_elsewhere(origin, outcome);
            }
            if let Some(reading) = &reread {
                self.end_new_tree(reading);
            }
            // A re-read after a write is where the changes stop being pending,
            // and the mount table is everyone's: whichever project's it was,
            // the columns in view may list the archive or be inside it.
            if let Some(archive) = &mounted {
                if reread.is_some() {
                    self.state.keep_columns_in(archive);
                }
                self.state.show_mounts();
            }
            if let Some(joined) = joined {
                effects.extend(self.serve_joined(joined, mounted.as_deref()));
            }
        }
        (true, effects)
    }

    /// An outcome for a project the user isn't in. It lands there
    /// ([`App::land_in`]), and an archive op it starts (a re-read after a
    /// write, a nested mount, a staging clean) is spawned there too, so its
    /// outcome comes back to that project. A size question or an editor would
    /// act on the view in front of the user, so each is dropped and said so
    /// (the arms check `in_background`), as is an effect held back for the
    /// mount.
    fn apply_archive_outcome_elsewhere(&mut self, origin: ProjectId, outcome: ArchiveOutcome) {
        // An in-flight message of this project's announced the op that is
        // over; one of the user's announces work still running.
        self.state.clear_progress_flash_of(origin);
        if !self.state.has_project(origin) {
            self.land_closed(origin, |app| {
                app.apply_archive_outcome_orphaned(origin, outcome);
            });
            return;
        }
        self.land_in(origin, |app| {
            let mut held_back = false;
            for effect in app.apply_one_archive_outcome(outcome) {
                match effect {
                    Effect::Archive(op) => app.spawn_archive_op(op),
                    effect => {
                        app.drop_effect(&effect);
                        held_back = true;
                    }
                }
            }
            if held_back {
                app.state
                    .flash_error("what was waiting on the archive was dropped; run it again there");
            }
        });
    }

    /// [`Self::spawn_archive_op_from`] the active project: the one whose
    /// handler asked (`run_effects` runs in the user's project), or the one
    /// an outcome landed in (`apply_archive_outcome_elsewhere`).
    pub(super) fn spawn_archive_op(&self, op: ArchiveOp) {
        self.spawn_archive_op_from(self.state.active, op);
    }

    /// Spawn the detached archive worker: run `op`, land its outcome on
    /// `runtime.archive_results` tagged with `origin`, and wake the loop. The
    /// single spawn site. `origin` may have closed: a re-read a closed
    /// project's write starts lands as its own.
    fn spawn_archive_op_from(&self, origin: ProjectId, op: ArchiveOp) {
        let results = self
            .runtime
            .archive_results
            .sender(self.runtime.pane_wake_tx.clone(), super::Wake::Archive);
        let undone = undone(&op);
        let mut cooking = Some(match self.named_wait(&op) {
            Some(what) => self.start_file_work(what),
            None => self.start_cooking(),
        });
        super::landing::spawn_worker(
            results,
            move || {
                let mut outcome = super::archive_ops::run_archive_op(op);
                if let ArchiveOutcome::MaterializedMany { work, .. } = &mut outcome {
                    *work = cooking.take();
                }
                (origin, outcome)
            },
            move |why| (origin, undone(why)),
        );
    }

    fn apply_one_archive_outcome(&mut self, outcome: ArchiveOutcome) -> Vec<Effect> {
        // An outcome means the op it was announcing is over, so the in-flight
        // message goes now — before the arms below get their say. Done here rather
        // than per-arm because the one that leaked was the arm with nothing to
        // report: entering an archive that had no warnings left "reading …" on
        // screen, reading as though more were coming. Only a `Progress` flash is
        // cleared, so a warning or error already showing survives.
        self.state.clear_progress_flash();
        match outcome {
            ArchiveOutcome::Mounted {
                index,
                capability,
                warnings,
                staging_root,
                staged,
                watch,
                then,
                depth,
            } => self.apply_mounted(
                landed_mount(*index, capability, warnings, staging_root, staged, depth),
                watch,
                then,
            ),
            read @ ArchiveOutcome::ReadBack { .. } => {
                let outcome = self.end_read_back(read);
                self.apply_one_archive_outcome(outcome)
            }
            // A question is modal: asked over another project, it would be
            // answered for the wrong place.
            ArchiveOutcome::NeedsConfirm { path, .. } if self.state.in_background => {
                self.state.flash_error(format!(
                    "{} asks before it opens; open it again there",
                    display_name(&path)
                ));
                Vec::new()
            }
            ArchiveOutcome::NeedsConfirm {
                path,
                question,
                then,
            } => {
                // The prompt is a round trip through the keyboard, and a
                // `PromptKind` is plain data — so what was waiting on the mount
                // waits here until the answer comes back.
                self.runtime.archive_mount_then = then.map(|effect| (path.clone(), effect));
                self.state.mode = Mode::Prompting(Prompt::simple(
                    PromptKind::ArchiveMountConfirm { path },
                    format!("{question} [Y/n] "),
                ));
                Vec::new()
            }
            // The name said archive, the bytes said otherwise: open it as the
            // file it is, which is what `Enter` would have done anyway.
            ArchiveOutcome::NotAnArchive { path, then } => self.do_after_materialize(then, &path),
            ArchiveOutcome::Failed { path, error } => {
                self.state
                    .flash_error(format!("{}: {error}", display_name(&path)));
                Vec::new()
            }
            ArchiveOutcome::Materialized { real, then } => {
                self.record_staged(&real);
                self.do_after_materialize(then, &real)
            }
            ArchiveOutcome::MaterializedMany {
                staged,
                unread,
                then,
                ..
            } => self.do_after_extraction(staged, unread, then),
            ArchiveOutcome::MaterializeFailed { error, staged } => {
                for real in &staged {
                    self.record_staged(real);
                }
                self.state.flash_error(error);
                Vec::new()
            }
            ArchiveOutcome::Written { archive, report } => self.apply_written(archive, report),
            ArchiveOutcome::WriteFailed { archive, error } => {
                self.flash_write_failed(&archive, &error);
                Vec::new()
            }
            ArchiveOutcome::Cleaned => Vec::new(),
        }
    }

    /// An outcome for a project that has closed. The mount table is the
    /// process's, so what an op did to it lands as it would anywhere: a mount
    /// is recorded, an extracted member is recorded as spyc's own, and a write
    /// clears the journal and has the archive read again from clean staging,
    /// that read tagged with the closed project so it lands here too. What
    /// would act on a project (entering a mount, opening a pager or an editor,
    /// asking a question) has none to act on and is dropped; a failed write
    /// still says so, as does work held back for a member. It runs in
    /// [`App::land_closed`], so what it says is named for the closed project.
    fn apply_archive_outcome_orphaned(&mut self, origin: ProjectId, outcome: ArchiveOutcome) {
        let effects = match outcome {
            ArchiveOutcome::Mounted {
                index,
                capability,
                warnings,
                staging_root,
                staged,
                watch,
                depth,
                then,
            } => {
                if then.is_some() {
                    self.flash_held_back_dropped();
                }
                let archive = index.archive.clone();
                let effects = self.record_mount(
                    landed_mount(*index, capability, warnings, staging_root, staged, depth),
                    watch,
                );
                self.restore_late_edits(&archive);
                effects
            }
            ArchiveOutcome::Materialized { real, then } => {
                self.record_staged(&real);
                if holds_back_work(&then) {
                    self.flash_held_back_dropped();
                }
                Vec::new()
            }
            ArchiveOutcome::MaterializedMany { staged, then, .. } => {
                for (_, real) in &staged {
                    self.record_staged(real);
                }
                if holds_back_work(&then) {
                    self.flash_held_back_dropped();
                }
                Vec::new()
            }
            ArchiveOutcome::MaterializeFailed { staged, .. } => {
                for real in &staged {
                    self.record_staged(real);
                }
                Vec::new()
            }
            ArchiveOutcome::Written { archive, report } => self.apply_written(archive, report),
            ArchiveOutcome::WriteFailed { archive, error } => {
                self.flash_write_failed(&archive, &error);
                Vec::new()
            }
            _ => Vec::new(),
        };
        for effect in effects {
            if let Effect::Archive(op) = effect {
                self.spawn_archive_op_from(origin, op);
            }
        }
    }

    /// Say that what a closed project's archive op held back, the yank or
    /// copy-out a member was extracted for, never ran.
    fn flash_held_back_dropped(&mut self) {
        self.state
            .flash_error("what was waiting on the archive was dropped; the project closed");
    }

    fn flash_written(&mut self, archive: &Path, report: &crate::archive::write::RepackReport) {
        let snapshot = report
            .snapshot
            .as_ref()
            .map_or_else(String::new, |_| " (original in the graveyard)".to_string());
        self.state.flash_info(format!(
            "wrote {} — {} member(s), {}{snapshot}",
            display_name(archive),
            report.members,
            crate::fs::ops::format_size(report.bytes),
        ));
    }

    fn flash_write_failed(&mut self, archive: &Path, error: &str) {
        self.state.flash_error(format!(
            "{} NOT written: {error} — changes are still pending",
            display_name(archive)
        ));
    }

    /// A mount landed: record it in the (global) mount table, then enter it,
    /// or hand back the effect that was waiting for it. One read again after a
    /// write moves no column that has a folder to stay in.
    fn apply_mounted(
        &mut self,
        mount: ArchiveMount,
        watch: Option<Box<StagingWatch>>,
        then: Option<Box<Effect>>,
    ) -> Vec<Effect> {
        let archive = mount.archive().to_path_buf();
        let notes = mount_notes(&mount.capability, &mount.warnings);
        let again = self.state.mounts.is_reading_again(&archive);
        let mut effects = self.record_mount(mount, watch);
        // Enter it, then say what was odd about it — the flash outlives
        // the chdir, so the note is what the user is left reading. A
        // held-back effect names where to land instead, and re-running it
        // is what gets the cursor and the message it came with.
        match then {
            Some(effect) => {
                self.state.mounts.touch(&archive);
                effects.push(*effect);
            }
            None if again => self.state.keep_columns_in(&archive),
            None => self.enter_mount(&archive),
        }
        if let Some(note) = notes.first() {
            let extra = notes.len().saturating_sub(1);
            self.state.flash_info(if extra > 0 {
                format!("{note} (+{extra} more — :archive info)")
            } else {
                note.clone()
            });
        }
        self.restore_late_edits(&archive);
        self.view.needs_full_repaint = true;
        effects
    }

    /// Record a landed mount in the (global) mount table, with the watch on
    /// its staging folder when it has one, handing back the clean-up of
    /// whatever it evicted. A watch left from an earlier mount of the same
    /// archive goes either way: it names nothing about this one.
    fn record_mount(
        &mut self,
        mount: ArchiveMount,
        watch: Option<Box<StagingWatch>>,
    ) -> Vec<Effect> {
        let archive = mount.archive().to_path_buf();
        match watch {
            Some(watch) => {
                self.runtime.staging_watches.insert(archive.clone(), *watch);
            }
            None => {
                self.runtime.staging_watches.remove(&archive);
            }
        }
        let protected = self.protected_archives();
        let evicted = self.state.mounts.insert(mount, &protected);
        self.rejoin_editor_copies(&archive);
        clean_effects(evicted)
    }

    /// A write-back landed: the journal is clean, and the archive is re-read.
    fn apply_written(
        &mut self,
        archive: PathBuf,
        report: crate::archive::write::RepackReport,
    ) -> Vec<Effect> {
        self.flash_written(&archive, &report);
        // Re-read it: a repack renumbers a zip's entries and moves a tar's
        // offsets, so every locator in the old index now points at the
        // wrong bytes. The mount has to be *dropped* for that to happen —
        // a live one is re-entered rather than re-indexed, which is right
        // everywhere except here. Its journal goes with it: only now does
        // the archive on disk hold the changes, so a failed write leaves
        // them pending. A nested archive is read from its staged copy,
        // which the write just replaced in place.
        let nested = self
            .state
            .mounts
            .get(&archive)
            .and_then(|m| (m.depth > 0).then(|| m.source().to_path_buf()));
        if let Some(copy) = &nested {
            self.watch_for_edits(copy);
        }
        let hold = self.end_write(&archive, report.sums);
        let effects = self.request_remount(&archive, nested, hold);
        // Writing an archive that lives inside another one changes a file
        // in that one's staging, so the outer now has a pending change of
        // its own. Say so rather than leaving it to the quit warning.
        let outer = self
            .state
            .mounts
            .member_of(&archive)
            .map(|(outer, _)| display_name(outer.archive()));
        if let Some(outer) = outer {
            self.state.flash_info(format!(
                "wrote {} into {outer} — :archive write there too",
                display_name(&archive)
            ));
        }
        effects
    }

    /// Carry out what was waiting on a member's bytes.
    pub(super) fn do_after_materialize(
        &mut self,
        then: MaterializeThen,
        real: &Path,
    ) -> Vec<Effect> {
        match then {
            MaterializeThen::OpenPager(dest) => {
                self.open_staged_in_pager(real, dest);
                Vec::new()
            }
            // A container inside a container: the bytes are on disk now, so mount
            // them — addressed where the user sees them, read from where they are.
            MaterializeThen::Mount { at, then } => self.request_nested_mount(&at, real, then),
            // An editor takes the terminal, or an overlay in a project the user
            // isn't looking at, where it would wait unseen.
            MaterializeThen::Edit { .. } if self.state.in_background => {
                self.state
                    .flash_error("edit not started; open it again there");
                Vec::new()
            }
            MaterializeThen::Edit { in_pane } => {
                let argv = crate::shell::resolve_editor();
                if argv.is_empty() {
                    self.state.flash_error("no $VISUAL or $EDITOR set");
                    return Vec::new();
                }
                // The editor gets a private copy, put back when it saves; the
                // staged copy is watched, as what it holds is the only record
                // that the member changed.
                let Some(real) = self.editor_file(real) else {
                    return Vec::new();
                };
                self.state
                    .flash_info("editing the extracted copy — :archive write to put it back");
                if in_pane {
                    let cmd = format!(
                        "{} {}",
                        argv.join(" "),
                        crate::shell::shell_quote(&real.display().to_string())
                    );
                    self.spawn_top_overlay(&cmd, &real);
                    return Vec::new();
                }
                let mut argv = argv;
                let program = argv.remove(0);
                argv.push(real.display().to_string());
                super::spawn_foreground(program, argv, false)
            }
            // A single-member retry: the effect's own paths are rewritten from
            // this one mapping.
            MaterializeThen::Retry(effect) => {
                let mut staged = std::collections::HashMap::new();
                if let Some(original) = self.mount_path_for_staged(real) {
                    staged.insert(original, real.to_path_buf());
                }
                vec![super::archive_route::rewrite_paths(*effect, &staged)]
            }
        }
    }

    /// Move the focused column to a mount's root.
    fn enter_mount(&mut self, archive: &Path) {
        self.state.mounts.touch(archive);
        self.open_folder(Want::new(archive.to_path_buf(), Seek::Folder, "archive"));
    }

    /// Where each column of every project is, a `b` that another is opening
    /// over included, since it comes back if that one doesn't open.
    fn column_dirs(&self) -> Vec<(ProjectId, PathBuf)> {
        let mut dirs = self.state.every_column_dir();
        dirs.extend(self.view.covered_folders());
        dirs
    }

    /// Archives that must not be evicted: one a column is standing in, one
    /// carrying changes the user hasn't written back, or one that an archive inside
    /// it is being read from. `Mounts::insert` spares one that another open one is
    /// inside.
    fn protected_archives(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for (_, dir) in self.column_dirs() {
            if let Some((mount, _)) = self.state.mounts.resolve(&dir) {
                out.push(mount.archive().to_path_buf());
            }
        }
        out.extend(
            self.state
                .mounts
                .iter()
                .filter(|m| m.is_dirty())
                .map(|m| m.archive().to_path_buf()),
        );
        // No mount is of an archive while it is read, and one inside another is read
        // from that one's tree.
        out.extend(
            (self.state.mounts.iter())
                .filter(|m| self.is_reading_in(&m.staging_root))
                .map(|m| m.archive().to_path_buf()),
        );
        out
    }
}

/// Remove staging trees left by spyc processes that are gone.
///
/// Staging directories are named `<pid>-<hash>`, so a dir whose pid no longer
/// exists belongs to a crashed or killed run and nothing will ever come back for
/// it. One with a list of unwritten changes beside it is kept for the person
/// ([`kept::keep_left`]). Runs at startup, off the hot path, and ignores every
/// error — a stale directory is untidy, never fatal.
///
/// Listed and removed through the folder's handle (`crate::state::private`),
/// walked down from the root spyc's start checked, so a link swapped in for
/// the root since deletes nothing of anyone's.
pub fn sweep_orphan_staging() {
    sweep_trees();
    kept::keep_left_saves();
}

fn sweep_trees() {
    let Some(root) = archives_root() else { return };
    let Ok(entries) = crate::state::private::list(&root) else {
        return;
    };
    let noted: std::collections::HashSet<String> = entries
        .iter()
        .filter_map(|e| Some(e.name.to_str()?.strip_suffix(kept::NOTED)?.to_string()))
        .collect();
    let reading: std::collections::HashSet<String> = entries
        .iter()
        .filter_map(|e| {
            Some(
                e.name
                    .to_str()?
                    .strip_suffix(extracted::READING)?
                    .to_string(),
            )
        })
        .collect();
    for entry in entries {
        let name = entry.name.to_string_lossy();
        if !left_by_one_gone(&name) {
            continue;
        }
        if let Some(tree) = name.strip_suffix(kept::NOTED) {
            kept::keep_left(&root.join(tree), &entry.path);
        } else if let Some(tree) = name.strip_suffix(extracted::READING) {
            // The tree's list of unwritten changes, once there is one, has them.
            if noted.contains(tree) {
                let _ = crate::state::private::remove(&entry.path);
            } else {
                held::keep_saved(&root.join(tree), &entry.path);
            }
        } else if held::is_held(&name) {
            let _ = held::keep_aside(&entry.path);
        } else if !noted.contains(&*name) && !reading.contains(&*name) {
            let _ = crate::state::private::remove_tree(&entry.path);
        }
    }
}

/// Whether `name`, `<pid>-<rest>`, is of a spyc that has ended, never this one.
fn left_by_one_gone(name: &str) -> bool {
    name.split_once('-')
        .and_then(|(pid, _)| pid.parse().ok())
        .is_some_and(|pid: u32| pid != std::process::id() && ended(pid))
}

/// Whether the spyc that was `pid` has ended: no process has the pid, or one
/// that ended and wasn't waited for, as a spyc killed in its session jar stays
/// while the jar does. One that can't be read counts as running, and so does
/// every one where this process itself can't be read (no `/proc`).
fn ended(pid: u32) -> bool {
    use crate::proc_group::{Start, start_of};
    let gone = |pid| start_of(pid) == Start::Gone;
    !crate::sysinfo::pid_alive(pid) || (gone(pid) && !gone(std::process::id()))
}

/// [`super::archive_route::archive_ancestor`] against the real filesystem.
///
/// The name test runs before the `is_file` stat and costs no syscall, so an
/// ordinary path pays nothing here — only one with an archive-shaped component in
/// it goes on to ask the disk.
pub(super) fn archive_ancestor_of(path: &Path) -> Option<(PathBuf, String)> {
    super::archive_route::archive_ancestor(path, &|p: &Path| {
        p.file_name()
            .is_some_and(|n| crate::archive::looks_mountable(&n.to_string_lossy()))
            && p.is_file()
    })
}

/// The clean-up of the staging trees `roots`. A clean-up runs on its own
/// thread, and a read of the same archive starting before it runs reads into
/// a tree at the same path, so each tree is first moved aside ([`set_aside`])
/// and the clean-up deletes only what it was handed.
fn clean_effects(roots: Vec<PathBuf>) -> Vec<Effect> {
    let roots: Vec<PathBuf> = roots.into_iter().filter_map(set_aside).collect();
    if roots.is_empty() {
        Vec::new()
    } else {
        vec![Effect::Archive(ArchiveOp::Clean {
            staging_roots: roots,
        })]
    }
}

/// Move the staging tree `root` out of its path, to a sibling the orphan sweep
/// knows by the same pid prefix, and return where it went; `None` when there
/// is no tree there to clean. A tree that can't be moved is cleaned in place.
fn set_aside(root: PathBuf) -> Option<PathBuf> {
    let aside = sibling_of(&root, "gone")?;
    match crate::state::private::rename(&root, &aside) {
        Ok(()) => Some(aside),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(root),
    }
}

/// A path beside the staging tree `root`, unique to this process, for what is
/// moved out of it (`what`): its name keeps `root`'s, so the orphan sweep
/// knows it by the same pid prefix.
fn sibling_of(root: &Path, what: &str) -> Option<PathBuf> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut name = root.file_name()?.to_os_string();
    name.push(format!(".{what}-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
    Some(root.with_file_name(name))
}

/// Where all staging trees live.
fn archives_root() -> Option<PathBuf> {
    crate::state::state_root().map(|r| r.join("archives"))
}

/// Staging directory for one archive: `<pid>-<hash of its path>`.
///
/// The pid scopes it to this process, so two spyc instances browsing the same
/// archive don't share a tree and the orphan sweep can tell whose is whose. The
/// hash keeps the name short and free of separators.
fn staging_root_for(archive: &Path) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    archive.hash(&mut hasher);
    Some(archives_root()?.join(format!("{}-{:016x}", std::process::id(), hasher.finish())))
}

/// The mount a read landed, recording `staged`, the tree as the read left
/// it, as spyc's own. The dirty check compares only what spyc recorded, so a
/// streamed mount, which writes every member during the pass, records them
/// all for an edit to any of them to be seen.
fn landed_mount(
    index: crate::archive::index::ArchiveIndex,
    capability: crate::archive::scan::Capability,
    warnings: Vec<String>,
    staging_root: PathBuf,
    staged: StagedStats,
    depth: usize,
) -> ArchiveMount {
    ArchiveMount {
        index,
        journal: Journal::default(),
        staged,
        capability,
        warnings,
        staging_root,
        last_used: 0,
        depth,
        editing: Vec::new(),
        given: crate::archive::mount::GivenOut::new(),
    }
}

/// Whether `then` carries an effect held back for the member, rather than
/// acting on the extracted copy in a project's view.
const fn holds_back_work(then: &MaterializeThen) -> bool {
    matches!(
        then,
        MaterializeThen::Retry(_) | MaterializeThen::Mount { then: Some(_), .. }
    )
}

fn display_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    /// The state root swapped for a link after spyc's start checked and held
    /// it: the start's sweep of staging trees deletes nothing in the folder the
    /// link leads to.
    #[test]
    fn the_staging_sweep_follows_no_link_swapped_in_for_the_held_state_root() {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("spyc");
        let mine = tmp.path().join("mine");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        // A pid no process has: above any pid_max.
        let member = mine.join("archives/2000000000-abc/member");
        std::fs::create_dir_all(member.parent().unwrap()).unwrap();
        std::fs::write(&member, "the user's").unwrap();
        // The same orphan in the checked root, so the sweep removes a tree
        // there: one removed by its path would be the user's, through the link.
        let orphan = root.join("archives/2000000000-abc");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&orphan)
            .unwrap();
        std::fs::write(orphan.join("member"), "spyc's").unwrap();
        crate::state::private::settle_root_at(&root).unwrap();
        std::fs::rename(&root, tmp.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(&mine, &root).unwrap();
        crate::state::with_state_root(&root, super::sweep_orphan_staging);
        assert_eq!(
            std::fs::read_to_string(&member).ok().as_deref(),
            Some("the user's"),
            "the sweep deleted through the link swapped in for the state root"
        );
        assert!(
            !tmp.path().join("moved/archives/2000000000-abc").exists(),
            "premise: the sweep removed the orphan in the checked root"
        );
    }

    use super::*;

    #[test]
    fn a_staging_root_is_scoped_to_this_process_and_the_archive() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let a = staging_root_for(Path::new("/src/one.zip")).unwrap();
            let b = staging_root_for(Path::new("/src/two.zip")).unwrap();
            assert_ne!(a, b, "different archives never share a tree");
            assert_eq!(
                a,
                staging_root_for(Path::new("/src/one.zip")).unwrap(),
                "the same archive resolves to the same tree"
            );
            let name = a.file_name().unwrap().to_string_lossy().into_owned();
            assert!(
                name.starts_with(&format!("{}-", std::process::id())),
                "the pid scopes it: {name}"
            );
            assert!(a.starts_with(tmp.path().join("archives")));
        });
    }

    /// Every member's staged path maps back to the member it stands in for —
    /// including a case-ranked one, whose bytes live under the reserved directory
    /// rather than at its own name.
    ///
    /// This is the inverse of `ArchiveMount::staging_path`, and the two are
    /// derived independently: the forward direction asks the entry, the reverse
    /// direction strips a prefix. A round trip is the only thing that keeps them
    /// agreeing, and getting it wrong hands one member another's journal path —
    /// which is how edits stop being noticed.
    #[test]
    fn a_staged_path_maps_back_to_its_own_member_at_every_rank() {
        use crate::archive::ArchiveFormat;
        use crate::archive::index::{Draft, IndexBuilder, Locator};
        use crate::archive::scan::Capability;

        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut b = IndexBuilder::new(100);
            for (i, name) in ["a/README", "a/readme"].iter().enumerate() {
                b.push(name, Draft::file(1, Locator::Zip { index: i }));
            }
            let (index, _) = b.finish(PathBuf::from("/src/pkg.zip"), ArchiveFormat::Zip, 10);

            let mut app = App::test_app(tmp.path().to_path_buf());
            let staging_root = tmp.path().join("staging");
            app.state.mounts.insert(
                ArchiveMount {
                    index: index.clone(),
                    journal: Journal::default(),
                    staged: StagedStats::new(),
                    capability: Capability::ReadWrite,
                    warnings: Vec::new(),
                    staging_root: staging_root.clone(),
                    last_used: 0,
                    depth: 0,
                    editing: Vec::new(),
                    given: crate::archive::mount::GivenOut::new(),
                },
                &[],
            );

            let mut ranks = Vec::new();
            for entry in &index.entries {
                ranks.push(entry.case_rank);
                let staged = staging_root.join(entry.staging_rel());
                assert_eq!(
                    app.mount_path_for_staged(&staged),
                    Some(PathBuf::from("/src/pkg.zip").join(&entry.inner)),
                    "{} staged at {}",
                    entry.inner,
                    entry.staging_rel().display()
                );
            }
            assert!(
                ranks.contains(&0) && ranks.iter().any(|r| *r > 0),
                "the fixture must cover both an unranked and a ranked member: {ranks:?}"
            );
        });
    }

    /// The sweep is what makes a `SIGKILL`ed spyc's staging bytes recoverable
    /// disk space, so it must reap a dead pid's tree and never touch a live one.
    #[test]
    fn the_sweep_reaps_dead_processes_and_spares_the_living() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let root = archives_root().unwrap();
            let mine = root.join(format!("{}-abc", std::process::id()));
            // pid 1 is always alive; a pid this high is not in use on any
            // reasonable system (Linux caps at 2^22 by default).
            let alive = root.join("1-def");
            let dead = root.join("4194304-999");
            let junk = root.join("not-a-pid");
            for d in [&mine, &alive, &dead, &junk] {
                std::fs::create_dir_all(d).unwrap();
            }

            sweep_orphan_staging();

            assert!(mine.exists(), "our own tree is in use");
            assert!(
                alive.exists(),
                "another running spyc's tree is not ours to delete"
            );
            assert!(!dead.exists(), "a dead process's tree is reaped");
            assert!(junk.exists(), "an unrecognized name is left alone");
        });
    }

    #[test]
    fn the_sweep_is_a_no_op_with_no_archives_dir() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), sweep_orphan_staging);
    }

    #[test]
    fn display_name_falls_back_to_the_whole_path() {
        assert_eq!(display_name(Path::new("/a/b/pkg.zip")), "pkg.zip");
        assert_eq!(display_name(Path::new("/")), "/");
    }
}
