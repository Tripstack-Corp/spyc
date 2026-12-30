//! Git status queries — gix only (no subprocess).
//!
//! ## Two-stage pipeline
//!
//! Status flows through two decoupled stages:
//!
//! 1. **Decode** — produce one [`StatusEntry`] per changed *repo-relative*
//!    path. [`repo_status`] walks the index/worktree/tree diffs in-process via
//!    gix. (A porcelain-text decoder survives as `#[cfg(test)]` scaffolding for
//!    the parity tests, which cross-check `repo_status` against `git`.)
//! 2. **Map to listing** — [`map_to_listing`] takes the decoded entries plus a
//!    dir-relative `prefix` and produces the basename-keyed
//!    [`GitFileStatus`](crate::ui::list_view::GitFileStatus) map the list view
//!    consumes (strip prefix, basename for in-dir files, aggregate deep files
//!    onto their parent dir).
//!
//! The live status path (the background git worker, `bootstrap.rs`) runs
//! [`repo_status`]; the result `Vec<StatusEntry>` is cached repo-wide and
//! re-filtered per listing dir via [`map_to_listing`] on each chdir.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::Context;

use crate::git::reach::Opened;
use crate::ui::list_view::{GitChange, GitFileStatus};

/// One changed repo-relative path, fully decoded into both porcelain halves.
/// Produced by the gix `repo_status` walk in production (and by the test-only
/// `decode_porcelain` for the parity tests), and is the input to
/// [`map_to_listing`], which turns it into the per-listing basename map.
///
/// `rela_path` is repo-root-relative with forward slashes. For a rename it is
/// the *destination* (new) path — matching git porcelain, which keys a rename
/// on its new name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEntry {
    pub rela_path: String,
    pub staged: Option<GitChange>,
    pub unstaged: Option<GitChange>,
    pub untracked: bool,
}

/// Decode one porcelain XY half (X = index/staged, Y = working tree) into a
/// `GitChange`. ` ` (and `?`/`!`) yield None — those are handled by the caller
/// via the special-case markers. Test-only scaffolding (paired with
/// [`decode_porcelain`]); production status is gix.
#[cfg(test)]
const fn decode_half(c: char) -> Option<GitChange> {
    match c {
        'M' | 'T' => Some(GitChange::Modified),
        'A' => Some(GitChange::Added),
        'D' => Some(GitChange::Deleted),
        'R' | 'C' => Some(GitChange::Renamed),
        'U' => Some(GitChange::Conflicted),
        _ => None,
    }
}

/// Decode raw `git status --porcelain` text into one [`StatusEntry`] per
/// changed path (repo-relative). Production status runs entirely on gix
/// ([`repo_status`]); this porcelain decoder survives only as **test
/// scaffolding** — the parity tests cross-check `repo_status` against
/// `decode_porcelain(git status --porcelain)`. Hence `#[cfg(test)]`.
#[cfg(test)]
fn decode_porcelain(porcelain: &str) -> Vec<StatusEntry> {
    let mut entries = Vec::new();
    for line in porcelain.lines() {
        if line.len() < 4 {
            continue;
        }
        let xy = &line[..2];
        let path_str = &line[3..];
        // For renames ("R  old -> new"), take the new (destination) name.
        let raw_path = path_str.rsplit(" -> ").next().unwrap_or(path_str);

        let (staged, unstaged, untracked) = if xy == "??" {
            (None, None, true)
        } else if xy == "!!" {
            continue; // ignored
        } else if xy.contains('U') || xy == "DD" || xy == "AA" {
            (
                Some(GitChange::Conflicted),
                Some(GitChange::Conflicted),
                false,
            )
        } else {
            let mut chars = xy.chars();
            let x = chars.next().unwrap_or(' ');
            let y = chars.next().unwrap_or(' ');
            (decode_half(x), decode_half(y), false)
        };
        entries.push(StatusEntry {
            rela_path: raw_path.to_string(),
            staged,
            unstaged,
            untracked,
        });
    }
    entries
}

/// Map decoded [`StatusEntry`]s to the basename-keyed [`GitFileStatus`] map
/// for one listing dir.
///
/// Strips `prefix`, gives in-this-dir files a basename entry, and aggregates
/// deep files onto their top-level parent dir (untracked-only subtree →
/// untracked dir; any tracked change → unstaged-Modified dir; tracked
/// outranks untracked and never downgrades).
///
/// The parity tests' porcelain decoder maps through it too, so the path-mapping
/// rules live in exactly one place.
#[must_use]
pub fn map_to_listing(entries: &[StatusEntry], prefix: &str) -> HashMap<String, GitFileStatus> {
    let mut map: HashMap<String, GitFileStatus> = HashMap::new();
    // Loop-invariant: the trailing-slash-normalized prefix only depends on
    // `prefix`, so build it once instead of per entry.
    let pfx = if prefix.is_empty() || prefix.ends_with('/') {
        prefix.to_string()
    } else {
        format!("{prefix}/")
    };
    for entry in entries {
        let raw_path = entry.rela_path.as_str();
        // Strip the directory prefix to get a path relative to the current
        // listing dir (entries carry repo-relative paths).
        let filename = if prefix.is_empty() {
            raw_path
        } else {
            match raw_path.strip_prefix(&pfx) {
                Some(rest) => rest,
                None => continue, // not under this directory
            }
        };
        let name = Path::new(filename)
            .file_name()
            .map_or_default(|n| n.to_string_lossy().into_owned());
        // Top component relative to THIS directory.
        let top_component = filename.split('/').next().unwrap_or(filename).to_string();
        let in_this_dir = top_component == filename;
        let status = GitFileStatus {
            staged: entry.staged,
            unstaged: entry.unstaged,
            untracked: entry.untracked,
        };
        // Only file rows in THIS directory get a basename entry. Otherwise a
        // deep entry like `services/AGENTS.md` would write
        // `AGENTS.md → Modified` and dirty the unrelated root-level
        // `AGENTS.md` row.
        if in_this_dir && !name.is_empty() {
            map.entry(name).or_insert(status);
        }
        // Mark the parent directory as dirty for entries in subtrees.
        // Directories don't have a meaningful per-half staging concept, so we
        // collapse to one of two shapes:
        //   - untracked (`?`) when the subtree's changes are *only* untracked
        //     content, and
        //   - unstaged-Modified (`~`) for any tracked change.
        // Tracked outranks untracked: a dir with both a modified file and a new
        // file reads as changed (`~`), not untracked. Because siblings arrive
        // in arbitrary order, an untracked flag set by an earlier sibling is
        // upgraded to `~` when a tracked sibling shows up; the reverse never
        // downgrades.
        if !in_this_dir && !top_component.is_empty() {
            let dir = map
                .entry(format!("{top_component}/"))
                .or_insert_with(GitFileStatus::clean);
            if status.untracked {
                if dir.is_clean() {
                    dir.untracked = true;
                }
            } else {
                // Overwrite wholesale: a tracked change supersedes any
                // untracked flag a prior sibling set, and dirs carry no
                // per-half staging detail.
                *dir = GitFileStatus::unstaged(GitChange::Modified);
            }
        }
    }
    map
}

/// Build the gix status [`Platform`] with the parity-sensitive options shared
/// between [`repo_status`] and
/// [`crate::git::diff_model::build::collect_worktree_plan`]: staged-rename
/// detection at git's default (-M50%), no index↔worktree rewrite detection
/// (see `case08b_unstaged_rename` for why that must stay off). The `untracked`
/// mode differs between callers — `Collapsed` for porcelain parity, `Files`
/// for the working-tree diff plan. Keeping this config in one place ensures
/// the two callers can't drift on parity-sensitive options.
pub fn make_status_platform(
    repo: &Opened,
    untracked: gix::status::UntrackedFiles,
) -> anyhow::Result<gix::status::Platform<'_, gix::progress::Discard>> {
    use gix::status::tree_index::TrackRenames;
    let platform = repo
        .status(gix::progress::Discard)
        .context("setting up the walk of the working tree")?
        .untracked_files(untracked)
        .tree_index_track_renames(TrackRenames::Given(gix::diff::Rewrites::default()));
    Ok(if repo.looks_into_submodules() {
        platform
    } else {
        platform.index_worktree_submodules(None::<gix::status::Submodule>)
    })
}

/// The live status backend (run by the background git worker, bootstrap.rs):
/// produce the same `Vec<StatusEntry>` as [`decode_porcelain`] does for
/// `git status --porcelain -unormal`, but without shelling out — walking the
/// index/worktree/tree diffs via gix directly.
///
/// Returns `None` if `repo_root` can't be opened as a repository or the status
/// walk can't start. One that stops on its way gives what it found, as some
/// markers beat none; [`repo_status_result`] is for whoever acts on the
/// answer. The `#[cfg(test)]` parity tests below cross-check it against
/// `git status --porcelain -unormal`.
///
/// ## Platform config (matching `git status --porcelain -unormal`)
///
/// * `untracked_files(Collapsed)` — gix's `CollapseDirectory`, matching
///   `-unormal`: a fully-untracked dir collapses to one `dir/` entry, while
///   untracked files under a tracked dir list individually. `Files` mode lists
///   every file separately, diverging from git.
/// * `tree_index_track_renames(Given(default))` and
///   `index_worktree_rewrites(default)` — enable rename detection at 50%
///   similarity (`gix_diff::Rewrites::default().percentage == 0.5`), matching
///   git's `status` default of `-M50%`. Without this, a staged rename shows as
///   a delete + add pair instead of a single `R`.
/// * default `head_tree` (HEAD) — compared against the index for the staged
///   column.
#[must_use]
pub fn repo_status(repo_root: &Path) -> Option<Vec<StatusEntry>> {
    let repo = Opened::own(repo_root).ok()?;
    marked(&repo, None)
}

/// What [`repo_status`] is of, going by `index` rather than `repo`'s own.
pub(super) fn marked(repo: &Opened, index: Option<gix::index::File>) -> Option<Vec<StatusEntry>> {
    let mut platform = platform_by(repo, None).ok()?;
    if let Some(index) = index {
        platform = platform.index(index.into());
    }
    Some(walk(repo, platform).ok()?.entries)
}

/// [`repo_status`], whole or with the cause of the failure.
///
/// The `Option` above is right for the marker hot path — a failed tick just
/// paints nothing and the next poll retries. It is wrong for a caller that
/// REFUSES work on failure: `safe_remove_worktree` used to collapse every cause
/// into "not a git worktree, or its status can't be read", which names the
/// target path as the suspect no matter what actually went wrong. A transient
/// failure then reads as a structural one, and the operator has nothing to go
/// on. (That is not hypothetical — it sent one investigation down a wrong path
/// entirely.) A folder that can't be listed is left out, as git leaves it out
/// with a warning; [`super::removal_look`] is for whoever deletes the tree.
pub fn repo_status_result(repo_root: &Path) -> anyhow::Result<Vec<StatusEntry>> {
    status_of(&Opened::own(repo_root)?)
}

/// [`repo_status_result`] of a repository already open, less what its reader
/// isn't shown.
pub fn status_of(repo: &Opened) -> anyhow::Result<Vec<StatusEntry>> {
    status_and_unlisted(repo, None).map(|(entries, _)| entries)
}

/// [`status_of`], and whether a folder it would look in couldn't be listed.
/// Whoever deletes the tree gives the `index` to go by: untracked files are then
/// listed even where the repository is set not to show them.
pub fn status_and_unlisted(
    repo: &Opened,
    index: Option<&gix::index::File>,
) -> anyhow::Result<(Vec<StatusEntry>, bool)> {
    // The walk doesn't name what of `HEAD` it can't read.
    super::discovery::head_tree(repo)?;
    super::walk::whole(repo, || {
        let walked = walk(repo, platform_by(repo, index)?)?;
        match walked.cut_short {
            None => Ok((walked.entries, walked.unlisted)),
            Some(cut_short) => Err(cut_short).context(WALKING),
        }
    })
}

/// What failed when a walk did.
pub const WALKING: &str = "walking the working tree";

/// Fetch-or-create the entry for `path`.
fn entry(by_path: &mut HashMap<String, StatusEntry>, path: String) -> &mut StatusEntry {
    by_path.entry(path.clone()).or_insert(StatusEntry {
        rela_path: path,
        staged: None,
        unstaged: None,
        untracked: false,
    })
}

/// What a walk found.
struct Walked {
    entries: Vec<StatusEntry>,
    /// What stopped it before its end.
    cut_short: Option<gix::Error>,
    /// Whether it passed over a folder that can't be listed. gix gives no error
    /// for one.
    unlisted: bool,
}

/// The platform of [`walk`]. With an `index` it has the walk that finds
/// untracked files, which gix leaves out where `repo` is set to show none.
fn platform_by<'repo>(
    repo: &'repo Opened,
    index: Option<&gix::index::File>,
) -> anyhow::Result<gix::status::Platform<'repo, gix::progress::Discard>> {
    // `-unormal`: collapse a fully-untracked dir to one `dir/` entry, but list
    // an untracked file inside a tracked dir individually. See the doc comment
    // of `repo_status` for why this is `Collapsed`, not `Files`. Rename-detection
    // config is shared with `collect_worktree_plan` via `make_status_platform`.
    let platform = make_status_platform(repo, gix::status::UntrackedFiles::Collapsed)?;
    let Some(index) = index else {
        return Ok(platform);
    };
    let collapsed = gix::dir::walk::EmissionMode::CollapseDirectory;
    let all = repo.dirwalk_options()?.emit_untracked(collapsed);
    Ok((platform.index(index.clone().into()))
        .index_worktree_options_mut(|options| options.dirwalk_options = Some(all)))
}

/// The walk of [`status_of`], by `platform`.
fn walk(
    repo: &Opened,
    platform: gix::status::Platform<'_, gix::progress::Discard>,
) -> anyhow::Result<Walked> {
    use gix::bstr::ByteSlice;
    use gix::diff::index::ChangeRef;
    use gix::status::Item;
    use gix::status::index_worktree::Item as IwItem;
    use gix::status::plumbing::index_as_worktree::{Change, EntryStatus};

    // Accumulate per repo-relative path: the staged column (TreeIndex) and the
    // unstaged/untracked column (IndexWorktree) for the same path merge into
    // one StatusEntry, mirroring how porcelain packs both into one `XY` line.
    let mut by_path: HashMap<String, StatusEntry> = HashMap::new();
    let mut cut_short = None;

    let mut items = platform.into_iter(None).context(WALKING)?;
    for item in items.by_ref() {
        // gix gives an error once, last: the entries before it stand.
        let item = match item {
            Ok(item) => item,
            Err(e) => {
                cut_short = Some(e);
                break;
            }
        };
        match item {
            // STAGED column: HEAD-tree vs index.
            Item::TreeIndex(change) => match change {
                ChangeRef::Addition { location, .. } => {
                    entry(&mut by_path, location.to_str_lossy().into_owned()).staged =
                        Some(GitChange::Added);
                }
                ChangeRef::Deletion { location, .. } => {
                    entry(&mut by_path, location.to_str_lossy().into_owned()).staged =
                        Some(GitChange::Deleted);
                }
                ChangeRef::Modification { location, .. } => {
                    entry(&mut by_path, location.to_str_lossy().into_owned()).staged =
                        Some(GitChange::Modified);
                }
                ChangeRef::Rewrite { location, .. } => {
                    // `location` is the destination (new) path; porcelain keys
                    // a rename on its new name. Emit nothing for source.
                    entry(&mut by_path, location.to_str_lossy().into_owned()).staged =
                        Some(GitChange::Renamed);
                }
            },
            // UNSTAGED + UNTRACKED column: index vs worktree.
            Item::IndexWorktree(iw) => match iw {
                IwItem::Modification {
                    rela_path, status, ..
                } => {
                    let path = rela_path.to_str_lossy().into_owned();
                    match status {
                        EntryStatus::Conflict { .. } => {
                            let e = entry(&mut by_path, path);
                            e.staged = Some(GitChange::Conflicted);
                            e.unstaged = Some(GitChange::Conflicted);
                        }
                        EntryStatus::Change(c) => match c {
                            Change::Removed => {
                                entry(&mut by_path, path).unstaged = Some(GitChange::Deleted);
                            }
                            Change::Type { .. }
                            | Change::Modification { .. }
                            | Change::SubmoduleModification(_) => {
                                entry(&mut by_path, path).unstaged = Some(GitChange::Modified);
                            }
                        },
                        // No observable change (`NeedsUpdate` is a stat-refresh
                        // hint), or an intent-to-add placeholder we don't model.
                        EntryStatus::NeedsUpdate(_) | EntryStatus::IntentToAdd => {}
                    }
                }
                IwItem::DirectoryContents {
                    entry: dir_entry, ..
                } => {
                    if dir_entry.status == gix::dir::entry::Status::Untracked {
                        // git porcelain reports a *collapsed* fully-untracked
                        // directory with a trailing slash (`?? sub/`). gix's
                        // `rela_path` carries no slash, so re-add it for a
                        // directory entry to match porcelain byte-for-byte (and
                        // so `map_to_listing` routes it through the parent-dir
                        // aggregation, not as an in-dir basename).
                        let mut path = dir_entry.rela_path.to_str_lossy().into_owned();
                        if dir_entry.disk_kind == Some(gix::dir::entry::Kind::Directory) {
                            path.push('/');
                        }
                        entry(&mut by_path, path).untracked = true;
                    }
                    // Ignored / Pruned / Tracked → skip.
                }
                IwItem::Rewrite {
                    source,
                    dirwalk_entry,
                    ..
                } => {
                    // With `index_worktree_rewrites` left disabled (see the
                    // platform setup above) gix doesn't emit this for the
                    // index↔worktree half, matching git porcelain: a
                    // worktree-only `mv` (no `git add`) shows as a deletion of
                    // the source plus an *untracked* destination — git won't
                    // pair them into one `R`, because the destination isn't
                    // tracked. Decode it that way so the porcelain parity
                    // contract holds even if rewrite detection is ever
                    // re-enabled here.
                    entry(&mut by_path, source.rela_path().to_str_lossy().into_owned()).unstaged =
                        Some(GitChange::Deleted);
                    entry(
                        &mut by_path,
                        dirwalk_entry.rela_path.to_str_lossy().into_owned(),
                    )
                    .untracked = true;
                }
            },
        }
    }

    for path in repo.moved_submodules() {
        entry(&mut by_path, path).unstaged = Some(GitChange::Modified);
    }
    by_path.retain(|path, _| !repo.keeps_back(path));
    let unlisted = (items.into_outcome())
        .and_then(|outcome| outcome.index_worktree.dirwalk)
        .is_some_and(|dirwalk| dirwalk.read_dir_errors > 0);
    Ok(Walked {
        entries: by_path.into_values().collect(),
        cut_short,
        unlisted,
    })
}

/// [`repo_status`] for the markers of a list, which has the names of the disk: where that
/// takes `Notes` and `notes` for one, git goes on by the name its index has. What git
/// itself is asked or told goes by [`repo_status`]. A tracked file that isn't on this Mac
/// has no marker, rather than be downloaded for one ([`super::away`]).
///
/// One look at the disk for each changed file, on such a disk only.
#[must_use]
pub fn repo_status_as_listed(repo_root: &Path) -> Option<Vec<StatusEntry>> {
    let repo = Opened::own(repo_root).ok()?;
    let mut entries = marked(&repo, super::away::index_without_them(&repo))?;
    let gone = Some(GitChange::Deleted);
    let may_differ =
        |entry: &StatusEntry| !entry.untracked && entry.staged != gone && entry.unstaged != gone;
    let ignores_case = || gix::open(repo_root).is_ok_and(|repo| super::names::ignores_case(&repo));
    if !entries.iter().any(may_differ) || !ignores_case() {
        return Some(entries);
    }
    let Ok(root) = std::fs::canonicalize(repo_root) else {
        return Some(entries);
    };
    for entry in entries.iter_mut().filter(|entry| may_differ(entry)) {
        if let Some(name) = name_on_disk(&root, &entry.rela_path) {
            entry.rela_path = name;
        }
    }
    Some(entries)
}

/// The name that `rela_path` has on disk, if that is another form of it. One that a link
/// on the way leads elsewhere from is no form of it.
fn name_on_disk(root: &Path, rela_path: &str) -> Option<String> {
    use crate::archive::given::fold;
    let at = std::fs::canonicalize(root.join(rela_path)).ok()?;
    let at = at.strip_prefix(root).ok()?.to_str()?;
    (at != rela_path && fold(at) == fold(rela_path)).then(|| at.to_owned())
}

/// [`repo_status_as_listed`] guarded against the racy-snapshot pitfall, returning the
/// entries alongside the `.git/index` + resolved-HEAD-ref mtimes (see
/// [`head_ref_mtime`]) they're consistent with (the `GitWorkerResult` shape the
/// off-thread git worker sends).
///
/// The status walk takes hundreds of ms on a large tree. If `.git/index` or
/// `HEAD` is rewritten *during* it (a `commit` / `checkout` / `git add` landing
/// concurrently — e.g. a rapid `git add … && git commit …`), the entries can be
/// paired with a mtime that coincides with the now-current index. That single
/// combination — stale entries stamped with the current mtime — is the one the
/// mtime-keyed status caches (`AppState::refresh_git_state`'s short-circuit and
/// `git_file_statuses_cached`'s reuse check) can never recover from: they treat
/// it as fresh forever and never re-walk, so committed files keep showing as
/// modified until an unrelated write moves the mtime.
///
/// Guard it: stat the mtimes before AND after the walk, and only trust the
/// result when they're unchanged across it — then the entries provably belong
/// to the stamped mtime. If they moved, the walk raced a write; retry for a
/// stable window. On persistent churn fall back to the last walk stamped with
/// its *before* mtimes: `before` is older than the now-moved on-disk mtime, so
/// the 1 Hz poll still diffs and re-walks (the safe "older key, newer status"
/// direction). We never stamp a stale snapshot as current.
pub fn repo_status_stable(
    repo_root: &Path,
) -> (
    Option<Vec<StatusEntry>>,
    Option<SystemTime>,
    Option<SystemTime>,
) {
    let gitdir = crate::git::discovery::gitdir(repo_root);
    let config = gitdir
        .as_deref()
        .and_then(crate::git::discovery::shared_config_path);
    // SPYC-TRAP(git-poll-key-single-source): stamp the walk with `poll_key`, the
    // same fn the poll compares against — never a hand-rolled subset of it.
    let stat = || {
        gitdir
            .as_deref()
            .and_then(|gd| poll_key(gd, config.as_deref()))
    };
    let (entries, key) = stable_walk(stat, || repo_status_as_listed(repo_root), 3);
    (entries, key.map(|(i, _)| i), key.map(|(_, h)| h))
}

/// The marker poll's freshness key for `gitdir`: `index`'s mtime paired with the
/// latest of [`head_ref_mtime`] and the repo's shared `config` (`None` when
/// either file can't be stat'd).
///
/// Config is folded in because it decides what `status` even reports — a repo
/// flipped to `core.bare` reports clean with no worktree — while moving neither
/// `index` nor `HEAD`. Observed: a stray `core.bare = true` blanked every marker
/// until the user chdir'd, because nothing else could invalidate the key. An
/// absent or unreadable config contributes nothing rather than failing the key.
///
/// SPYC-TRAP(git-poll-key-single-source): every producer and consumer of
/// `git_poll_cache` computes the key HERE. Two subtly different key functions
/// never compare equal, and the 1 Hz poll then re-walks the whole repo forever.
pub fn poll_key(gitdir: &Path, config: Option<&Path>) -> Option<(SystemTime, SystemTime)> {
    let index = std::fs::metadata(gitdir.join("index"))
        .and_then(|m| m.modified())
        .ok()?;
    let head = head_ref_mtime(gitdir)?;
    let head = config
        .and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .map_or(head, |cfg| head.max(cfg));
    Some((index, head))
}

/// The mtime that moves when the checked-out branch advances (a **commit**) or
/// changes (a **checkout**) — the marker poll's HEAD-side freshness key.
///
/// `<gitdir>/HEAD` alone is insufficient: for an attached HEAD it's the symbolic
/// `ref: refs/heads/<branch>` pointer, which git rewrites only on checkout —
/// **never on commit**. A commit moves the resolved ref instead
/// (`<common>/refs/heads/<branch>`, or `<common>/packed-refs` when the ref is
/// packed). Watching only the pointer means an external commit (another shell,
/// an agent) leaves this key unchanged, the poll short-circuits, and committed
/// files keep showing as modified. We return the latest of the HEAD-file and
/// resolved-ref mtimes so both a commit *and* a checkout refresh the poll. A
/// detached HEAD stores the commit id in the HEAD file itself, so its own mtime
/// already tracks commits — the `None` ref branch falls back to it.
pub fn head_ref_mtime(gitdir: &Path) -> Option<SystemTime> {
    let head_file = gitdir.join("HEAD");
    let head_mtime = std::fs::metadata(&head_file)
        .and_then(|m| m.modified())
        .ok();
    let ref_mtime = std::fs::read_to_string(&head_file)
        .ok()
        .and_then(|contents| {
            let refname = contents.strip_prefix("ref: ")?.trim().to_string();
            // Worktree branch refs live in the *common* gitdir, not the per-worktree one.
            let common = common_gitdir(gitdir);
            std::fs::metadata(common.join(&refname))
                .and_then(|m| m.modified())
                .ok()
                // Ref packed away → no loose file; the packed-refs mtime is the signal.
                .or_else(|| {
                    std::fs::metadata(common.join("packed-refs"))
                        .and_then(|m| m.modified())
                        .ok()
                })
        });
    match (head_mtime, ref_mtime) {
        (Some(h), Some(r)) => Some(h.max(r)),
        (h, r) => h.or(r),
    }
}

/// The common gitdir shared across linked worktrees. A linked worktree's gitdir
/// (`.git/worktrees/<name>`) records the shared dir in a `commondir` file
/// (typically `../..`); a normal `.git` has none and is its own common dir. The
/// returned path may keep unresolved `..` components — the OS resolves them on
/// `stat`, so we skip a hot-path `canonicalize`.
fn common_gitdir(gitdir: &Path) -> PathBuf {
    std::fs::read_to_string(gitdir.join("commondir"))
        .map_or_else(|_| gitdir.to_path_buf(), |rel| gitdir.join(rel.trim()))
}

/// Generic stat-walk-stat consistency guard (see [`repo_status_stable`]).
/// Extracted from the IO so the race handling is unit-testable with injected
/// `stat`/`walk` closures. Returns the walk result paired with the `stat` key
/// it is consistent with: the `before` key of a walk the key didn't move
/// across, or — on persistent churn after `max_tries` — the last walk stamped
/// with its (older) `before` key, which still forces a re-walk on the next poll.
fn stable_walk<K, E>(
    mut stat: impl FnMut() -> K,
    mut walk: impl FnMut() -> E,
    max_tries: u32,
) -> (E, K)
where
    K: PartialEq,
{
    let mut fallback: Option<(E, K)> = None;
    for _ in 0..max_tries.max(1) {
        let before = stat();
        let result = walk();
        let after = stat();
        if before == after {
            // Key stable across the walk → `result` corresponds to it.
            return (result, before);
        }
        // A write raced the walk; the pair may be inconsistent. Keep it stamped
        // with the older `before` key as a fallback (the on-disk key has since
        // moved, so a re-walk is still forced) and retry for a stable window.
        fallback = Some((result, before));
    }
    fallback.expect("loop runs at least once and sets fallback whenever it doesn't return early")
}

#[cfg(test)]
mod tests;
