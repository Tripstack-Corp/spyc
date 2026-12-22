//! What becomes of an archive's unwritten changes as spyc ends. They live in
//! this process and its staging trees, and no saved session carries a mount,
//! so a spyc that ends drops them. Every way out that has someone to ask asks
//! first, naming the archives ([`App::ask_about_unwritten`]); a yes lets go
//! what the question named ([`App::agree_to_drop`]) and no more. An archive
//! changed since, as by an agent saving a member while `^d`'s session jar
//! starts, is found as the staging trees go ([`App::clean_all_staging`]): its
//! tree is moved to a folder of its own, under [`KEPT`], which no start's sweep
//! deletes, with a list of the changes beside it.
//!
//! A spyc that is killed, terminated or loses its terminal can ask nobody and
//! may run nothing more, so the list is kept up as the changes are made:
//! [`App::settle_unwritten_notes`] writes each changed archive's beside its
//! staging tree ([`NOTED`]) and removes it once nothing is unwritten. The next
//! start's sweep moves a dead spyc's tree with such a list to a kept folder,
//! and every start says which are there ([`App::say_kept_archives`]) until the
//! person deletes them.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::app::App;
use crate::archive::Change;

/// What the folder of an archive's kept changes is called, before what its
/// staging tree was. No process id opens it, so no spyc's sweep of the trees
/// of dead processes takes it.
const KEPT: &str = "unwritten-";

/// The extracted files in a kept folder, the changed ones among them.
const FILES: &str = "files";

/// The archive's path and its changes, in a kept folder.
const NOTE: &str = "changes.txt";

/// What a staging tree's name is followed by in its list of unwritten
/// changes, a file beside it while its spyc runs.
pub(super) const NOTED: &str = ".changed";

/// The archives whose unwritten changes the person was asked about, and the
/// lists of those there are.
#[derive(Debug, Default)]
pub struct Unwritten {
    /// Those the last question named.
    named: Vec<PathBuf>,
    /// Those a yes let go, for the spyc that ends now.
    agreed: Vec<PathBuf>,
    /// Each changed archive's staging tree, and the changes its list has.
    noted: HashMap<PathBuf, (PathBuf, Vec<Change>)>,
}

impl App {
    /// What leaving spyc for good would drop, for a refusal to say: how many
    /// archives have changes nobody has written back, one an agent just made
    /// among them.
    pub(in crate::app) fn unwritten_archives(&mut self) -> Option<String> {
        self.scan_archive_edits();
        said_unwritten(self.dirty_mounts().len())
    }

    /// [`Self::unwritten_archives`], for a question whose yes drops them.
    pub(in crate::app) fn ask_about_unwritten(&mut self) -> Option<String> {
        self.scan_archive_edits();
        self.runtime.handover_state.unwritten.named = self.dirty_mounts();
        said_unwritten(self.runtime.handover_state.unwritten.named.len())
    }

    /// spyc ends, the last question answered yes or with nothing to name:
    /// what it named may go.
    pub(in crate::app) fn agree_to_drop(&mut self) {
        let unwritten = &mut self.runtime.handover_state.unwritten;
        unwritten.agreed = std::mem::take(&mut unwritten.named);
    }

    /// The archives with unwritten changes, for `spyc shutdown`'s question to
    /// name.
    pub(in crate::app) fn unwritten_named(&mut self) -> Vec<String> {
        self.scan_archive_edits();
        let dirty = self.dirty_mounts();
        dirty.iter().map(|a| a.display().to_string()).collect()
    }

    /// `spyc shutdown` ends the session, its user having let go the unwritten
    /// changes to `drop`, archives as [`Self::unwritten_named`] names them.
    pub(in crate::app) fn let_go_of(&mut self, drop: &[String]) {
        self.runtime.handover_state.unwritten.agreed = (self.state.mounts.iter())
            .map(|m| m.archive().to_path_buf())
            .filter(|a| drop.contains(&a.display().to_string()))
            .collect();
    }

    /// spyc stays after all: a later end drops nothing on this yes.
    pub(in crate::app) fn withdraw_agreement(&mut self) {
        self.runtime.handover_state.unwritten.agreed.clear();
    }

    /// Bring each archive's list of unwritten changes up to its journal, for
    /// the spyc that starts after this one was killed. Writes only what
    /// changed since the last pass.
    pub(in crate::app) fn settle_unwritten_notes(&mut self) {
        use crate::state::private;
        let noted = &mut self.runtime.handover_state.unwritten.noted;
        let mounts = &self.state.mounts;
        noted.retain(|archive, (root, _)| {
            let still = mounts
                .get(archive)
                .is_some_and(crate::archive::mount::ArchiveMount::is_dirty);
            if !still {
                let _ = private::remove(&note_beside(root));
            }
            still
        });
        for mount in mounts.iter().filter(|m| m.is_dirty()) {
            let (archive, changes) = (mount.archive(), mount.journal.changes());
            if noted.get(archive).is_some_and(|(_, had)| had == changes) {
                continue;
            }
            let root = mount.staging_root.clone();
            let note = note_of(archive, changes);
            if let Err(e) = private::write(&note_beside(&root), note.as_bytes()) {
                crate::spyc_debug!("archive: no list beside {}: {e:#}", root.display());
            }
            noted.insert(archive.to_path_buf(), (root, changes.to_vec()));
        }
    }

    /// spyc ends with nobody to ask, its terminal gone: the staging trees
    /// stay, and their lists have every change made until now.
    pub(in crate::app) fn leave_unwritten_noted(&mut self) {
        self.scan_archive_edits();
        self.settle_unwritten_notes();
    }

    /// Say which archives' unwritten changes are kept from a spyc that ended,
    /// at every start until their folders are deleted: the flash that they
    /// are, the event log where.
    pub(in crate::app) fn say_kept_archives(&mut self) {
        let kept = kept_folders();
        let Some((_, first)) = kept.first() else {
            return;
        };
        for (folder, archive) in &kept {
            self.state.note_event(&format!(
                "unwritten changes to {} are kept in {}: copy out what you need, \
                 then delete that folder",
                shown(archive),
                shown(folder)
            ));
        }
        let of = match kept.len() {
            1 => spyc_jar::clean::shown_name(&super::display_name(first)),
            n => format!("{n} archives"),
        };
        let mut said = format!(
            "unwritten changes to {of}, from a spyc that ended, are kept (:events says where)"
        );
        // The restore's own word came first, and isn't lost under this one.
        if let Some(before) = self.state.flash.take() {
            said = format!("{said}; {}", before.text);
        }
        self.state.flash_error(said);
    }

    /// Remove every staging tree this process created, as it ends; the
    /// startup sweep is the backstop for a process that died. Looks for
    /// changes once more first: an archive with some that nobody let go is
    /// kept, and spyc says where.
    pub(in crate::app) fn clean_all_staging(&mut self) {
        self.scan_archive_edits();
        let mut failed = Vec::new();
        let mut unasked = self.dirty_mounts();
        unasked.retain(|a| !self.runtime.handover_state.unwritten.agreed.contains(a));
        for archive in unasked {
            let Some(mount) = self.state.mounts.get(&archive) else {
                continue;
            };
            let root = mount.staging_root.clone();
            let at = match keep(&root, &note_of(&archive, mount.journal.changes())) {
                Ok(kept) => kept,
                Err(e) => {
                    crate::spyc_debug!("archive: {} stays: {e:#}", root.display());
                    failed.push(root.clone());
                    root
                }
            };
            let said = format!(
                "unwritten changes to {} are kept in {}",
                shown(&archive),
                shown(&at)
            );
            self.state.note_event(&said);
            let _ = writeln!(std::io::stderr(), "spyc: {said}");
        }
        // A tree that couldn't be moved stays, its list beside it, for the
        // next start to try again.
        self.settle_unwritten_notes();
        self.runtime.handover_state.unwritten.noted.clear();
        for root in self.state.mounts.drain_all() {
            if !failed.contains(&root) {
                let _ = crate::state::private::remove(&note_beside(&root));
                let _ = crate::state::private::remove_tree(&root);
            }
        }
    }
}

/// `archives` archives with unwritten changes, in words.
fn said_unwritten(archives: usize) -> Option<String> {
    (archives > 0).then(|| format!("{archives} archive(s) have unwritten changes (:archive write)"))
}

/// A path, for a line of text.
fn shown(path: &Path) -> String {
    spyc_jar::clean::shown_path(&crate::paths::display_tilde(path), PATH_SHOWN)
}

/// How much of a path a line shows.
const PATH_SHOWN: usize = 400;

/// What [`NOTE`] says: the archive's path on its first line, then a line for
/// each change, a delete or a rename having no file to show for it.
fn note_of(archive: &Path, changes: &[Change]) -> String {
    let mut lines = vec![archive.display().to_string(), String::new()];
    lines.extend(changes.iter().map(|change| match change {
        Change::Added { inner } => format!("added {inner}"),
        Change::Replaced { inner } => format!("changed {inner}"),
        Change::Deleted { inner } => format!("deleted {inner}"),
        Change::Renamed { from, to } => format!("renamed {from} to {to}"),
    }));
    lines.join("\n") + "\n"
}

/// Where the list of the staging tree `root`'s unwritten changes is.
fn note_beside(root: &Path) -> PathBuf {
    let mut name = root.file_name().unwrap_or_default().to_os_string();
    name.push(NOTED);
    root.with_file_name(name)
}

/// Keep the staging tree `root` of a spyc that has gone, whose list of
/// unwritten changes is at `note`. The list goes last, so a start that sweeps
/// at the same moment never sees the tree without it. A tree that can't be
/// moved stays, with its list, for the next start.
pub(super) fn keep_left(root: &Path, note: &Path) {
    use crate::state::private;
    let Ok(text) = private::read_to_string(note) else {
        return;
    };
    let had_tree = private::look(root).is_ok();
    let Ok(kept) = keep(root, &text) else {
        return;
    };
    if private::remove(note).is_err() && !had_tree {
        // Another spyc starting now kept it first.
        let _ = private::remove_tree(&kept);
    }
}

/// The folders of kept changes, each with its archive's path, oldest first.
fn kept_folders() -> Vec<(PathBuf, PathBuf)> {
    let Some(root) = super::archives_root() else {
        return Vec::new();
    };
    let mut kept: Vec<(PathBuf, PathBuf)> = crate::state::private::list(&root)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.is_dir() && e.name.to_string_lossy().starts_with(KEPT))
        .map(|e| {
            let note = crate::state::private::read_to_string(&e.path.join(NOTE));
            let archive = note.ok().and_then(|n| n.lines().next().map(PathBuf::from));
            let archive = archive.unwrap_or_else(|| PathBuf::from("an archive"));
            (e.path, archive)
        })
        .collect();
    kept.sort();
    kept
}

/// Move the staging tree `root` to a kept folder with `note` in it, and
/// return the folder. The note is written first: a crash in between leaves
/// the tree where it was. A mount that extracted nothing has no tree.
fn keep(root: &Path, note: &str) -> std::io::Result<PathBuf> {
    use crate::state::private;
    let name = root.file_name().unwrap_or_default().to_string_lossy();
    let kept = root.with_file_name(format!("{KEPT}{}-{name}", crate::sysinfo::epoch_nanos()));
    private::make_dir(&kept)?;
    let moved = private::write(&kept.join(NOTE), note.as_bytes()).and_then(|()| {
        match private::rename(root, &kept.join(FILES)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    });
    if let Err(e) = moved {
        let _ = private::remove_tree(&kept);
        return Err(e);
    }
    Ok(kept)
}
