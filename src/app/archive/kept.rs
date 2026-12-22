//! What becomes of an archive's unwritten changes as spyc ends. They live in
//! this process and its staging trees, and no saved session carries a mount,
//! so a spyc that ends drops them. Every way out that has someone to ask asks
//! first, naming the archives ([`App::ask_about_unwritten`]); a yes lets go
//! what the question named ([`App::agree_to_drop`]) and no more. An archive
//! changed since, as by an agent saving a member while `^d`'s session jar
//! starts, is found as the staging trees go ([`App::clean_all_staging`]): its
//! tree is moved to a folder of its own, [`KEPT`]`*`, which no start's sweep
//! deletes, with a list of the changes beside it.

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

/// The archives whose unwritten changes the person was asked about.
#[derive(Debug, Default)]
pub struct Unwritten {
    /// Those the last question named.
    named: Vec<PathBuf>,
    /// Those a yes let go, for the spyc that ends now.
    agreed: Vec<PathBuf>,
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
        self.runtime.unwritten.named = self.dirty_mounts();
        said_unwritten(self.runtime.unwritten.named.len())
    }

    /// spyc ends, the last question answered yes or with nothing to name:
    /// what it named may go.
    pub(in crate::app) fn agree_to_drop(&mut self) {
        self.runtime.unwritten.agreed = std::mem::take(&mut self.runtime.unwritten.named);
    }

    /// spyc stays after all: a later end drops nothing on this yes.
    pub(in crate::app) fn withdraw_agreement(&mut self) {
        self.runtime.unwritten.agreed.clear();
    }

    /// Remove every staging tree this process created, as it ends; the
    /// startup sweep is the backstop for a process that died. Looks for
    /// changes once more first: an archive with some that nobody let go is
    /// kept, and spyc says where.
    pub(in crate::app) fn clean_all_staging(&mut self) {
        self.scan_archive_edits();
        let mut failed = Vec::new();
        for archive in self.dirty_mounts() {
            if self.runtime.unwritten.agreed.contains(&archive) {
                continue;
            }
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
        for root in self.state.mounts.drain_all() {
            if !failed.contains(&root) {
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
    let mut note = format!("{}\n\n", archive.display());
    for change in changes {
        note.push_str(&match change {
            Change::Added { inner } => format!("added {inner}\n"),
            Change::Replaced { inner } => format!("changed {inner}\n"),
            Change::Deleted { inner } => format!("deleted {inner}\n"),
            Change::Renamed { from, to } => format!("renamed {from} to {to}\n"),
        });
    }
    note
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
