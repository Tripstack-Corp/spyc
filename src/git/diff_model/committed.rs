//! What a branch's commits changed, as its part of the plan of a diff since
//! the branch left its base.

use super::blob::tree_blob_at;
use super::build::WorkItem;
use std::collections::BTreeSet;

/// Fold `committed`, the paths a branch's commits changed since `old_tree`,
/// into the working-tree plan as plain paths, but for those a staged rename
/// pairs. A staged rename whose source `old_tree` lacks (a file the branch
/// added, then moved) has no old side to pair, so its destination is a plain
/// path too: an addition.
pub fn fold_committed(
    plan: Vec<WorkItem>,
    mut committed: BTreeSet<String>,
    old_tree: Option<&gix::Tree<'_>>,
) -> anyhow::Result<Vec<WorkItem>> {
    let (mut renames, mut plain) = (Vec::new(), Vec::new());
    for item in plan {
        let pairs = match &item {
            WorkItem::Rename { source, .. } => tree_blob_at(old_tree, source)?.is_some(),
            WorkItem::Path { .. } => false,
        };
        if pairs { &mut renames } else { &mut plain }.push(item);
    }
    committed.extend(plain.iter().map(|item| item.key().to_string()));
    for item in &renames {
        if let WorkItem::Rename { source, dest, .. } = item {
            committed.remove(source);
            committed.remove(dest);
        }
    }
    let mut out = renames;
    out.extend(committed.into_iter().map(|path| WorkItem::Path { path }));
    Ok(out)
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
        .filter(|change| !of_a_folder(change))
        .flat_map(|c| [c.source_location(), c.location()])
        .map(|path| path.to_str_lossy().into_owned())
        .collect())
}

/// Whether `change` is of a folder itself. gix lists each beside the files in it
/// that changed.
pub fn of_a_folder(change: &gix::object::tree::diff::ChangeDetached) -> bool {
    change.entry_mode().is_tree() && change.source_entry_mode_and_id().0.is_tree()
}
