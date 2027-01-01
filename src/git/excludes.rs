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
//! [`Stamp`] is the times of the two exclude files outside the worktree, and of
//! the configuration that names one of them, by which the git worker tells that
//! one changed.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The exclude files outside a repo's worktree, `info/exclude` and the user's
/// own, and the configuration files, one of which may name another exclude file,
/// each with its time when a status walk was about to read it. A change to one
/// changes what `status` reports, and moves nothing in the marker poll's key
/// (`git::status::poll_key`), which has the repo's own configuration alone.
///
/// Read off spyc's first thread: `core.excludesFile` names any path, one on a
/// mount that doesn't answer too (#2558).
#[derive(Clone, Debug, Default)]
pub struct Stamp {
    excludes: Vec<Timed>,
    config: Vec<Timed>,
}

/// A file and its time, if it has one.
type Timed = (PathBuf, Option<SystemTime>);

impl Stamp {
    /// The files that say what the repo at `repo_root` excludes, as they are
    /// now. None need exist.
    pub fn of(repo_root: &Path) -> Self {
        let Ok(repo) = gix::open(repo_root) else {
            return Self::default();
        };
        let shared = repo.common_dir().join("info/exclude");
        let excludes = [Some(shared), own_excludes_path(&repo)];
        let mut config = config_files(&repo);
        let mut seen = std::collections::HashSet::new();
        config.retain(|file| seen.insert(file.clone()));
        let timed = |file: PathBuf| {
            let time = changed_at(&file);
            (file, time)
        };
        Self {
            excludes: excludes.into_iter().flatten().map(timed).collect(),
            config: config.into_iter().map(timed).collect(),
        }
    }

    /// Whether each file still has the time it had.
    pub fn is_current(&self) -> bool {
        let mut files = self.excludes.iter().chain(&self.config);
        files.all(|(file, time)| changed_at(file) == *time)
    }

    /// The exclude files alone, which `:why git` lists as such.
    pub fn files(&self) -> &[Timed] {
        &self.excludes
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
    named.or_else(|| Some(own_git_dir()?.join("ignore")))
}

/// The user's folder for git's files.
fn own_git_dir() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(crate::config::home_dir()?.join(".config")))?;
    Some(config.join("git"))
}

/// The files `repo`'s configuration was read from, with those it includes, and
/// the user's own. One that may be made later, or included on a condition that
/// doesn't hold now, is among them.
fn config_files(repo: &gix::Repository) -> Vec<PathBuf> {
    let snapshot = repo.config_snapshot();
    let mut files = Vec::new();
    for section in snapshot.plumbing().sections() {
        let Some(file) = &section.meta().path else {
            continue;
        };
        files.push(file.clone());
        let name = section.header().name().to_string();
        if name.eq_ignore_ascii_case("include") || name.eq_ignore_ascii_case("includeIf") {
            for included in section.values("path") {
                let included = crate::paths::expand_tilde(&included.to_string());
                files.push(file.with_file_name("").join(included));
            }
        }
    }
    files.extend(std::env::var_os("GIT_CONFIG_GLOBAL").map(PathBuf::from));
    files.extend(crate::config::home_dir().map(|home| home.join(".gitconfig")));
    files.extend(own_git_dir().map(|dir| dir.join("config")));
    files
}

// Counts `with_checker` calls so tests can assert how often a code path pays
// for one: each opens the repo and reads and SHA-1-verifies the whole index.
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
    // `index_or_empty` tolerates a fresh repo with no `.git/index` yet (the
    // `Worktree::excludes()` shortcut errors there). Gitignore rules come from
    // the `.gitignore` files + `.git/info/exclude` + `core.excludesFile`
    // regardless of the index, so an empty one is fine.
    let index = repo.index_or_empty().ok()?;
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

    /// #2687: a configuration file that comes to name another exclude file is a
    /// change, by any file git reads for it.
    #[test]
    fn a_change_to_the_configuration_is_a_change() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("r");
        gix::init(&root).unwrap();
        let own = tmp.path().join("own.conf");
        let include = own.to_str().unwrap();
        crate::git::test_support::run_git(&root, &["config", "include.path", include]);
        std::fs::write(&own, "[core]\nexcludesFile = /nowhere/one\n").unwrap();
        let stamp = Stamp::of(&root);
        assert!(stamp.is_current(), "premise");
        // Past the file times' granularity.
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::write(&own, "[core]\nexcludesFile = /nowhere/two\n").unwrap();
        assert!(!stamp.is_current(), "{stamp:?}");
    }

    /// An included file that isn't there yet may come to name an exclude file,
    /// one under a condition too.
    #[test]
    fn an_included_file_made_later_is_a_change() {
        for key in ["include.path", "includeIf.gitdir:**/r/.path"] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap().join("r");
            gix::init(&root).unwrap();
            let own = root.with_file_name("own.conf");
            crate::git::test_support::run_git(&root, &["config", key, own.to_str().unwrap()]);
            assert!(gix::open(&root).is_ok(), "{key}: a missing one is no error");
            let stamp = Stamp::of(&root);
            assert!(stamp.is_current(), "{key}: premise");
            std::fs::write(&own, "[core]\nexcludesFile = /nowhere/one\n").unwrap();
            assert!(!stamp.is_current(), "{key}: {stamp:?}");
            let named = Stamp::of(&root);
            let one = named
                .files()
                .iter()
                .any(|(f, _)| f.ends_with("nowhere/one"));
            assert!(one, "{key}: {named:?}");
        }
    }

    /// Git refuses a configuration that includes itself: there is an answer all
    /// the same, and at once.
    #[test]
    fn a_configuration_that_includes_itself_has_a_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        gix::init(root).unwrap();
        crate::git::test_support::run_git(root, &["config", "include.path", "config"]);
        let stamp = Stamp::of(root);
        assert!(stamp.is_current(), "{stamp:?}");
    }

    /// The user's own configuration counts before it exists.
    #[test]
    fn the_users_configuration_is_among_the_files() {
        let tmp = tempfile::tempdir().unwrap();
        gix::init(tmp.path()).unwrap();
        let home = tmp.path().join("home");
        crate::config::with_home_root(&home, || {
            let stamp = Stamp::of(tmp.path());
            let files: Vec<_> = stamp.config.iter().map(|(file, _)| file).collect();
            assert!(files.contains(&&home.join(".gitconfig")), "{files:?}");
        });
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
}
