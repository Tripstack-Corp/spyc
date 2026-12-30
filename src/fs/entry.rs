//! One directory entry: its name, its kind (directory, executable, file,
//! symlink) and metadata, and the suffix a row shows for that kind.

use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    Executable,
    File,
    Symlink,
    Other,
}

/// Which file an entry is, whatever its name: some disks give a number again, so when it
/// was made is part of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileId {
    disk: u64,
    number: u64,
    made: SystemTime,
}

impl FileId {
    /// `None` where the disk doesn't say when it was made, which macOS gives as 0: many
    /// disks over the network. Their numbers alone may be given again.
    fn of(md: &Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt as _;
        Some(Self {
            disk: md.dev(),
            number: md.ino(),
            made: (md.created().ok()).filter(|at| *at > SystemTime::UNIX_EPOCH)?,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    pub mtime: SystemTime,
    /// `None` for one that isn't on a disk, or can't be told.
    pub id: Option<FileId>,
    /// The number of the disk it is on; `None` for one that isn't on a disk.
    pub disk: Option<u64>,
}

impl Entry {
    /// Whether this is still the file `was` was, written to since or not. Where
    /// the disk can't tell one file from another, one written to is another.
    pub fn is_still(&self, was: &Self) -> bool {
        self.kind == was.kind
            && match (self.id, was.id) {
                (Some(now), Some(then)) => now == then,
                _ => (self.size, self.mtime) == (was.size, was.mtime),
            }
    }

    pub fn from_dir_entry(dir_entry: &std::fs::DirEntry) -> std::io::Result<Self> {
        let path = dir_entry.path();
        let name = dir_entry.file_name().to_string_lossy().into_owned();
        let md = dir_entry.metadata()?;
        Ok(Self::from_parts(path, name, &md))
    }

    fn from_parts(path: PathBuf, name: String, md: &Metadata) -> Self {
        let kind = classify(md);
        let size = md.len();
        let mtime = md.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        Self {
            path,
            name,
            kind,
            size,
            mtime,
            id: FileId::of(md),
            disk: Some(std::os::unix::fs::MetadataExt::dev(md)),
        }
    }

    /// A synthetic entry for a git-deleted file that no longer exists on disk,
    /// so the listing can show it (struck-through). It's a `File` with zero
    /// size and the epoch mtime — those only affect where it sorts under
    /// size/mtime ordering (it sinks to the end, which is sensible for a file
    /// that's gone); under name/ext it interleaves by name like any other.
    /// `path` is the would-be path (`dir/name`) so restore knows the target.
    pub fn deleted_placeholder(dir: &Path, name: &str) -> Self {
        Self {
            path: dir.join(name),
            name: name.to_string(),
            kind: EntryKind::File,
            size: 0,
            mtime: SystemTime::UNIX_EPOCH,
            id: None,
            disk: None,
        }
    }

    /// Display name with a trailing `/` for directories or `*` for
    /// executables (both are classic spy / `ls -F` conventions).
    pub fn display_name(&self) -> String {
        format!("{}{}", self.name, kind_suffix(self.kind))
    }
}

/// Classify a path's metadata into an [`EntryKind`]. Directories win over
/// symlinks (a followed symlink-to-dir reads as `Dir`); a symlink that isn't
/// followed reads as `Symlink`; regular files split on the executable bit.
/// The single source of truth for both the directory listing and the
/// long-listing (`L`) table.
pub fn classify(md: &Metadata) -> EntryKind {
    if md.is_dir() {
        EntryKind::Dir
    } else if md.file_type().is_symlink() {
        EntryKind::Symlink
    } else if md.is_file() {
        if is_executable(md) {
            EntryKind::Executable
        } else {
            EntryKind::File
        }
    } else {
        EntryKind::Other
    }
}

/// The classic `ls -F` name suffix for a kind: `/` for directories, `*` for
/// executables, nothing otherwise. Shared by `Entry::display_name` and the
/// long-listing name column.
pub const fn kind_suffix(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Dir => "/",
        EntryKind::Executable => "*",
        _ => "",
    }
}

/// Follow `path` through symlinks and report whether the *target*
/// is a directory. Returns `false` on broken/missing symlinks (and
/// on any other I/O error) — callers treat that as "fall through to
/// the file dispatch", which will surface the real error there.
pub fn target_is_dir(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|md| md.is_dir())
}

#[cfg(unix)]
fn is_executable(md: &Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    md.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_md: &Metadata) -> bool {
    false
}

#[cfg(test)]
mod kind_suffix_tests {
    use super::*;

    #[test]
    fn kind_suffix_matches_ls_f_convention() {
        assert_eq!(kind_suffix(EntryKind::Dir), "/");
        assert_eq!(kind_suffix(EntryKind::Executable), "*");
        assert_eq!(kind_suffix(EntryKind::File), "");
        assert_eq!(kind_suffix(EntryKind::Symlink), "");
        assert_eq!(kind_suffix(EntryKind::Other), "");
    }

    #[test]
    fn display_name_decorates_via_shared_suffix() {
        let mk = |name: &str, kind| Entry {
            path: PathBuf::from(name),
            name: name.to_string(),
            kind,
            size: 0,
            mtime: SystemTime::UNIX_EPOCH,
            id: None,
            disk: None,
        };
        assert_eq!(mk("d", EntryKind::Dir).display_name(), "d/");
        assert_eq!(mk("x", EntryKind::Executable).display_name(), "x*");
        assert_eq!(mk("f", EntryKind::File).display_name(), "f");
        assert_eq!(mk("l", EntryKind::Symlink).display_name(), "l");
    }
}

#[cfg(test)]
#[cfg(unix)]
mod target_is_dir_tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    #[test]
    fn follows_symlink_to_dir() {
        let tmp = tempdir().unwrap();
        let real_dir = tmp.path().join("real");
        std::fs::create_dir(&real_dir).unwrap();
        let link = tmp.path().join("link");
        symlink(&real_dir, &link).unwrap();
        assert!(target_is_dir(&link));
    }

    #[test]
    fn follows_symlink_to_file_returns_false() {
        let tmp = tempdir().unwrap();
        let real_file = tmp.path().join("f");
        std::fs::File::create(&real_file).unwrap();
        let link = tmp.path().join("link");
        symlink(&real_file, &link).unwrap();
        assert!(!target_is_dir(&link));
    }

    #[test]
    fn broken_symlink_returns_false() {
        let tmp = tempdir().unwrap();
        let link = tmp.path().join("link");
        symlink(tmp.path().join("does-not-exist"), &link).unwrap();
        assert!(!target_is_dir(&link));
    }
}

#[cfg(test)]
mod still_tests {
    use super::*;

    /// By its number where the disk gives one, else by its size and time.
    #[test]
    fn a_file_written_to_is_still_that_file_where_the_disk_can_tell() {
        let made = SystemTime::UNIX_EPOCH;
        let of = |number: Option<u64>, size| Entry {
            path: "/f".into(),
            name: "f".into(),
            kind: EntryKind::File,
            size,
            mtime: made,
            id: number.map(|number| FileId {
                disk: 1,
                number,
                made,
            }),
            disk: Some(1),
        };
        assert!(of(Some(1), 9).is_still(&of(Some(1), 5)), "written to");
        assert!(!of(Some(2), 5).is_still(&of(Some(1), 5)), "another file");
        assert!(of(None, 5).is_still(&of(None, 5)), "left alone");
        assert!(!of(None, 9).is_still(&of(None, 5)), "it can't be told");
        assert!(!of(None, 5).is_still(&of(Some(1), 9)), "nor here");
        let folder = Entry {
            kind: EntryKind::Dir,
            ..of(Some(1), 5)
        };
        assert!(!folder.is_still(&of(Some(1), 5)), "a folder by now");
    }
}

#[cfg(test)]
#[cfg(target_os = "macos")]
mod file_id_tests {
    use super::*;

    /// As some disks over the network don't, macOS's `/dev` doesn't say when a file was
    /// made. The number alone may be given again.
    #[test]
    fn a_file_whose_disk_does_not_say_when_it_was_made_can_not_be_told() {
        let of = |at: &std::path::Path| FileId::of(&std::fs::symlink_metadata(at).unwrap());
        assert_eq!(of(std::path::Path::new("/dev/null")), None);
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(of(file.path()).is_some());
    }
}
