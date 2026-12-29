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

#[cfg(test)]
mod tests {
    use super::*;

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
