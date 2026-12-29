//! The names git has for files by the names a list has them by. A list has the disk's
//! own, and git the index's: on a disk that takes `Notes` and `notes` for one, a file that
//! is renamed so keeps the old name in the index. The markers' way back from git's name to
//! the list's is [`super::status::repo_status_as_listed`].

use crate::archive::given::fold;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

/// Whether git found the disk of this repository to ignore case, as it was made there.
pub(super) fn ignores_case(repo: &gix::Repository) -> bool {
    repo.config_snapshot().boolean("core.ignoreCase") == Some(true)
}

/// `listed`, paths by the repository's top as a list has them, and with them each other
/// form of one that the index has it by, or what is in it if it is a folder. Untracked
/// files in a folder go by the list's name for it, so that stays.
///
/// One pass through the index, and a look at the disk for each other form, where the
/// repository's disk ignores case. Elsewhere it is `listed`.
#[must_use]
pub fn in_index(repo_root: &Path, listed: Vec<String>) -> Vec<String> {
    let forms = other_forms(repo_root, &listed).unwrap_or_default();
    let mut all = listed;
    all.extend(forms.into_iter().map(|(_, form)| form));
    all
}

/// The one name the index has for the file `listed`: that one if it is there, else its
/// other form. `listed` when it has neither.
#[must_use]
pub fn one_in_index(repo_root: &Path, listed: String) -> String {
    let forms = other_forms(repo_root, std::slice::from_ref(&listed));
    let has_it = super::discovery::is_tracked(repo_root, &listed);
    let other = forms.and_then(|forms| forms.into_iter().next());
    match other {
        Some((_, form)) if !has_it => form,
        _ => listed,
    }
}

/// Each other form that the index has of one of `listed`, after that one's place in it.
/// `None` when the repository can't be read or its disk doesn't ignore case.
fn other_forms(repo_root: &Path, listed: &[String]) -> Option<Vec<(usize, String)>> {
    if listed.is_empty() {
        return None;
    }
    let repo = gix::open(repo_root).ok()?;
    if !ignores_case(&repo) {
        return None;
    }
    let index = repo.index_or_load_from_head_or_empty().ok()?;
    let mut by_fold: HashMap<String, Vec<usize>> = HashMap::new();
    for (n, path) in listed.iter().enumerate() {
        by_fold.entry(fold(path)).or_default().push(n);
    }
    let depths: HashSet<usize> = listed.iter().map(|path| path.split('/').count()).collect();
    let mut forms = Vec::new();
    for depth in depths {
        // What is in a folder comes in a row there.
        let mut last = String::new();
        for entry in index.entries() {
            let path = entry.path(&index).to_string();
            let Some(start) = start_of(&path, depth).filter(|start| *start != last) else {
                continue;
            };
            for &n in by_fold.get(&fold(start)).into_iter().flatten() {
                let form = (n, start.to_owned());
                if listed[n] != start
                    && !forms.contains(&form)
                    && are_one(&repo_root.join(&listed[n]), &repo_root.join(start))
                {
                    forms.push(form);
                }
            }
            start.clone_into(&mut last);
        }
    }
    Some(forms)
}

/// The first `depth` names of `path`, if it has as many.
fn start_of(path: &str, depth: usize) -> Option<&str> {
    let ends = path.match_indices('/').map(|(at, _)| at);
    let end = ends.chain([path.len()]).nth(depth.checked_sub(1)?)?;
    Some(&path[..end])
}

/// Whether both names lead to one entry of a folder. A link is itself.
fn are_one(a: &Path, b: &Path) -> bool {
    let id = |at| fs::symlink_metadata(at).map(|there| (there.dev(), there.ino()));
    id(a).is_ok_and(|a| id(b).is_ok_and(|b| a == b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::run_git;

    #[test]
    fn the_start_of_a_path_is_its_first_names() {
        let starts = [1, 2, 3, 4].map(|depth| start_of("a/bc/d", depth));
        assert_eq!(starts, [Some("a"), Some("a/bc"), Some("a/bc/d"), None]);
        assert_eq!(start_of("a", 0), None);
    }

    /// Git says whether they are, so on any system: two files that are one on the disk by
    /// a hard link too, as each name is its own.
    #[test]
    fn where_two_names_are_two_files_each_is_itself() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::write(root.join("notes"), "one").unwrap();
        run_git(root, &["init", "-q", "--initial-branch=main"]);
        run_git(root, &["add", "."]);
        // On a disk that ignores case it is there already.
        let _ = fs::hard_link(root.join("notes"), root.join("Notes"));
        let listed = || vec!["Notes".to_owned()];
        run_git(root, &["config", "core.ignoreCase", "false"]);
        assert_eq!(in_index(root, listed()), ["Notes"]);
        assert_eq!(one_in_index(root, "Notes".to_owned()), "Notes");
        run_git(root, &["config", "core.ignoreCase", "true"]);
        assert_eq!(in_index(root, listed()), ["Notes", "notes"]);
        assert_eq!(one_in_index(root, "Notes".to_owned()), "notes");
        assert_eq!(
            in_index(root, Vec::new()),
            [""; 0],
            "all of it stays all of it"
        );
        assert_eq!(one_in_index(root, "none".to_owned()), "none");
    }
}
