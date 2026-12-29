//! A live mount and the registry of them.
//!
//! A mount is an [`ArchiveIndex`] plus the user's pending changes — no OS
//! handles, so it lives in the Model. Mounts are addressed by the archive file's
//! own path: `/src/pkg.zip` is the root, `/src/pkg.zip/a/b.txt` is a member, and
//! since the archive is a *file*, nothing real can occupy the paths beneath it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::fs::listing::Listing;
use crate::state::private;

pub use super::given::GivenOut;
use super::given::{Given, Owner, Places, fold, folded};
use super::index::{ArchiveEntryKind, ArchiveIndex, IndexEntry};
use super::journal::{Change, Journal, StagedStats};
use super::scan::Capability;
use super::{ArchiveFormat, listing};

/// How many archives stay mounted at once.
///
/// Each holds its index in memory, so the cap is about not accumulating tens of
/// megabytes of entry tables across a long session — the staging bytes are
/// capped separately.
pub const MAX_MOUNTS: usize = 8;

/// A member the user can act on.
///
/// Two things can occupy a path inside a mount, and only one of them is in the
/// index: a member the archive stores, and a file the user brought in, which
/// exists as a journal entry plus bytes in the staging tree until the next
/// write-back. Asking the index alone is how a put file came to list fine but
/// refuse every read, edit and delete with "no such member".
#[derive(Debug)]
pub enum MemberRef<'a> {
    /// Stored in the archive. Its bytes may or may not be staged yet.
    Archived(&'a IndexEntry),
    /// Brought in by the user. There is nothing in the container to extract —
    /// the staging tree holds the only copy, at `rel` under the staging root.
    Added { inner: String, rel: PathBuf },
}

impl MemberRef<'_> {
    /// The member's path in the archive's own namespace — the journal key.
    pub fn inner(&self) -> &str {
        match self {
            Self::Archived(entry) => &entry.inner,
            Self::Added { inner, .. } => inner,
        }
    }

    /// Where its bytes live under the staging root.
    pub fn staging_rel(&self) -> PathBuf {
        match self {
            Self::Archived(entry) => entry.staging_rel(),
            Self::Added { rel, .. } => rel.clone(),
        }
    }
}

/// One mounted archive.
#[derive(Debug)]
pub struct ArchiveMount {
    pub index: ArchiveIndex,
    /// Changes the user has made but not written back.
    pub journal: Journal,
    /// What spyc has put in the staging tree, and what it looked like then.
    pub staged: StagedStats,
    pub capability: Capability,
    /// Notes worth showing the user about how odd this archive is.
    pub warnings: Vec<String>,
    /// Directory holding this mount's extracted bytes.
    pub staging_root: PathBuf,
    /// Monotonic stamp of the last time a column entered this mount, so the
    /// least-recently-used one is the one evicted.
    pub last_used: u64,
    /// How many archives deep this one is: 0 when it's a file on disk, 1 for one
    /// inside that, and so on. Carried rather than derived so a third level can't
    /// read as a second.
    pub depth: usize,
    /// Members handed to an editor, by journal path.
    ///
    /// An edit leaves no journal entry of its own — the evidence is the staged
    /// file's `(size, mtime)` against what spyc recorded. Knowing which members to
    /// look at means the check costs a stat or two per loop wake instead of one
    /// per member, which matters for an archive with 50k of them.
    pub editing: Vec<String>,
    /// Where a member's bytes were once, by a path no record is of now: it was
    /// discarded, or extracted before the archive was last written.
    pub given: GivenOut,
}

impl ArchiveMount {
    /// Where this mount is addressed — its root, and the registry key. Every
    /// member path sits under it.
    pub fn archive(&self) -> &Path {
        &self.index.archive
    }

    /// The file its bytes come out of. Differs from [`Self::archive`] only for a
    /// nested archive, which is read from the staged copy.
    pub fn source(&self) -> &Path {
        self.index.source()
    }

    pub const fn format(&self) -> ArchiveFormat {
        self.index.format
    }

    /// The archive's file name, plus the path within it — the status-bar label.
    pub fn label(&self, inner: &str) -> String {
        listing::mount_label(&self.index, inner)
    }

    /// The rows for a directory inside this mount.
    pub fn listing_for(&self, inner: &str) -> Listing {
        listing::listing_for(&self.index, &self.journal, &self.staged, inner)
    }

    /// The member behind an absolute mount path, resolving through any pending
    /// rename — a row the user is looking at may be displayed somewhere other
    /// than where the archive stores it.
    pub fn entry_at(&self, path: &Path) -> Option<&IndexEntry> {
        let MemberRef::Archived(entry) = self.member_at(path)? else {
            return None;
        };
        Some(entry)
    }

    /// The member behind an absolute mount path, archived **or** merely added.
    ///
    /// The one place that knows those are the two ways a path inside a mount can
    /// be real. Everything that acts on a member goes through this rather than
    /// [`Self::entry_at`], which answers the narrower question "what does the
    /// archive store here?" and is `None` for a file the user brought in.
    pub fn member_at(&self, path: &Path) -> Option<MemberRef<'_>> {
        let shown = self.index.inner_of(path)?;
        if shown.is_empty() {
            // The container itself is not one of its own members.
            return None;
        }
        let inner = self.journal.original_of(&shown);
        let stored = self.index.get(&inner);
        if let Some(entry) = stored.filter(|_| !self.journal.is_deleted(&inner)) {
            return Some(MemberRef::Archived(entry));
        }
        // The name of a removed member can be that of a file brought in since. An
        // addition's bytes stay where they were staged, and a later rename moves
        // none — the same place `plan_repack` reads from.
        let mut added = self.journal.additions();
        let added = added.find(|added| self.journal.effective(added) == shown);
        added.map_or_else(
            || stored.map(MemberRef::Archived),
            |added| {
                Some(MemberRef::Added {
                    rel: self.journal.place_of(added),
                    inner: added.to_string(),
                })
            },
        )
    }

    /// Absolute path of a member's bytes, staged or not yet.
    pub fn bytes_at(&self, path: &Path) -> Option<PathBuf> {
        Some(self.staging_root.join(self.member_at(path)?.staging_rel()))
    }

    /// Absolute staging path for a member's bytes.
    pub fn staging_path(&self, entry: &IndexEntry) -> PathBuf {
        listing::staging_path(&self.staging_root, entry)
    }

    /// Whether the member's bytes are already on disk.
    pub fn is_materialized(&self, entry: &IndexEntry) -> bool {
        self.staging_path(entry).exists()
    }

    pub const fn is_dirty(&self) -> bool {
        self.journal.is_dirty()
    }

    /// Where the bytes of `inner` go under the staging root, a member of the
    /// archive's or one to add.
    pub fn place_of(&self, inner: &str) -> PathBuf {
        let entry = self.index.get(inner);
        entry.map_or_else(|| self.journal.place_of(inner), IndexEntry::staging_rel)
    }

    /// The places in the staging tree that are taken, for files being brought in to
    /// get their own ([`Places::place`]): a member's, extracted or not, an
    /// addition's, and any a program may still save another member at.
    pub fn places(&self) -> Places {
        let mut places = Places::default();
        for entry in &self.index.entries {
            if entry.kind == ArchiveEntryKind::Dir {
                places.hold_folder(&entry.inner);
            } else {
                places.hold(&entry.staging_rel(), Some(&entry.inner));
            }
        }
        for added in self.journal.additions() {
            places.hold(&self.journal.place_of(added), Some(added));
        }
        for rel in self.given.keys() {
            places.hold_for_its_name(rel);
        }
        places
    }

    /// Each file whose bytes aren't at its own name under the staging root, and
    /// where they are.
    pub fn apart(&self) -> Vec<(String, PathBuf)> {
        let added = self.journal.added_apart();
        let added = added.map(|(inner, at)| (inner.to_string(), at.to_path_buf()));
        let mut added: Vec<_> = added.collect();
        added.sort_unstable();
        self.index.apart.iter().cloned().chain(added).collect()
    }

    /// The archived member whose bytes go at `rel` under the staging root.
    pub fn placed_at(&self, rel: &Path) -> Option<&IndexEntry> {
        let inner = super::index::inner_of_staged(rel).to_str()?;
        self.index.get(inner).filter(|e| e.has_bytes_at(rel))
    }

    /// The members at a path given out before that no record is of.
    pub fn unrecorded(&self) -> impl Iterator<Item = &IndexEntry> {
        let at = self.given.keys().filter_map(|rel| self.placed_at(rel));
        at.filter(|entry| !self.staged.contains_key(&entry.inner))
    }

    /// Every path another program may know a member by once the changes are
    /// written, with the name the member has then, or had last.
    pub fn given_out(&self) -> GivenOut {
        let mut renamed: HashSet<&Path> = HashSet::new();
        let mut deleted: HashSet<&Path> = HashSet::new();
        for change in self.journal.changes() {
            match change {
                Change::Renamed { from, .. } => renamed.insert(Path::new(from)),
                Change::Deleted { inner } => deleted.insert(Path::new(inner)),
                _ => continue,
            };
        }
        let mut gone: HashMap<String, Owner> = HashMap::new();
        // Every rename is walked only for a member that has one.
        let mut then = |inner: &str| {
            let of =
                |named: &HashSet<&Path>| Path::new(inner).ancestors().any(|at| named.contains(at));
            let name = if of(&renamed) {
                self.journal.effective(inner)
            } else {
                inner.to_string()
            };
            let known = self.index.get(inner).is_some() || self.journal.is_addition(inner);
            if known && !of(&deleted) {
                return Owner::Here(name);
            }
            let owner = gone.entry(inner.to_string());
            owner.or_insert_with(|| Owner::gone(name)).clone()
        };
        let mut all = GivenOut::new();
        for (rel, given) in &self.given {
            let owner = match &given.owner {
                Owner::Here(inner) => then(inner),
                gone @ Owner::Gone { .. } => gone.clone(),
            };
            let taken = given.taken;
            all.insert(rel.clone(), Given { owner, taken });
        }
        let recorded = self.staged.iter().filter(|(_, stat)| !stat.is_dir);
        let recorded = recorded.map(|(inner, _)| inner);
        // One replaced before it was ever extracted has no record.
        let replaced = self.journal.changes().iter();
        let replaced = replaced.filter_map(|change| match change {
            Change::Replaced { inner } => Some(inner),
            _ => None,
        });
        for inner in recorded.chain(replaced) {
            let (owner, taken) = (then(inner), None);
            all.insert(self.place_of(inner), Given { owner, taken });
        }
        all
    }

    /// Take the file `inner`, brought in and not written, out again. A program
    /// may still save it at its path in the staging tree.
    pub fn forget_addition(&mut self, inner: &str) {
        let owner = Owner::gone(self.journal.effective(inner));
        let at = self.journal.place_of(inner);
        self.journal.forget_addition(inner);
        self.staged.remove(inner);
        for given in self.given.values_mut() {
            if given.owner == Owner::Here(inner.to_string()) {
                given.owner = owner.clone();
            }
        }
        let taken = self.given.get(&at).and_then(|given| given.taken);
        self.given.insert(at, Given { owner, taken });
    }

    /// The member given out at `rel` has gone, and a program saved it since: from
    /// now on it is a file to add, at each path it was given out at. Its name:
    /// the one it had, `last` where nothing else says, if no other has that.
    pub fn bring_back(&mut self, rel: &Path, last: &str) -> String {
        let owner = self.given.get(rel).map(|given| given.owner.clone());
        if let Some(Owner::Here(inner)) = owner {
            return inner;
        }
        let last = owner.as_ref().map_or(last, Owner::name);
        let name = self.free_name(last, owner.as_ref());
        for given in self.given.values_mut() {
            if Some(&given.owner) == owner.as_ref() {
                given.owner = Owner::Here(name.clone());
            }
        }
        name
    }

    /// `last`, or the first of `last-2`, `last-3` and so on that no member
    /// has, had before the pending changes, or is to have, and whose place in the
    /// staging tree is given out for none but `owner`.
    fn free_name(&self, last: &str, owner: Option<&Owner>) -> String {
        let journal = &self.journal;
        let mut taken: HashSet<String> = HashSet::new();
        let members = self.index.entries.iter().map(|e| e.inner.as_str());
        for inner in members.chain(journal.additions()) {
            taken.insert(fold(inner));
            taken.insert(fold(&journal.effective(inner)));
        }
        for (rel, given) in &self.given {
            if Some(&given.owner) != owner {
                taken.insert(folded(rel));
                if !given.owner.is_gone() {
                    taken.insert(fold(given.owner.name()));
                }
            }
        }
        // A folder it was in may have gone, or be a file's name now.
        let in_folder = (Path::new(last).ancestors().skip(1))
            .filter_map(Path::to_str)
            .filter(|at| !at.is_empty())
            .all(|at| {
                let file = self
                    .index
                    .get(at)
                    .is_some_and(|e| e.kind != ArchiveEntryKind::Dir);
                !file && !journal.is_addition(at) && !journal.is_deleted(at)
            });
        let base = if in_folder {
            last
        } else {
            last.rsplit_once('/').map_or(last, |(_, name)| name)
        };
        let is_free = |name: &String| {
            let at = Path::new(name);
            let own = self.given.get(at).is_some_and(|g| Some(&g.owner) == owner);
            !taken.contains(&fold(name))
                && !journal.is_deleted(name)
                && (own || private::look(&self.staging_root.join(at)).is_err())
        };
        let (mut name, mut n) = (base.to_string(), 1);
        while !is_free(&name) {
            n += 1;
            name = numbered(base, n);
        }
        name
    }
}

/// `name` with `-n` before its extension.
fn numbered(name: &str, n: u32) -> String {
    let (folder, file) = name
        .rsplit_once('/')
        .map_or(("", name), |(dir, file)| (dir, file));
    let file = Path::new(file);
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let extension = file
        .extension()
        .map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
    let slash = if folder.is_empty() { "" } else { "/" };
    format!("{folder}{slash}{stem}-{n}{extension}")
}

/// The mounted archives, newest activity last.
#[derive(Debug, Default)]
pub struct Mounts {
    live: Vec<ArchiveMount>,
    /// Staging trees left behind by a mount dropped mid-session, still owed a
    /// removal at teardown.
    orphaned: Vec<PathBuf>,
    /// Of each archive whose mount was dropped to read it again after a write,
    /// the paths its members were known by, for the mount that read makes.
    given: HashMap<PathBuf, GivenOut>,
    /// The archives being read again after a write. No mount is of one, though a
    /// column in it stays there.
    reading_again: HashSet<PathBuf>,
    tick: u64,
}

impl Mounts {
    pub const fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    pub const fn len(&self) -> usize {
        self.live.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &ArchiveMount> {
        self.live.iter()
    }

    /// The mount containing `path`, with the inner path within it.
    ///
    /// Prefers the **longest** matching archive path, so a mount nested inside
    /// another resolves to the inner one rather than whichever was registered
    /// first.
    pub fn resolve(&self, path: &Path) -> Option<(&ArchiveMount, String)> {
        self.live
            .iter()
            .filter_map(|m| m.index.inner_of(path).map(|inner| (m, inner)))
            .max_by_key(|(m, _)| m.archive().as_os_str().len())
    }

    /// Whether `path` is at or inside any mount.
    ///
    /// True for the archive file itself, which is what makes it a valid
    /// *destination* — putting a file into `pkg.zip` means its root directory.
    /// Asking "is this a member?" is [`Self::holds_member`].
    pub fn contains(&self, path: &Path) -> bool {
        self.resolve(path).is_some()
    }

    /// The nearest directory to `dir` a process can start in: `dir` itself
    /// outside every archive, else the one holding the outermost, since a path
    /// inside one names no directory on disk.
    pub fn real_dir<'a>(&self, dir: &'a Path) -> &'a Path {
        let mut dir = dir;
        while (self.contains(dir) || self.is_reading_again(dir))
            && let Some(parent) = dir.parent()
        {
            dir = parent;
        }
        dir
    }

    /// The mount `path` is a **member** of, excluding the mount root.
    ///
    /// A mounted archive is still an ordinary file where it lives: it can be
    /// entered, yanked, copied, renamed and deleted like any other. Treating it
    /// as a member of itself asks the index for the entry named `""`, which is
    /// how re-entering a mounted archive once failed with "no such member".
    pub fn member_of(&self, path: &Path) -> Option<(&ArchiveMount, String)> {
        self.resolve(path).filter(|(_, inner)| !inner.is_empty())
    }

    /// Whether `path` names a member inside a mount, rather than a container.
    pub fn holds_member(&self, path: &Path) -> bool {
        self.member_of(path).is_some()
    }

    /// The mount that lists `path`, with its path in it. An open archive in another
    /// is listed there, and [`Self::member_of`] doesn't say so.
    pub fn lister_of(&self, path: &Path) -> Option<(&ArchiveMount, String)> {
        self.live
            .iter()
            .filter_map(|m| m.index.inner_of(path).map(|inner| (m, inner)))
            .filter(|(_, inner)| !inner.is_empty())
            .max_by_key(|(m, _)| m.archive().as_os_str().len())
    }

    /// Whether `path` is listed in a mount, open archive or not.
    pub fn lists(&self, path: &Path) -> bool {
        self.lister_of(path).is_some()
    }

    pub fn get(&self, archive: &Path) -> Option<&ArchiveMount> {
        self.live.iter().find(|m| m.archive() == archive)
    }

    pub fn get_mut(&mut self, archive: &Path) -> Option<&mut ArchiveMount> {
        self.live.iter_mut().find(|m| m.archive() == archive)
    }

    /// Mark a mount as just used, which is what keeps it off the eviction block.
    pub fn touch(&mut self, archive: &Path) {
        self.tick += 1;
        let tick = self.tick;
        if let Some(m) = self.get_mut(archive) {
            m.last_used = tick;
        }
    }

    /// Register a mount, evicting the least-recently-used ones past
    /// [`MAX_MOUNTS`]. Returns the staging roots of everything evicted, for the
    /// caller to clean up.
    ///
    /// `protected` names archives a column is currently inside, or that carry
    /// unwritten changes — evicting either would pull the ground out from under
    /// the user, so they're never candidates however old they are. Nor is `mount`
    /// itself, or one that another is inside: that one is read from it, and
    /// written into it.
    pub fn insert(&mut self, mount: ArchiveMount, protected: &[PathBuf]) -> Vec<PathBuf> {
        self.tick += 1;
        let mut mount = mount;
        mount.last_used = self.tick;
        self.reading_again.remove(mount.archive());
        if let Some(given) = self.given.remove(mount.archive()) {
            mount.given = given;
            let recorded: Vec<PathBuf> = (mount.given.keys())
                .filter(|rel| {
                    let entry = mount.placed_at(rel);
                    entry.is_some_and(|e| mount.staged.contains_key(&e.inner))
                })
                .cloned()
                .collect();
            for rel in recorded {
                mount.given.remove(&rel);
            }
        }
        // Re-mounting an archive replaces its entry rather than duplicating it.
        if let Some(pos) = self
            .live
            .iter()
            .position(|m| m.archive() == mount.archive())
        {
            let old = std::mem::replace(&mut self.live[pos], mount);
            return if old.staging_root == self.live[pos].staging_root {
                Vec::new()
            } else {
                vec![old.staging_root]
            };
        }
        let opened = mount.archive().to_path_buf();
        self.live.push(mount);

        let mut evicted = Vec::new();
        while self.live.len() > MAX_MOUNTS {
            let victim = self
                .live
                .iter()
                .enumerate()
                .filter(|(_, m)| m.archive() != opened && !self.has_one_inside(m))
                .filter(|(_, m)| !protected.iter().any(|p| p == m.archive()) && !m.is_dirty())
                .min_by_key(|(_, m)| m.last_used)
                .map(|(i, _)| i);
            match victim {
                Some(i) => evicted.push(self.live.remove(i).staging_root),
                // Everything is in use or dirty: hold them all rather than
                // discard state the user still needs.
                None => break,
            }
        }
        evicted
    }

    /// Whether an archive inside `outer` is mounted, at any depth.
    fn has_one_inside(&self, outer: &ArchiveMount) -> bool {
        let mut mounts = self.live.iter().map(ArchiveMount::archive);
        mounts.any(|m| m != outer.archive() && m.starts_with(outer.archive()))
    }

    /// Drop a mount, returning its staging root to clean up.
    pub fn remove(&mut self, archive: &Path) -> Option<PathBuf> {
        self.take(archive).map(|mount| mount.staging_root)
    }

    /// Drop a mount, handing it back.
    pub fn take(&mut self, archive: &Path) -> Option<ArchiveMount> {
        let pos = self.live.iter().position(|m| m.archive() == archive)?;
        Some(self.live.remove(pos))
    }

    /// Drop the mount of an archive that was written, to read it again, handing it
    /// back with every path given out for its members in `given`: the mount
    /// that read makes has them too.
    pub fn take_to_read_again(&mut self, archive: &Path) -> Option<ArchiveMount> {
        let mut mount = self.take(archive)?;
        mount.given = mount.given_out();
        self.given
            .insert(archive.to_path_buf(), mount.given.clone());
        self.reading_again.insert(archive.to_path_buf());
        Some(mount)
    }

    /// Whether `path` is at or inside an archive being read again after a write.
    pub fn is_reading_again(&self, path: &Path) -> bool {
        self.reading_again.iter().any(|at| path.starts_with(at))
    }

    /// The archive being read again after a write that `path` is at or inside, the
    /// innermost of several; `None` for a path in an open one inside it.
    pub fn read_again_at(&self, path: &Path) -> Option<&Path> {
        let at = self.reading_again.iter().filter(|at| path.starts_with(at));
        let at = at.max_by_key(|at| at.as_os_str().len())?;
        let open = self.resolve(path);
        (!open.is_some_and(|(mount, _)| mount.archive().starts_with(at))).then_some(at.as_path())
    }

    /// The paths its members were known by, of an `archive` written and with no
    /// mount since.
    pub fn given_before(&self, archive: &Path) -> GivenOut {
        self.given.get(archive).cloned().unwrap_or_default()
    }

    /// The read of `archive` after its write ended, with a mount or without.
    pub fn end_reading_again(&mut self, archive: &Path) {
        self.reading_again.remove(archive);
    }

    /// Hand back a staging root whose mount is gone but which nobody has removed
    /// yet, so teardown still gets to it.
    ///
    /// The caller that drops a mount can't always emit the removal itself — the
    /// effect screen returns one effect, and it's the user's.
    pub fn defer_cleanup(&mut self, root: PathBuf) {
        self.orphaned.push(root);
    }

    /// Whether `root` was handed back by [`Self::defer_cleanup`]. It is the caller's
    /// to clean from then on.
    pub fn take_cleanup(&mut self, root: &Path) -> bool {
        let before = self.orphaned.len();
        self.orphaned.retain(|left| left != root);
        self.orphaned.len() < before
    }

    /// Drop every mount, returning all staging roots — the quit path.
    pub fn drain_all(&mut self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = self.live.drain(..).map(|m| m.staging_root).collect();
        roots.append(&mut self.orphaned);
        roots
    }

    pub fn dirty_count(&self) -> usize {
        self.live.iter().filter(|m| m.is_dirty()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::index::{Draft, IndexBuilder, Locator};

    fn mount_at(archive: &str, members: &[&str]) -> ArchiveMount {
        let mut b = IndexBuilder::new(1000);
        for (i, name) in members.iter().enumerate() {
            b.push(name, Draft::file(1, Locator::Zip { index: i }));
        }
        let (index, _) = b.finish(PathBuf::from(archive), ArchiveFormat::Zip, 10);
        ArchiveMount {
            index,
            journal: Journal::default(),
            staged: StagedStats::new(),
            capability: Capability::ReadWrite,
            warnings: Vec::new(),
            staging_root: PathBuf::from(format!("/staging/{}", archive.replace('/', "_"))),
            last_used: 0,
            depth: 0,
            editing: Vec::new(),
            given: crate::archive::mount::GivenOut::new(),
        }
    }

    #[test]
    fn a_path_inside_a_mount_resolves_to_its_inner_path() {
        let mut mounts = Mounts::default();
        mounts.insert(mount_at("/src/pkg.zip", &["a/b.txt"]), &[]);

        let (m, inner) = mounts.resolve(Path::new("/src/pkg.zip/a/b.txt")).unwrap();
        assert_eq!(m.archive(), Path::new("/src/pkg.zip"));
        assert_eq!(inner, "a/b.txt");

        let (_, root) = mounts.resolve(Path::new("/src/pkg.zip")).unwrap();
        assert_eq!(root, "", "the archive's own path is the mount root");
    }

    /// A container is not a member of itself. Conflating the two asks the index
    /// for the entry named `""`, which is how re-entering a mounted archive once
    /// failed with "no such member" — and it's why a mounted `pkg.zip` can still
    /// be yanked, copied, renamed and deleted like the file it is.
    #[test]
    fn a_mount_root_is_not_one_of_its_own_members() {
        let mut mounts = Mounts::default();
        mounts.insert(mount_at("/src/pkg.zip", &["a/b.txt"]), &[]);

        let root = Path::new("/src/pkg.zip");
        assert!(mounts.contains(root), "the root is at a mount");
        assert!(!mounts.holds_member(root), "but it is not a member");
        assert!(mounts.member_of(root).is_none());

        let member = Path::new("/src/pkg.zip/a/b.txt");
        assert!(mounts.holds_member(member));
        assert_eq!(
            mounts.member_of(member).map(|(_, inner)| inner),
            Some("a/b.txt".to_string())
        );
    }

    /// No mount is of an archive being read again after a write, and a path in it
    /// is no directory on disk still: a program is started in the one it is in.
    #[test]
    fn a_program_starts_beside_an_archive_being_read_again() {
        let mut mounts = Mounts::default();
        mounts.insert(mount_at("/src/pkg.zip", &["d/a.txt"]), &[]);
        let archive = Path::new("/src/pkg.zip");
        let folder = archive.join("d");
        assert!(mounts.take_to_read_again(archive).is_some());
        assert_eq!(mounts.real_dir(&folder), Path::new("/src"));
        mounts.end_reading_again(archive);
        assert_eq!(mounts.real_dir(&folder), folder, "it is no archive's now");
    }

    /// A staging tree handed over when its mount was dropped mid-session is still
    /// owed a removal, so teardown has to hand it back.
    #[test]
    fn a_deferred_staging_tree_is_still_returned_at_teardown() {
        let mut mounts = Mounts::default();
        mounts.insert(mount_at("/src/pkg.zip", &["a.txt"]), &[]);
        let orphan = mounts.remove(Path::new("/src/pkg.zip")).unwrap();
        mounts.defer_cleanup(orphan.clone());

        assert_eq!(mounts.drain_all(), vec![orphan]);
    }

    /// A file the user put in is a member the moment it's recorded — not only
    /// once it's been written back. The index doesn't know it, which is why
    /// `entry_at` alone left every read, edit and delete of a put file refusing
    /// with "no such member".
    #[test]
    fn a_pending_addition_is_a_member_the_index_never_heard_of() {
        let mut mounts = Mounts::default();
        mounts.insert(mount_at("/src/pkg.zip", &["a.txt"]), &[]);
        let m = mounts.get_mut(Path::new("/src/pkg.zip")).unwrap();
        m.journal.add("brought.txt");

        let added = Path::new("/src/pkg.zip/brought.txt");
        assert!(
            m.entry_at(added).is_none(),
            "the archive stores nothing there"
        );
        let member = m.member_at(added).expect("but it is still a member");
        assert!(matches!(member, MemberRef::Added { .. }));
        assert_eq!(member.inner(), "brought.txt");
        assert_eq!(
            m.bytes_at(added),
            Some(PathBuf::from("/staging/_src_pkg.zip/brought.txt")),
            "its bytes are the staged copy the put wrote"
        );
    }

    /// A rename moves no bytes, so a renamed addition still reads from where it
    /// was staged — the same path `plan_repack` takes it from.
    #[test]
    fn a_renamed_addition_still_resolves_to_its_original_staged_bytes() {
        let mut mounts = Mounts::default();
        mounts.insert(mount_at("/src/pkg.zip", &["a.txt"]), &[]);
        let m = mounts.get_mut(Path::new("/src/pkg.zip")).unwrap();
        m.journal.add("brought.txt");
        m.journal.rename("brought.txt", "renamed.txt");

        let member = m
            .member_at(Path::new("/src/pkg.zip/renamed.txt"))
            .expect("addressed by the name it shows under");
        assert_eq!(
            member.inner(),
            "brought.txt",
            "keyed in the archive's namespace"
        );
        assert_eq!(member.staging_rel(), PathBuf::from("brought.txt"));
    }

    #[test]
    fn an_archived_member_resolves_to_its_index_entry() {
        let mut mounts = Mounts::default();
        mounts.insert(mount_at("/src/pkg.zip", &["a/b.txt"]), &[]);
        let m = mounts.get(Path::new("/src/pkg.zip")).unwrap();
        let member = m.member_at(Path::new("/src/pkg.zip/a/b.txt")).unwrap();
        assert!(matches!(member, MemberRef::Archived(_)));
        assert_eq!(member.inner(), "a/b.txt");
        // The container itself resolves to no member, added or archived.
        assert!(m.member_at(Path::new("/src/pkg.zip")).is_none());
    }

    #[test]
    fn a_path_outside_every_mount_resolves_to_nothing() {
        let mut mounts = Mounts::default();
        mounts.insert(mount_at("/src/pkg.zip", &["a.txt"]), &[]);
        assert!(mounts.resolve(Path::new("/src/other.zip/a")).is_none());
        assert!(mounts.resolve(Path::new("/src")).is_none());
        assert!(!mounts.contains(Path::new("/etc/passwd")));
    }

    /// An archive mounted inside another mount's staging tree must resolve to
    /// the inner one, or entering it would list the outer archive's members.
    #[test]
    fn the_longest_matching_mount_wins() {
        let mut mounts = Mounts::default();
        mounts.insert(mount_at("/a.zip", &["inner.zip"]), &[]);
        mounts.insert(mount_at("/a.zip/inner.zip", &["deep.txt"]), &[]);

        let (m, inner) = mounts
            .resolve(Path::new("/a.zip/inner.zip/deep.txt"))
            .unwrap();
        assert_eq!(m.archive(), Path::new("/a.zip/inner.zip"));
        assert_eq!(inner, "deep.txt");
    }

    #[test]
    fn re_mounting_replaces_rather_than_duplicates() {
        let mut mounts = Mounts::default();
        mounts.insert(mount_at("/a.zip", &["one.txt"]), &[]);
        mounts.insert(mount_at("/a.zip", &["one.txt", "two.txt"]), &[]);
        assert_eq!(mounts.len(), 1);
        assert_eq!(
            mounts.get(Path::new("/a.zip")).unwrap().index.entries.len(),
            2
        );
    }

    #[test]
    fn the_least_recently_used_mount_is_evicted_past_the_cap() {
        let mut mounts = Mounts::default();
        for i in 0..MAX_MOUNTS {
            mounts.insert(mount_at(&format!("/a{i}.zip"), &["f.txt"]), &[]);
        }
        // Re-enter the oldest so it is no longer the eviction candidate.
        mounts.touch(Path::new("/a0.zip"));

        let evicted = mounts.insert(mount_at("/new.zip", &["f.txt"]), &[]);
        assert_eq!(mounts.len(), MAX_MOUNTS);
        assert_eq!(evicted.len(), 1);
        assert!(
            mounts.get(Path::new("/a0.zip")).is_some(),
            "recently used, kept"
        );
        assert!(
            mounts.get(Path::new("/a1.zip")).is_none(),
            "oldest, evicted"
        );
        assert!(
            evicted[0].to_string_lossy().contains("a1.zip"),
            "the evicted staging root comes back for cleanup: {evicted:?}"
        );
    }

    /// An inner archive is read from the outer one's extracted copy, so an outer one
    /// goes only once nothing in it is open, whichever was used last.
    #[test]
    fn an_archive_with_an_open_one_inside_it_is_never_evicted() {
        let deep = ["/t.zip", "/t.zip/m.zip", "/t.zip/m.zip/b.zip"];
        for last in deep {
            let mut mounts = Mounts::default();
            for at in deep {
                mounts.insert(mount_at(at, &["f.txt"]), &[]);
            }
            mounts.touch(Path::new(last));
            for i in 0..MAX_MOUNTS {
                mounts.insert(mount_at(&format!("/a{i}.zip"), &["f.txt"]), &[]);
                let open = deep.map(|at| mounts.get(Path::new(at)).is_some());
                assert!(open.is_sorted_by(|outer, inner| outer >= inner), "{open:?}");
                assert!(mounts.len() <= MAX_MOUNTS);
            }
            assert!(
                mounts.get(Path::new(deep[0])).is_none(),
                "they go in the end"
            );
        }
    }

    /// Once nothing keeps them, archives inside others go with the ones they are in
    /// in one opening.
    #[test]
    fn nested_archives_nothing_keeps_go_down_to_the_cap_at_once() {
        let mut mounts = Mounts::default();
        let deep: Vec<PathBuf> = (0..5)
            .flat_map(|i| {
                let top = PathBuf::from(format!("/t{i}.zip"));
                let middle = top.join("m.zip");
                let inner = middle.join("b.zip");
                [top, middle, inner]
            })
            .collect();
        for at in &deep {
            mounts.insert(mount_at(at.to_str().unwrap(), &["f.txt"]), &deep);
        }
        assert_eq!(mounts.len(), deep.len(), "premise");
        mounts.insert(mount_at("/new.zip", &["f.txt"]), &[]);
        assert_eq!(mounts.len(), MAX_MOUNTS);
        for at in mounts.iter().map(ArchiveMount::archive) {
            let above = at.parent().unwrap();
            assert!(
                above == Path::new("/") || mounts.get(above).is_some(),
                "{at:?}"
            );
        }
    }

    /// Evicting the archive a column is standing in would strand it, and
    /// evicting a dirty one would silently discard the user's edits.
    #[test]
    fn a_mount_in_use_or_dirty_is_never_evicted() {
        let mut mounts = Mounts::default();
        let protected = vec![PathBuf::from("/a0.zip")];
        for i in 0..MAX_MOUNTS {
            mounts.insert(mount_at(&format!("/a{i}.zip"), &["f.txt"]), &protected);
        }
        mounts
            .get_mut(Path::new("/a1.zip"))
            .unwrap()
            .journal
            .delete("f.txt");

        mounts.insert(mount_at("/new.zip", &["f.txt"]), &protected);
        assert!(mounts.get(Path::new("/a0.zip")).is_some(), "in use");
        assert!(mounts.get(Path::new("/a1.zip")).is_some(), "dirty");
        assert!(
            mounts.get(Path::new("/a2.zip")).is_none(),
            "the next oldest goes"
        );
        assert_eq!(mounts.dirty_count(), 1);
    }

    /// With every mount pinned there is nothing safe to evict, so the cap gives
    /// way rather than dropping state the user still needs.
    #[test]
    fn the_cap_yields_when_nothing_can_be_evicted() {
        let mut mounts = Mounts::default();
        let protected: Vec<PathBuf> = (0..=MAX_MOUNTS)
            .map(|i| PathBuf::from(format!("/a{i}.zip")))
            .collect();
        for i in 0..=MAX_MOUNTS {
            mounts.insert(mount_at(&format!("/a{i}.zip"), &["f.txt"]), &protected);
        }
        assert_eq!(mounts.len(), MAX_MOUNTS + 1);
    }

    #[test]
    fn removing_and_draining_hand_back_the_staging_roots() {
        let mut mounts = Mounts::default();
        mounts.insert(mount_at("/a.zip", &["f.txt"]), &[]);
        mounts.insert(mount_at("/b.zip", &["f.txt"]), &[]);

        let root = mounts.remove(Path::new("/a.zip")).unwrap();
        assert!(root.to_string_lossy().contains("a.zip"));
        assert_eq!(mounts.len(), 1);

        assert_eq!(mounts.drain_all().len(), 1);
        assert!(mounts.is_empty());
    }

    #[test]
    fn an_entry_is_found_through_a_pending_rename() {
        let mut mounts = Mounts::default();
        mounts.insert(mount_at("/a.zip", &["src/main.rs"]), &[]);
        let m = mounts.get_mut(Path::new("/a.zip")).unwrap();
        m.journal.rename("src", "source");

        let entry = m
            .entry_at(Path::new("/a.zip/source/main.rs"))
            .expect("the displayed path resolves back to the stored member");
        assert_eq!(entry.inner, "src/main.rs");
    }
}
