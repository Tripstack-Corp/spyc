//! Soft-delete cache for files removed via `R` and items expelled
//! from the inventory.
//!
//! ## Why a separate stage from "real" trash
//!
//! Two-stage: `R` → graveyard (compressed tar.zst, one-keystroke undo inside
//! spyc, for the fat-finger case) → system trash (uncompressed, browsable in
//! the OS's own UI, for long-tail recovery) once the graveyard exceeds its cap.
//!
//! ## Schema
//!
//! Each entry is a pair under `$XDG_STATE_HOME/spyc/graveyard/`:
//!   - `<uuid>.json` — `Entry` metadata (orig path, kind, sizes, ts)
//!   - `<uuid>.tar.zst` — zstd-compressed tarball of the content
//!
//! Single regular files and directory trees use the same shape so
//! there's only one read/write code path. tar's `HeaderMode::Complete`
//! captures mode bits (chmod), mtime, and (best-effort) UID/GID;
//! restore (`fs::ops::unpack_new`) opts in to
//! `set_preserve_permissions(true)` and
//! `set_preserve_mtime(true)`. Symlinks are preserved as symlinks.
//! xattrs / ACLs / macOS resource forks are NOT preserved — adding
//! them later requires PAX extensions in the tar header and is
//! out of scope for v1 (rare on the file types spyc users typically
//! work with).
//!
//! ## Cascade
//!
//! Cap defaults to 500 MB. On `App::new`, while `total > cap`, the oldest entry
//! is unpacked and its paths handed to the system trash, then the spyc artifacts
//! removed (flash: "N items moved to system trash"). Legacy pre-v1.41.0 entries
//! the new reader can't unpack are cascaded the same way.
//!
//! The cascade walks the directory **once** and tracks the running total in
//! memory. It used to re-derive the total from disk per eviction, which is
//! quadratic in filesystem work and — running synchronously in `App::new` —
//! reached the user as a launch that appeared to hang.

#[cfg(not(target_os = "macos"))]
mod home_trash;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

/// Total graveyard cap. When exceeded at startup, oldest entries
/// cascade to the system trash until the total falls below this.
/// 500 MB is generous for source-y deletions but small enough that
/// a stray `R` on a build dir doesn't hide there for weeks.
pub const GRAVEYARD_CAP_BYTES: u64 = 500 * 1024 * 1024;

/// The tarball an entry is written into, zstd-compressed.
type Archive = tar::Builder<zstd::stream::write::Encoder<'static, Box<dyn std::io::Write>>>;

/// Write a tarball of what `append` puts in it to `file`. Most of a small one, or all
/// of it, is written by the last step, which a full disk fails as it does any other.
fn pack(
    file: impl std::io::Write + 'static,
    append: impl FnOnce(&mut Archive) -> std::io::Result<()>,
) -> std::io::Result<()> {
    // Default level (3) is a good speed/ratio balance for the source-y files this
    // typically holds.
    let mut builder = tar::Builder::new(zstd::stream::write::Encoder::new(
        Box::new(file) as Box<dyn std::io::Write>,
        0,
    )?);
    // Capture full metadata (mode, mtime, uid, gid). UID/GID restore is best-effort
    // and silently no-ops without root.
    builder.mode(tar::HeaderMode::Complete);
    builder.follow_symlinks(false);
    append(&mut builder)?;
    builder.into_inner()?.finish()?.flush()
}

/// What the entry held. Files and dirs share the same on-disk
/// shape (a tarball with one or many entries); the kind drives the
/// human-facing label (e.g. "file foo.txt" vs "dir src/ (12 files)").
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
}

/// Per-entry metadata. The `<uuid>.tar.zst` blob lives next to the
/// `<uuid>.json` that describes it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// Stable identifier (used for the filename pair).
    pub id: String,
    /// Absolute path of the root we removed (the directory itself,
    /// or the single file). Restore-to-original puts it back here.
    pub orig_path: PathBuf,
    /// Basename of `orig_path` — cached so the viewer doesn't have
    /// to re-derive it on every render.
    pub filename: String,
    /// `File`, `Dir`, or `Symlink`. Drives the viewer label and the
    /// "(N files)" annotation.
    pub kind: EntryKind,
    /// Number of paths inside the tarball. 1 for files / symlinks;
    /// for dirs, the recursive file count (excluding the root dir
    /// itself).
    pub file_count: u64,
    /// Total uncompressed size (sum of file sizes, in bytes). For
    /// dirs this is the tree size; for files / symlinks the file
    /// size.
    pub uncompressed_size: u64,
    /// Compressed `.tar.zst` size on disk. Used for the cap check.
    pub compressed_size: u64,
    /// Epoch seconds when the entry was written.
    pub timestamp: u64,
}

/// In-memory snapshot of the on-disk graveyard. Loaded at startup
/// (and after each mutation) by walking the directory and parsing
/// every `.json`. Sorted newest-first so the viewer naturally puts
/// the most-recent removal at the cursor.
#[derive(Debug, Default, Clone)]
pub struct Graveyard {
    pub entries: Vec<Entry>,
}

impl Graveyard {
    pub fn load() -> Self {
        let Some(dir) = graveyard_dir() else {
            return Self::default();
        };
        let mut entries = read_entries(&dir);
        entries.sort_by_key(|e| std::cmp::Reverse(e.timestamp));
        Self { entries }
    }

    /// Whether the graveyard is in `at`, or is reached through it: removed, `at` would
    /// take along what was just put there.
    pub fn is_in(at: &Path) -> bool {
        use std::os::unix::fs::MetadataExt as _;
        let id = |at: &Path| {
            let there = std::fs::symlink_metadata(at).ok()?;
            Some((there.dev(), there.ino()))
        };
        let (Some(dir), Some(it)) = (graveyard_dir(), id(at)) else {
            return false;
        };
        let real = dir
            .ancestors()
            .find_map(|on| std::fs::canonicalize(on).ok());
        [Some(dir), real]
            .iter()
            .flatten()
            .any(|way| way.ancestors().any(|on| id(on) == Some(it)))
    }

    /// Total compressed size on disk. Used for the cascade check.
    pub fn total_bytes(&self) -> u64 {
        self.entries.iter().map(|e| e.compressed_size).sum()
    }

    /// Move `src` into the graveyard. Returns the new entry, or an
    /// error if anything in the tar/zstd/io chain fails. The source
    /// path is **not** removed by this call — callers (`R` handler,
    /// `inventory::move_to_graveyard`) own that step so the caller
    /// can decide what to do on failure (don't unlink if archiving
    /// fails).
    pub fn write_entry(src: &Path) -> std::io::Result<Entry> {
        Self::write_held(src).map(|(entry, _)| entry)
    }

    /// [`Self::write_entry`], for a `src` that is removed next: until the lock is
    /// dropped, no spyc brings the entry back ([`Self::take_back`]).
    pub fn write_held(src: &Path) -> std::io::Result<(Entry, Held)> {
        let name = src
            .file_name()
            .ok_or_else(|| std::io::Error::other("path has no filename"))?;
        // Of the folder alone: `src` may be a link, whose place isn't that of what it
        // leads to.
        let folder = src.parent().filter(|at| !at.as_os_str().is_empty());
        let folder = std::fs::canonicalize(folder.unwrap_or(Path::new(".")));
        let orig_path = folder.map_or_else(|_| src.to_path_buf(), |folder| folder.join(name));
        Self::write_held_as(src, &name.to_string_lossy(), orig_path)
    }

    /// Like `write_entry` but with caller-supplied display name (the
    /// basename inside the tarball) and `orig_path` (the metadata
    /// field). Used by `worktree_clean` so the graveyard's recorded
    /// "original path" is the user's source, not the staging copy it
    /// happens to read from.
    pub fn write_entry_as(
        src: &Path,
        display_name: &str,
        orig_path: PathBuf,
    ) -> std::io::Result<Entry> {
        Self::write_held_as(src, display_name, orig_path).map(|(entry, _)| entry)
    }

    fn write_held_as(
        src: &Path,
        display_name: &str,
        orig_path: PathBuf,
    ) -> std::io::Result<(Entry, Held)> {
        let md = std::fs::symlink_metadata(src)?;
        let kind = if md.file_type().is_symlink() {
            EntryKind::Symlink
        } else if md.is_dir() {
            EntryKind::Dir
        } else {
            EntryKind::File
        };
        // Single root inside the archive — the display name. On
        // restore we untar into a destination dir and that name
        // appears there (file or dir). For dirs we MUST use
        // `append_dir_all` — `append_path_with_name` only writes
        // the dir entry itself, not the contents.
        let append = |builder: &mut Archive| match kind {
            EntryKind::Dir => builder.append_dir_all(display_name, src),
            EntryKind::File | EntryKind::Symlink => {
                builder.append_path_with_name(src, display_name)
            }
        };
        let sizes = || match kind {
            EntryKind::File | EntryKind::Symlink => (1, md.len()),
            EntryKind::Dir => walk_size(src),
        };
        Self::archive(kind, display_name, orig_path, append, sizes)
    }

    /// [`Self::write_entry_as`] for the file `file` has open, as it is now:
    /// an inventory item's stored copy, opened and checked by
    /// `state::private`, so nothing swapped in at its path since is read.
    /// It is archived with `mode`, the item's file's: the stored copy is
    /// closed to its owner, so its own mode isn't the one a restore gives
    /// back.
    pub fn write_file_entry_as(
        file: &mut std::fs::File,
        display_name: &str,
        orig_path: PathBuf,
        mode: u32,
    ) -> std::io::Result<Entry> {
        let md = file.metadata()?;
        let len = md.len();
        let append = |builder: &mut Archive| {
            let mut header = tar::Header::new_gnu();
            header.set_metadata_in_mode(&md, tar::HeaderMode::Complete);
            header.set_mode(mode & 0o7777);
            builder.append_data(&mut header, display_name, file)
        };
        let sizes = || (1, len);
        Self::archive(EntryKind::File, display_name, orig_path, append, sizes)
            .map(|(entry, _)| entry)
    }

    /// A new entry: `append` puts its one root, named `display_name`, in
    /// the tarball, and `sizes` counts its files and bytes after.
    fn archive(
        kind: EntryKind,
        display_name: &str,
        orig_path: PathBuf,
        append: impl FnOnce(&mut Archive) -> std::io::Result<()>,
        sizes: impl FnOnce() -> (u64, u64),
    ) -> std::io::Result<(Entry, Held)> {
        let dir = graveyard_dir()
            .ok_or_else(|| std::io::Error::other("no $HOME / $XDG_STATE_HOME for graveyard"))?;
        crate::state::private::make_dir(&dir)?;

        let id = uuid::Uuid::now_v7().to_string();
        let tar_path = dir.join(format!("{id}.tar.zst"));
        let json_path = dir.join(format!("{id}.json"));

        let tar_file = crate::state::private::open_file(&tar_path, rustix::fs::OFlags::TRUNC)?;
        // Until its `.json` is there: a spyc that starts removes an old one without, which
        // a killed spyc left (`state::health`), unless it is held.
        let held = tar_file.try_clone()?;
        let _ = rustix::fs::flock(&held, rustix::fs::FlockOperation::LockExclusive);
        if let Err(e) = pack(tar_file, append) {
            // What there is of it would keep a full disk full.
            let _ = crate::state::private::remove(&tar_path);
            return Err(e);
        }
        crate::fs::ops::reached("graveyard.packed");

        // Walk to count files + sum uncompressed bytes. Done
        // separately from the tar pass so failures during the walk
        // (permissions, races) don't leave a half-written archive.
        let (file_count, uncompressed_size) = sizes();
        let compressed_size = crate::state::private::look(&tar_path).map_or(0, |f| f.len());

        let entry = Entry {
            id,
            orig_path,
            filename: display_name.to_string(),
            kind,
            file_count,
            uncompressed_size,
            compressed_size,
            timestamp: crate::sysinfo::epoch_secs(),
        };

        // Persist metadata last so a crash mid-write leaves an
        // orphan tarball (cleaned up by health check) rather than
        // an entry with no payload.
        let json = serde_json::to_string_pretty(&entry).map_err(std::io::Error::other)?;
        crate::state::private::write(&json_path, json.as_bytes()).inspect_err(|_| {
            let _ = crate::state::private::remove(&tar_path);
        })?;
        // An older spyc looks at no lock, and a disk may have none. What was archived is
        // removed once this says it is here.
        let there = crate::state::private::look(&tar_path);
        if !there.is_ok_and(|it| it.is_open_in(&held).unwrap_or(false)) {
            let _ = crate::state::private::remove(&json_path);
            return Err(std::io::Error::other(
                "its archive was removed as it was written",
            ));
        }
        Ok((entry, Held(held)))
    }

    /// Restore `entry`'s tarball into `dest_dir`: all of it, once it
    /// is unpacked beside its place, or none. Refuses to overwrite
    /// existing files — caller can flash a clear error and let the
    /// user pick a different destination. Preserves mode bits and
    /// mtime.
    pub fn restore(entry: &Entry, dest_dir: &Path) -> std::io::Result<()> {
        use crate::fs::ops::{or_what_is_no_folder, unpack_where_it_fits};
        let tarball = || zstd::stream::read::Decoder::new(Self::stored(entry)?);
        // Before anything is made: it may not open.
        drop(tarball()?);
        std::fs::create_dir_all(dest_dir).map_err(|e| or_what_is_no_folder(e, dest_dir))?;
        unpack_where_it_fits(tarball, &entry.filename, dest_dir)
    }

    /// [`Self::restore`], and the entry leaves the graveyard. One that another restore or
    /// a purge has is left to it. So is one whose source is still being removed: what is
    /// there yet would be taken for restored already, and then go.
    pub fn take_back(entry: &Entry, dest_dir: &Path) -> Result<(), NotBack> {
        let _on_its_way = OnItsWay::begin_as(entry, Way::Back).map_err(|way| {
            NotBack::Taken(match way {
                Way::Back => "it is being restored already",
                Way::ToTrash => "it is already being moved to the system trash",
            })
        })?;
        match Self::stored(entry) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(NotBack::Taken("it has left the graveyard already"));
            }
            Ok(file) if crate::state::private::is_held(&file) => {
                return Err(NotBack::Taken("it is still being removed"));
            }
            _ => {}
        }
        Self::restore(entry, dest_dir).map_err(NotBack::Failed)?;
        Self::delete_entry(entry);
        Ok(())
    }

    /// `entry`'s compressed tarball, open to read.
    fn stored(entry: &Entry) -> std::io::Result<std::fs::File> {
        let dir = graveyard_dir()
            .ok_or_else(|| std::io::Error::other("no $HOME / $XDG_STATE_HOME for graveyard"))?;
        let tar_path = dir.join(format!("{}.tar.zst", entry.id));
        let stored = crate::state::private::open_stored(&tar_path);
        Ok(stored
            .map_err(|e| crate::fs::ops::failed_at(e, &tar_path))?
            .0)
    }

    /// Delete `entry`'s spyc artifacts (.json and .tar.zst). Used
    /// by the cascade after the content has been handed to the
    /// system trash, and by the viewer's `dd`/`x` purge. Failures
    /// are swallowed (best-effort cleanup; the orphan path will
    /// be cleared by the next health check).
    pub fn delete_entry(entry: &Entry) {
        let Some(dir) = graveyard_dir() else {
            return;
        };
        let _ = crate::state::private::remove(&dir.join(format!("{}.json", entry.id)));
        let _ = crate::state::private::remove(&dir.join(format!("{}.tar.zst", entry.id)));
    }

    /// Push `entry` into the system trash by unpacking the tarball
    /// and handing each top-level path to
    /// [`crate::fs::trash`]. This is what the cascade calls per entry,
    /// and what the viewer's `dd`/`x` purge also calls.
    ///
    /// On success, the spyc artifacts are removed: what the trash has is
    /// on its disk by then. On failure, the
    /// entry stays put so the user can retry. One that is on its way
    /// is not sent beside itself.
    pub fn cascade_entry_to_trash(entry: &Entry) -> std::io::Result<Purge> {
        let _on_its_way = match OnItsWay::begin_as(entry, Way::ToTrash) {
            Ok(on_its_way) => on_its_way,
            Err(Way::ToTrash) => return Ok(Purge::Underway),
            Err(Way::Back) => return Ok(Purge::Restoring),
        };
        if Self::stored(entry).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            return Ok(Purge::Gone);
        }
        Self::unpack_to_trash(entry)?;
        Self::delete_entry(entry);
        let listed = graveyard_dir().map(|dir| dir.join(format!("{}.json", entry.id)));
        if listed.is_some_and(|at| crate::state::private::look(&at).is_ok()) {
            return Err(std::io::Error::other(
                "it is in the system trash, but can't be removed from the graveyard",
            ));
        }
        Ok(Purge::Moved)
    }

    /// On the home trash's own disk ([`home_trash`]).
    #[cfg(not(target_os = "macos"))]
    fn unpack_to_trash(entry: &Entry) -> std::io::Result<()> {
        let stored = Self::stored(entry)?;
        let beside = home_trash::beside(&stored)?;
        let tarball = zstd::stream::read::Decoder::new(stored)?;
        crate::fs::ops::unpack_for(tarball, &entry.filename, &beside, to_trash)
    }

    /// In a temporary directory.
    #[cfg(target_os = "macos")]
    fn unpack_to_trash(entry: &Entry) -> std::io::Result<()> {
        let temp = crate::state::private::temp_dir("spyc-trash-")?;
        Self::restore(entry, temp.path())?;
        // Usually one, by the name we tarred. One that can't be listed is an error, since
        // the entry and the temporary directory go next.
        let held = std::fs::read_dir(temp.path())?.map(|held| held.map(|held| held.path()));
        let held = held.collect::<std::io::Result<Vec<_>>>()?;
        crate::fs::ops::kept_by_the_trash(&held, temp.path(), to_trash).inspect_err(|_| {
            // Its drop can't empty a folder that is closed to writing.
            let _ = crate::fs::ops::remove_unpacked(temp.path());
        })
    }

    /// FIFO cascade: while total bytes > `cap`, send the oldest
    /// entry to the system trash. Pre-v1.41.0 paired
    /// `<uuid>.json` + `<uuid>.dat` entries are silently ignored
    /// (the new reader skips them; we don't try to migrate them
    /// since they're a transient soft-delete cache and major
    /// version bumps can lose their contents). Returns
    /// `(trash_count, error_count)`.
    /// Also the *decision*: returns `(0, 0)` without evicting anything when the
    /// graveyard is already under `cap_bytes`, so callers need not (and must
    /// not) pre-check with their own [`load`](Self::load) — that second walk is
    /// pure cost.
    pub fn cascade_until_under(cap_bytes: u64) -> (usize, usize) {
        // ONE directory walk. The running total is then kept in memory and
        // decremented per successful eviction. Re-deriving it from disk each
        // iteration made this quadratic in filesystem work, and since it runs
        // synchronously in `App::new` that landed on the user as a startup that
        // never finished: measured on a release build with trivial 1 KiB
        // entries, 800 of them took 25s and 801 directory walks.
        let mut g = Self::load();
        let mut trashed = 0usize;
        let mut errors = 0usize;
        let mut total = g.total_bytes();
        // Sort oldest-first for the cascade so users keep their
        // most recent (and most likely undo-target) deletions.
        g.entries.sort_by_key(|e| e.timestamp);
        for entry in g.entries {
            if total < cap_bytes {
                break;
            }
            match Self::cascade_entry_to_trash(&entry) {
                Ok(purge) => {
                    // Only a *successful* eviction frees bytes. A failed one
                    // leaves us over cap, so we move on to the next-oldest
                    // rather than stopping — matching the previous behaviour,
                    // which re-read the unchanged total and kept going. What
                    // the user purges meanwhile counts as freed, not as ours.
                    total = total.saturating_sub(entry.compressed_size);
                    trashed += usize::from(purge == Purge::Moved);
                }
                Err(_) => errors += 1,
            }
        }
        (trashed, errors)
    }
}

/// The lock on an entry's archive, which [`Graveyard::write_held`] gives.
pub struct Held(std::fs::File);

impl Drop for Held {
    fn drop(&mut self) {
        // A child on its way to its `exec` has the file open too.
        let _ = rustix::fs::flock(&self.0, rustix::fs::FlockOperation::Unlock);
    }
}

/// What came of a purge that didn't fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purge {
    /// The entry is in the system trash.
    Moved,
    /// Another purge in this spyc has it, and hasn't ended.
    Underway,
    /// A restore in this spyc has it, and hasn't ended.
    Restoring,
    /// It had left the graveyard.
    Gone,
}

/// Why [`Graveyard::take_back`] brought nothing back.
#[derive(Debug)]
pub enum NotBack {
    /// Another act has the entry, or had it: no restore anywhere would bring it.
    Taken(&'static str),
    /// It wouldn't go to that folder. It is in the graveyard still.
    Failed(std::io::Error),
}

impl std::fmt::Display for NotBack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Taken(why) => f.write_str(why),
            Self::Failed(e) => write!(f, "{e:#}"),
        }
    }
}

/// Where an entry goes from the graveyard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    ToTrash,
    Back,
}

/// The tarballs whose purge or restore goes on in this spyc: `dd`, `Z`, `p`, `:undo` and
/// the trim at the start each have a thread of their own, and one may wait on Finder for
/// long.
static ON_THEIR_WAY: Mutex<BTreeMap<PathBuf, Way>> = Mutex::new(BTreeMap::new());

/// An entry's place in [`ON_THEIR_WAY`], until this drops.
struct OnItsWay(PathBuf);

impl OnItsWay {
    /// The way another takes it, when one has it.
    fn begin_as(entry: &Entry, way: Way) -> Result<Self, Way> {
        let tarball = graveyard_dir()
            .unwrap_or_default()
            .join(format!("{}.tar.zst", entry.id));
        let mut on_their_way = on_their_way();
        // None is made when refused: its drop would take the other's place.
        if let Some(way) = on_their_way.get(&tarball) {
            return Err(*way);
        }
        on_their_way.insert(tarball.clone(), way);
        drop(on_their_way);
        Ok(Self(tarball))
    }

    /// To the system trash; none when another has it.
    #[cfg(test)]
    fn begin(entry: &Entry) -> Option<Self> {
        Self::begin_as(entry, Way::ToTrash).ok()
    }
}

/// `entry` as one whose purge goes on, until what this gives drops.
#[cfg(test)]
pub fn on_its_way(entry: &Entry) -> impl Drop + use<> {
    OnItsWay::begin(entry).expect("no other purge has it")
}

/// Hold up whatever would take an entry, until what this gives drops.
#[cfg(test)]
pub fn none_begins() -> impl Drop {
    on_their_way()
}

impl Drop for OnItsWay {
    fn drop(&mut self) {
        on_their_way().remove(&self.0);
    }
}

fn on_their_way() -> MutexGuard<'static, BTreeMap<PathBuf, Way>> {
    ON_THEIR_WAY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Hand `paths` to the system trash.
fn to_trash(paths: &[PathBuf]) -> std::io::Result<()> {
    let why = |e| std::io::Error::other(format!("trash: {e}"));
    crate::fs::trash::to_trash(paths).map_err(why)
}

fn graveyard_dir() -> Option<PathBuf> {
    crate::state::state_root().map(|r| r.join("graveyard"))
}

// Counts `read_entries` calls so tests can assert how many times a code path
// walks the graveyard directory. A full walk is `read_dir` plus one file read
// and one `exists` per entry, so "how many walks" is the cost that matters.
//
// Thread-local, not a global: the test binary runs cases in parallel, and a
// shared counter would mix one test's walks into another's assertion. Pairs with
// the thread-local state-root override these tests already use.
#[cfg(test)]
thread_local! {
    pub static DIR_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Walks counted on this thread since [`reset_dir_scans`].
#[cfg(test)]
pub fn dir_scans() -> usize {
    DIR_SCANS.with(std::cell::Cell::get)
}

#[cfg(test)]
pub fn reset_dir_scans() {
    DIR_SCANS.with(|c| c.set(0));
}

fn read_entries(dir: &Path) -> Vec<Entry> {
    #[cfg(test)]
    DIR_SCANS.update(|n| n + 1);
    let Ok(entries) = crate::state::private::list(dir) else {
        return Vec::new();
    };
    entries
        .into_iter()
        .filter(|e| e.path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|e| {
            let text = crate::state::private::read_to_string(&e.path).ok()?;
            let entry: Entry = serde_json::from_str(&text).ok()?;
            // Only an entry whose `id` is its file's stem, one name in this
            // listing, so every path built from it stays in `dir`.
            if e.path.file_stem()? != entry.id.as_str() {
                return None;
            }
            // Drop entries whose tarball is missing — orphaned by a
            // mid-write crash or a manual rm. The next health check
            // will clean these up; here we just don't surface them.
            let dir = e.path.parent()?.to_path_buf();
            let tar_path = dir.join(format!("{}.tar.zst", entry.id));
            if crate::state::private::look(&tar_path).is_err() {
                return None;
            }
            Some(entry)
        })
        .collect()
}

fn walk_size(root: &Path) -> (u64, u64) {
    let mut count = 0u64;
    let mut bytes = 0u64;
    walk_size_inner(root, &mut count, &mut bytes);
    (count, bytes)
}

fn walk_size_inner(p: &Path, count: &mut u64, bytes: &mut u64) {
    let Ok(md) = std::fs::symlink_metadata(p) else {
        return;
    };
    if md.file_type().is_symlink() {
        *count += 1;
        *bytes += md.len();
        return;
    }
    if md.is_file() {
        *count += 1;
        *bytes += md.len();
        return;
    }
    if md.is_dir() {
        let Ok(rd) = std::fs::read_dir(p) else {
            return;
        };
        for ent in rd.flatten() {
            walk_size_inner(&ent.path(), count, bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn fresh_root() -> tempfile::TempDir {
        tempdir().unwrap()
    }

    #[test]
    fn write_and_restore_single_file_roundtrips_with_perms() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let src = work.path().join("hello.sh");
            crate::fork_lock::write_file(&src, "#!/bin/sh\necho hi\n").unwrap();
            // Mark executable so we can verify mode-bit preservation.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o755)).unwrap();
            }

            let entry = Graveyard::write_entry(&src).unwrap();
            assert_eq!(entry.kind, EntryKind::File);
            assert_eq!(entry.file_count, 1);
            assert!(entry.uncompressed_size > 0);
            assert!(entry.compressed_size > 0);
            assert_eq!(entry.filename, "hello.sh");

            // Restore into a fresh dir and check the file's there with
            // the right content and mode.
            let dest = tempdir().unwrap();
            Graveyard::restore(&entry, dest.path()).unwrap();
            let restored = dest.path().join("hello.sh");
            let body = std::fs::read_to_string(&restored).unwrap();
            assert!(body.starts_with("#!/bin/sh"));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&restored).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o755, "exec bits not preserved");
            }
        });
    }

    #[test]
    fn write_and_restore_directory_tree() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let tree_root = work.path().join("proj");
            std::fs::create_dir(&tree_root).unwrap();
            std::fs::write(tree_root.join("a.txt"), "alpha").unwrap();
            std::fs::create_dir(tree_root.join("sub")).unwrap();
            std::fs::write(tree_root.join("sub/b.txt"), "beta").unwrap();

            let entry = Graveyard::write_entry(&tree_root).unwrap();
            assert_eq!(entry.kind, EntryKind::Dir);
            assert_eq!(entry.file_count, 2, "expected 2 files in tree");

            let dest = tempdir().unwrap();
            Graveyard::restore(&entry, dest.path()).unwrap();
            assert_eq!(
                std::fs::read_to_string(dest.path().join("proj/a.txt")).unwrap(),
                "alpha"
            );
            assert_eq!(
                std::fs::read_to_string(dest.path().join("proj/sub/b.txt")).unwrap(),
                "beta"
            );
        });
    }

    #[test]
    fn restore_refuses_to_overwrite() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let src = work.path().join("important.txt");
            std::fs::write(&src, "original").unwrap();
            let entry = Graveyard::write_entry(&src).unwrap();

            let dest = tempdir().unwrap();
            let conflict = dest.path().join("important.txt");
            std::fs::write(&conflict, "DO NOT OVERWRITE").unwrap();

            let err =
                Graveyard::restore(&entry, dest.path()).expect_err("expected an overwrite refusal");
            let _ = err; // exact kind varies across tar versions
            assert_eq!(
                std::fs::read_to_string(&conflict).unwrap(),
                "DO NOT OVERWRITE",
                "existing file was clobbered"
            );
        });
    }

    fn set_mode(at: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(at, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn mode_of(at: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::symlink_metadata(at).unwrap().permissions().mode() & 0o7777
    }

    fn names(dir: &Path) -> Vec<String> {
        let there = std::fs::read_dir(dir).unwrap();
        let mut names: Vec<String> = there
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// An entry of a folder `proj` with `a.txt` and `sub/b.txt`, once `also` has
    /// done more to it, and a folder to restore it to.
    fn removed_folder(also: impl FnOnce(&Path)) -> (Entry, tempfile::TempDir) {
        let work = tempdir().unwrap();
        let proj = work.path().join("proj");
        std::fs::create_dir_all(proj.join("sub")).unwrap();
        std::fs::write(proj.join("a.txt"), "alpha").unwrap();
        std::fs::write(proj.join("sub/b.txt"), "beta").unwrap();
        also(&proj);
        let entry = Graveyard::write_entry(&proj).unwrap();
        set_mode(&proj, 0o755);
        set_mode(&proj.join("sub"), 0o755);
        (entry, tempdir().unwrap())
    }

    /// What was removed was there, so it can be there again, though the folder it is
    /// unpacked in has a longer path than its own place.
    #[test]
    fn a_restore_goes_to_the_longest_path() {
        const LONGEST: usize = libc::PATH_MAX as usize - 1;
        crate::state::with_state_root(fresh_root().path(), || {
            let work = tempdir().unwrap();
            let file = work.path().join("a.txt");
            std::fs::write(&file, "alpha").unwrap();
            let file = Graveyard::write_entry(&file).unwrap();
            let (folder, _) = removed_folder(|_| {});
            // With the `/` before it, how far below its folder the longest path of each goes.
            for (entry, inner, below) in [(&file, "a.txt", 6), (&folder, "proj/sub/b.txt", 15)] {
                for short in [0, 1, 5, 10, 20, 30, 40, 60] {
                    let top = tempdir().unwrap();
                    let mut dest = std::fs::canonicalize(top.path()).unwrap();
                    let top = dest.clone();
                    let len = LONGEST - below - short;
                    while dest.as_os_str().len() + 202 < len {
                        dest.push("d".repeat(100));
                    }
                    let rest = len - dest.as_os_str().len() - 1;
                    // Two names where one would be too long.
                    if rest > 200 {
                        dest.push("e".repeat(100));
                    }
                    dest.push("f".repeat(len - dest.as_os_str().len() - 1));
                    std::fs::create_dir_all(&dest).unwrap();

                    let back = Graveyard::restore(entry, &dest);
                    assert!(back.is_ok(), "{inner}, {short} to spare: {back:?}");
                    assert!(dest.join(inner).exists(), "{inner}, {short} to spare");
                    for at in dest.ancestors().take_while(|at| at.starts_with(&top)) {
                        let left = names(at);
                        assert!(
                            !left.iter().any(|name| name.starts_with(".spyc-copy-")),
                            "{inner}, {short} to spare: {left:?}"
                        );
                    }
                }
            }
        });
    }

    /// Its place is its own, not that of what it leads to.
    #[test]
    fn a_link_that_was_removed_comes_back_where_it_was() {
        crate::state::with_state_root(fresh_root().path(), || {
            let tmp = tempdir().unwrap();
            let work = std::fs::canonicalize(tmp.path()).unwrap();
            for folder in ["here", "far/folder"] {
                std::fs::create_dir_all(work.join(folder)).unwrap();
            }
            std::fs::write(work.join("far/file"), "far").unwrap();
            let link = work.join("here/link");
            for target in ["file", "folder", "nowhere"] {
                std::os::unix::fs::symlink(format!("../far/{target}"), &link).unwrap();
                let entry = Graveyard::write_entry(&link).unwrap();
                std::fs::remove_file(&link).unwrap();
                assert_eq!(entry.orig_path, link, "{target}");
                Graveyard::restore(&entry, entry.orig_path.parent().unwrap()).unwrap();
                assert!(link.is_symlink(), "{target}");
                std::fs::remove_file(&link).unwrap();
            }
            assert_eq!(names(&work.join("far")), ["file", "folder"]);
        });
    }

    /// Modes, a read-only folder's too, times and links are as they were.
    #[test]
    fn a_restored_folder_has_its_modes_times_and_links() {
        crate::state::with_state_root(fresh_root().path(), || {
            let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
            let (entry, dest) = removed_folder(|proj| {
                std::os::unix::fs::symlink("sub/b.txt", proj.join("link")).unwrap();
                std::os::unix::fs::symlink("nowhere", proj.join("dangling")).unwrap();
                let a = std::fs::File::options()
                    .write(true)
                    .open(proj.join("a.txt"));
                a.unwrap().set_modified(then).unwrap();
                set_mode(&proj.join("a.txt"), 0o640);
                set_mode(&proj.join("sub"), 0o500);
                set_mode(proj, 0o555);
            });
            Graveyard::restore(&entry, dest.path()).unwrap();
            let proj = dest.path().join("proj");
            let modes = [&proj, &proj.join("sub"), &proj.join("a.txt")].map(|at| mode_of(at));
            set_mode(&proj, 0o755);
            set_mode(&proj.join("sub"), 0o755);
            assert_eq!(modes, [0o555, 0o500, 0o640]);
            let link = |name| std::fs::read_link(proj.join(name)).unwrap();
            assert_eq!(link("link"), Path::new("sub/b.txt"));
            assert_eq!(link("dangling"), Path::new("nowhere"));
            let a = std::fs::metadata(proj.join("a.txt")).unwrap();
            assert_eq!(a.modified().unwrap(), then);
            assert_eq!(names(dest.path()), ["proj"]);
        });
    }

    /// A date before 1970, or a far one, is one like any other.
    #[test]
    fn a_restored_file_has_its_date_however_far_it_is() {
        crate::state::with_state_root(fresh_root().path(), || {
            let (epoch, second) = (std::time::UNIX_EPOCH, std::time::Duration::from_secs(1));
            for then in [epoch - second * 152_391_233, epoch + second * 4_000_000_000] {
                let (entry, dest) = removed_folder(|proj| {
                    let a = std::fs::File::options()
                        .write(true)
                        .open(proj.join("a.txt"));
                    a.unwrap().set_modified(then).unwrap();
                });
                Graveyard::restore(&entry, dest.path()).unwrap();
                let a = std::fs::metadata(dest.path().join("proj/a.txt")).unwrap();
                assert_eq!(a.modified().unwrap(), then);
            }
        });
    }

    /// A folder of that name there again takes what it hasn't got.
    #[test]
    fn a_folder_restored_over_one_of_its_name_joins_it() {
        crate::state::with_state_root(fresh_root().path(), || {
            let (entry, dest) = removed_folder(|proj| set_mode(proj, 0o555));
            let proj = dest.path().join("proj");
            std::fs::create_dir_all(proj.join("sub")).unwrap();
            std::fs::write(proj.join("sub/new.txt"), "newer").unwrap();
            Graveyard::restore(&entry, dest.path()).unwrap();
            let mode = mode_of(&proj);
            set_mode(&proj, 0o755);
            assert_eq!(mode, 0o555);
            assert_eq!(names(&proj), ["a.txt", "sub"]);
            assert_eq!(names(&proj.join("sub")), ["b.txt", "new.txt"]);
        });
    }

    /// What a restore that was cut short had brought is there already: the next one brings
    /// the rest, however much that is, into folders that are closed again too (#2701).
    #[test]
    fn a_restore_goes_on_from_one_cut_short() {
        crate::state::with_state_root(fresh_root().path(), || {
            for missing in [&["a.txt"][..], &["sub/b.txt"], &["link", "a.txt"], &[]] {
                let (entry, dest) = removed_folder(|proj| {
                    std::os::unix::fs::symlink("nowhere", proj.join("link")).unwrap();
                    set_mode(&proj.join("sub"), 0o500);
                    set_mode(proj, 0o555);
                });
                let proj = dest.path().join("proj");
                Graveyard::restore(&entry, dest.path()).unwrap();
                if !missing.is_empty() {
                    // It closes the folders last, once all is in.
                    set_mode(&proj, 0o755);
                    set_mode(&proj.join("sub"), 0o700);
                }
                for name in missing {
                    std::fs::remove_file(proj.join(name)).unwrap();
                }
                let done = Graveyard::restore(&entry, dest.path());
                let modes = [&proj, &proj.join("sub")].map(|at| mode_of(at));
                set_mode(&proj, 0o755);
                set_mode(&proj.join("sub"), 0o755);
                assert!(done.is_ok(), "{missing:?}: {done:?}");
                assert_eq!(modes, [0o555, 0o500], "{missing:?}");
                assert_eq!(names(&proj), ["a.txt", "link", "sub"], "{missing:?}");
                let b = std::fs::read_to_string(proj.join("sub/b.txt"));
                assert_eq!(b.unwrap(), "beta", "{missing:?}");
                assert_eq!(names(dest.path()), ["proj"], "{missing:?}");
            }
        });
    }

    /// Only what is as the restore would make it was brought by one: a file with other
    /// bytes, another date or another mode, and a link that leads elsewhere, is the user's.
    #[test]
    fn a_restore_goes_past_nothing_that_differs() {
        type Change = fn(&Path);
        let changes: [(&str, Change); 4] = [
            ("bytes", |proj| {
                let a = proj.join("a.txt");
                let then = std::fs::metadata(&a).unwrap().modified().unwrap();
                std::fs::write(&a, "ALPHA").unwrap();
                let a = std::fs::File::options().write(true).open(a).unwrap();
                a.set_modified(then).unwrap();
            }),
            ("date", |proj| {
                std::fs::write(proj.join("a.txt"), "alpha").unwrap();
            }),
            ("mode", |proj| set_mode(&proj.join("a.txt"), 0o600)),
            ("link", |proj| {
                std::fs::remove_file(proj.join("link")).unwrap();
                std::os::unix::fs::symlink("elsewhere", proj.join("link")).unwrap();
            }),
        ];
        crate::state::with_state_root(fresh_root().path(), || {
            for (what, change) in changes {
                let (entry, dest) = removed_folder(|proj| {
                    std::os::unix::fs::symlink("nowhere", proj.join("link")).unwrap();
                    set_mode(&proj.join("a.txt"), 0o644);
                    let a = std::fs::File::options()
                        .write(true)
                        .open(proj.join("a.txt"));
                    a.unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
                });
                let proj = dest.path().join("proj");
                Graveyard::restore(&entry, dest.path()).unwrap();
                std::fs::remove_file(proj.join("sub/b.txt")).unwrap();
                change(&proj);
                let why = Graveyard::restore(&entry, dest.path()).expect_err(what);
                assert!(why.to_string().contains("already exists"), "{what}: {why}");
                assert_eq!(names(&proj.join("sub")), [] as [&str; 0], "{what}");
            }
        });
    }

    /// One with a file of the same name in it is left as it was, with nothing added.
    #[test]
    fn a_folder_refused_for_one_file_adds_no_other() {
        crate::state::with_state_root(fresh_root().path(), || {
            let (entry, dest) = removed_folder(|_| {});
            let proj = dest.path().join("proj");
            std::fs::create_dir_all(proj.join("sub")).unwrap();
            std::fs::write(proj.join("sub/b.txt"), "newer").unwrap();
            let why = Graveyard::restore(&entry, dest.path()).unwrap_err();
            assert_eq!(names(&proj), ["sub"], "{why}");
            assert_eq!(names(&proj.join("sub")), ["b.txt"]);
            let b = std::fs::read_to_string(proj.join("sub/b.txt")).unwrap();
            assert_eq!(b, "newer");
        });
    }

    /// One of which a part can't go in is left as it was too, and the cause is said.
    #[test]
    fn a_folder_that_cant_all_go_in_adds_nothing() {
        crate::state::with_state_root(fresh_root().path(), || {
            let (entry, dest) = removed_folder(|_| {});
            let proj = dest.path().join("proj");
            std::fs::create_dir_all(proj.join("sub")).unwrap();
            set_mode(&proj.join("sub"), 0o555);
            let why = Graveyard::restore(&entry, dest.path()).unwrap_err();
            set_mode(&proj.join("sub"), 0o755);
            assert!(why.to_string().contains("Permission denied"), "{why}");
            assert_eq!(names(&proj), ["sub"], "{why}");
            assert_eq!(names(&proj.join("sub")), [] as [&str; 0]);
        });
    }

    /// A tarball that ends early, as one on a failing disk, leaves no part.
    #[test]
    fn a_restore_that_fails_part_way_leaves_nothing() {
        crate::state::with_state_root(fresh_root().path(), || {
            let (entry, dest) = removed_folder(|proj| {
                // Bytes that hardly compress, over many of its blocks.
                let mut n = 1u64;
                let more: Vec<u8> = std::iter::repeat_with(|| {
                    n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                    n.to_le_bytes()[7]
                })
                .take(1 << 20)
                .collect();
                std::fs::write(proj.join("sub/more"), more).unwrap();
            });
            let tar = graveyard_dir()
                .unwrap()
                .join(format!("{}.tar.zst", entry.id));
            let whole = std::fs::metadata(&tar).unwrap().len();
            let file = std::fs::File::options().write(true).open(&tar).unwrap();
            file.set_len(whole / 2).unwrap();
            assert!(Graveyard::restore(&entry, dest.path()).is_err());
            assert_eq!(names(dest.path()), [] as [&str; 0]);
        });
    }

    /// A tarball in the graveyard that is a link, or isn't this user's, is
    /// never restored: what it holds would land in the user's directory.
    #[test]
    fn restore_refuses_a_tarball_through_a_link_or_of_another_user() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let src = work.path().join("a.txt");
            crate::fork_lock::write_file(&src, "alpha").unwrap();
            let entry = Graveyard::write_entry(&src).unwrap();
            let other = rustix::process::getuid().as_raw() + 1;
            let theirs = tempdir().unwrap();
            let restored =
                crate::state::private::as_uid(other, || Graveyard::restore(&entry, theirs.path()));
            assert!(restored.is_err(), "another user's tarball was restored");
            assert!(
                !theirs.path().join("a.txt").exists(),
                "a file was restored from it"
            );
            let tar = graveyard_dir()
                .unwrap()
                .join(format!("{}.tar.zst", entry.id));
            let moved = work.path().join("elsewhere.tar.zst");
            std::fs::rename(&tar, &moved).unwrap();
            std::os::unix::fs::symlink(&moved, &tar).unwrap();
            let dest = tempdir().unwrap();
            assert!(
                Graveyard::restore(&entry, dest.path()).is_err(),
                "a tarball was restored through a link"
            );
            assert!(
                !dest.path().join("a.txt").exists(),
                "a file was restored through the link"
            );
            std::fs::remove_file(&tar).unwrap();
            std::fs::rename(&moved, &tar).unwrap();
            Graveyard::restore(&entry, dest.path())
                .expect("premise: this user's own tarball restores");
        });
    }

    /// A tarball 2.4.0 made at umask 002 is `0664`: it restores after the
    /// upgrade, and is closed to its owner's bits.
    #[test]
    fn a_tarball_2_4_0_left_open_restores_and_is_closed() {
        use std::os::unix::fs::PermissionsExt;
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let src = work.path().join("a.txt");
            crate::fork_lock::write_file(&src, "alpha").unwrap();
            let entry = Graveyard::write_entry(&src).unwrap();
            let tar = graveyard_dir()
                .unwrap()
                .join(format!("{}.tar.zst", entry.id));
            std::fs::set_permissions(&tar, std::fs::Permissions::from_mode(0o664)).unwrap();
            let dest = tempdir().unwrap();
            Graveyard::restore(&entry, dest.path()).expect("a 0664 tarball restores");
            assert_eq!(
                std::fs::read_to_string(dest.path().join("a.txt")).unwrap(),
                "alpha"
            );
            let mode = std::fs::metadata(&tar).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "the tarball wasn't closed");
        });
    }

    /// An entry whose `id` isn't its file's name lists nothing and reaches
    /// nothing outside the graveyard: deleting what loads leaves a pair
    /// it names elsewhere, and another entry's pair, as they are.
    #[test]
    fn an_entry_whose_id_isnt_its_files_name_reaches_nothing_outside() {
        let root = fresh_root();
        let outside = tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let src = work.path().join("a.txt");
            crate::fork_lock::write_file(&src, "alpha").unwrap();
            let real = Graveyard::write_entry(&src).unwrap();
            let dir = graveyard_dir().unwrap();
            let elsewhere = root.path().join("elsewhere");
            std::fs::create_dir(&elsewhere).unwrap();
            for (at, stem) in [(outside.path(), "x"), (elsewhere.as_path(), "y")] {
                crate::fork_lock::write_file(at.join(format!("{stem}.json")), "{}").unwrap();
                crate::fork_lock::write_file(at.join(format!("{stem}.tar.zst")), "tar").unwrap();
            }
            let far = outside.path().join("x");
            for (stem, id) in [
                ("far", far.to_str().unwrap()),
                ("up", "../elsewhere/y"),
                ("twin", real.id.as_str()),
            ] {
                let planted = Entry {
                    id: id.to_string(),
                    ..real.clone()
                };
                crate::state::private::write(
                    &dir.join(format!("{stem}.json")),
                    serde_json::to_string(&planted).unwrap().as_bytes(),
                )
                .unwrap();
                crate::state::private::write(&dir.join(format!("{stem}.tar.zst")), b"tar").unwrap();
            }
            let loaded = Graveyard::load();
            for entry in loaded.entries.iter().filter(|e| e.id != real.id) {
                Graveyard::delete_entry(entry);
            }
            for (at, stem) in [(outside.path(), "x"), (elsewhere.as_path(), "y")] {
                assert!(at.join(format!("{stem}.json")).exists(), "{stem}.json went");
                assert!(
                    at.join(format!("{stem}.tar.zst")).exists(),
                    "{stem}.tar.zst went"
                );
            }
            let ids: Vec<&str> = loaded.entries.iter().map(|e| e.id.as_str()).collect();
            assert_eq!(ids, [real.id.as_str()], "a planted entry was listed");
            assert!(dir.join(format!("{}.tar.zst", real.id)).exists());
        });
    }

    #[test]
    fn load_returns_newest_first() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let a = work.path().join("a.txt");
            let b = work.path().join("b.txt");
            std::fs::write(&a, "a").unwrap();
            std::fs::write(&b, "b").unwrap();

            let mut e1 = Graveyard::write_entry(&a).unwrap();
            e1.timestamp = 1000;
            let mut e2 = Graveyard::write_entry(&b).unwrap();
            e2.timestamp = 2000;
            // Persist the doctored timestamps so the loader sees them.
            let dir = graveyard_dir().unwrap();
            std::fs::write(
                dir.join(format!("{}.json", e1.id)),
                serde_json::to_string(&e1).unwrap(),
            )
            .unwrap();
            std::fs::write(
                dir.join(format!("{}.json", e2.id)),
                serde_json::to_string(&e2).unwrap(),
            )
            .unwrap();

            let g = Graveyard::load();
            assert_eq!(g.entries.len(), 2);
            assert_eq!(g.entries[0].timestamp, 2000, "newest should be first");
            assert_eq!(g.entries[1].timestamp, 1000);
        });
    }

    /// The source is removed once this says it is packed.
    #[test]
    fn a_tarball_the_disk_has_no_room_for_is_an_error() {
        struct Room(usize);
        impl std::io::Write for Room {
            fn write(&mut self, some: &[u8]) -> std::io::Result<usize> {
                if self.0 == 0 {
                    return Err(std::io::ErrorKind::StorageFull.into());
                }
                let taken = some.len().min(self.0);
                self.0 -= taken;
                Ok(taken)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let work = tempdir().unwrap();
        let src = work.path().join("a.txt");
        std::fs::write(&src, "alpha").unwrap();
        for room in [0, 10, 1 << 20] {
            let packed = super::pack(Room(room), |tar| tar.append_path_with_name(&src, "a.txt"));
            assert_eq!(packed.is_ok(), room == 1 << 20, "{room}: {packed:?}");
        }
    }

    /// Another spyc that starts looks for what a killed one left, as this one has the
    /// archive whole and its `.json` still to write. What was removed is removed after.
    #[test]
    fn a_spyc_that_starts_leaves_an_entry_that_is_being_written() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let src = work.path().join("x.txt");
            std::fs::write(&src, "hi").unwrap();
            let state = root.path().to_path_buf();
            crate::fs::ops::meanwhile("graveyard.packed", move || {
                crate::state::health::check(&state);
            });
            let entry = Graveyard::write_entry(&src).unwrap();
            assert_eq!(Graveyard::load().entries.len(), 1);
            let back = work.path().join("back");
            Graveyard::restore(&entry, &back).unwrap();
            assert_eq!(std::fs::read_to_string(back.join("x.txt")).unwrap(), "hi");
        });
    }

    /// The computer slept for days as it was written.
    #[test]
    fn a_spyc_that_starts_leaves_an_entry_whose_writing_took_days() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let src = work.path().join("x.txt");
            std::fs::write(&src, "hi").unwrap();
            let state = root.path().to_path_buf();
            crate::fs::ops::meanwhile("graveyard.packed", move || {
                let dir = state.join("graveyard");
                let then = std::time::SystemTime::now() - std::time::Duration::from_hours(48);
                for name in names(&dir) {
                    let file = std::fs::File::options().write(true).open(dir.join(name));
                    file.unwrap().set_modified(then).unwrap();
                }
                crate::state::health::check(&state);
            });
            Graveyard::write_entry(&src).unwrap();
            assert_eq!(Graveyard::load().entries.len(), 1);
        });
    }

    /// A disk that is full by then: each try would leave a whole archive on it.
    #[test]
    fn an_entry_whose_json_cant_be_written_leaves_no_archive() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let src = work.path().join("x.txt");
            std::fs::write(&src, "hi").unwrap();
            let dir = graveyard_dir().unwrap();
            let within = dir.clone();
            crate::fs::ops::meanwhile("graveyard.packed", move || {
                for name in names(&within) {
                    let json = name.replace(".tar.zst", ".json");
                    std::fs::create_dir(within.join(json)).unwrap();
                }
            });
            assert!(Graveyard::write_entry(&src).is_err());
            let left = names(&dir);
            assert!(
                !left.iter().any(|name| name.ends_with(".tar.zst")),
                "{left:?}"
            );
        });
    }

    /// As an older spyc removes it, which looks at no lock.
    #[test]
    fn an_entry_whose_archive_goes_as_it_is_written_is_an_error() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let src = work.path().join("x.txt");
            std::fs::write(&src, "hi").unwrap();
            let dir = graveyard_dir().unwrap();
            let within = dir.clone();
            crate::fs::ops::meanwhile("graveyard.packed", move || {
                for name in names(&within) {
                    std::fs::remove_file(within.join(name)).unwrap();
                }
            });
            assert!(Graveyard::write_entry(&src).is_err());
            assert_eq!(names(&dir), [""; 0]);
        });
    }

    #[test]
    fn delete_entry_removes_pair() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let src = work.path().join("x.txt");
            std::fs::write(&src, "hi").unwrap();
            let entry = Graveyard::write_entry(&src).unwrap();

            let dir = graveyard_dir().unwrap();
            assert!(dir.join(format!("{}.json", entry.id)).exists());
            assert!(dir.join(format!("{}.tar.zst", entry.id)).exists());

            Graveyard::delete_entry(&entry);
            assert!(!dir.join(format!("{}.json", entry.id)).exists());
            assert!(!dir.join(format!("{}.tar.zst", entry.id)).exists());
        });
    }

    #[test]
    fn orphan_tarball_without_json_is_ignored() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let dir = graveyard_dir().unwrap();
            std::fs::create_dir_all(&dir).unwrap();
            // Stray tarball with no metadata — load should skip it
            // gracefully (the next health pass cleans it up).
            std::fs::write(dir.join("orphan.tar.zst"), b"not really a tar").unwrap();
            let g = Graveyard::load();
            assert!(g.entries.is_empty());
        });
    }

    // ── the system trash ──────────────────────────────────────────

    /// As with a second `dd` while Finder thinks about the first, and one after it. No
    /// trash is reached: this spyc would try the archive, which can't be read.
    #[test]
    fn an_entry_on_its_way_to_the_trash_is_not_sent_again() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            plant_undeletable_entries(1, 10);
            let entry = Graveyard::load().entries.remove(0);
            let purge = || Graveyard::cascade_entry_to_trash(&entry);
            let first = OnItsWay::begin(&entry).unwrap();
            assert_eq!(purge().unwrap(), Purge::Underway);
            assert_eq!(Graveyard::cascade_until_under(0), (0, 0), "the trim");
            assert_eq!(purge().unwrap(), Purge::Underway, "it is the first's still");
            drop(first);
            assert!(purge().is_err(), "premise: it is tried");
            assert!(purge().is_err(), "one that failed may be tried again");
            Graveyard::delete_entry(&entry);
            assert_eq!(purge().unwrap(), Purge::Gone);
        });
    }

    /// Else a purge would remove the archive a restore reads, or a restore bring back what
    /// goes to the trash too.
    #[test]
    fn an_entry_goes_one_way_at_a_time() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            plant_undeletable_entries(1, 10);
            let entry = Graveyard::load().entries.remove(0);
            let back = || Graveyard::take_back(&entry, root.path()).unwrap_err();
            let restore = OnItsWay::begin_as(&entry, Way::Back).unwrap();
            let purge = Graveyard::cascade_entry_to_trash(&entry);
            assert_eq!(purge.unwrap(), Purge::Restoring);
            assert_eq!(back().to_string(), "it is being restored already");
            drop(restore);
            let _purge = OnItsWay::begin(&entry).unwrap();
            assert_eq!(
                back().to_string(),
                "it is already being moved to the system trash"
            );
            assert_eq!(Graveyard::load().entries.len(), 1);
        });
    }

    /// In a trash of the test's own. Linux has `harness_tests::purge_trash`.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_purged_entry_is_in_the_trash_or_in_the_graveyard() {
        let root = fresh_root();
        let trash = root.path().join("Trash");
        crate::state::with_state_root(&root.path().join("state"), || {
            let folder = root.path().join("folder");
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("a.txt"), "alpha").unwrap();
            let entry = Graveyard::write_entry(&folder).unwrap();
            let purge = || Graveyard::cascade_entry_to_trash(&entry);

            // A file is where the trash would be made.
            std::fs::write(&trash, "").unwrap();
            let refused = crate::fs::trash::stand_in::with(&trash, purge);
            let why = refused.unwrap_err().to_string();
            assert!(why.starts_with("trash: "), "{why}");
            assert_eq!(Graveyard::load().entries.len(), 1);

            std::fs::remove_file(&trash).unwrap();
            crate::fs::trash::stand_in::with(&trash, purge).unwrap();
            let there = std::fs::read_to_string(trash.join("files/folder/a.txt"));
            assert_eq!(there.unwrap(), "alpha");
            assert_eq!(Graveyard::load().entries.len(), 0);
        });
    }

    /// A folder in it is closed, which keeps its owner from removing what it holds.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_purge_the_trash_refuses_leaves_no_copy_behind() {
        let root = fresh_root();
        crate::state::with_state_root(&root.path().join("state"), || {
            let name = root.path().file_name().unwrap().to_str().unwrap();
            let folder = root.path().join(name);
            std::fs::create_dir_all(folder.join("closed")).unwrap();
            std::fs::write(folder.join("closed/a.txt"), "alpha").unwrap();
            set_mode(&folder.join("closed"), 0o555);
            let entry = Graveyard::write_entry(&folder).unwrap();
            set_mode(&folder.join("closed"), 0o755);
            // This test has no trash.
            assert!(Graveyard::cascade_entry_to_trash(&entry).is_err());
            let temporary = std::fs::read_dir(std::env::temp_dir()).unwrap();
            let left: Vec<PathBuf> = temporary
                .map(|made| made.unwrap().path())
                .filter(|made| made != root.path() && made.join(name).exists())
                .collect();
            for made in &left {
                set_mode(&made.join(name).join("closed"), 0o755);
                std::fs::remove_dir_all(made).unwrap();
            }
            assert_eq!(left, [] as [PathBuf; 0]);
        });
    }

    /// Its row stays, and the next `dd` puts another in the trash.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_purged_entry_that_cannot_leave_the_graveyard_is_said_to_stay() {
        let root = fresh_root();
        crate::state::with_state_root(&root.path().join("state"), || {
            let file = root.path().join("a.txt");
            std::fs::write(&file, "alpha").unwrap();
            let entry = Graveyard::write_entry(&file).unwrap();
            let dir = graveyard_dir().unwrap();
            set_mode(&dir, 0o500);
            let purge = || Graveyard::cascade_entry_to_trash(&entry);
            let purged = crate::fs::trash::stand_in::with(&root.path().join("Trash"), purge);
            let left = Graveyard::load().entries.len();
            set_mode(&dir, 0o700);
            assert_eq!(left, 1, "premise: it can't be removed");
            let why = purged.unwrap_err().to_string();
            assert!(why.contains("is in the system trash"), "{why}");
        });
    }

    /// Wherever its archive ends: the last few bytes end the archive and hold no file, so
    /// without them the entry may go, whole.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_purged_entry_whose_archive_is_cut_short_goes_whole_or_stays() {
        let root = fresh_root();
        let trash = root.path().join("Trash");
        crate::state::with_state_root(&root.path().join("state"), || {
            let folder = root.path().join("folder");
            std::fs::create_dir(&folder).unwrap();
            // Noise, as what packs small is read whole or not at all.
            let mut noise = 1u32;
            let mut byte = || {
                noise ^= noise << 13;
                noise ^= noise >> 17;
                noise ^= noise << 5;
                noise as u8
            };
            for name in ["a", "b", "c"] {
                let bytes: Vec<u8> = (0..200_000).map(|_| byte()).collect();
                std::fs::write(folder.join(name), bytes).unwrap();
            }
            let purged = |cut: &dyn Fn(usize) -> usize| {
                let entry = Graveyard::write_entry(&folder).unwrap();
                let named = format!("{}.tar.zst", entry.id);
                let archive = graveyard_dir().unwrap().join(named);
                let whole = std::fs::read(&archive).unwrap();
                let end = cut(whole.len());
                std::fs::write(&archive, &whole[..end]).unwrap();
                let purge = || Graveyard::cascade_entry_to_trash(&entry);
                let went = crate::fs::trash::stand_in::with(&trash, purge).is_ok();
                if went {
                    for name in ["a", "b", "c"] {
                        let there = std::fs::read(trash.join("files/folder").join(name));
                        let was = std::fs::read(folder.join(name)).unwrap();
                        assert!(
                            there.is_ok_and(|there| there == was),
                            "{name}, cut at {end}"
                        );
                    }
                    std::fs::remove_dir_all(&trash).unwrap();
                }
                assert!(!trash.exists(), "a part went, cut at {end}");
                let left = Graveyard::load().entries.len();
                assert_eq!(left, usize::from(!went), "cut at {end}");
                Graveyard::delete_entry(&entry);
                went
            };
            for part in 0..60 {
                assert!(!purged(&|len| len * part / 60), "{part} of 60 parts");
            }
            for less in 1..60 {
                purged(&|len| len - less);
            }
            assert!(purged(&|len| len), "nothing is cut");
        });
    }

    // ── cascade cost ──────────────────────────────────────────────
    //
    // Reported by a user: "my graveyard got filled up and it super broke the
    // load times … had to manually delete them from outside spyc cause it
    // wasn't booting up". The cascade runs synchronously in `App::new`, so
    // anything superlinear there is startup latency with no UI to explain it.

    /// Plant `n` entries whose metadata claims `bytes_each` compressed bytes.
    ///
    /// The tarball is deliberately **invalid** so `cascade_entry_to_trash`
    /// fails at its `restore` step, which happens *before* the trash.
    /// That keeps this test off the developer's real system trash while still
    /// driving the full cascade loop: nothing is deleted, so the running total
    /// never drops and every entry is visited.
    fn plant_undeletable_entries(n: usize, bytes_each: u64) {
        let dir = graveyard_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..n {
            let id = format!("00000000-0000-4000-8000-{i:012}");
            let entry = Entry {
                id: id.clone(),
                filename: format!("f{i}.txt"),
                orig_path: PathBuf::from(format!("/tmp/f{i}.txt")),
                timestamp: i as u64,
                kind: EntryKind::File,
                file_count: 1,
                uncompressed_size: bytes_each,
                compressed_size: bytes_each,
            };
            std::fs::write(
                dir.join(format!("{id}.json")),
                serde_json::to_string(&entry).unwrap(),
            )
            .unwrap();
            // Present (so the reader keeps the entry) but not a real zstd
            // stream (so restore refuses and we never reach the trash).
            std::fs::write(dir.join(format!("{id}.tar.zst")), b"not a zstd stream").unwrap();
        }
    }

    /// The reported bug: the cascade re-walked the whole graveyard directory on
    /// **every iteration**, so evicting N entries cost N directory walks —
    /// N read_dir calls plus N² file reads. One walk is enough: the total is
    /// known up front and each eviction's size is known.
    #[test]
    fn cascade_walks_the_directory_once_not_once_per_entry() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            const N: usize = 40;
            plant_undeletable_entries(N, 1024);

            reset_dir_scans();
            // Cap 0 ⇒ every entry is over budget, so the loop visits all N.
            let (trashed, errors) = Graveyard::cascade_until_under(0);
            let scans = dir_scans();

            assert_eq!(trashed, 0, "the planted tarballs are not restorable");
            assert_eq!(errors, N, "so every entry should report an error");
            assert!(
                scans <= 2,
                "cascade walked the graveyard {scans} times for {N} entries; \
                 that is the O(N^2) startup stall (expected at most 2)"
            );
        });
    }

    /// The startup check itself must not pay for the directory twice: bootstrap
    /// asks whether the graveyard is over cap, and the cascade then re-derived
    /// the same answer from disk.
    #[test]
    fn deciding_to_cascade_and_cascading_share_one_walk() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            plant_undeletable_entries(8, 1024);
            reset_dir_scans();
            let _ = Graveyard::cascade_until_under(0);
            let scans = dir_scans();
            assert!(scans <= 2, "expected at most 2 walks, got {scans}");
        });
    }

    /// An under-cap graveyard must cost exactly one walk and evict nothing —
    /// the common case on every launch.
    #[test]
    fn an_under_cap_graveyard_evicts_nothing() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            plant_undeletable_entries(5, 10);
            reset_dir_scans();
            let (trashed, errors) = Graveyard::cascade_until_under(GRAVEYARD_CAP_BYTES);
            let scans = dir_scans();
            assert_eq!((trashed, errors), (0, 0), "nothing to do under cap");
            assert!(scans <= 1, "expected 1 walk for a no-op, got {scans}");
        });
    }

    /// The state root swapped for a link after spyc's start checked and held
    /// it: a new entry's compressed size is its tarball's in the checked root,
    /// not what a look by path through the link finds.
    #[cfg(unix)]
    #[test]
    fn a_new_entrys_size_is_looked_at_in_the_checked_root() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("spyc");
        let mine = tmp.path().join("mine");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::create_dir_all(mine.join("graveyard")).unwrap();
        let src = tmp.path().join("buried.txt");
        crate::fork_lock::write_file(&src, "bury me\n").unwrap();
        crate::state::private::settle_root_at(&root).unwrap();
        std::fs::rename(&root, tmp.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(&mine, &root).unwrap();
        let entry = crate::state::with_state_root(&root, || Graveyard::write_entry(&src)).unwrap();
        let tarball = tmp
            .path()
            .join(format!("moved/graveyard/{}.tar.zst", entry.id));
        let size = std::fs::metadata(&tarball)
            .expect("premise: the tarball is in the checked root")
            .len();
        assert!(size > 0, "premise: a tarball has bytes");
        assert_eq!(
            entry.compressed_size, size,
            "the size was looked at through the link swapped in for the state root"
        );
    }
}
