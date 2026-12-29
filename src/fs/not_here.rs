//! A file whose contents aren't on this Mac: iCloud, or another such service,
//! keeps a name, a size and a time for it, and brings the rest when it is read.
//! Asking which costs a `stat` and starts no download.

use std::fs::Metadata;

/// `SF_DATALESS` of `<sys/stat.h>`.
const DATALESS: u32 = 0x4000_0000;

/// Whether a file with these `st_flags` has no contents here.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const fn not_here(flags: u32) -> bool {
    flags & DATALESS != 0
}

/// The size of the file `md` is of, if a read would have to download it.
#[cfg(target_os = "macos")]
pub fn size_to_download(md: &Metadata) -> Option<u64> {
    use std::os::macos::fs::MetadataExt as _;
    (md.is_file() && not_here(md.st_flags())).then_some(md.len())
}

/// The size of the file `md` is of, if a read would have to download it.
#[cfg(not(target_os = "macos"))]
pub const fn size_to_download(_md: &Metadata) -> Option<u64> {
    None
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
        assert_ne!(crate::fs::finder::find_paths(tmp.path(), "a", 10).len(), 0);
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
    fn a_plain_file_and_a_folder_are_here() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a");
        std::fs::write(&file, "text").unwrap();
        for path in [file.as_path(), tmp.path()] {
            assert_eq!(size_to_download(&std::fs::metadata(path).unwrap()), None);
        }
    }
}
