//! Per-change `FileDiff` builders + the status-walk reduction.
//!
//! The scope entry points in [`super`] decide *what* to compare; this module
//! turns each individual change (a status item, a `tree_index` change, or a
//! `diff_tree_to_tree` change) into one [`FileDiff`], delegating the blob line
//! diff to [`super::blob`]. It also reduces the working-tree status walk into a
//! per-path plan ([`collect_worktree_plan`]) with rename detection.

use super::blob::{
    beyond_a_link, blob_similarity, diff_kind_from_cache, path_selected, set_blob, tree_blob_at,
    worktree_kind, worktree_similarity,
};
use crate::git::model::{DiffKind, FileDiff, FileStatus, lang_hint_for};
use crate::git::reach::Opened;
use std::collections::BTreeSet;

/// One unit of work for the working-tree (`gd`) diff: either a detected
/// rename/copy pair, or a single path whose HEAD blob is diffed against its
/// worktree file (covering modifications, additions, deletions, and untracked
/// files).
pub enum WorkItem {
    Rename {
        source: String,
        dest: String,
        copy: bool,
    },
    Path {
        path: String,
    },
}

impl WorkItem {
    /// Whether any path of it is kept back from the reader of `repo`.
    pub fn kept_back(&self, repo: &Opened) -> bool {
        let source = match self {
            Self::Rename { source, .. } => Some(source),
            Self::Path { .. } => None,
        };
        repo.keeps_back(self.key()) || source.is_some_and(|source| repo.keeps_back(source))
    }

    /// The destination/own path used to sort and path-filter the plan.
    pub fn key(&self) -> &str {
        match self {
            Self::Rename { dest, .. } | Self::Path { path: dest } => dest,
        }
    }
}

/// Walk the repo status once and reduce it to the per-path plan the
/// working-tree diff needs: rename/copy pairs (from the staged `tree_index`
/// and unstaged `index_worktree` rewrite arms) and otherwise one
/// `WorkItem::Path` per changed/untracked path. Untracked files are requested
/// individually (`UntrackedFiles::Files`) so each becomes its own addition,
/// not a collapsed `dir/` entry. `None` if the status walk can't run.
pub fn collect_worktree_plan(repo: &Opened) -> Option<Vec<WorkItem>> {
    use gix::bstr::ByteSlice;
    use gix::diff::index::ChangeRef;
    use gix::status::index_worktree::Item as IwItem;
    use gix::status::{Item, UntrackedFiles};

    // `UntrackedFiles::Files`: each untracked file becomes its own WorkItem
    // so the diff plan sees individual additions. Staged-rename detection and
    // the deliberate omission of index↔worktree rewrite detection are shared
    // with `repo_status` via `crate::git::status::make_status_platform`.
    let platform = crate::git::status::make_status_platform(repo, UntrackedFiles::Files)?;

    // Rename pairs override the per-path treatment of their endpoints, so we
    // remember which paths are consumed by a rename and skip emitting a plain
    // Path item for them.
    let mut renames: Vec<WorkItem> = Vec::new();
    let mut consumed: BTreeSet<String> = BTreeSet::new();
    let mut plain: BTreeSet<String> = BTreeSet::new();

    for item in platform.into_iter(None).ok()? {
        let item = item.ok()?;
        match item {
            Item::TreeIndex(change) => match change {
                ChangeRef::Rewrite {
                    source_location,
                    location,
                    copy,
                    ..
                } => {
                    let source = source_location.to_str_lossy().into_owned();
                    let dest = location.to_str_lossy().into_owned();
                    consumed.insert(source.clone());
                    consumed.insert(dest.clone());
                    renames.push(WorkItem::Rename { source, dest, copy });
                }
                ChangeRef::Addition { location, .. }
                | ChangeRef::Deletion { location, .. }
                | ChangeRef::Modification { location, .. } => {
                    plain.insert(location.to_str_lossy().into_owned());
                }
            },
            Item::IndexWorktree(iw) => match iw {
                IwItem::Rewrite {
                    source,
                    dirwalk_entry,
                    ..
                } => {
                    // With `index_worktree_rewrites` left disabled (above) gix
                    // doesn't emit this for the unstaged half — the rename
                    // decomposes into a Modification{Removed} (source) plus a
                    // DirectoryContents{Untracked} (dest), which the arms below
                    // turn into a deletion + an addition. Decode it the same way
                    // defensively (BOTH sides, not just the dest) so the deletion
                    // half survives even if rewrite detection is ever re-enabled.
                    plain.insert(source.rela_path().to_str_lossy().into_owned());
                    plain.insert(dirwalk_entry.rela_path.to_str_lossy().into_owned());
                }
                IwItem::Modification { rela_path, .. } => {
                    plain.insert(rela_path.to_str_lossy().into_owned());
                }
                IwItem::DirectoryContents {
                    entry: dir_entry, ..
                } => {
                    if dir_entry.status == gix::dir::entry::Status::Untracked
                        && dir_entry.disk_kind != Some(gix::dir::entry::Kind::Directory)
                    {
                        plain.insert(dir_entry.rela_path.to_str_lossy().into_owned());
                    }
                }
            },
        }
    }

    plain.extend(repo.moved_submodules());
    let mut out = renames;
    for p in plain {
        if !consumed.contains(&p) {
            out.push(WorkItem::Path { path: p });
        }
    }
    Some(out)
}

/// Walk the repo status and reduce its *unstaged* half (index↔worktree) to the
/// per-path plan plain-`git diff` ([`super::diff_index_to_worktree`]) needs: a
/// repo-relative path per modified / deleted tracked file and per untracked
/// file. The staged (`tree_index`) half is intentionally **ignored** — `git
/// diff` compares the index to the worktree, so a path whose worktree already
/// matches its staged content has nothing to show. Rename detection stays off
/// (shared with [`collect_worktree_plan`] via `make_status_platform`), so an
/// unstaged rename decomposes into a deletion + an addition, matching git's
/// rename-detection-off default for the working-tree diff. `None` if the walk
/// can't run.
pub fn collect_index_worktree_plan(repo: &Opened) -> Option<Vec<String>> {
    use gix::bstr::ByteSlice;
    use gix::status::index_worktree::Item as IwItem;
    use gix::status::plumbing::index_as_worktree::{Change, EntryStatus};
    use gix::status::{Item, UntrackedFiles};

    // `UntrackedFiles::Files` so each untracked file is its own addition (not a
    // collapsed `dir/` entry) — same choice as `collect_worktree_plan`.
    let platform = crate::git::status::make_status_platform(repo, UntrackedFiles::Files)?;
    let mut plain: BTreeSet<String> = BTreeSet::new();

    for item in platform.into_iter(None).ok()? {
        let item = item.ok()?;
        // Only the unstaged (index↔worktree) half is relevant for `git diff`.
        let Item::IndexWorktree(iw) = item else {
            continue;
        };
        match iw {
            IwItem::Modification {
                rela_path, status, ..
            } => {
                // Emit only real content changes; a conflict (no clean two-way
                // diff), a stat-refresh hint, or an intent-to-add placeholder
                // has nothing to render here.
                if let EntryStatus::Change(
                    Change::Removed
                    | Change::Type { .. }
                    | Change::Modification { .. }
                    | Change::SubmoduleModification(_),
                ) = status
                {
                    plain.insert(rela_path.to_str_lossy().into_owned());
                }
            }
            IwItem::DirectoryContents {
                entry: dir_entry, ..
            } => {
                if dir_entry.status == gix::dir::entry::Status::Untracked
                    && dir_entry.disk_kind != Some(gix::dir::entry::Kind::Directory)
                {
                    plain.insert(dir_entry.rela_path.to_str_lossy().into_owned());
                }
            }
            IwItem::Rewrite {
                source,
                dirwalk_entry,
                ..
            } => {
                // Rewrite detection is disabled (see `make_status_platform`), so
                // this normally doesn't fire; decode BOTH sides defensively so a
                // rename's deletion half survives if it's ever re-enabled.
                plain.insert(source.rela_path().to_str_lossy().into_owned());
                plain.insert(dirwalk_entry.rela_path.to_str_lossy().into_owned());
            }
        }
    }

    plain.extend(repo.moved_submodules());
    Some(plain.into_iter().collect())
}

/// Fold `committed`, the paths a branch's commits changed since `old_tree`,
/// into the working-tree plan as plain paths, but for those a staged rename
/// pairs. A staged rename whose source `old_tree` lacks (a file the branch
/// added, then moved) has no old side to pair, so its destination is a plain
/// path too: an addition.
pub fn fold_committed(
    plan: Vec<WorkItem>,
    mut committed: BTreeSet<String>,
    old_tree: Option<&gix::Tree<'_>>,
) -> Vec<WorkItem> {
    let in_old = |path: &str| old_tree.and_then(|t| tree_blob_at(t, path)).is_some();
    let (renames, plain): (Vec<WorkItem>, Vec<WorkItem>) = plan
        .into_iter()
        .partition(|item| matches!(item, WorkItem::Rename { source, .. } if in_old(source)));
    committed.extend(plain.iter().map(|item| item.key().to_string()));
    for item in &renames {
        if let WorkItem::Rename { source, dest, .. } = item {
            committed.remove(source);
            committed.remove(dest);
        }
    }
    let mut out = renames;
    out.extend(committed.into_iter().map(|path| WorkItem::Path { path }));
    out
}

/// The paths whose entries differ between the trees `old` and `new`: what the
/// commits between them changed, a committed rename as its two paths.
/// Directories are walked into, never listed themselves.
pub fn committed_paths(
    repo: &gix::Repository,
    old: &gix::Tree<'_>,
    new: &gix::Tree<'_>,
) -> anyhow::Result<BTreeSet<String>> {
    use gix::bstr::ByteSlice;
    let opts = gix::diff::Options::default().with_rewrites(None);
    let changes = repo.diff_tree_to_tree(Some(old), Some(new), opts)?;
    Ok(changes
        .iter()
        .filter(|c| !(c.entry_mode().is_tree() && c.source_entry_mode_and_id().0.is_tree()))
        .flat_map(|c| [c.source_location(), c.location()])
        .map(|path| path.to_str_lossy().into_owned())
        .collect())
}

/// Build a `FileDiff` for a detected working-tree rename/copy: old side is
/// `old_tree`'s blob at `source`, new side is the worktree file at `dest`.
pub fn build_worktree_rename(
    rc: &mut gix::diff::blob::Platform,
    repo: &Opened,
    old_tree: &gix::Tree<'_>,
    source: &str,
    dest: &str,
    copy: bool,
) -> Option<FileDiff> {
    use gix::bstr::BStr;
    use gix::object::tree::EntryKind;

    let old = tree_blob_at(old_tree, source);
    if beyond_a_link(repo.workdir()?, dest) {
        return deleted_file(repo, source, old?);
    }
    if let Some(commit) = commit_of(old) {
        return match submodule_in_worktree(repo, dest, commit) {
            Some(new) => Some(moved_submodule((source, commit), (dest, new), copy)),
            None => submodule_file(source, old, None),
        };
    }
    let (old_id, _kind) = old?;
    let null = gix::ObjectId::null(repo.object_hash());

    // Similarity is computed against the actual worktree content of `dest`.
    let here = repo.workdir()?.join(dest);
    let similarity = worktree_similarity(repo, old_id, &here);
    let status = if copy {
        FileStatus::Copied { similarity }
    } else {
        FileStatus::Renamed { similarity }
    };

    set_blob(
        rc,
        repo,
        old_id,
        EntryKind::Blob,
        BStr::new(source.as_bytes()),
        false,
    );
    set_blob(
        rc,
        repo,
        null,
        worktree_kind(&here).unwrap_or(EntryKind::Blob),
        BStr::new(dest.as_bytes()),
        true,
    );

    Some(FileDiff {
        old_path: Some(source.to_string()),
        new_path: Some(dest.to_string()),
        status,
        kind: diff_kind_from_cache(rc),
        lang_hint: lang_hint_for(dest),
    })
}

/// Build a `FileDiff` for a working-tree (`gd`, `gm`) path: old side is the
/// old tree's blob (if any), new side is the worktree file (read via the
/// worktree root in `rc`), of the kind `here`, `None` for none. `None` if there's nothing to
/// diff. The status is `Added` (no old blob), `Deleted` (no worktree file), or `Modified`.
pub fn build_worktree_file(
    rc: &mut gix::diff::blob::Platform,
    repo: &gix::Repository,
    path: &str,
    old_blob: Option<gix::ObjectId>,
    here: Option<gix::object::tree::EntryKind>,
) -> Option<FileDiff> {
    use gix::bstr::BStr;
    use gix::object::tree::EntryKind;

    let rela = BStr::new(path.as_bytes());
    let null = gix::ObjectId::null(repo.object_hash());

    let (status, old_path, new_path) = match (&old_blob, here.is_some()) {
        (None, true) => (FileStatus::Added, None, Some(path.to_string())),
        (Some(_), false) => (FileStatus::Deleted, Some(path.to_string()), None),
        (Some(_), true) => (
            FileStatus::Modified,
            Some(path.to_string()),
            Some(path.to_string()),
        ),
        // Neither present (e.g. a path that vanished between status + diff):
        // nothing to show.
        (None, false) => return None,
    };

    // Old side: the HEAD blob (object id, no worktree root) or a null id for an
    // addition. New side: a null id with the worktree root set, so the cache
    // reads the live file by `rela_path` (a missing file is treated as a
    // deletion by the pipeline, which is what we want).
    let old_id = old_blob.unwrap_or(null);
    set_blob(rc, repo, old_id, EntryKind::Blob, rela, false);
    // SPYC-TRAP(worktree-diff-follows-no-link): as a link it is read as its
    // target's name; as a blob, the file it leads to would be, wherever that is.
    set_blob(rc, repo, null, here.unwrap_or(EntryKind::Blob), rela, true);

    Some(FileDiff {
        old_path,
        new_path,
        status,
        kind: diff_kind_from_cache(rc),
        lang_hint: lang_hint_for(path),
    })
}

/// The `FileDiff` of `path`, `old` in its old tree and gone from the working
/// tree, which isn't looked at.
fn deleted_file(
    repo: &gix::Repository,
    path: &str,
    (id, kind): (gix::ObjectId, gix::object::tree::EntryKind),
) -> Option<FileDiff> {
    use gix::diff::blob::pipeline::{Mode, WorktreeRoots};
    let path = path.to_string();
    let gone = OwnedIndexChange::Deletion { path, id, kind };
    build_index_submodule(&gone).or_else(|| {
        let mut rc = (repo.diff_resource_cache(Mode::ToGit, WorktreeRoots::default())).ok()?;
        Some(build_index_change_file(&mut rc, repo, &gone))
    })
}

/// One side of a change: its object and what kind of entry it is, `None` where
/// the path isn't there.
type Side = Option<(gix::ObjectId, gix::object::tree::EntryKind)>;

/// What the index has at `path`.
pub fn staged_at(index: &gix::index::State, path: &str) -> Side {
    let entry = index.entry_by_path(gix::bstr::BStr::new(path.as_bytes()))?;
    Some((entry.id, entry.mode.to_tree_entry_mode()?.kind()))
}

/// The commit of a side that is a submodule (a gitlink).
fn commit_of(side: Side) -> Option<gix::ObjectId> {
    use gix::object::tree::EntryKind;
    side.and_then(|(id, kind)| (kind == EntryKind::Commit).then_some(id))
}

/// The submodules a merge left in conflict among `paths` (every one, when
/// empty). The index has no one commit for such a path, only each side's, so
/// no comparison of two sides lists it: each scope shows these as they are.
pub fn submodules_in_conflict(index: &gix::index::State, paths: &[String]) -> Vec<FileDiff> {
    use gix::index::entry::{Mode, Stage};

    let mut sides: std::collections::BTreeMap<String, [String; 2]> =
        std::collections::BTreeMap::new();
    for entry in index.entries().iter().filter(|e| e.mode == Mode::COMMIT) {
        let side = match entry.stage() {
            Stage::Ours => 0,
            Stage::Theirs => 1,
            Stage::Unconflicted | Stage::Base => continue,
        };
        let path = entry.path(index).to_string();
        if path_selected(&path, paths) {
            sides.entry(path).or_default()[side] = entry.id.to_hex().to_string();
        }
    }
    sides
        .into_iter()
        .map(|(path, [ours, theirs])| FileDiff {
            lang_hint: lang_hint_for(&path),
            old_path: Some(path.clone()),
            new_path: Some(path),
            status: FileStatus::Modified,
            kind: DiffKind::SubmoduleConflict { ours, theirs },
        })
        .collect()
}

/// Whether `path` is one of the submodules in `conflicts`.
pub fn is_in_conflict(conflicts: &[FileDiff], path: &str) -> bool {
    conflicts
        .iter()
        .any(|c| c.new_path.as_deref() == Some(path))
}

/// `files` with the submodules in `conflicts` among them, in path order.
pub fn with_conflicts(mut files: Vec<FileDiff>, conflicts: Vec<FileDiff>) -> Vec<FileDiff> {
    if !conflicts.is_empty() {
        files.extend(conflicts);
        files.sort_by(|a, b| {
            let key = |f: &FileDiff| f.new_path.clone().or_else(|| f.old_path.clone());
            key(a).cmp(&key(b))
        });
    }
    files
}

/// The commit the submodule at `path` in the working tree is at: the one
/// checked out there, or `staged` where none is (it isn't initialized).
/// `None` when its directory is gone.
fn submodule_in_worktree(
    repo: &Opened,
    path: &str,
    staged: gix::ObjectId,
) -> Option<gix::ObjectId> {
    let dir = repo.workdir()?.join(path);
    if !std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir()) {
        return None;
    }
    Some(repo.head_of(&dir).unwrap_or(staged))
}

/// The `FileDiff` of `path` where a side is a submodule: the commits it
/// names. A side that is a file names none. `None` when nothing changed.
fn submodule_file(path: &str, old: Side, new: Side) -> Option<FileDiff> {
    let status = match (old, new) {
        (old, new) if old == new => return None,
        (None, _) => FileStatus::Added,
        (_, None) => FileStatus::Deleted,
        (Some((_, was)), Some((_, is))) if was != is => FileStatus::TypeChange,
        _ => FileStatus::Modified,
    };
    let hex = |side| commit_of(side).map_or_else(String::new, |id| id.to_hex().to_string());
    Some(FileDiff {
        old_path: old.map(|_| path.to_string()),
        new_path: new.map(|_| path.to_string()),
        status,
        kind: DiffKind::Submodule {
            old: hex(old),
            new: hex(new),
        },
        lang_hint: lang_hint_for(path),
    })
}

/// The `FileDiff` of a submodule moved or copied from `source` to `dest`. git
/// pairs one only with a submodule staged at the same commit, so they're alike.
fn moved_submodule(
    (source, old): (&str, gix::ObjectId),
    (dest, new): (&str, gix::ObjectId),
    copy: bool,
) -> FileDiff {
    let similarity = 100;
    FileDiff {
        old_path: Some(source.to_string()),
        new_path: Some(dest.to_string()),
        status: if copy {
            FileStatus::Copied { similarity }
        } else {
            FileStatus::Renamed { similarity }
        },
        kind: DiffKind::Submodule {
            old: old.to_hex().to_string(),
            new: new.to_hex().to_string(),
        },
        lang_hint: lang_hint_for(dest),
    }
}

/// Build the `FileDiff` of `path` between `old` and the working tree, where
/// the index has `staged`. A submodule on either side is compared by its
/// commit; everything else is [`build_worktree_file`]'s.
pub fn build_worktree_path(
    rc: &mut gix::diff::blob::Platform,
    repo: &Opened,
    path: &str,
    old: Side,
    staged: Side,
) -> Option<FileDiff> {
    use gix::object::tree::EntryKind;

    let workdir = repo.workdir()?;
    if beyond_a_link(workdir, path) {
        return deleted_file(repo, path, old?);
    }
    let old_commit = commit_of(old);
    let here = worktree_kind(&workdir.join(path));
    if here.is_some() {
        if old_commit.is_none() {
            return build_worktree_file(rc, repo, path, old.map(|(id, _)| id), here);
        }
        // A file in a submodule's place: its lines are all new, and the
        // submodule's commit is no blob to compare them with.
        let mut file = build_worktree_file(rc, repo, path, None, here)?;
        file.old_path = Some(path.to_string());
        file.status = FileStatus::TypeChange;
        return Some(file);
    }
    let staged = commit_of(staged);
    if old_commit.is_none() && staged.is_none() {
        return build_worktree_file(rc, repo, path, old.map(|(id, _)| id), None);
    }
    let new = staged.and_then(|staged| submodule_in_worktree(repo, path, staged));
    submodule_file(path, old, new.map(|id| (id, EntryKind::Commit)))
}

/// Whether `file`, the diff of the working-tree file at `worktree_path`
/// against `old` (its old tree's blob and kind), shows no change at all: the
/// same kind, and no line changed, or for a binary the same bytes. A change a
/// branch committed and the working tree has put back is such a file, which
/// `git diff` leaves out. A mode-only change differs in kind, so it stays.
pub fn unchanged_from_old(
    repo: &gix::Repository,
    worktree_path: &std::path::Path,
    old: Option<(gix::ObjectId, gix::object::tree::EntryKind)>,
    file: &FileDiff,
) -> bool {
    let Some((old_id, old_kind)) = old else {
        return false;
    };
    if file.status != FileStatus::Modified || worktree_kind(worktree_path) != Some(old_kind) {
        return false;
    }
    match &file.kind {
        DiffKind::Text(hunks) => hunks.is_empty(),
        DiffKind::Binary => {
            std::fs::read(worktree_path).ok().and_then(|bytes| {
                gix::objs::compute_hash(repo.object_hash(), gix::objs::Kind::Blob, &bytes).ok()
            }) == Some(old_id)
        }
        DiffKind::Submodule { .. } | DiffKind::SubmoduleConflict { .. } | DiffKind::Error(_) => {
            false
        }
    }
}

/// An owned copy of one `tree_index` (staged) change, decoupled from the
/// transient `ChangeRef` borrow so the diff resource cache (which also borrows
/// the repo's object store) can be built afterwards.
pub enum OwnedIndexChange {
    Addition {
        path: String,
        id: gix::ObjectId,
        kind: gix::object::tree::EntryKind,
    },
    Deletion {
        path: String,
        id: gix::ObjectId,
        kind: gix::object::tree::EntryKind,
    },
    Modification {
        path: String,
        old_id: gix::ObjectId,
        old_kind: gix::object::tree::EntryKind,
        new_id: gix::ObjectId,
        new_kind: gix::object::tree::EntryKind,
    },
    Rewrite {
        source_path: String,
        source_id: gix::ObjectId,
        source_kind: gix::object::tree::EntryKind,
        dest_path: String,
        dest_id: gix::ObjectId,
        dest_kind: gix::object::tree::EntryKind,
        copy: bool,
    },
}

impl OwnedIndexChange {
    /// The destination/own path used to sort and path-filter staged changes.
    pub fn path(&self) -> &str {
        match self {
            Self::Addition { path, .. }
            | Self::Deletion { path, .. }
            | Self::Modification { path, .. } => path,
            Self::Rewrite { dest_path, .. } => dest_path,
        }
    }
}

/// Convert a borrowed `tree_index` `ChangeRef` into an owned `OwnedIndexChange`,
/// or `None` for an entry kind we can't represent as a blob (e.g. a tree mode).
pub fn own_index_change(change: &gix::diff::index::ChangeRef<'_, '_>) -> Option<OwnedIndexChange> {
    use gix::bstr::ByteSlice;
    use gix::diff::index::ChangeRef;

    let mode_kind = |m: gix::index::entry::Mode| m.to_tree_entry_mode().map(|tm| tm.kind());

    match change {
        ChangeRef::Addition {
            location,
            entry_mode,
            id,
            ..
        } => Some(OwnedIndexChange::Addition {
            path: location.to_str_lossy().into_owned(),
            id: id.as_ref().to_owned(),
            kind: mode_kind(*entry_mode)?,
        }),
        ChangeRef::Deletion {
            location,
            entry_mode,
            id,
            ..
        } => Some(OwnedIndexChange::Deletion {
            path: location.to_str_lossy().into_owned(),
            id: id.as_ref().to_owned(),
            kind: mode_kind(*entry_mode)?,
        }),
        ChangeRef::Modification {
            location,
            previous_entry_mode,
            previous_id,
            entry_mode,
            id,
            ..
        } => Some(OwnedIndexChange::Modification {
            path: location.to_str_lossy().into_owned(),
            old_id: previous_id.as_ref().to_owned(),
            old_kind: mode_kind(*previous_entry_mode)?,
            new_id: id.as_ref().to_owned(),
            new_kind: mode_kind(*entry_mode)?,
        }),
        ChangeRef::Rewrite {
            source_location,
            source_entry_mode,
            source_id,
            location,
            entry_mode,
            id,
            copy,
            ..
        } => Some(OwnedIndexChange::Rewrite {
            source_path: source_location.to_str_lossy().into_owned(),
            source_id: source_id.as_ref().to_owned(),
            source_kind: mode_kind(*source_entry_mode)?,
            dest_path: location.to_str_lossy().into_owned(),
            dest_id: id.as_ref().to_owned(),
            dest_kind: mode_kind(*entry_mode)?,
            copy: *copy,
        }),
    }
}

/// The `FileDiff` of a staged change with a submodule on either side; `None`
/// for any other.
pub fn build_index_submodule(change: &OwnedIndexChange) -> Option<FileDiff> {
    let (path, old, new) = match change {
        OwnedIndexChange::Addition { path, id, kind } => (path, None, Some((*id, *kind))),
        OwnedIndexChange::Deletion { path, id, kind } => (path, Some((*id, *kind)), None),
        OwnedIndexChange::Modification {
            path,
            old_id,
            old_kind,
            new_id,
            new_kind,
        } => (path, Some((*old_id, *old_kind)), Some((*new_id, *new_kind))),
        OwnedIndexChange::Rewrite {
            source_path,
            source_id,
            source_kind,
            dest_path,
            dest_id,
            dest_kind,
            copy,
        } => {
            let old = commit_of(Some((*source_id, *source_kind)))?;
            let new = commit_of(Some((*dest_id, *dest_kind)))?;
            return Some(moved_submodule((source_path, old), (dest_path, new), *copy));
        }
    };
    commit_of(old).or(commit_of(new))?;
    submodule_file(path, old, new)
}

/// Build a `FileDiff` for one staged (`tree_index`) change, running the blob
/// line diff via the resource cache.
pub fn build_index_change_file(
    rc: &mut gix::diff::blob::Platform,
    repo: &gix::Repository,
    change: &OwnedIndexChange,
) -> FileDiff {
    use gix::bstr::BStr;

    match change {
        OwnedIndexChange::Addition { path, id, kind } => {
            set_blob(
                rc,
                repo,
                gix::ObjectId::null(repo.object_hash()),
                *kind,
                BStr::new(path.as_bytes()),
                false,
            );
            set_blob(rc, repo, *id, *kind, BStr::new(path.as_bytes()), true);
            FileDiff {
                old_path: None,
                new_path: Some(path.clone()),
                status: FileStatus::Added,
                kind: diff_kind_from_cache(rc),
                lang_hint: lang_hint_for(path),
            }
        }
        OwnedIndexChange::Deletion { path, id, kind } => {
            set_blob(rc, repo, *id, *kind, BStr::new(path.as_bytes()), false);
            set_blob(
                rc,
                repo,
                gix::ObjectId::null(repo.object_hash()),
                *kind,
                BStr::new(path.as_bytes()),
                true,
            );
            FileDiff {
                old_path: Some(path.clone()),
                new_path: None,
                status: FileStatus::Deleted,
                kind: diff_kind_from_cache(rc),
                lang_hint: lang_hint_for(path),
            }
        }
        OwnedIndexChange::Modification {
            path,
            old_id,
            old_kind,
            new_id,
            new_kind,
        } => {
            let status = if old_kind == new_kind {
                FileStatus::Modified
            } else {
                FileStatus::TypeChange
            };
            set_blob(
                rc,
                repo,
                *old_id,
                *old_kind,
                BStr::new(path.as_bytes()),
                false,
            );
            set_blob(
                rc,
                repo,
                *new_id,
                *new_kind,
                BStr::new(path.as_bytes()),
                true,
            );
            FileDiff {
                old_path: Some(path.clone()),
                new_path: Some(path.clone()),
                status,
                kind: diff_kind_from_cache(rc),
                lang_hint: lang_hint_for(path),
            }
        }
        OwnedIndexChange::Rewrite {
            source_path,
            source_id,
            source_kind,
            dest_path,
            dest_id,
            dest_kind,
            copy,
        } => {
            // Recompute rather than reuse gix's detection diff: the index diff
            // API (`gix::diff::index::ChangeRef::Rewrite`) doesn't surface the
            // `DiffLineStats` its rewrite tracker computed, so there's nothing to
            // reuse on this path. Keeping the dedicated `blob_similarity` (one
            // algorithm- and metric-pinned calc) also keeps the `R<n>`/`C<n>` %
            // identical across `gd`/`gD`/`show`; it runs in the off-thread diff
            // worker, so the extra blob diff per (rare) renamed file costs no UI
            // responsiveness.
            let similarity = blob_similarity(repo, *source_id, *dest_id);
            let status = if *copy {
                FileStatus::Copied { similarity }
            } else {
                FileStatus::Renamed { similarity }
            };
            set_blob(
                rc,
                repo,
                *source_id,
                *source_kind,
                BStr::new(source_path.as_bytes()),
                false,
            );
            set_blob(
                rc,
                repo,
                *dest_id,
                *dest_kind,
                BStr::new(dest_path.as_bytes()),
                true,
            );
            FileDiff {
                old_path: Some(source_path.clone()),
                new_path: Some(dest_path.clone()),
                status,
                kind: diff_kind_from_cache(rc),
                lang_hint: lang_hint_for(dest_path),
            }
        }
    }
}

/// Build a `FileDiff` for one `diff_tree_to_tree` change (used by `show`),
/// using gix's `set_resource_by_change` to set the resources from the blob ids.
/// Submodule (commit-mode) entries become [`DiffKind::Submodule`] rather than a
/// blob diff.
pub fn build_tree_change_file(
    rc: &mut gix::diff::blob::Platform,
    repo: &gix::Repository,
    change: gix::object::tree::diff::ChangeDetached,
) -> Option<FileDiff> {
    use gix::bstr::ByteSlice;
    use gix::object::tree::EntryMode;
    use gix::object::tree::diff::ChangeDetached as Change;

    let is_submodule = |m: EntryMode| m.is_commit();

    // Detect submodule changes (commit-mode entries) before running a blob
    // diff, which would otherwise try to read a non-existent blob.
    match &change {
        Change::Addition {
            location,
            entry_mode,
            id,
            ..
        } if is_submodule(*entry_mode) => {
            let path = location.to_str_lossy().into_owned();
            return Some(FileDiff {
                old_path: None,
                new_path: Some(path.clone()),
                status: FileStatus::Added,
                kind: DiffKind::Submodule {
                    old: String::new(),
                    new: id.to_hex().to_string(),
                },
                lang_hint: lang_hint_for(&path),
            });
        }
        Change::Deletion {
            location,
            entry_mode,
            id,
            ..
        } if is_submodule(*entry_mode) => {
            let path = location.to_str_lossy().into_owned();
            return Some(FileDiff {
                old_path: Some(path.clone()),
                new_path: None,
                status: FileStatus::Deleted,
                kind: DiffKind::Submodule {
                    old: id.to_hex().to_string(),
                    new: String::new(),
                },
                lang_hint: lang_hint_for(&path),
            });
        }
        Change::Modification {
            location,
            previous_id,
            id,
            entry_mode,
            previous_entry_mode,
            ..
        } if is_submodule(*entry_mode) || is_submodule(*previous_entry_mode) => {
            let path = location.to_str_lossy().into_owned();
            return Some(FileDiff {
                old_path: Some(path.clone()),
                new_path: Some(path.clone()),
                status: FileStatus::Modified,
                kind: DiffKind::Submodule {
                    old: previous_id.to_hex().to_string(),
                    new: id.to_hex().to_string(),
                },
                lang_hint: lang_hint_for(&path),
            });
        }
        _ => {}
    }

    // Determine the model status + paths from the change shape.
    let (old_path, new_path, status) = match &change {
        Change::Addition { location, .. } => (
            None,
            Some(location.to_str_lossy().into_owned()),
            FileStatus::Added,
        ),
        Change::Deletion { location, .. } => (
            Some(location.to_str_lossy().into_owned()),
            None,
            FileStatus::Deleted,
        ),
        Change::Modification {
            location,
            entry_mode,
            previous_entry_mode,
            ..
        } => {
            let status = if entry_mode.kind() == previous_entry_mode.kind() {
                FileStatus::Modified
            } else {
                FileStatus::TypeChange
            };
            let p = location.to_str_lossy().into_owned();
            (Some(p.clone()), Some(p), status)
        }
        Change::Rewrite {
            source_location,
            location,
            copy,
            source_id,
            id,
            ..
        } => {
            // The tree-diff `Change::Rewrite` *does* carry gix's detection
            // `DiffLineStats`, but we deliberately recompute with the same
            // `blob_similarity` the index path uses (which can't reuse — see
            // `build_index_change_file`): gix's stat similarity is byte-based
            // while ours is line-based, so reusing only here would make `show`'s
            // `R<n>`/`C<n>` % disagree with `gd`/`gD`'s. One pinned metric across
            // all views beats saving a blob diff on a rare renamed file.
            let similarity = blob_similarity(repo, *source_id, *id);
            let status = if *copy {
                FileStatus::Copied { similarity }
            } else {
                FileStatus::Renamed { similarity }
            };
            (
                Some(source_location.to_str_lossy().into_owned()),
                Some(location.to_str_lossy().into_owned()),
                status,
            )
        }
    };

    let lang = lang_hint_for(new_path.as_deref().or(old_path.as_deref()).unwrap_or(""));

    // Set both resources from the blob ids, then read the resulting hunks.
    rc.set_resource_by_change(change.to_ref(), &repo.objects)
        .ok()?;
    let kind = diff_kind_from_cache(rc);

    Some(FileDiff {
        old_path,
        new_path,
        status,
        kind,
        lang_hint: lang,
    })
}
