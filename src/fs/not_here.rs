//! A file whose contents aren't on this Mac: iCloud, or another such service,
//! keeps a name, a size and a time for it, and brings the rest when it is read.
//! A folder can be here in name only too: its names come when it is listed, or
//! when a path leads through it (`EDEADLK` in `open(2)`). Asking which costs a
//! `stat` and starts no download.

use std::collections::HashSet;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// `SF_DATALESS` of `<sys/stat.h>`.
pub const DATALESS: u32 = 0x4000_0000;

/// The Mac that has a file in name only, to the user who reads of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lacks {
    ThisMac,
    /// Another host, which fetches the file for itself.
    ThatMac,
}

impl Lacks {
    /// The words for it in a list of details.
    pub const fn words(self) -> &'static str {
        match self {
            Self::ThisMac => "not on this Mac",
            Self::ThatMac => "not on that Mac",
        }
    }

    /// What it is to open such a file, whose contents or names are `what`.
    pub fn opening(self, what: &str) -> String {
        let brings = match self {
            Self::ThisMac => "downloads",
            Self::ThatMac => "has the host fetch",
        };
        format!("{}: opening it {brings} {what}", self.words())
    }
}

/// Whether what has these `st_flags` has no contents here.
pub const fn not_here(flags: u32) -> bool {
    flags & DATALESS != 0
}

#[cfg(target_os = "macos")]
fn flags_of(md: &Metadata) -> u32 {
    std::os::macos::fs::MetadataExt::st_flags(md)
}

#[cfg(not(target_os = "macos"))]
const fn flags_of(_: &Metadata) -> u32 {
    0
}

/// Whether the file or folder at `path`, which `md` is of, is here in name only.
pub fn is_away(path: &Path, md: &Metadata) -> bool {
    #[cfg(test)]
    if stand_in::is_said(path) {
        return true;
    }
    let _ = path;
    (md.is_file() || md.is_dir()) && not_here(flags_of(md))
}

/// The size of the file at `path`, which `md` is of, if a read would have to
/// download it.
pub fn size_to_download(path: &Path, md: &Metadata) -> Option<u64> {
    let size = (md.is_file() && is_away(path, md)).then_some(md.len());
    #[cfg(test)]
    stand_in::read_now(path);
    size
}

/// Whether it is iCloud that keeps the file at `path`, which isn't here:
/// Dropbox, OneDrive and others keep theirs under `CloudStorage`.
pub fn is_icloud(path: &Path) -> bool {
    path.components()
        .all(|part| part.as_os_str() != "CloudStorage")
}

/// Whether spyc looks for such files at all: elsewhere than on a Mac there are
/// none.
pub const LOOKS: bool = cfg!(any(test, target_os = "macos"));

/// How many files and folders a search passed by, as they aren't here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PassedBy {
    pub files: usize,
    pub folders: usize,
}

impl PassedBy {
    /// `None` where none was.
    pub fn words(self) -> Option<String> {
        let count = |n: usize, what| match n {
            0 => None,
            1 => Some(format!("1 {what}")),
            n => Some(format!("{n} {what}s")),
        };
        let counts = [count(self.files, "file"), count(self.folders, "folder")];
        let counts: Vec<String> = counts.into_iter().flatten().collect();
        let were = match self.files + self.folders {
            0 => return None,
            1 => "wasn't",
            _ => "weren't",
        };
        let counts = counts.join(" and ");
        Some(format!("{counts} not on this Mac {were} searched"))
    }
}

/// What one search has passed by so far, shared by who searches and who shows
/// it. By path, as a walk of a repository inside another can meet a file twice.
#[derive(Clone, Default)]
pub struct Tally(Arc<Mutex<[HashSet<PathBuf>; 2]>>);

impl Tally {
    fn paths(&self) -> MutexGuard<'_, [HashSet<PathBuf>; 2]> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `path`, which `md` is of, is to be passed by. It is counted then.
    pub fn passes(&self, path: &Path, md: &Metadata) -> bool {
        let away = is_away(path, md);
        if away {
            self.paths()[usize::from(md.is_dir())].insert(path.to_path_buf());
        }
        away
    }

    pub fn so_far(&self) -> PassedBy {
        let [files, folders] = &*self.paths();
        PassedBy {
            files: files.len(),
            folders: folders.len(),
        }
    }
}

/// A test's word that a file or a folder isn't here. The flag is the system's
/// alone to set, so no test can make a real one.
#[cfg(test)]
pub mod stand_in {
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, MutexGuard, PoisonError};

    /// What is said now, over every test in the process: each in a temporary
    /// folder of its own. `true` for one that comes at its first read.
    static SAID: Mutex<Vec<(PathBuf, bool)>> = Mutex::new(Vec::new());

    fn said() -> MutexGuard<'static, Vec<(PathBuf, bool)>> {
        SAID.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Said of `0` until it is dropped.
    pub struct NotHere(PathBuf);

    impl NotHere {
        pub fn of(path: &Path) -> Self {
            Self::say(path, false)
        }

        /// It has come once it is read, as a download brings it.
        pub fn until_read(path: &Path) -> Self {
            Self::say(path, true)
        }

        fn say(path: &Path, comes: bool) -> Self {
            let path = std::fs::canonicalize(path).unwrap();
            said().push((path.clone(), comes));
            Self(path)
        }
    }

    impl Drop for NotHere {
        fn drop(&mut self) {
            said().retain(|(path, _)| *path != self.0);
        }
    }

    pub(super) fn is_said(path: &Path) -> bool {
        let said = said();
        if said.is_empty() {
            return false;
        }
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        said.iter().any(|(at, _)| *at == path)
    }

    /// `path` is about to be read.
    pub(super) fn read_now(path: &Path) {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        said().retain(|(at, comes)| !comes || *at != path);
    }
}

/// Tells whether a file's contents were read, by its access time, for a test of
/// code that is only to look. A file last read before it was written has a new
/// one at its next read, on macOS and on Linux.
#[cfg(test)]
pub mod unread {
    use std::fs::{File, FileTimes};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    pub struct Unread(PathBuf, SystemTime);

    impl Unread {
        /// `path`, as if last read long ago. Its other times stay.
        pub fn of(path: &Path) -> Self {
            let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
            let file = File::options().write(true).open(path).unwrap();
            file.set_times(FileTimes::new().set_accessed(long_ago))
                .unwrap();
            Self(path.to_path_buf(), long_ago)
        }
    }

    pub fn was_read(file: &Unread) -> bool {
        std::fs::metadata(&file.0).unwrap().accessed().unwrap() != file.1
    }
}

#[cfg(test)]
mod tests {
    use super::unread::{Unread, was_read};
    use super::*;

    /// What a list shows of a file, how it is sorted, what `F` finds and the
    /// long listing take no byte of its contents, so none starts a download.
    #[test]
    fn a_list_a_search_by_name_and_the_details_read_no_contents() {
        use crate::fs::listing::{Listing, SortMode};
        let tmp = tempfile::tempdir().unwrap();
        let names = ["a.txt", "b.csv", "c.png", "d.zip", "e.md", "noext"];
        let paths = names.map(|name| tmp.path().join(name));
        for path in &paths {
            std::fs::write(path, "text\n").unwrap();
        }
        let files = paths.each_ref().map(|path| Unread::of(path));
        let unread = |what: &str| {
            for file in &files {
                assert!(!was_read(file), "{what} read a file");
            }
        };

        let mut listing = Listing::read(tmp.path()).unwrap();
        assert_eq!(listing.entries.len(), names.len());
        for mode in [
            SortMode::Name,
            SortMode::Size,
            SortMode::Mtime,
            SortMode::Ext,
        ] {
            listing.sort(mode, false);
        }
        unread("the list");
        assert_ne!(
            crate::fs::finder::find_paths(tmp.path(), "a", 10, &Tally::default()).len(),
            0
        );
        unread("`F`");
        let refs = paths.each_ref().map(std::path::PathBuf::as_path);
        assert_ne!(crate::fs::long_listing::format_long_listing(&refs).len(), 0);
        unread("the long listing");

        // The time does tell: `:filetype` reads the start of a file.
        crate::fs::ops::file_type_label(&paths[0]);
        assert!(was_read(&files[0]), "this disk keeps no access times");
    }

    #[test]
    fn one_flag_says_that_a_file_isnt_here() {
        assert!(not_here(0x4000_0000));
        // With `UF_COMPRESSED` and `UF_TRACKED` beside it, as iCloud sets.
        assert!(not_here(0x4000_0060));
        // `UF_COMPRESSED`, `UF_HIDDEN`, `SF_RESTRICTED`: all of it is here.
        for flags in [0, 0x20, 0x8000, 0x0008_0000, 0x8000_0000, 0x2000_0000] {
            assert!(!not_here(flags), "{flags:#x}");
        }
    }

    #[test]
    fn what_was_passed_by_is_said_and_nothing_is_where_none_was() {
        let words = |files, folders| PassedBy { files, folders }.words();
        assert_eq!(words(0, 0), None);
        for (files, folders, want) in [
            (1, 0, "1 file not on this Mac wasn't searched"),
            (3, 0, "3 files not on this Mac weren't searched"),
            (0, 1, "1 folder not on this Mac wasn't searched"),
            (1, 1, "1 file and 1 folder not on this Mac weren't searched"),
            (
                2,
                3,
                "2 files and 3 folders not on this Mac weren't searched",
            ),
        ] {
            assert_eq!(words(files, folders).as_deref(), Some(want));
        }
    }

    /// `:filetype` and `L` say it, and what a look at the contents would cost.
    #[test]
    fn the_details_say_what_isnt_here() {
        let tmp = tempfile::tempdir().unwrap();
        let (file, dir) = (tmp.path().join("a.txt"), tmp.path().join("d"));
        std::fs::write(&file, "x".repeat(2048)).unwrap();
        std::fs::create_dir(&dir).unwrap();
        let long = || crate::fs::long_listing::format_long_listing(&[&file, &dir]).join("\n");
        assert!(!long().contains("not on this Mac"));
        let _away = [&file, &dir].map(|path| stand_in::NotHere::of(path));

        let label = crate::fs::ops::file_type_label;
        let size = crate::fs::ops::format_size(2048);
        let want = format!("not on this Mac: opening it downloads {size}");
        assert_eq!(label(&file), want);
        assert!(label(&dir).starts_with("directory, not on this Mac"));
        let long = long();
        for shown in ["a.txt (not on this Mac)", "d/ (not on this Mac)"] {
            assert!(long.contains(shown), "{long}");
        }
    }

    #[test]
    fn a_plain_file_and_a_folder_are_here() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a");
        std::fs::write(&file, "text").unwrap();
        for path in [file.as_path(), tmp.path()] {
            let md = std::fs::metadata(path).unwrap();
            assert_eq!(size_to_download(path, &md), None);
            assert!(!is_away(path, &md));
        }
    }
}
