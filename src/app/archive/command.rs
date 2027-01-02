//! `:archive` and the verbs behind it (info, list, write, discard, unmount,
//! cancel), plus the answer to the write-before-unmount prompt.

use std::path::{Path, PathBuf};

use super::kept::all_named;
use super::{clean_effects, differs, display_name, not_written};
use crate::app::archive_ops::ArchiveOp;
use crate::app::{App, Effect, Mode, Prompt, PromptKind};
use crate::archive::ArchiveMount;
use crate::archive::given::Given;
use crate::archive::read::print::Origin;
use crate::mcp_cmd::UnwrittenArchive;
use crate::ui::{display_width, status::truncate_middle};

impl App {
    /// Drop a mount and its staged bytes. Refuses while a column is inside it,
    /// in any project — unmounting the ground a column stands on would strand
    /// it.
    pub(in crate::app) fn unmount_archive(&mut self, archive: &Path) -> Vec<Effect> {
        let standing: Vec<_> = self
            .column_dirs()
            .into_iter()
            .filter(|(_, d)| {
                self.state
                    .mounts
                    .resolve(d)
                    .is_some_and(|(m, _)| m.archive() == archive)
            })
            .map(|(project, _)| project)
            .collect();
        if standing.contains(&self.state.active) {
            self.state.flash_error("archive: climb out of it first (u)");
            return Vec::new();
        }
        if let Some(other) = standing.first().and_then(|id| self.state.project(*id)) {
            let label = other.label();
            self.state
                .flash_error(format!("archive: a column in {label} is inside it"));
            return Vec::new();
        }
        if self.refuse_mounted_inside(archive) {
            return Vec::new();
        }
        if let Some(staging) = self.state.mounts.remove(archive) {
            self.runtime.archive_shared.copies.let_go(&staging);
            self.state.show_mounts();
            self.state
                .flash_info(format!("closed {}", display_name(archive)));
            clean_effects(vec![staging])
        } else {
            self.state.flash_error("archive: it isn't open");
            Vec::new()
        }
    }

    /// Archives that must not be evicted: one a column is standing in, one
    /// carrying changes the user hasn't written back, one whose member an editor saved
    /// where spyc couldn't take it back, or one that an archive inside
    /// it is being read from. `Mounts::insert` spares one that another open one is
    /// inside.
    pub(super) fn protected_archives(&self) -> Vec<PathBuf> {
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
        let copies = self.runtime.editor_copies.iter();
        out.extend((copies.filter(|c| c.only_here)).map(|c| c.archive().to_path_buf()));
        // No mount is of an archive while it is read, and one inside another is read
        // from that one's tree.
        out.extend(
            (self.state.mounts.iter())
                .filter(|m| self.is_reading_in(&m.staging_root))
                .map(|m| m.archive().to_path_buf()),
        );
        out
    }

    /// Whether an archive inside `archive` is being read, saying so when one is.
    pub(super) fn refuse_while_read_inside(&mut self, archive: &Path) -> bool {
        let mount = self.state.mounts.get(archive);
        if !mount.is_some_and(|m| self.is_reading_in(&m.staging_root)) {
            return false;
        }
        self.state.flash_error(format!(
            "archive: one inside {} is being read; try again once it has opened",
            display_name(archive)
        ));
        true
    }

    /// Whether an archive is mounted or being read inside `archive`, saying which
    /// when one is: it reads from a staged copy in `archive`'s tree, which
    /// unmounting `archive`, or the re-read a write of it ends with, deletes.
    fn refuse_mounted_inside(&mut self, archive: &Path) -> bool {
        if self.refuse_while_read_inside(archive) {
            return true;
        }
        let Some(staging) = self
            .state
            .mounts
            .get(archive)
            .map(|m| m.staging_root.clone())
        else {
            return false;
        };
        let Some(child) = self
            .state
            .mounts
            .iter()
            .find(|m| m.depth > 0 && m.archive() != archive && m.source().starts_with(&staging))
            .map(|m| m.archive().to_path_buf())
        else {
            return false;
        };
        // By its path: a rename in this one leaves it where no list shows it.
        let at = child.strip_prefix(self.state.asked_dir()).unwrap_or(&child);
        let said = unmount_first(&display_name(&child), at, self.view.term_size.0.into());
        self.state.flash_error(said);
        true
    }

    /// Where a column goes as `archive` is unmounted: the folder it is in, or the
    /// nearest above that is still there in an outer archive changed since.
    fn folder_above(&self, archive: &Path) -> Option<PathBuf> {
        let is_there = |at: &&Path| {
            let inside = self.state.mounts.resolve(at);
            inside.is_none_or(|(mount, inner)| {
                inner.is_empty() || !mount.listing_for(&inner).entries.is_empty()
            })
        };
        let mut above = archive.ancestors().skip(1);
        above.find(is_there).map(Path::to_path_buf)
    }

    /// Throw away an archive's pending changes: the journal *and* the staged copies
    /// that superseded its bytes.
    ///
    /// Clearing the journal alone left an edited copy on disk, and the next scan
    /// re-recorded it as pending moments later — so discarded changes came straight
    /// back. Re-mounting would drop them too, but a live mount is re-*entered*
    /// rather than re-read, and issuing a staging clean beside a fresh mount races
    /// it: each archive op rides its own worker thread and both name the same
    /// staging path. Removing exactly what was recorded needs neither.
    fn discard_pending(&mut self, archive: &Path) {
        // Each member, and its path under the staging root.
        let mut drop_files: Vec<(String, PathBuf)> = Vec::new();
        let mut brought: Vec<String> = Vec::new();
        if let Some(mount) = self.state.mounts.get(archive) {
            for change in mount.journal.changes() {
                match change {
                    // A member the user brought in has no index entry.
                    crate::archive::Change::Added { inner } => {
                        brought.push(inner.clone());
                    }
                    // A replaced one is at its entry's staging path, which differs
                    // from the inner path for a case-colliding member.
                    crate::archive::Change::Replaced { inner } => {
                        if let Some(entry) = mount.index.get(inner) {
                            drop_files.push((inner.clone(), entry.staging_rel()));
                        }
                    }
                    // A delete or rename never wrote anything: they're index edits.
                    crate::archive::Change::Deleted { .. }
                    | crate::archive::Change::Renamed { .. } => {}
                }
            }
        }
        if let Some(mount) = self.state.mounts.get_mut(archive) {
            (self.runtime.archive_shared.copies).let_go(&mount.staging_root);
            for inner in brought {
                let at = mount.journal.place_of(&inner);
                let _ = std::fs::remove_file(mount.staging_root.join(at));
                mount.forget_addition(&inner);
            }
            for (inner, rel) in drop_files {
                let _ = std::fs::remove_file(mount.staging_root.join(&rel));
                mount.staged.remove(&inner);
                // An agent that goes on saving it has made a change since.
                mount.given.insert(rel, Given::of(inner));
            }
            mount.journal.clear();
            mount.editing.clear();
        }
        self.state.flash_info("archive: pending changes discarded");
        // The rows come from the index plus the journal, so they have to be rebuilt
        // for the deletes and renames to come back, in either column.
        self.state.refresh_listing();
        self.state.show_mounts();
    }

    /// Which archive `:archive write` / `discard` means.
    ///
    /// Inside a mount it's that one. From outside it used to be nothing at all,
    /// which left the container's `~` marker as a dead end: you could see an
    /// archive held unwritten changes and had to climb back in to act on it. So:
    /// the archive under the cursor if it's a dirty mount — that's the row telling
    /// you — else the only dirty mount when there's exactly one. Several are named
    /// rather than guessed at.
    fn archive_to_act_on(&self, verb: &str) -> Result<PathBuf, String> {
        if let Some((mount, _)) = self.state.mounts.resolve(self.state.asked_dir()) {
            return Ok(mount.archive().to_path_buf());
        }
        let cursor = self.state.asked_row().map(|row| row.path);
        if let Some(path) = cursor
            && self.state.mounts.get(&path).is_some()
            && self.mount_is_dirty(&path)
        {
            return Ok(path);
        }
        let dirty = self.dirty_mounts();
        match dirty.len() {
            0 => Err(format!("archive: nothing to {verb}")),
            1 => Ok(dirty[0].clone()),
            _ => Err(which_one(&dirty, verb, self.view.term_size.0.into())),
        }
    }

    /// `:archive [info|list|unmount]`.
    pub(crate) fn cmd_archive(&mut self, arg: &str) -> Vec<Effect> {
        // Anything about to be reported — or written — should account for edits
        // made outside spyc's own ops, including to members the user never opened.
        self.scan_archive_edits();
        let arg = arg.trim();
        let of_this_one = matches!(arg, "" | "info" | "write" | "discard" | "unmount");
        if of_this_one && self.refuse_in_closed(&[self.state.asked_dir().to_path_buf()]) {
            return Vec::new();
        }
        match arg {
            "" | "info" => {
                self.archive_info();
                Vec::new()
            }
            "list" => {
                self.archive_list();
                Vec::new()
            }
            "write" => match self.archive_to_act_on("write") {
                Ok(archive) => self.write_effect(&archive).into_iter().collect(),
                Err(why) => {
                    self.state.flash_error(why);
                    Vec::new()
                }
            },
            "discard" => match self.archive_to_act_on("discard") {
                Ok(archive) => {
                    if !self.refuse_while_written(&archive) {
                        self.discard_pending(&archive);
                    }
                    Vec::new()
                }
                Err(why) => {
                    self.state.flash_error(why);
                    Vec::new()
                }
            },
            "cancel" => {
                self.cancel_archive_mount();
                self.state.flash_info("archive: cancel requested");
                Vec::new()
            }
            "unmount" => {
                let dir = self.state.asked_dir().to_path_buf();
                if let Some((mount, _)) = self.state.mounts.resolve(&dir) {
                    let archive = mount.archive().to_path_buf();
                    if self.refuse_while_written(&archive) {
                        return Vec::new();
                    }
                    // Unwritten changes would go with the mount, so ask before
                    // dropping them rather than after.
                    let ask = self.state.active_project().config.archive.write_back
                        == crate::config::WriteBack::Ask;
                    if ask && let Some(named) = self.unwritten_in(&archive) {
                        self.ask_to_write_first(&archive, named, "");
                        return Vec::new();
                    }
                    // Step out *now*, not via a deferred `ChangeDir`: the unmount
                    // below refuses while a column is inside, and a queued effect
                    // hasn't moved it yet.
                    // The column may be out of it already, by another's doing.
                    let here = self.state.mounts.resolve(&self.state.cur().listing.dir);
                    let inside = here.is_some_and(|(m, _)| m.archive() == archive);
                    if inside && let Some(parent) = self.folder_above(&archive) {
                        self.state
                            .change_dir(&parent, Some(&archive), None, "chdir");
                    }
                    self.unmount_archive(&archive)
                } else {
                    self.state.flash_error("archive: not inside an archive");
                    Vec::new()
                }
            }
            other => {
                let got = crate::shell::assignments::without_values(other);
                self.state.flash_error(format!(
                    "archive: unknown subcommand `{got}` \
                     (info | list | write | discard | unmount | cancel)"
                ));
                Vec::new()
            }
        }
    }

    /// Everything spyc knows about the mount the cursor is in.
    fn archive_info(&mut self) {
        let dir = self.state.asked_dir().to_path_buf();
        let Some((mount, inner)) = self.state.mounts.resolve(&dir) else {
            // Out here the useful answer is what *is* mounted — an archive holding
            // unwritten changes is otherwise invisible from outside it.
            if self.state.mounts.is_empty() {
                self.state.flash_error("archive: not inside an archive");
            } else {
                self.archive_list();
            }
            return;
        };
        let mut lines = vec![
            format!("archive: {}", mount.archive().display()),
            format!("format:  {}", mount.format().label()),
            format!(
                "items: {}{}",
                mount.index.entries.len(),
                if mount.index.truncated {
                    " (capped)"
                } else {
                    ""
                }
            ),
            format!(
                "size:    {} uncompressed, {} on disk",
                crate::fs::ops::format_size(mount.index.total_uncompressed),
                crate::fs::ops::format_size(mount.index.compressed_size),
            ),
            format!(
                "write:   {}",
                mount
                    .capability
                    .reason()
                    .map_or_else(|| "yes".to_string(), |why| format!("no: {why}")),
            ),
            format!("staging: {}", mount.staging_root.display()),
            format!("here:    /{inner}"),
        ];
        if mount.is_dirty() {
            lines.push(format!("pending: {}", mount.journal.counts().badge()));
        }
        if !mount.warnings.is_empty() {
            lines.push(String::new());
            lines.push("notes:".to_string());
            lines.extend(mount.warnings.iter().map(|w| format!("  {w}")));
        }
        self.open_archive_dump("archive info", lines);
    }

    /// Every mounted archive, for when several are open at once.
    fn archive_list(&mut self) {
        if self.state.mounts.is_empty() {
            self.state.flash_info("no archive is open");
            return;
        }
        let lines: Vec<String> = self
            .state
            .mounts
            .iter()
            .map(|m| {
                let badge = if m.is_dirty() {
                    format!(" [{}]", m.journal.counts().badge())
                } else {
                    String::new()
                };
                let ro = if m.capability.is_writable() {
                    ""
                } else {
                    " (ro)"
                };
                format!(
                    "{}: {}, {}{}{}",
                    m.archive().display(),
                    crate::words::counted(m.index.entries.len(), "item"),
                    m.format().label(),
                    ro,
                    badge
                )
            })
            .collect();
        self.open_archive_dump("open archives", lines);
    }

    /// Open a text dump in the pager — the same shape as `:activity dump` and
    /// `:agent list`.
    fn open_archive_dump(&mut self, title: &'static str, lines: Vec<String>) {
        let mut view = crate::ui::pager::PagerView::new_plain(title, lines);
        view.saveable = true;
        self.set_pager(view);
    }

    /// Ask whether to write `archive`'s changes, `named`, back before it is
    /// unmounted, `why` first.
    fn ask_to_write_first(&mut self, archive: &Path, named: UnwrittenArchive, why: &str) {
        let mount = self.state.mounts.get(archive);
        let counts = mount.map_or_else(String::new, |m| m.journal.counts().badge());
        let kind = PromptKind::ArchiveWriteConfirm {
            archive: archive.to_path_buf(),
            named: Box::new(named),
        };
        let name = display_name(archive);
        let question = format!("{why}write {counts} back to {name}? n loses them [Y/n] ");
        self.state.mode = Mode::Prompting(Prompt::simple(kind, question));
    }

    /// Answer to "write these changes back?" — `yes` writes and then unmounts,
    /// `no` unmounts and leaves the changes pending in nothing (the mount is
    /// gone), which is why the prompt defaults to yes. A `no` is to the changes
    /// the question `named`: with one more, or another save, it asks again.
    pub(in crate::app) fn finish_archive_write_confirm(
        &mut self,
        archive: &Path,
        named: &UnwrittenArchive,
        yes: bool,
    ) -> Vec<Effect> {
        if yes {
            // Unmount after the write lands, not before: the drain re-mounts the
            // archive so the index matches what is now on disk.
            return self.write_effect(archive).into_iter().collect();
        }
        let now = self.unwritten_in(archive);
        if let Some(now) = now.filter(|now| !all_named(named, now)) {
            self.ask_to_write_first(archive, now, "changed again: ");
            return Vec::new();
        }
        if let Some(parent) = self.folder_above(archive) {
            self.state.change_dir(&parent, Some(archive), None, "chdir");
        }
        self.state
            .flash_info("archive closed; its changes were discarded");
        self.unmount_archive(archive)
    }

    /// Each archive `mount` is inside, nearest first, for a write to find it where it
    /// was read. One that isn't open, or that is to lose what `mount` is of, can't
    /// take the write: the reason.
    fn archives_around(&self, mount: &ArchiveMount) -> Result<Vec<Origin>, String> {
        let mut around = Vec::new();
        let mut inner = mount;
        while inner.depth > 0 {
            let source = inner.source();
            let mut mounts = self.state.mounts.iter();
            let outer = mounts.find(|m| source.starts_with(&m.staging_root));
            let name = display_name(inner.archive());
            let outer = outer.ok_or_else(|| format!("the archive {name} is in was closed"))?;
            let rel = source.strip_prefix(&outer.staging_root).unwrap_or(source);
            let entry = outer.placed_at(rel).map(|entry| entry.inner.as_str());
            if entry.is_some_and(|entry| outer.journal.is_deleted(entry)) {
                let outer = display_name(outer.archive());
                return Err(format!("{name} is removed in {outer}, not written yet"));
            }
            around.push(Origin::of(&outer.index));
            inner = outer;
        }
        Ok(around)
    }

    /// The write-back op for a mount, or `None` when there is nothing to write.
    ///
    /// The plan is built here, on the main thread, from the journal plus a fresh
    /// stat of the staged files — the comparison against what spyc recorded at
    /// materialize time is what notices an edit made by an editor or an agent.
    fn write_effect(&mut self, archive: &Path) -> Option<Effect> {
        const MB: u64 = 1024 * 1024;
        if self.refuse_while_written(archive)
            || self.refuse_while_copied_into(archive)
            || self.refuse_mounted_inside(archive)
        {
            return None;
        }
        let snapshot_limit = self
            .state
            .active_project()
            .config
            .archive
            .snapshot_max_mb
            .saturating_mul(MB);
        // Everything the op needs is gathered before the first flash, so the
        // immutable read of the mount ends before the mutable borrow begins.
        let prepared = {
            let mount = self.state.mounts.get(archive)?;
            let now = self.staged_now(mount);
            let within = self.archives_around(mount);
            if !mount.is_dirty() && !differs(&mount.staged, &now) {
                None
            } else if let Some(why) =
                crate::app::state::archive::read_only_refusal(&mount.capability)
            {
                // Each edit is refused when it's made; this catches an edit
                // saved outside spyc, which nothing could refuse.
                Some(Err(why))
            } else if let Err(why) = &within {
                Some(Err(not_written(archive, why)))
            } else {
                let op = ArchiveOp::Write {
                    steps: crate::archive::plan_repack(
                        &mount.index,
                        &mount.journal,
                        &mount.staged,
                        &now,
                    ),
                    within: within.unwrap_or_default(),
                    index: Box::new(mount.index.clone()),
                    staging_root: mount.staging_root.clone(),
                    opts: crate::archive::write::RepackOptions {
                        snapshot_original: mount.index.compressed_size <= snapshot_limit,
                        free_space_margin: 8 * MB,
                        verify_budget: self
                            .state
                            .active_project()
                            .config
                            .archive
                            .extract_budget_mb
                            .saturating_mul(MB),
                    },
                };
                Some(Ok((op, now)))
            }
        };
        match prepared {
            None => {
                self.state.flash_info("archive: nothing to write");
                None
            }
            Some(Err(why)) => {
                self.state.flash_error(why);
                None
            }
            Some(Ok((op, planned))) => {
                self.start_write(archive, planned);
                self.state
                    .flash_progress(format!("writing {}…", display_name(archive)));
                Some(Effect::Archive(op))
            }
        }
    }
}

/// Says that the archive `name`, open at `at`, has to be unmounted first, and how, in
/// `cols` columns: a path that is cut can't be followed.
fn unmount_first(name: &str, at: &Path, cols: usize) -> String {
    let at = at.display();
    let whole = [
        format!("archive: close {name} first: :cd {at}, then :archive unmount"),
        format!("archive: first :cd {at}, then :archive unmount"),
    ];
    let fits = |said: &String| display_width(said) <= cols;
    whole.into_iter().find(fits).unwrap_or_else(|| {
        let listed = |name: &str| {
            format!("first :archive unmount {name}, inside it (:archive list says where)")
        };
        let room = cols.saturating_sub(display_width(&listed("")));
        listed(&truncate_middle(name, room))
    })
}

/// Names `archives` to pick the one to `verb` from, in `cols` columns. The
/// message row is clipped, not wrapped, so the way on comes first, and names
/// that don't fit are counted.
fn which_one(archives: &[PathBuf], verb: &str, cols: usize) -> String {
    let names = told_apart(archives);
    let all = names.join(", ");
    let counted = |named: &str, more: usize| {
        format!("put the cursor on one: {named} and {more} more (:archive list)")
    };
    let whole = [
        format!("put the cursor on one to {verb}: {all}"),
        format!("put the cursor on one: {all}"),
    ];
    let some = (1..names.len())
        .rev()
        .map(|n| counted(&names[..n].join(", "), names.len() - n));
    let fits = |said: &String| display_width(said) <= cols;
    whole.into_iter().chain(some).find(fits).unwrap_or_else(|| {
        let more = names.len() - 1;
        let room = cols.saturating_sub(display_width(&counted("", more)));
        counted(&truncate_middle(&names[0], room), more)
    })
}

/// Each archive's file name, with as many of the folders above it as tell it
/// from the others.
fn told_apart(archives: &[PathBuf]) -> Vec<String> {
    let name = |archive: &PathBuf| {
        let parts: Vec<_> = archive.components().collect();
        let end = (1..parts.len())
            .map(|n| parts[parts.len() - n..].iter().collect::<PathBuf>())
            .find(|end| archives.iter().filter(|a| a.ends_with(end)).count() == 1)
            .unwrap_or_else(|| archive.clone());
        spyc_jar::clean::seen(&end.to_string_lossy())
    };
    archives.iter().map(name).collect()
}
