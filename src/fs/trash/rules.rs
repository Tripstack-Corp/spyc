//! The freedesktop trash rules that need no disk: names, the `.trashinfo` file's text and
//! which folder at the top of a disk may hold each user's trash.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_encode};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};

const INFO: &str = ".trashinfo";

/// The longest name a file has on Linux's disks, in bytes.
const LONGEST: usize = 255;

/// The home trash with these two variables. One that is empty counts as not set.
pub(super) fn home_trash(data_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let set = |var: Option<OsString>| var.filter(|at| !at.is_empty()).map(PathBuf::from);
    let data = set(data_home).or_else(|| set(home).map(|home| home.join(".local/share")));
    data.map(|data| data.join("Trash"))
}

/// The `nth` name to try in the trash for a file `name`: its own, then `name.2` and so
/// on. It is cut where its `.trashinfo` would have too long a name, which loses nothing:
/// that file holds the whole one.
pub(super) fn name_in_trash(name: &OsStr, nth: usize) -> OsString {
    let number = if nth == 1 {
        String::new()
    } else {
        format!(".{nth}")
    };
    let room = LONGEST - INFO.len() - number.len();
    let kept = name.to_str().map_or_else(
        || &name.as_bytes()[..name.len().min(room)],
        |text| text[..text.floor_char_boundary(room)].as_bytes(),
    );
    OsString::from_vec([kept, number.as_bytes()].concat())
}

/// The name of the file that says where `name`, in the trash, was.
pub(super) fn info_name(name: &OsStr) -> OsString {
    let mut info = name.to_os_string();
    info.push(INFO);
    info
}

/// The text of the `.trashinfo` file of what was at `path` until `when`, a local time.
/// In a trash that isn't the home trash, `path` is relative to the top of its disk.
pub(super) fn info(path: &Path, when: &str) -> String {
    /// Every other byte stands as `%XX`, but for letters and digits.
    const AS_THEY_ARE: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    let path = percent_encode(path.as_os_str().as_bytes(), AS_THEY_ARE);
    format!("[Trash Info]\nPath={path}\nDeletionDate={when}\n")
}

/// Whether what is at `.Trash`, at the top of a disk, may hold each user's trash: a folder,
/// no link, with the sticky bit in its `mode`. Without that, any user could take away
/// another's.
pub(super) const fn may_be_shared(is_folder: bool, mode: u32) -> bool {
    is_folder && mode & 0o1000 != 0
}
