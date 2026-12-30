//! Tracked files whose contents aren't on this Mac, as iCloud leaves them. To
//! tell whether one changed, a status walk reads it where its times differ from
//! the index's, which would download it, for a marker nobody asked for. The
//! walk behind the markers is told that such a file is unchanged instead.

use std::path::Path;

use gix::index::entry::{Flags, Mode};

use super::reach::Opened;

/// Whether `root` is where iCloud, or another such service, may keep files: each
/// tracked file there is looked at once more, which is nothing anyone else is
/// to pay for. `home` holds the two folders that iCloud can take over.
fn may_hold_some(root: &Path, home: Option<&Path>) -> bool {
    let named = |name: &str| root.components().any(|part| part.as_os_str() == name);
    let ours = home.is_some_and(|home| {
        ["Desktop", "Documents"]
            .iter()
            .any(|dir| root.starts_with(home.join(dir)))
    });
    ours || named("Mobile Documents") || named("CloudStorage")
}

/// `repo`'s index with the files that aren't here marked as unchanged, if there
/// is one.
pub(super) fn index_without_them(repo: &Opened) -> Option<gix::index::File> {
    let root = std::fs::canonicalize(repo.workdir()?).ok()?;
    let home = std::env::home_dir().and_then(|home| std::fs::canonicalize(home).ok());
    if !may_hold_some(&root, home.as_deref()) {
        return None;
    }
    let is_away = |path: &Path| {
        let md = std::fs::symlink_metadata(path);
        md.is_ok_and(|md| crate::fs::not_here::size_to_download(path, &md).is_some())
    };
    index_without(repo, &root, is_away)
}

pub(super) fn index_without(
    repo: &Opened,
    root: &Path,
    is_away: impl Fn(&Path) -> bool,
) -> Option<gix::index::File> {
    let mut index = gix::index::File::clone(&*repo.index_or_empty().ok()?);
    let mut any = false;
    for (entry, path) in index.entries_mut_with_paths() {
        let is_file = entry.mode.contains(Mode::FILE);
        let is_away = |path: std::borrow::Cow<'_, Path>| is_away(&root.join(path));
        if is_file && gix::path::from_bstr(path).is_ok_and(is_away) {
            entry.flags.insert(Flags::ASSUME_VALID);
            any = true;
        }
    }
    any.then_some(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::not_here::unread::{Unread, was_read};
    use crate::git::test_support::{fresh_repo, run_git};

    #[test]
    fn only_where_a_service_keeps_files_is_each_one_looked_at() {
        let home = Path::new("/U/me");
        for (root, may) in [
            ("/U/me/Library/Mobile Documents/com~apple~CloudDocs/r", true),
            ("/U/me/Library/CloudStorage/Dropbox/r", true),
            ("/U/me/Documents/r", true),
            ("/U/me/Desktop", true),
            ("/U/me/src/r", false),
            ("/U/me/Documents2/r", false),
            ("/Volumes/x/Documents/r", false),
        ] {
            assert_eq!(may_hold_some(Path::new(root), Some(home)), may, "{root}");
        }
        assert!(!may_hold_some(Path::new("/U/me/Documents"), None));
    }

    /// The markers' walk reads a file whose times changed, but not one that
    /// isn't here.
    #[test]
    fn a_file_that_isnt_here_gets_no_marker_and_is_not_read() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(fresh_repo(tmp.path())).unwrap();
        for name in ["away.txt", "here.txt"] {
            std::fs::write(root.join(name), "one\n").unwrap();
        }
        run_git(&root, &["add", "-A"]);
        run_git(&root, &["commit", "-q", "-m", "both"]);
        for name in ["away.txt", "here.txt"] {
            std::fs::write(root.join(name), "two\n").unwrap();
        }
        let files = ["away.txt", "here.txt"].map(|name| Unread::of(&root.join(name)));

        let repo = Opened::own(&root).unwrap();
        let index = index_without(&repo, &root, |path| path.ends_with("away.txt"));
        let marked = super::super::status::marked(&repo, index).unwrap();
        let marked: Vec<_> = marked.iter().map(|entry| &*entry.rela_path).collect();
        assert_eq!(marked, ["here.txt"]);
        assert_eq!(files.each_ref().map(was_read), [false, true]);
        assert!(index_without(&repo, &root, |_| false).is_none());
    }
}
