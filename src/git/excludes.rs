//! Gitignore-aware path exclusion via gix's worktree exclude stack.
//!
//! Used to drop FSEvents under gitignored build/cache dirs (`target/`,
//! `fuzz/target`, `node_modules/`, `.claude/`, …) so their churn never
//! triggers a listing / git-status refresh. The recursive FSEvents watch
//! can't skip those subtrees itself (macOS hands us one stream for the whole
//! tree), so we filter at ingest time. git-faithful: honours nested
//! `.gitignore`, `.git/info/exclude`, and `core.excludesFile`. Built once per
//! event batch (the exclude stack borrows the opened repo, so it can't be
//! cached across calls).
//!
//! [`Stamp`] is the times of the two exclude files outside the worktree, by
//! which the git worker tells that one changed.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The exclude files outside a repo's worktree, `info/exclude` and the user's
/// own, each with its time when a status walk was about to read it. A change
/// to one changes what `status` reports, and moves nothing in the marker
/// poll's key (`git::status::poll_key`).
///
/// Read off spyc's first thread: `core.excludesFile` names any path, one on a
/// mount that doesn't answer too (#2558).
#[derive(Clone, Debug, Default)]
pub struct Stamp(Vec<(PathBuf, Option<SystemTime>)>);

impl Stamp {
    /// The exclude files of the repo at `repo_root`, as they are now. Neither
    /// need exist.
    pub fn of(repo_root: &Path) -> Self {
        let Ok(repo) = gix::open(repo_root) else {
            return Self::default();
        };
        let shared = repo.common_dir().join("info/exclude");
        let files = [Some(shared), own_excludes_path(&repo)];
        Self(
            files
                .into_iter()
                .flatten()
                .map(|file| {
                    let time = changed_at(&file);
                    (file, time)
                })
                .collect(),
        )
    }

    /// Whether each file still has the time it had.
    pub fn is_current(&self) -> bool {
        self.0.iter().all(|(file, time)| changed_at(file) == *time)
    }

    pub fn files(&self) -> &[(PathBuf, Option<SystemTime>)] {
        &self.0
    }
}

/// When `file` was last changed; none for one that isn't there, nor for a
/// device: `/dev/null`'s time moves on macOS as anything writes to it.
fn changed_at(file: &Path) -> Option<SystemTime> {
    crate::pause::at_once_made("git.excludes");
    let found = std::fs::metadata(file)
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    found.modified().ok()
}

/// The user's own exclude file, which `status` heeds in every repo:
/// `core.excludesFile`, else git's default place for one.
fn own_excludes_path(repo: &gix::Repository) -> Option<PathBuf> {
    let named = repo
        .config_snapshot()
        .trusted_path("core.excludesFile")
        .ok()?;
    named.or_else(|| {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(crate::config::home_dir()?.join(".config")))?;
        Some(config.join("git/ignore"))
    })
}

// Counts `with_checker` calls so tests can assert how often a code path pays
// for one: each opens the repo and rebuilds its exclude stack from disk.
// Thread-local so parallel test cases don't mix their counts.
#[cfg(test)]
thread_local! {
    pub static CHECKER_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Checker builds counted on this thread since [`reset_checker_builds`].
#[cfg(test)]
pub fn checker_builds() -> usize {
    CHECKER_BUILDS.with(std::cell::Cell::get)
}

#[cfg(test)]
pub fn reset_checker_builds() {
    CHECKER_BUILDS.with(|c| c.set(0));
}

/// Open the repo at `repo_root`, build its exclude stack once, and hand a
/// `is_excluded(absolute_path) -> bool` checker to `f`.
///
/// Returns `None` (without calling `f`) when the repo / worktree / exclude
/// stack can't be built — callers treat that as "don't filter" (fail open:
/// better to over-refresh than to silently drop a real change).
///
/// Reads the exclude files, so never on spyc's first thread, as [`Stamp`]
/// (#2614).
pub fn with_checker<R>(
    repo_root: &Path,
    f: impl FnOnce(&mut dyn FnMut(&Path) -> bool) -> R,
) -> Option<R> {
    #[cfg(test)]
    CHECKER_BUILDS.update(|n| n + 1);
    crate::reads_here::reading();
    let repo = gix::open(repo_root).ok()?;
    // Gitignore rules come from `.gitignore`, `.git/info/exclude`, and
    // `core.excludesFile` regardless of `.git/index`, so build an empty
    // in-memory index state instead of reading and SHA-1-verifying the
    // repository's index file on every exclude batch.
    let index = gix::index::State::new(repo.object_hash());
    let mut stack = repo
        .excludes(
            &index,
            None,
            gix::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
        )
        .ok()?;
    let mut is_excluded = |abs: &Path| -> bool {
        let Ok(rel) = abs.strip_prefix(repo_root) else {
            return false; // outside the repo — not ours to ignore
        };
        if rel.is_empty() {
            return false; // the repo root itself
        }
        // Pass the leaf's mode so a bare ignored *directory* (`target/`) is
        // matched, not just files under it. A missing path (a delete event)
        // → `None` (assume file); files under an ignored dir are still
        // reported excluded because `at_path` matches ancestor rules on the
        // way down, regardless of the leaf's mode.
        let mode = std::fs::symlink_metadata(abs).ok().map(|m| {
            if m.is_dir() {
                gix::index::entry::Mode::DIR
            } else {
                gix::index::entry::Mode::FILE
            }
        });
        matches!(stack.at_path(rel, mode), Ok(platform) if platform.is_excluded())
    };
    Some(f(&mut is_excluded))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `core.excludesFile` of `/dev/null`, which turns the user's own file
    /// off, has no time: on macOS the device's moves by itself, and each move
    /// would be taken for a change.
    #[test]
    fn a_device_named_as_the_exclude_file_has_no_time() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        gix::init(root).unwrap();
        crate::git::test_support::run_git(root, &["config", "core.excludesFile", "/dev/null"]);
        let stamp = Stamp::of(root);
        assert!(
            stamp.files().contains(&("/dev/null".into(), None)),
            "{stamp:?}"
        );
        assert!(stamp.is_current());
    }

    #[test]
    fn excludes_top_level_and_nested_gitignored_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        gix::init(root).unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n.claude\nnode_modules/\n").unwrap();
        std::fs::create_dir_all(root.join("fuzz")).unwrap();
        // NESTED ignore — the case a root-only matcher misses.
        std::fs::write(root.join("fuzz/.gitignore"), "target/\n").unwrap();
        std::fs::create_dir_all(root.join("target/deps")).unwrap();
        std::fs::create_dir_all(root.join("fuzz/target/x")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();

        with_checker(root, |is_excluded| {
            // Top-level gitignored dir + a file deep under it.
            assert!(is_excluded(&root.join("target")));
            assert!(is_excluded(&root.join("target/deps/foo.o")));
            assert!(is_excluded(&root.join(".claude/history.jsonl")));
            assert!(is_excluded(&root.join("node_modules/pkg/index.js")));
            // NESTED gitignored dir (via fuzz/.gitignore) — the bug case.
            assert!(is_excluded(&root.join("fuzz/target")));
            assert!(is_excluded(&root.join("fuzz/target/x/y.bin")));
            // Real source — NOT excluded.
            assert!(!is_excluded(&root.join("src/main.rs")));
            assert!(!is_excluded(&root.join("Cargo.toml")));
            assert!(!is_excluded(&root.join("fuzz/fuzz_targets/a.rs")));
        })
        .expect("exclude checker should build for a fresh repo");
    }

    /// Exclude checks consult `.gitignore` / `info/exclude` / `core.excludesFile`
    /// alone and must never read or verify `.git/index`.
    #[test]
    fn with_checker_does_not_read_git_index() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        gix::init(root).unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
        // A corrupt `.git/index` makes `repo.index_or_empty()` error out,
        // proving whether `with_checker` reads the index file at all.
        std::fs::write(root.join(".git/index"), b"not-a-valid-git-index").unwrap();

        let excluded = with_checker(root, |is_excluded| {
            is_excluded(&root.join("target/debug/spyc"))
        });
        assert_eq!(
            excluded,
            Some(true),
            "with_checker must not depend on reading `.git/index`"
        );
    }
}
