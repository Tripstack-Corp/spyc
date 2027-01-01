//! Paths in a mount's staging tree that another program may still know: each
//! file spyc puts there is one an agent can save, at any time after. Most are
//! recorded (`ArchiveMount::staged`) and compared with that record. This is the
//! rest (#2591, #2575).
//!
//! - A member spyc is extracting has no record until the loop hears of it.
//!   [`Placed`] has what the worker put there, from before the file is.
//! - A member with no copy of spyc's now, as one discarded, or one that was
//!   extracted before the archive was written and read again. Any file at its
//!   place is a save.
//! - A path the member had before a write renamed or removed it. A save there is
//!   copied to the member's place, or is a file to add, under a name no other
//!   has. A member with the old name is extracted elsewhere
//!   (`crate::archive::given::Places`), but a file the user brings in under that
//!   very name has the path from then on.
//!
//! The last two are in `ArchiveMount::given`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::display_name;
use super::edits::{AUTO_SCAN_MAX, stat_file};
use super::extracted::Tree;
use crate::app::App;
use crate::archive::given::{Owner, folded};
use crate::archive::index::ArchiveEntryKind;
use crate::archive::journal::StagedStat;
use crate::archive::mount::ArchiveMount;
use crate::state::private;

/// The files spyc's workers put in staging trees that the loop hasn't recorded,
/// as they left them. Shared with each worker, which notes a file before it is
/// there: one the loop finds and this doesn't have is another program's.
#[derive(Debug, Clone, Default)]
pub struct Placed(Arc<Mutex<HashMap<PathBuf, Vec<StagedStat>>>>);

impl Placed {
    fn lock(&self) -> MutexGuard<'_, HashMap<PathBuf, Vec<StagedStat>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// spyc is about to put a file at `at`, as `stat` has it.
    pub fn note(&self, at: &Path, stat: StagedStat) {
        self.lock().entry(at.to_path_buf()).or_default().push(stat);
    }

    /// Whether `stat` is of a file spyc put at `at`.
    pub(super) fn is_spycs(&self, at: &Path, stat: &StagedStat) -> bool {
        self.lock().get(at).is_some_and(|put| put.contains(stat))
    }

    fn take(&self, at: &Path) -> Vec<StagedStat> {
        self.lock().remove(at).unwrap_or_default()
    }
}

/// What the loop shares with its archive workers.
#[derive(Debug, Default)]
pub struct Shared {
    /// The cancel flag of the last mount the user started, so that a long
    /// tarball can be abandoned with `:archive cancel`. Replaced per mount, so
    /// cancelling one never cancels the next; a mount started in the background
    /// keeps its own (`App::mount_cancel`).
    pub cancel: Arc<AtomicBool>,
    /// What the workers extract (`App::record_staged`).
    pub placed: Placed,
    /// What is being copied in (`App::copy_in`).
    pub copies: super::writes::CopiesIn,
    /// What is being copied out (`App::copy_out`).
    pub copied_out: super::copy_out::CopiesOut,
    /// What archives that spyc moved or removed left in their staging trees.
    pub left: Left,
}

/// The staging trees of archives that spyc moved or removed.
#[derive(Debug, Default)]
pub struct Left {
    /// Those still at their path, which a yank may read.
    pub in_place: Vec<Tree>,
    /// Those moved out of it for another archive: no path anybody has leads there.
    pub aside: Vec<Tree>,
}

/// Whether `stat`, of the file at `at` that is `mount`'s member `inner` and
/// that no record is of, is a save another program made. A link, or a file
/// where the archive has something else, is not taken for one.
pub(super) fn unrecorded_save(
    mount: &ArchiveMount,
    inner: &str,
    stat: &StagedStat,
    placed: &Placed,
) -> bool {
    mount.index.get(inner).is_some_and(|entry| {
        let at = mount.staging_path(entry);
        entry.kind == ArchiveEntryKind::File
            && private::look(&at).is_ok_and(|found| found.is_file())
            && !placed.is_spycs(&at, stat)
    })
}

/// Whether `now`, the stat of `mount`'s copy of `inner`, is of a save: it isn't as
/// spyc recorded it, or is an [`unrecorded_save`].
pub(super) fn is_saved(
    mount: &ArchiveMount,
    inner: &str,
    now: &StagedStat,
    placed: &Placed,
) -> bool {
    mount.staged.get(inner).map_or_else(
        || unrecorded_save(mount, inner, now, placed),
        |recorded| recorded != now,
    )
}

impl App {
    /// A member's extraction landed at `real`: record it as spyc left it, so
    /// that a save made since is a change. With nothing noted, spyc found a file
    /// there and left it: it is as it was recorded before, or, never recorded,
    /// another program's.
    pub(super) fn record_staged(&mut self, real: &Path) {
        let put = self.runtime.archive_shared.placed.take(real);
        let Some((archive, inner)) = self.staged_owner(real) else {
            return;
        };
        let Some(mount) = self.state.mounts.get_mut(&archive) else {
            return;
        };
        let Some(now) = stat_file(real) else {
            return;
        };
        let entry = mount.index.get(&inner);
        if entry.is_none_or(|entry| entry.kind != ArchiveEntryKind::File) {
            mount.staged.insert(inner, now);
            return;
        }
        let own = put
            .contains(&now)
            .then_some(now)
            .or_else(|| mount.staged.get(&inner).copied())
            .or_else(|| put.first().copied());
        if let Some(own) = own {
            mount.staged.insert(inner.clone(), own);
        }
        // For the next check to look at.
        if own != Some(now) && !mount.editing.contains(&inner) {
            mount.editing.push(inner);
        }
    }

    /// Take each save at a path its member no longer has: its bytes go to the
    /// member's place, as an editor's do (`App::put_back_edits`), and the member
    /// is changed, or, one the archive no longer has, a file to add. A watched
    /// mount looks at what the watch named, and one that isn't at every such path
    /// if `every`, or if there are at most [`AUTO_SCAN_MAX`].
    pub(super) fn take_old_path_saves(&mut self, every: bool) -> bool {
        let mut found = Vec::new();
        let mut failed = Vec::new();
        let mut said = Vec::new();
        let archives: Vec<PathBuf> = self
            .state
            .mounts
            .iter()
            .filter(|m| !m.given.is_empty())
            .map(|m| m.archive().to_path_buf())
            .collect();
        for archive in archives {
            let watch = self.runtime.staging_watches.get_mut(&archive);
            let Some(mount) = self.state.mounts.get_mut(&archive) else {
                continue;
            };
            let rels: Vec<PathBuf> = match watch {
                Some(watch) => watch.old_paths.drain().collect(),
                None if every || mount.given.len() <= AUTO_SCAN_MAX => {
                    mount.given.keys().cloned().collect()
                }
                None => Vec::new(),
            };
            let mut changed = Vec::new();
            for rel in rels {
                match take_save(mount, &rel, &self.runtime.archive_shared.placed) {
                    Ok(Some(save)) => {
                        said.extend(
                            save.again
                                .map(|was| added_again(&archive, &was, &save.inner)),
                        );
                        changed.push(save.inner);
                    }
                    Ok(None) => {}
                    Err(e) => failed.push(format!(
                        "archive: {} is saved but won't be written to the archive: {e:#}",
                        mount.staging_root.join(&rel).display()
                    )),
                }
            }
            if !changed.is_empty() {
                found.push((archive, changed));
            }
        }
        for what in said {
            self.state.flash_info(what);
        }
        for why in failed {
            self.state.flash_error(why);
        }
        self.record_replacements(found)
    }
}

/// What a save of a member that has gone from `archive` is, for a flash: it was
/// `was`, and is `inner` now.
pub(super) fn added_again(archive: &Path, was: &str, inner: &str) -> String {
    let name = display_name(archive);
    let new = if was == inner {
        String::new()
    } else {
        format!(", as {inner}")
    };
    format!("{was} was removed from {name} but saved again, so :archive write adds it{new}")
}

/// A new save at a path given out: of the member `inner`, which its bytes are
/// put in the place of. `again` is what a member that has gone was called.
struct Save {
    inner: String,
    again: Option<String>,
}

/// The new save at `rel`, its bytes put in the member's place; `None` when there is no new save, or `rel` is a place of the archive's own
/// now, which the check of its members looks at.
fn take_save(
    mount: &mut ArchiveMount,
    rel: &Path,
    placed: &Placed,
) -> std::io::Result<Option<Save>> {
    if mount.placed_at(rel).is_some() {
        return Ok(None);
    }
    let at = mount.staging_root.join(rel);
    let Some(given) = mount.given.get(rel) else {
        return Ok(None);
    };
    let Some(found) = private::look(&at).ok().filter(private::Listed::is_file) else {
        return Ok(None);
    };
    let now = StagedStat {
        size: found.len(),
        mtime: found.modified(),
        is_dir: false,
    };
    if given.taken == Some(now) {
        return Ok(None);
    }
    // One brought in under the member's old name is itself, and no save of it.
    if mount.journal.addition_at(rel).is_some() {
        return Ok(None);
    }
    let owner = given.owner.clone();
    // Before the bytes are read: a save in the middle of that is a new one. One
    // that can't be taken is said once.
    if let Some(given) = mount.given.get_mut(rel) {
        given.taken = Some(now);
    }
    if let Some(own) = named_in_another_case(mount, rel, found.ino()) {
        let saved = is_saved(mount, &own, &now, placed);
        return Ok(saved.then_some(Save {
            inner: own,
            again: None,
        }));
    }
    let (inner, again) = match owner {
        Owner::Here(inner) => (inner, None),
        Owner::Gone { name, .. } => (mount.bring_back(rel, &name), Some(name)),
    };
    let to = mount.staging_root.join(mount.place_of(&inner));
    if to != at {
        if let Some(folder) = to.parent() {
            private::make_dir(folder)?;
        }
        if now.size > private::MAX_READ_BACK {
            private::rename(&at, &to)?;
        } else {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut private::open_member(&at)?, &mut bytes)?;
            private::write(&to, &bytes)?;
        }
    }
    Ok(Some(Save { inner, again }))
}

/// The archive's own file that the one found at `rel`, of inode `ino`, is, under
/// a name that differs only in case or in how an accent is composed: some disks
/// have one file for both names.
pub(super) fn named_in_another_case(mount: &ArchiveMount, rel: &Path, ino: u64) -> Option<String> {
    let name = folded(rel);
    let members = mount.index.entries.iter();
    let members = members.map(|entry| (entry.staging_rel(), entry.inner.as_str()));
    let brought = mount.journal.additions();
    let brought = brought.map(|a| (mount.journal.place_of(a), a));
    members
        .chain(brought)
        .filter(|(own, _)| own != rel && folded(own) == name)
        .find(|(own, _)| private::look(&mount.staging_root.join(own)).is_ok_and(|f| f.ino() == ino))
        .map(|(_, inner)| inner.to_string())
}
