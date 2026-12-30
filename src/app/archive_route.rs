//! The one place that knows an effect might be carrying a path inside an archive.
//!
//! Effects are already the sole route to the OS, so screening them here covers
//! every op at once instead of teaching each handler about mounts. An effect
//! whose paths are all real passes straight through; one that names a member gets
//! held back until those bytes exist, then re-run against the extracted copies;
//! one that would *write* into a container is refused.
//!
//! The match over path-bearing effects is exhaustive on purpose. A future effect
//! that carries a path has to be classified here or the build fails, which is the
//! difference between a considered decision and a silent hole.
//!
//! Every change the journal records leaves here as a `Record` or a
//! `RewriteAndRecord`, so this is where a read-only mount refuses each one,
//! whatever key, prompt or tool produced it.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::archive::given::{Places, fold};
use crate::archive::mount::MemberRef;
use crate::archive::{ArchiveMount, Mounts};
use crate::fs::EntryKind;

use super::Effect;
use super::archive_ops::Unread;
use super::file_ops::FileOp;
use super::inventory_ops::{InventoryOp, YankSource as InventoryYankSource};

/// What to do with an outgoing effect. Takes ownership so a held-back effect can
/// be handed straight back later without the enum needing to be cloneable.
#[derive(Debug)]
pub enum ArchiveSink {
    /// Nothing in it touches a mount — run it as-is.
    PassThrough(Effect),
    /// Extract these members first, then run the effect again — by then its
    /// paths resolve to real files.
    Materialize {
        members: Vec<PathBuf>,
        then: Box<Effect>,
    },
    /// A copy out: what it copies is made whole first, folders and all
    /// ([`super::archive::CopyOut`]).
    TakeOut(Effect),
    /// Can't be done inside an archive; the string is shown to the user.
    Refuse(Cow<'static, str>),
    /// The op takes the archive *file* — deleting, moving or renaming it. Drop
    /// these mounts first, then run it: a mount keyed on a path that no longer
    /// holds that archive would resolve a future file's members against a stale
    /// index.
    UnmountFirst {
        archives: Vec<PathBuf>,
        effect: Box<Effect>,
    },
    /// The op means something different inside a container: record it as a pending
    /// change rather than touching the filesystem. Deleting or renaming a member
    /// is an index edit, which is why either costs nothing however large it is.
    Record(Vec<PendingChange>),
    /// Both: run `effect` — already pointed at the staging tree — and record what
    /// it will have added or replaced. Bringing a file *in* genuinely needs its
    /// bytes copied somewhere, and staging is where the repack reads them from.
    RewriteAndRecord {
        effect: Box<Effect>,
        changes: Vec<PendingChange>,
    },
}

/// A filesystem op reinterpreted as a change to a container.
#[derive(Debug, PartialEq, Eq)]
pub enum PendingChange {
    Delete {
        archive: PathBuf,
        inner: String,
    },
    Rename {
        archive: PathBuf,
        from: String,
        to: String,
    },
    Add {
        archive: PathBuf,
        inner: String,
        /// Where its bytes go under the staging root.
        place: PathBuf,
    },
    /// A member whose staged bytes a copy in overwrites.
    Replace {
        archive: PathBuf,
        inner: String,
    },
}

impl PendingChange {
    /// The archive the change is to.
    pub fn archive(&self) -> &Path {
        match self {
            Self::Delete { archive, .. }
            | Self::Rename { archive, .. }
            | Self::Add { archive, .. }
            | Self::Replace { archive, .. } => archive,
        }
    }
}

/// Classify `effect` against the live mounts.
///
/// `is_staged` answers "are this member's bytes already on disk?" and `is_dir`
/// "is this source a directory?" — both passed in rather than checked here so the
/// routing itself stays testable without a filesystem.
pub fn route_archive_effect(
    effect: Effect,
    mounts: &Mounts,
    is_staged: &dyn Fn(&Path) -> bool,
    inventory_names: &dyn Fn(&[String]) -> Vec<String>,
    is_dir: &dyn Fn(&Path) -> bool,
) -> ArchiveSink {
    if mounts.is_empty() {
        return ArchiveSink::PassThrough(effect);
    }
    match classify(&effect, mounts, is_staged, inventory_names, is_dir) {
        Verdict::Pass => ArchiveSink::PassThrough(effect),
        // Substitute what's already on disk now, and let the extraction's own
        // result substitute the rest — an op must never see a mount path.
        Verdict::Need { members, staged } => ArchiveSink::Materialize {
            members,
            then: Box::new(rewrite_paths(effect, &staged)),
        },
        Verdict::Staged(staged) => ArchiveSink::PassThrough(rewrite_paths(effect, &staged)),
        Verdict::TakeOut => ArchiveSink::TakeOut(effect),
        Verdict::Refuse(why) => ArchiveSink::Refuse(Cow::Borrowed(why)),
        Verdict::TakesContainer(archives) => ArchiveSink::UnmountFirst {
            archives,
            effect: Box::new(effect),
        },
        Verdict::Record(changes) => match read_only(&changes, mounts) {
            Some(why) => ArchiveSink::Refuse(Cow::Owned(why)),
            None => ArchiveSink::Record(changes),
        },
        Verdict::RewriteAndRecord { effect, changes } => match read_only(&changes, mounts) {
            Some(why) => ArchiveSink::Refuse(Cow::Owned(why)),
            None => ArchiveSink::RewriteAndRecord { effect, changes },
        },
    }
}

/// The refusal when any of `changes` is to a read-only mount: a selection is
/// refused whole, never half-recorded.
fn read_only(changes: &[PendingChange], mounts: &Mounts) -> Option<String> {
    changes.iter().find_map(|change| {
        let mount = mounts.get(change.archive())?;
        super::state::archive::read_only_refusal(&mount.capability)
    })
}

/// The decision, before the effect is moved into a sink.
enum Verdict {
    Pass,
    /// Extract `members`; `staged` names the ones already on disk, whose paths are
    /// substituted before the effect is held back.
    Need {
        members: Vec<PathBuf>,
        staged: HashMap<PathBuf, PathBuf>,
    },
    /// Every member named is on disk already — only the paths need substituting.
    Staged(HashMap<PathBuf, PathBuf>),
    /// Copy some of its sources out of an archive.
    TakeOut,
    Refuse(&'static str),
    TakesContainer(Vec<PathBuf>),
    Record(Vec<PendingChange>),
    RewriteAndRecord {
        effect: Box<Effect>,
        changes: Vec<PendingChange>,
    },
}

fn classify(
    effect: &Effect,
    mounts: &Mounts,
    is_staged: &dyn Fn(&Path) -> bool,
    inventory_names: &dyn Fn(&[String]) -> Vec<String>,
    is_dir: &dyn Fn(&Path) -> bool,
) -> Verdict {
    match effect {
        // --- reads: extract, then run ---
        // A yank names each file twice — where to read it, and what to remember it
        // as — and only the former can be a member path needing extraction.
        Effect::Inventory(InventoryOp::Yank { sources }) => {
            let reads: Vec<PathBuf> = sources.iter().map(|s| s.read.clone()).collect();
            need(&reads, mounts, is_staged)
        }
        Effect::FileOp(
            FileOp::PipeContent { paths, .. }
            | FileOp::LongList { paths, .. }
            | FileOp::FileType { paths },
        ) => need(paths, mounts, is_staged),

        // Copying *out* is a read of the sources. Copying *in* would rewrite the
        // container, which is a different feature.
        Effect::FileOp(FileOp::Copy { paths, dest }) => {
            if mounts.contains(dest) {
                if paths.iter().any(|p| mounts.lists(p)) {
                    return Verdict::Refuse(COPY_WITHIN);
                }
                return bring_in(paths, dest, mounts, is_dir);
            }
            copy_out(paths, mounts)
        }

        Effect::FileOp(FileOp::OpenSpecialFile { path, .. }) => {
            need(std::slice::from_ref(path), mounts, is_staged)
        }

        // --- writes: not this feature ---
        // A move out of an archive removes the member, and a rename inside it
        // rewrites the container.
        Effect::FileOp(FileOp::Move { paths, dest }) => move_to(paths, dest, mounts),
        // A `%` destination's fan-out, one pair per source.
        Effect::FileOp(FileOp::RenameEach { pairs, is_move }) => {
            if *is_move {
                move_each(pairs, mounts)
            } else {
                copy_each(pairs, mounts)
            }
        }
        Effect::Inventory(InventoryOp::Put { dest_dir, ids, .. }) => {
            put_in(dest_dir, ids, mounts, inventory_names)
        }
        // Deleting a member is an edit to the container's index, not a file
        // removal — recorded now, applied by the next write-back. A mixed
        // selection is refused rather than half-done: the two halves have
        // different recovery stories (the graveyard vs. the journal).
        Effect::Graveyard(op) => {
            let paths = graveyard_paths(op);
            // A restore writes a new file, which is a write into the container.
            if matches!(op, super::graveyard_ops::GraveyardOp::Restore { .. }) {
                return if paths.iter().any(|p| mounts.contains(p)) {
                    Verdict::Refuse("archive: restore outside the archive, then copy it in")
                } else {
                    Verdict::Pass
                };
            }
            if let Some(verdict) = takes_container(&paths, mounts) {
                return verdict;
            }
            let (members, outside): (Vec<&PathBuf>, Vec<&PathBuf>) =
                paths.iter().partition(|p| mounts.holds_member(p));
            if members.is_empty() {
                return Verdict::Pass;
            }
            if !outside.is_empty() {
                return Verdict::Refuse(
                    "archive: select members or files, not both — they delete differently",
                );
            }
            let changes = members
                .iter()
                .filter_map(|p| {
                    let (mount, _) = mounts.member_of(p)?;
                    Some(PendingChange::Delete {
                        archive: mount.archive().to_path_buf(),
                        inner: mount.member_at(p)?.inner().to_string(),
                    })
                })
                .collect::<Vec<_>>();
            if changes.is_empty() {
                Verdict::Refuse("archive: no such member")
            } else {
                Verdict::Record(changes)
            }
        }
        Effect::FileOp(FileOp::GitRestore { repo_root, .. }) => {
            if mounts.contains(repo_root) {
                Verdict::Refuse("archive: no git inside an archive")
            } else {
                Verdict::Pass
            }
        }

        // A listing refresh inside a mount is served from the index, never from a
        // directory read, so this worker must not be pointed at one.
        Effect::FileOp(FileOp::RefreshListing { dir, .. }) => {
            if mounts.contains(dir) {
                Verdict::Refuse("archive: listing is served from the index")
            } else {
                Verdict::Pass
            }
        }

        // Everything else carries no filesystem path we could be wrong about:
        // terminal writes, signals, clipboard, pane IO, timers, the archive ops
        // themselves. `ChangeDir` is deliberately here — navigating *into* a mount
        // is the whole point, and `chdir_into_mount` handles it.
        _ => Verdict::Pass,
    }
}

/// The refusal for copying a member to somewhere in its own archive: a rename
/// dressed as a copy, with the source's bytes not yet on disk.
const COPY_WITHIN: &str = "archive: copy out first, then in";

/// The refusal for a copy in where a copy on disk fails: several files to one
/// name, or one to a name already taken.
const INTO_A_DIR_OR_A_NEW_NAME: &str = "archive: copy into a directory, or one file to a new name";

/// The refusal for a copy in to a name the journal can't record an addition
/// under.
const UNDER_OWN_NAMES: &str = "archive: copy files in under their own names, then rename";

/// The refusal for a copy into a directory over a name a pending change holds:
/// a delete would hide the copy, and a rename keeps the bytes of the member it
/// shows under the name the archive stores.
const HELD: &str = "archive: a pending change holds that name — :archive write first";

/// The refusal for a file copied over a directory, which fails on disk too.
const OVER_A_DIRECTORY: &str = "archive: a directory has that name";

/// The refusal for a file copied over a link, which on disk writes wherever the
/// link points.
const OVER_A_LINK: &str = "archive: a link has that name";

/// The refusal for a copy over a member staged apart from its name because
/// another's differs only in case: on some disks they are one file.
const BUT_FOR_CASE: &str =
    "archive: two members share that name but for case or an accent's form — rename one first";

/// The refusal for a copy into a directory of files from several folders that have
/// one place there: the last would be all that was left.
const TWO_OF_ONE_NAME: &str =
    "archive: two of the files have one name — copy one, rename it, then copy the other";

/// The refusal for a put to a name already listed, as a put on disk refuses.
const TAKEN: &str = "archive: that name is taken — a put doesn't overwrite";

/// A `%` copy fan-out, answered pair by pair as [`FileOp::Copy`] is. Its
/// sources stay where they are, so no pair is ever journaled as a rename, and a
/// mounted archive among them is a file to read, not one being taken away.
fn copy_each(pairs: &[(PathBuf, PathBuf)], mounts: &Mounts) -> Verdict {
    if pairs.iter().any(|(_, dst)| mounts.contains(dst)) {
        if pairs.iter().any(|(src, _)| mounts.lists(src)) {
            return Verdict::Refuse(COPY_WITHIN);
        }
        // One file to a new name goes through `bring_in`; a fan-out of them
        // is refused whole rather than staged pair by pair.
        return Verdict::Refuse(UNDER_OWN_NAMES);
    }
    copy_out(pairs.iter().map(|(src, _)| src), mounts)
}

/// A copy to a place on disk.
fn copy_out<'a>(sources: impl IntoIterator<Item = &'a PathBuf>, mounts: &Mounts) -> Verdict {
    if sources.into_iter().any(|src| mounts.lists(src)) {
        Verdict::TakeOut
    } else {
        Verdict::Pass
    }
}

/// The refusal for a move across the boundary, which is a copy plus a delete, in
/// one of two orders, with two different failure halves. The user can do both steps
/// deliberately.
const MOVE_ACROSS: &str = "archive: move in or out isn't a single step — copy, then delete";

fn move_to(paths: &[PathBuf], dest: &Path, mounts: &Mounts) -> Verdict {
    let each: Vec<_> = paths.iter().map(|p| (p.as_path(), dest)).collect();
    if let Some(verdict) = renames_open(&each, mounts) {
        return verdict;
    }
    let dest_in = mounts.contains(dest);
    if !dest_in && let Some(verdict) = takes_container(paths, mounts) {
        return verdict;
    }
    let sources_in = paths.iter().filter(|p| mounts.holds_member(p)).count();
    if sources_in == 0 && !dest_in {
        return Verdict::Pass;
    }
    if sources_in == paths.len() && dest_in {
        return rename_within(paths, dest, mounts);
    }
    Verdict::Refuse(MOVE_ACROSS)
}

/// A move, by its `(src, dst)` pairs, of an archive open in another: it is a member
/// there, not a file of its own, and a rename of it once its mount is dropped, as a
/// removal is. Moved anywhere but within the outer one it is refused, still open.
/// `None` when no source is one.
fn renames_open(pairs: &[(&Path, &Path)], mounts: &Mounts) -> Option<Verdict> {
    let open: Vec<&Path> = (pairs.iter().map(|(src, _)| *src))
        .filter(|src| mounts.get(src).is_some() && mounts.lists(src))
        .collect();
    let first = open.first()?;
    let (outer, _) = mounts.lister_of(first)?;
    let is_outer = |mount: Option<(&ArchiveMount, String)>| {
        mount.is_some_and(|(mount, _)| mount.archive() == outer.archive())
    };
    let mut each = pairs.iter();
    if !each.all(|(src, dst)| is_outer(mounts.lister_of(src)) && is_outer(mounts.resolve(dst))) {
        return Some(Verdict::Refuse(MOVE_ACROSS));
    }
    let archives = (mounts.iter().map(ArchiveMount::archive))
        .filter(|at| open.iter().any(|src| at.starts_with(src)))
        .map(Path::to_path_buf)
        .collect();
    Some(Verdict::TakesContainer(archives))
}

/// A `%` move fan-out: inside one archive, each pair is a rename.
fn move_each(pairs: &[(PathBuf, PathBuf)], mounts: &Mounts) -> Verdict {
    let each: Vec<_> = (pairs.iter())
        .map(|(src, dst)| (src.as_path(), dst.as_path()))
        .collect();
    if let Some(verdict) = renames_open(&each, mounts) {
        return verdict;
    }
    // Renaming the archive file itself is an ordinary rename, once its
    // mount stops claiming the old name.
    if !pairs.iter().any(|(_, dst)| mounts.contains(dst)) {
        let srcs: Vec<PathBuf> = pairs.iter().map(|(src, _)| src.clone()).collect();
        if let Some(verdict) = takes_container(&srcs, mounts) {
            return verdict;
        }
    }
    let touching = pairs
        .iter()
        .filter(|(src, dst)| mounts.holds_member(src) || mounts.contains(dst))
        .count();
    if touching == 0 {
        return Verdict::Pass;
    }
    let changes: Vec<PendingChange> = pairs
        .iter()
        .filter_map(|(src, dst)| rename_change(src, dst, mounts))
        .collect();
    if changes.len() == pairs.len() {
        Verdict::Record(changes)
    } else {
        Verdict::Refuse("archive: rename members within the archive, not across it")
    }
}

/// Copying real files into a container: point the op at the staging tree and
/// record what it will have added. It lands as a copy on disk does — into a
/// directory under each file's own name, or one file to a new name — and is
/// refused wherever a copy on disk fails.
fn bring_in(
    paths: &[PathBuf],
    dest: &Path,
    mounts: &Mounts,
    is_dir: &dyn Fn(&Path) -> bool,
) -> Verdict {
    // A directory is recorded as ONE addition while the copy writes its whole
    // subtree into staging, so the repack emits the name and drops everything
    // under it — and the verify pass can't catch that, because it compares the
    // new archive against the same plan the children were already missing from.
    // Refusing beats a write-back that reports success and loses the contents.
    if paths.iter().any(|p| is_dir(p)) {
        return Verdict::Refuse(
            "archive: copy files in, not directories — the contents would be lost",
        );
    }
    let Some((mount, shown)) = mounts.resolve(dest) else {
        return Verdict::Pass;
    };
    if shown_kind(mount, &shown) == Some(EntryKind::Dir) {
        return into_dir(paths, mount, &shown);
    }
    match paths {
        [path] => to_new_name(path, dest, mount, shown),
        _ => Verdict::Refuse(INTO_A_DIR_OR_A_NEW_NAME),
    }
}

/// Each file into the directory the mount shows at `shown`, under its own name.
fn into_dir(paths: &[PathBuf], mount: &ArchiveMount, shown: &str) -> Verdict {
    let landings: Vec<(&PathBuf, String)> = paths
        .iter()
        .filter_map(|p| Some((p, join_inner(shown, &p.file_name()?.to_string_lossy()))))
        .collect();
    if landings.is_empty() {
        return Verdict::Refuse("archive: nothing to copy in");
    }
    let mut names = std::collections::HashSet::new();
    if !landings.iter().all(|(_, landing)| names.insert(landing)) {
        return Verdict::Refuse(TWO_OF_ONE_NAME);
    }
    let mut changes = Vec::new();
    // A file's bytes may be at another name than its own (`Places`).
    let mut places = mount.places();
    let mut pairs = Vec::new();
    let mut apart = false;
    for (path, landing) in landings {
        let change = match land(mount, landing.clone(), &mut places) {
            Ok(change) => change,
            Err(why) => return Verdict::Refuse(why),
        };
        let place = match &change {
            PendingChange::Add { place, .. } => place.clone(),
            _ => mount.place_of(&landing),
        };
        apart |= place != Path::new(&landing);
        let folder = place.parent().unwrap_or(Path::new(""));
        pairs.push((path.clone(), mount.staging_root.join(folder)));
        changes.push(change);
    }
    let (paths, dest) = (paths.to_vec(), mount.staging_root.join(shown));
    let op = match pairs.as_slice() {
        [(_, dest)] if apart => FileOp::Copy {
            paths,
            dest: dest.clone(),
        },
        _ if apart => FileOp::RenameEach {
            pairs,
            is_move: false,
        },
        _ => FileOp::Copy { paths, dest },
    };
    Verdict::RewriteAndRecord {
        effect: Box::new(Effect::FileOp(op)),
        changes,
    }
}

/// What a file copied to `landing`, a path the mount shows in a directory,
/// does there, as a copy on disk does: a free name takes an addition, and a
/// file's name a replacement of its bytes, a file copied in before staying the
/// one addition it is.
fn land(
    mount: &ArchiveMount,
    landing: String,
    places: &mut Places,
) -> Result<PendingChange, &'static str> {
    let archive = mount.archive().to_path_buf();
    match shown_kind(mount, &landing) {
        None if claimed(mount, &landing) => Err(HELD),
        None => Ok(PendingChange::Add {
            archive,
            place: places.place(&landing),
            inner: landing,
        }),
        Some(EntryKind::Dir) => Err(OVER_A_DIRECTORY),
        Some(EntryKind::Symlink | EntryKind::Other) => Err(OVER_A_LINK),
        Some(EntryKind::File | EntryKind::Executable) => {
            match mount.member_at(&mount.index.mount_path(&landing)) {
                // Shown under a name a pending rename gave it.
                Some(member) if member.inner() != landing => Err(HELD),
                Some(MemberRef::Archived(entry))
                    if entry.staging_rel() != Path::new(&landing)
                        && named_but_for_case(mount, &landing) =>
                {
                    Err(BUT_FOR_CASE)
                }
                Some(MemberRef::Archived(_)) => Ok(PendingChange::Replace {
                    archive,
                    inner: landing,
                }),
                Some(MemberRef::Added { rel, .. }) => Ok(PendingChange::Add {
                    archive,
                    inner: landing,
                    place: rel,
                }),
                None => Err(HELD),
            }
        }
    }
}

/// Whether some disk takes another member's name for `landing` ([`fold`]).
fn named_but_for_case(mount: &ArchiveMount, landing: &str) -> bool {
    let folded = fold(landing);
    (mount.index.entries.iter()).any(|e| e.inner != landing && fold(&e.inner) == folded)
}

/// A put of the inventory items `ids` into `dest_dir`: inside a mount, an
/// addition under each item's name, its bytes put in the staging tree.
fn put_in(
    dest_dir: &Path,
    ids: &[String],
    mounts: &Mounts,
    inventory_names: &dyn Fn(&[String]) -> Vec<String>,
) -> Verdict {
    if !mounts.contains(dest_dir) {
        return Verdict::Pass;
    }
    let Some((mount, inner_dir)) = mounts.resolve(dest_dir) else {
        return Verdict::Pass;
    };
    // The inventory worker copies from its own cache into a directory, so
    // pointing it at the staging tree is all it takes; the names it will
    // write are the yanked files' own.
    let mut changes: Vec<PendingChange> = Vec::new();
    let mut places = mount.places();
    let mut apart = Vec::new();
    for name in inventory_names(ids) {
        let inner = join_inner(&inner_dir, &name);
        if let Some(why) = put_refusal(mount, &inner, &changes) {
            return Verdict::Refuse(why);
        }
        let place = places.place(&inner);
        if place != Path::new(&inner) {
            let folder = place.parent().unwrap_or(Path::new(""));
            apart.push((name, mount.staging_root.join(folder)));
        }
        changes.push(PendingChange::Add {
            archive: mount.archive().to_path_buf(),
            inner,
            place,
        });
    }
    if changes.is_empty() {
        return Verdict::Refuse("archive: nothing to put");
    }
    Verdict::RewriteAndRecord {
        effect: Box::new(Effect::Inventory(InventoryOp::Put {
            dest_dir: mount.staging_root.join(&inner_dir),
            ids: ids.to_vec(),
            apart,
        })),
        changes,
    }
}

/// Why a put can't write `inner`: a put on disk doesn't overwrite, and the
/// journal can't hold an addition under a name a pending change holds.
/// `earlier` are the additions this put makes before it.
fn put_refusal(
    mount: &ArchiveMount,
    inner: &str,
    earlier: &[PendingChange],
) -> Option<&'static str> {
    let again = earlier
        .iter()
        .any(|change| matches!(change, PendingChange::Add { inner: added, .. } if added == inner));
    if again || shown_kind(mount, inner).is_some() {
        Some(TAKEN)
    } else if claimed(mount, inner) {
        Some(HELD)
    } else {
        None
    }
}

/// One file to `shown`, where the mount shows nothing: an addition under that
/// name, its bytes copied to its place in the staging tree.
fn to_new_name(path: &Path, dest: &Path, mount: &ArchiveMount, shown: String) -> Verdict {
    if shown_kind(mount, &shown).is_some() {
        return Verdict::Refuse(INTO_A_DIR_OR_A_NEW_NAME);
    }
    // A trailing `/` names a directory, and a copy doesn't make one.
    let parent = shown.rsplit_once('/').map_or("", |(parent, _)| parent);
    if dest.as_os_str().as_encoded_bytes().ends_with(b"/")
        || shown_kind(mount, parent) != Some(EntryKind::Dir)
    {
        return Verdict::Refuse("archive: no such directory");
    }
    if claimed(mount, &shown) {
        return Verdict::Refuse(UNDER_OWN_NAMES);
    }
    let place = mount.places().place(&shown);
    Verdict::RewriteAndRecord {
        effect: Box::new(Effect::FileOp(FileOp::Copy {
            paths: vec![path.to_path_buf()],
            dest: mount.staging_root.join(&place),
        })),
        changes: vec![PendingChange::Add {
            archive: mount.archive().to_path_buf(),
            inner: shown,
            place,
        }],
    }
}

/// What the mount's listing shows at the displayed path `shown`, or `None`
/// where it shows nothing, as for a path on disk that doesn't exist.
pub(in crate::app) fn shown_kind(mount: &ArchiveMount, shown: &str) -> Option<EntryKind> {
    if shown.is_empty() {
        return Some(EntryKind::Dir);
    }
    let (parent, name) = shown.rsplit_once('/').unwrap_or(("", shown));
    mount
        .listing_for(parent)
        .entries
        .into_iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.kind)
}

/// Whether a pending change still holds `shown`, a name the listing doesn't
/// show: a delete of it would hide an addition there, and a rename away from it
/// would carry one along, from the staging path the renamed member still uses.
fn claimed(mount: &ArchiveMount, shown: &str) -> bool {
    mount.journal.is_deleted(shown) || mount.journal.effective(shown) != shown
}

/// Moving members inside one container is a rename — no bytes move, which is why
/// it costs nothing even for a huge member.
fn rename_within(paths: &[PathBuf], dest: &Path, mounts: &Mounts) -> Verdict {
    let Some((mount, dest_inner)) = mounts.resolve(dest) else {
        return Verdict::Pass;
    };
    // A destination the archive already holds as a directory takes each source
    // under its own name; anything else is a single rename to that exact name.
    let into_dir = mount.index.is_dir(&dest_inner);
    if !into_dir && paths.len() > 1 {
        return Verdict::Refuse("archive: rename one member at a time, or into a directory");
    }
    let mut changes = Vec::new();
    for path in paths {
        let Some((src_mount, from)) = mounts.member_of(path) else {
            return Verdict::Refuse("archive: rename members within the archive, not across it");
        };
        if src_mount.archive() != mount.archive() {
            return Verdict::Refuse("archive: rename members within one archive");
        }
        let to = if into_dir {
            let name = from.rsplit_once('/').map_or(from.as_str(), |(_, n)| n);
            join_inner(&dest_inner, name)
        } else {
            dest_inner.clone()
        };
        changes.push(PendingChange::Rename {
            archive: mount.archive().to_path_buf(),
            from,
            to,
        });
    }
    Verdict::Record(changes)
}

/// The archive an *unmounted* path is inside, if any.
///
/// A mount is addressed under the archive's own path, so `…/pkg.zip/src` names a
/// place inside `pkg.zip` whether or not it happens to be mounted right now. That
/// is what turns a path saved earlier — a mark, a harpoon slot, a restored session
/// cwd — back into "mount this, then go there", and it's the same walk that will
/// find a nested container.
///
/// `is_container` is injected because deciding it means asking the filesystem
/// whether an ancestor is a file; this half stays pure and testable.
pub fn archive_ancestor(
    path: &Path,
    is_container: &dyn Fn(&Path) -> bool,
) -> Option<(PathBuf, String)> {
    // Deepest first: with a nested container the inner one owns the path.
    for ancestor in path.ancestors() {
        if !is_container(ancestor) {
            continue;
        }
        let rel = path.strip_prefix(ancestor).ok()?;
        if rel.is_empty() {
            // The archive itself — mount it and land at its root.
            return Some((ancestor.to_path_buf(), String::new()));
        }
        // Normalized for the same reason a member name is: a `..` between here
        // and the archive would name somewhere outside it.
        let inner = crate::archive::index::normalize(&rel.to_string_lossy()).ok()?;
        return Some((ancestor.to_path_buf(), inner.inner));
    }
    None
}

/// The files and folders `effect` takes from where they are, by a move, a rename or a
/// removal, on disk or in an archive.
pub fn taken_away(effect: &Effect) -> Vec<&Path> {
    match effect {
        Effect::FileOp(FileOp::Move { paths, .. })
        | Effect::Graveyard(super::graveyard_ops::GraveyardOp::Archive { paths }) => {
            paths.iter().map(PathBuf::as_path).collect()
        }
        Effect::FileOp(FileOp::RenameEach {
            pairs,
            is_move: true,
        }) => pairs.iter().map(|(src, _)| src.as_path()).collect(),
        _ => Vec::new(),
    }
}

/// The mounted archive *files* among `paths`, when the op would move or remove
/// them, and each one mounted inside those: a container going away has to take
/// its mount with it, and one inside is read from it and written into it.
///
/// `None` when nothing in `paths` is a mount root, which is the common case.
fn takes_container(paths: &[PathBuf], mounts: &Mounts) -> Option<Verdict> {
    let taken: Vec<&PathBuf> = paths.iter().filter(|p| mounts.get(p).is_some()).collect();
    let archives: Vec<PathBuf> = mounts
        .iter()
        .map(ArchiveMount::archive)
        .filter(|at| taken.iter().any(|p| at.starts_with(p)))
        .map(Path::to_path_buf)
        .collect();
    if archives.is_empty() {
        return None;
    }
    if paths.iter().any(|p| mounts.holds_member(p)) {
        // One is a change to a container, the other a change to what's inside
        // one: different recovery stories, so not in a single step.
        return Some(Verdict::Refuse(
            "archive: select members or whole archives, not both",
        ));
    }
    Some(Verdict::TakesContainer(archives))
}

/// One `(src, dst)` pair as a rename, when both sides are the same container.
fn rename_change(src: &Path, dst: &Path, mounts: &Mounts) -> Option<PendingChange> {
    let (src_mount, from) = mounts.member_of(src)?;
    let (dst_mount, to) = mounts.member_of(dst)?;
    (src_mount.archive() == dst_mount.archive()).then(|| PendingChange::Rename {
        archive: src_mount.archive().to_path_buf(),
        from,
        to,
    })
}

fn join_inner(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// Sort the members among `paths` into "needs extracting" and "already on disk,
/// here is where".
///
/// A member's bytes are **never** at its mount path — extracted, they live in the
/// staging tree, so an op naming one has to be pointed there whether or not
/// anything had to be extracted first. Skipping the substitution because nothing
/// needed extracting is how a yank inside a streamed `.tar.gz` (where the mount
/// stages every member up front) reached the OS as
/// `demo.tar.gz/src/main.rs: Not a directory`.
///
/// A mounted archive named here is a real file already and needs neither: a read
/// of `pkg.zip` itself is a read of `pkg.zip`, mounted or not. One in another
/// archive is a member of that one.
fn need(paths: &[PathBuf], mounts: &Mounts, is_staged: &dyn Fn(&Path) -> bool) -> Verdict {
    let mut wanted: Vec<PathBuf> = Vec::new();
    let mut staged: HashMap<PathBuf, PathBuf> = HashMap::new();
    for path in paths.iter().filter(|p| mounts.lists(p)) {
        match staging_path(path, mounts).filter(|_| is_staged(path)) {
            Some(real) => {
                staged.insert(path.clone(), real);
            }
            // Not extracted — or extracted somewhere we can't name, in which case
            // extracting it again is how it gets a path we can.
            None => wanted.push(path.clone()),
        }
    }
    if wanted.is_empty() {
        if staged.is_empty() {
            // Nothing in `paths` is in an archive.
            Verdict::Pass
        } else {
            Verdict::Staged(staged)
        }
    } else {
        Verdict::Need {
            members: wanted,
            staged,
        }
    }
}

/// Where a member's extracted bytes live, or would.
fn staging_path(member: &Path, mounts: &Mounts) -> Option<PathBuf> {
    let (mount, _) = mounts.lister_of(member)?;
    mount.bytes_at(member)
}

fn graveyard_paths(op: &super::graveyard_ops::GraveyardOp) -> Vec<PathBuf> {
    match op {
        super::graveyard_ops::GraveyardOp::Archive { paths } => paths.clone(),
        // Restoring, purging, or enforcing the cap targets the graveyard's own
        // store, never a mount.
        super::graveyard_ops::GraveyardOp::Restore { dest, .. } => vec![dest.clone()],
        // Nor does a count change one.
        super::graveyard_ops::GraveyardOp::Purge { .. }
        | super::graveyard_ops::GraveyardOp::PurgeAll { .. }
        | super::graveyard_ops::GraveyardOp::Count { .. }
        | super::graveyard_ops::GraveyardOp::CascadeToCap { .. } => Vec::new(),
    }
}

/// Rewrite every mount path in `effect` to where its bytes actually live.
///
/// Applied when a held-back effect is re-run: the op itself never learns that its
/// inputs came out of an archive, which is why nothing downstream needed changing.
pub fn rewrite_paths(effect: Effect, staged: &HashMap<PathBuf, PathBuf>) -> Effect {
    let map = |p: &PathBuf| staged.get(p).cloned().unwrap_or_else(|| p.clone());
    let map_all = |paths: &[PathBuf]| paths.iter().map(map).collect::<Vec<_>>();
    match effect {
        // Only `read` moves to the staging tree; `record_as` stays the member path,
        // which is the whole point of carrying both.
        Effect::Inventory(InventoryOp::Yank { sources }) => Effect::Inventory(InventoryOp::Yank {
            sources: sources
                .iter()
                .map(|s| InventoryYankSource {
                    read: map(&s.read),
                    record_as: s.record_as.clone(),
                    unread: s.unread.clone(),
                })
                .collect(),
        }),
        Effect::FileOp(FileOp::Copy { paths, dest }) => Effect::FileOp(FileOp::Copy {
            paths: map_all(&paths),
            dest,
        }),
        // Each source reads from staging; each target stays where the user named.
        Effect::FileOp(FileOp::RenameEach { pairs, is_move }) => {
            Effect::FileOp(FileOp::RenameEach {
                pairs: pairs
                    .into_iter()
                    .map(|(src, dst)| (map(&src), dst))
                    .collect(),
                is_move,
            })
        }
        Effect::FileOp(FileOp::PipeContent {
            use_inventory,
            inventory_ids,
            paths,
        }) => Effect::FileOp(FileOp::PipeContent {
            use_inventory,
            inventory_ids,
            paths: map_all(&paths),
        }),
        Effect::FileOp(FileOp::LongList { paths, title }) => Effect::FileOp(FileOp::LongList {
            paths: map_all(&paths),
            title,
        }),
        Effect::FileOp(FileOp::FileType { paths }) => Effect::FileOp(FileOp::FileType {
            paths: map_all(&paths),
        }),
        Effect::FileOp(FileOp::OpenSpecialFile {
            path,
            theme,
            open_as_rendered,
            wrap,
            dest,
        }) => Effect::FileOp(FileOp::OpenSpecialFile {
            path: map(&path),
            theme,
            open_as_rendered,
            wrap,
            dest,
        }),
        // Only the effects `route_archive_effect` can hold back need rewriting;
        // anything else reaches here unchanged by construction.
        other => other,
    }
}

/// `effect`, told which of the members it reads couldn't be extracted, and why. Only
/// a yank says it.
pub fn told_of_unread(mut effect: Effect, unread: &[Unread]) -> Effect {
    if let Effect::Inventory(InventoryOp::Yank { sources }) = &mut effect {
        for source in sources {
            // One of another archive may have been told already.
            if let Some(its) = unread.iter().find(|un| un.member == source.record_as) {
                source.unread = Some(its.why.clone());
            }
        }
    }
    effect
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::file_ops::PagerDest;
    use crate::archive::index::{Draft, IndexBuilder, Locator};
    use crate::archive::journal::{Journal, StagedStats};
    use crate::archive::mount::ArchiveMount;
    use crate::archive::{ArchiveFormat, Capability};

    fn mounts_with(members: &[&str]) -> Mounts {
        let mut b = IndexBuilder::new(100);
        for (i, name) in members.iter().enumerate() {
            b.push(name, Draft::file(1, Locator::Zip { index: i }));
        }
        let (index, _) = b.finish(PathBuf::from("/src/pkg.zip"), ArchiveFormat::Zip, 10);
        let mut mounts = Mounts::default();
        mounts.insert(
            ArchiveMount {
                index,
                journal: Journal::default(),
                staged: StagedStats::new(),
                capability: Capability::ReadWrite,
                warnings: Vec::new(),
                staging_root: PathBuf::from("/staging"),
                last_used: 0,
                depth: 0,
                editing: Vec::new(),
                given: crate::archive::mount::GivenOut::new(),
            },
            &[],
        );
        mounts
    }

    fn nothing_staged(_: &Path) -> bool {
        false
    }

    /// The inventory lookup the Put arm needs; these tests don't exercise it.
    fn no_names(_: &[String]) -> Vec<String> {
        Vec::new()
    }

    /// Every copy-in source is a plain file unless a test says otherwise.
    fn no_dirs(_: &Path) -> bool {
        false
    }

    fn all_staged(_: &Path) -> bool {
        true
    }

    fn member(name: &str) -> PathBuf {
        PathBuf::from("/src/pkg.zip").join(name)
    }

    #[test]
    fn with_nothing_mounted_every_effect_passes_through() {
        let effect = Effect::Inventory(InventoryOp::Yank {
            sources: vec![PathBuf::from("/real/file.txt")]
                .into_iter()
                .map(crate::app::inventory_ops::YankSource::plain)
                .collect(),
        });
        assert!(matches!(
            route_archive_effect(
                effect,
                &Mounts::default(),
                &nothing_staged,
                &no_names,
                &no_dirs
            ),
            ArchiveSink::PassThrough(_)
        ));
    }

    #[test]
    fn an_effect_over_real_files_passes_through_even_with_a_mount_open() {
        let mounts = mounts_with(&["a.txt"]);
        let effect = Effect::Inventory(InventoryOp::Yank {
            sources: vec![PathBuf::from("/real/file.txt")]
                .into_iter()
                .map(crate::app::inventory_ops::YankSource::plain)
                .collect(),
        });
        assert!(matches!(
            route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs),
            ArchiveSink::PassThrough(_)
        ));
    }

    /// The headline: yanking a member holds the op back until its bytes exist.
    #[test]
    fn yanking_a_member_is_held_back_for_extraction() {
        let mounts = mounts_with(&["a.txt", "d/b.txt"]);
        let effect = Effect::Inventory(InventoryOp::Yank {
            sources: vec![member("a.txt"), member("d/b.txt")]
                .into_iter()
                .map(crate::app::inventory_ops::YankSource::plain)
                .collect(),
        });
        let ArchiveSink::Materialize { members, then } =
            route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs)
        else {
            panic!("a member yank must be materialized first");
        };
        assert_eq!(members, [member("a.txt"), member("d/b.txt")]);
        assert!(matches!(*then, Effect::Inventory(InventoryOp::Yank { .. })));
    }

    /// Already-extracted members need no round trip — that's what makes a second
    /// read free.
    #[test]
    fn staged_members_pass_straight_through() {
        let mounts = mounts_with(&["a.txt"]);
        let effect = Effect::Inventory(InventoryOp::Yank {
            sources: vec![member("a.txt")]
                .into_iter()
                .map(crate::app::inventory_ops::YankSource::plain)
                .collect(),
        });
        assert!(matches!(
            route_archive_effect(effect, &mounts, &all_staged, &no_names, &no_dirs),
            ArchiveSink::PassThrough(_)
        ));
    }

    /// A mixed selection extracts only the members, and only the unstaged ones.
    #[test]
    fn only_the_unstaged_members_are_extracted() {
        let mounts = mounts_with(&["a.txt", "b.txt"]);
        let staged = |p: &Path| p == member("b.txt");
        let effect = Effect::Inventory(InventoryOp::Yank {
            sources: vec![
                PathBuf::from("/real/x.txt"),
                member("a.txt"),
                member("b.txt"),
            ]
            .into_iter()
            .map(crate::app::inventory_ops::YankSource::plain)
            .collect(),
        });
        let ArchiveSink::Materialize { members, .. } =
            route_archive_effect(effect, &mounts, &staged, &no_names, &no_dirs)
        else {
            panic!("expected a materialize");
        };
        assert_eq!(members, [member("a.txt")]);
    }

    #[test]
    fn copying_out_of_an_archive_is_a_read() {
        let mounts = mounts_with(&["a.txt"]);
        let effect = Effect::FileOp(FileOp::Copy {
            paths: vec![member("a.txt")],
            dest: PathBuf::from("/home/me"),
        });
        assert!(matches!(
            route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs),
            ArchiveSink::TakeOut(_)
        ));
    }

    /// Copying *into* a container points the op at the staging tree and records
    /// the addition — the bytes have to exist somewhere for the repack to read.
    #[test]
    fn copying_into_an_archive_stages_the_file_and_records_it() {
        let mounts = mounts_with(&["a.txt", "d/keep.txt"]);
        let effect = Effect::FileOp(FileOp::Copy {
            paths: vec![PathBuf::from("/real/x.txt")],
            dest: member("d"),
        });
        let ArchiveSink::RewriteAndRecord { effect, changes } =
            route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs)
        else {
            panic!("a copy in must be staged and recorded");
        };
        let Effect::FileOp(FileOp::Copy { dest, .. }) = *effect else {
            panic!("still a copy");
        };
        assert_eq!(
            dest,
            PathBuf::from("/staging/d"),
            "the copy is redirected into the staging tree"
        );
        assert_eq!(
            changes,
            [PendingChange::Add {
                archive: PathBuf::from("/src/pkg.zip"),
                inner: "d/x.txt".to_string(),
                place: PathBuf::from("d/x.txt"),
            }]
        );
    }

    /// A directory copied in is recorded as ONE addition while the copy writes its
    /// whole subtree into staging, so the repack emitted the bare name and dropped
    /// everything under it — reporting a successful write. The verify pass can't
    /// catch it either: it compares the new archive against the same plan the
    /// children were already missing from.
    #[test]
    fn copying_a_directory_into_an_archive_is_refused() {
        let mounts = mounts_with(&["a.txt", "d/keep.txt"]);
        let is_dir = |p: &Path| p == Path::new("/real/docs");
        let effect = Effect::FileOp(FileOp::Copy {
            paths: vec![PathBuf::from("/real/docs")],
            dest: member("d"),
        });
        let ArchiveSink::Refuse(why) =
            route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &is_dir)
        else {
            panic!("a directory copy-in must be refused, not silently flattened");
        };
        assert!(why.contains("not directories"), "{why}");

        // One directory in the selection is enough — the rest would land while its
        // contents were lost, which is the half-done outcome the refusals avoid.
        let mixed = Effect::FileOp(FileOp::Copy {
            paths: vec![PathBuf::from("/real/x.txt"), PathBuf::from("/real/docs")],
            dest: member("d"),
        });
        assert!(matches!(
            route_archive_effect(mixed, &mounts, &nothing_staged, &no_names, &is_dir),
            ArchiveSink::Refuse(_)
        ));
    }

    /// A directory copied *outside* any archive is an ordinary recursive copy and
    /// is none of this screen's business.
    #[test]
    fn copying_a_directory_outside_an_archive_is_untouched() {
        let mounts = mounts_with(&["a.txt"]);
        let is_dir = |p: &Path| p == Path::new("/real/docs");
        let effect = Effect::FileOp(FileOp::Copy {
            paths: vec![PathBuf::from("/real/docs")],
            dest: PathBuf::from("/home/me"),
        });
        assert!(matches!(
            route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &is_dir),
            ArchiveSink::PassThrough(_)
        ));
    }

    /// Copying a member into the same archive would be a rename dressed as a
    /// copy, with the source's bytes not yet on disk. Two steps, deliberately.
    #[test]
    fn copying_a_member_into_its_own_archive_is_refused() {
        let mounts = mounts_with(&["a.txt", "d/keep.txt"]);
        let effect = Effect::FileOp(FileOp::Copy {
            paths: vec![member("a.txt")],
            dest: member("d"),
        });
        assert!(matches!(
            route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs),
            ArchiveSink::Refuse(_)
        ));
    }

    /// Moving members inside one container is a rename: no bytes move, so it is
    /// recorded rather than performed.
    #[test]
    fn moving_members_within_an_archive_is_recorded_as_a_rename() {
        let mounts = mounts_with(&["a.txt", "d/keep.txt"]);
        let effect = Effect::FileOp(FileOp::Move {
            paths: vec![member("a.txt")],
            dest: member("d"),
        });
        let ArchiveSink::Record(changes) =
            route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs)
        else {
            panic!("a move within the archive is a rename");
        };
        assert_eq!(
            changes,
            [PendingChange::Rename {
                archive: PathBuf::from("/src/pkg.zip"),
                from: "a.txt".to_string(),
                to: "d/a.txt".to_string(),
            }]
        );
    }

    /// Moving across the boundary is a copy plus a delete, with two failure
    /// halves — the user can do both steps and see each land.
    #[test]
    fn moving_across_the_archive_boundary_is_refused() {
        let mounts = mounts_with(&["a.txt"]);
        for effect in [
            Effect::FileOp(FileOp::Move {
                paths: vec![member("a.txt")],
                dest: PathBuf::from("/home/me"),
            }),
            Effect::FileOp(FileOp::Move {
                paths: vec![PathBuf::from("/real/x.txt")],
                dest: member("d"),
            }),
        ] {
            let ArchiveSink::Refuse(why) =
                route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs)
            else {
                panic!("a move across the boundary must be refused");
            };
            assert!(why.contains("copy, then delete"), "{why}");
        }
    }

    /// Deleting a member is an index edit, not a file removal — so it is recorded
    /// against the container rather than sent to the graveyard, and a 500 MB
    /// member can be dropped without ever extracting it.
    #[test]
    fn deleting_a_member_is_recorded_not_unlinked() {
        let mounts = mounts_with(&["a.txt"]);
        let effect = Effect::Graveyard(crate::app::graveyard_ops::GraveyardOp::Archive {
            paths: vec![member("a.txt")],
        });
        let ArchiveSink::Record(changes) =
            route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs)
        else {
            panic!("a member delete must be recorded");
        };
        assert_eq!(
            changes,
            [PendingChange::Delete {
                archive: PathBuf::from("/src/pkg.zip"),
                inner: "a.txt".to_string(),
            }]
        );
    }

    /// A selection spanning both a member and a real file would delete two ways at
    /// once — the graveyard for one, the journal for the other — with different
    /// recovery stories. Refusing beats doing half of each.
    #[test]
    fn a_mixed_delete_selection_is_refused() {
        let mounts = mounts_with(&["a.txt"]);
        let effect = Effect::Graveyard(crate::app::graveyard_ops::GraveyardOp::Archive {
            paths: vec![member("a.txt"), PathBuf::from("/real/x.txt")],
        });
        let ArchiveSink::Refuse(why) =
            route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs)
        else {
            panic!("a mixed selection must be refused");
        };
        assert!(why.contains("not both"), "{why}");
    }

    /// Deleting a real file while an archive happens to be mounted is untouched.
    #[test]
    fn deleting_a_real_file_is_unaffected_by_an_open_mount() {
        let mounts = mounts_with(&["a.txt"]);
        let effect = Effect::Graveyard(crate::app::graveyard_ops::GraveyardOp::Archive {
            paths: vec![PathBuf::from("/real/x.txt")],
        });
        assert!(matches!(
            route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs),
            ArchiveSink::PassThrough(_)
        ));
    }

    /// A listing refresh inside a mount comes from the index; pointing the
    /// directory-reading worker at one would return an empty listing.
    #[test]
    fn a_listing_refresh_inside_a_mount_is_refused() {
        let mounts = mounts_with(&["a.txt"]);
        let effect = Effect::FileOp(FileOp::RefreshListing {
            side: crate::app::state::Side::Left,
            dir: PathBuf::from("/src/pkg.zip"),
            generation: 1,
        });
        assert!(matches!(
            route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs),
            ArchiveSink::Refuse(_)
        ));
    }

    /// Navigating into a mount is the feature working, not something to screen.
    #[test]
    fn changing_directory_into_a_mount_passes_through() {
        let mounts = mounts_with(&["a.txt"]);
        let effect = Effect::ChangeDir {
            path: member("d"),
            focus: None,
            on_ok: None,
            err_prefix: "chdir",
        };
        assert!(matches!(
            route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs),
            ArchiveSink::PassThrough(_)
        ));
    }

    #[test]
    fn rewriting_points_an_effect_at_the_extracted_copies() {
        let mut staged = HashMap::new();
        staged.insert(member("a.txt"), PathBuf::from("/staging/a.txt"));

        let rewritten = rewrite_paths(
            Effect::Inventory(InventoryOp::Yank {
                sources: vec![member("a.txt"), PathBuf::from("/real/x.txt")]
                    .into_iter()
                    .map(crate::app::inventory_ops::YankSource::plain)
                    .collect(),
            }),
            &staged,
        );
        let Effect::Inventory(InventoryOp::Yank { sources }) = rewritten else {
            panic!("shape preserved");
        };
        assert_eq!(
            sources.iter().map(|s| s.read.clone()).collect::<Vec<_>>(),
            [
                PathBuf::from("/staging/a.txt"),
                PathBuf::from("/real/x.txt")
            ],
            "members are redirected to read from staging, real paths left alone"
        );
        assert_eq!(
            sources
                .iter()
                .map(|s| s.record_as.clone())
                .collect::<Vec<_>>(),
            [member("a.txt"), PathBuf::from("/real/x.txt")],
            "and each is still remembered by the path the user sees"
        );
    }

    #[test]
    fn rewriting_preserves_everything_except_the_paths() {
        let mut staged = HashMap::new();
        staged.insert(member("a.txt"), PathBuf::from("/staging/a.txt"));

        let rewritten = rewrite_paths(
            Effect::FileOp(FileOp::Copy {
                paths: vec![member("a.txt")],
                dest: PathBuf::from("/home/me"),
            }),
            &staged,
        );
        let Effect::FileOp(FileOp::Copy { paths, dest }) = rewritten else {
            panic!("shape preserved");
        };
        assert_eq!(paths, [PathBuf::from("/staging/a.txt")]);
        assert_eq!(
            dest,
            PathBuf::from("/home/me"),
            "the destination is untouched"
        );
    }

    #[test]
    fn rewriting_a_pipe_keeps_its_inventory_selection() {
        let staged = HashMap::new();
        let rewritten = rewrite_paths(
            Effect::FileOp(FileOp::PipeContent {
                use_inventory: true,
                inventory_ids: vec!["id-1".to_string()],
                paths: vec![],
            }),
            &staged,
        );
        let Effect::FileOp(FileOp::PipeContent {
            use_inventory,
            inventory_ids,
            ..
        }) = rewritten
        else {
            panic!("shape preserved");
        };
        assert!(use_inventory);
        assert_eq!(inventory_ids, ["id-1"]);
    }

    #[test]
    fn rewriting_leaves_an_unrelated_effect_alone() {
        let staged = HashMap::new();
        let rewritten = rewrite_paths(
            Effect::FileOp(FileOp::OpenSpecialFile {
                path: PathBuf::from("/dev/zero"),
                theme: crate::ui::theme::Theme::default(),
                open_as_rendered: false,
                wrap: None,
                dest: PagerDest::Overlay { scroll: None },
            }),
            &staged,
        );
        let Effect::FileOp(FileOp::OpenSpecialFile { path, .. }) = rewritten else {
            panic!("shape preserved");
        };
        assert_eq!(path, PathBuf::from("/dev/zero"));
    }

    // ── the container itself ─────────────────────────────────────────────

    /// The archive file is a real file: reading it is not a member read, so it
    /// passes straight through however it's named.
    #[test]
    fn reading_the_archive_file_itself_passes_through() {
        let mounts = mounts_with(&["a.txt"]);
        let container = PathBuf::from("/src/pkg.zip");
        for effect in [
            Effect::Inventory(InventoryOp::Yank {
                sources: vec![container.clone()]
                    .into_iter()
                    .map(crate::app::inventory_ops::YankSource::plain)
                    .collect(),
            }),
            Effect::FileOp(FileOp::FileType {
                paths: vec![container.clone()],
            }),
            Effect::FileOp(FileOp::Copy {
                paths: vec![container],
                dest: PathBuf::from("/elsewhere"),
            }),
        ] {
            assert!(
                matches!(
                    route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs),
                    ArchiveSink::PassThrough(_)
                ),
                "a mounted archive is still an ordinary file to read"
            );
        }
    }

    /// Deleting, moving or renaming the archive takes the mount with it — left
    /// behind, it would resolve a future file at that path against a stale index.
    #[test]
    fn an_op_that_takes_the_container_unmounts_it_first() {
        let mounts = mounts_with(&["a.txt"]);
        let container = PathBuf::from("/src/pkg.zip");
        for effect in [
            Effect::Graveyard(crate::app::graveyard_ops::GraveyardOp::Archive {
                paths: vec![container.clone()],
            }),
            Effect::FileOp(FileOp::Move {
                paths: vec![container.clone()],
                dest: PathBuf::from("/elsewhere"),
            }),
            Effect::FileOp(FileOp::RenameEach {
                pairs: vec![(container.clone(), PathBuf::from("/src/renamed.zip"))],
                is_move: true,
            }),
        ] {
            let sink = route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs);
            let ArchiveSink::UnmountFirst { archives, .. } = sink else {
                panic!("expected an unmount, got {sink:?}");
            };
            assert_eq!(archives, std::slice::from_ref(&container));
        }
    }

    /// One is a change to a container, the other a change to what's inside one.
    /// They recover differently, so they aren't done in a single step.
    #[test]
    fn deleting_a_container_and_a_member_together_is_refused() {
        let mounts = mounts_with(&["a.txt"]);
        let sink = route_archive_effect(
            Effect::Graveyard(crate::app::graveyard_ops::GraveyardOp::Archive {
                paths: vec![PathBuf::from("/src/pkg.zip"), member("a.txt")],
            }),
            &mounts,
            &nothing_staged,
            &no_names,
            &no_dirs,
        );
        assert!(matches!(sink, ArchiveSink::Refuse(_)), "got {sink:?}");
    }

    // ── reaching a place inside an unmounted archive ──────────────────────

    /// The predicate the App supplies from the filesystem; here it's a set.
    fn containers(names: &[&str]) -> impl Fn(&Path) -> bool + use<> {
        let set: Vec<PathBuf> = names.iter().map(PathBuf::from).collect();
        move |p: &Path| set.iter().any(|c| c == p)
    }

    #[test]
    fn a_path_inside_an_unmounted_archive_names_the_archive_and_the_way_in() {
        let is_container = containers(&["/src/pkg.zip"]);
        assert_eq!(
            archive_ancestor(Path::new("/src/pkg.zip/a/b.txt"), &is_container),
            Some((PathBuf::from("/src/pkg.zip"), "a/b.txt".to_string()))
        );
        // The archive itself: mount it and land at its root.
        assert_eq!(
            archive_ancestor(Path::new("/src/pkg.zip"), &is_container),
            Some((PathBuf::from("/src/pkg.zip"), String::new()))
        );
    }

    #[test]
    fn an_ordinary_path_names_no_archive() {
        let is_container = containers(&["/src/pkg.zip"]);
        assert_eq!(
            archive_ancestor(Path::new("/src/main.rs"), &is_container),
            None
        );
        assert_eq!(archive_ancestor(Path::new("/src"), &is_container), None);
        // Named like one but not a file on disk — the predicate is what decides.
        assert_eq!(
            archive_ancestor(Path::new("/src/other.zip/a"), &is_container),
            None
        );
    }

    /// With one archive inside another, the deepest owns the path — the same rule
    /// `Mounts::resolve` applies to a live mount.
    #[test]
    fn the_innermost_container_wins() {
        let is_container = containers(&["/src/outer.zip", "/src/outer.zip/inner.zip"]);
        assert_eq!(
            archive_ancestor(Path::new("/src/outer.zip/inner.zip/a.txt"), &is_container),
            Some((
                PathBuf::from("/src/outer.zip/inner.zip"),
                "a.txt".to_string()
            ))
        );
    }

    /// A `..` between the archive and the target names somewhere outside it, so
    /// there is nothing here to mount into.
    #[test]
    fn a_traversing_path_reaches_no_archive() {
        let is_container = containers(&["/src/pkg.zip"]);
        assert_eq!(
            archive_ancestor(Path::new("/src/pkg.zip/../escape"), &is_container),
            None
        );
    }

    /// `p` in an archive has no folder on the disk to restore to. `P` goes to the disk
    /// from there too.
    #[test]
    fn a_restore_into_an_archive_is_refused_and_one_out_of_it_isnt() {
        use crate::app::graveyard_ops::{GraveyardOp, RestoredBy};
        let mounts = mounts_with(&["a.txt"]);
        let to = |dest: &str, by| {
            let entry = Box::new(crate::state::graveyard::Entry {
                id: "id".into(),
                orig_path: PathBuf::from("/real/x.txt"),
                filename: "x.txt".into(),
                kind: crate::state::graveyard::EntryKind::File,
                file_count: 1,
                uncompressed_size: 1,
                compressed_size: 1,
                timestamp: 1,
            });
            let dest = PathBuf::from(dest);
            let effect = Effect::Graveyard(GraveyardOp::Restore { entry, dest, by });
            route_archive_effect(effect, &mounts, &nothing_staged, &no_names, &no_dirs)
        };
        let into = to("/src/pkg.zip", RestoredBy::ToCwd);
        assert!(
            matches!(&into, ArchiveSink::Refuse(why) if why.contains("outside the archive")),
            "{into:?}"
        );
        let out = to("/real", RestoredBy::ToOriginal);
        assert!(matches!(out, ArchiveSink::PassThrough(_)), "{out:?}");
    }
}
