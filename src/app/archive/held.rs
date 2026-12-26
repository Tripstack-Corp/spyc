//! The changed copies of an archive's members between its write and the end of
//! the re-read that follows. The re-read moves each aside ([`ReadBack::hold_copies`])
//! before it empties the staging tree, and puts back those whose bytes the
//! archive now has ([`ReadBack::put_back_carried`]). The rest wait for the
//! mount.
//!
//! Until then they are in no journal. A spyc that ends meanwhile, or whose
//! re-read failed, counts them among its unwritten changes, and one that is
//! killed leaves them to the next start's sweep ([`keep_aside`]). A note beside
//! the folder they are in names each, with the SHA-256 the write took for its
//! member, so that the sweep keeps what the archive doesn't have and no more.
//! The staging tree's own list goes once every copy is moved, not before.
//!
//! Another program can save a member at any moment of the read, over a copy the
//! read is about to put there. So nothing is put over a file: what is found in
//! the tree as it is emptied, and as the extracted members take its place, is
//! held with the rest ([`ReadBack::empty_tree`], [`ReadBack::fill`]), and all
//! of it is compared with the archive at once. What is saved after that is found
//! by [`Tree`], and stays there to be pending in the mount. When no mount comes,
//! the read having failed or spyc ending, it is held too
//! ([`ReadBack::hold_saved`]). Each tree that goes is moved out of its place and
//! looked at once more there; until that is done a list beside it says which of
//! its files are spyc's own, for the start after a kill ([`list_files`]).
//!
//! The worker that reads and the loop share a [`ReadBack`]: whichever needs
//! the copies held first moves them, and what the loop takes as spyc ends, the
//! worker no longer touches.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use anyhow::Context as _;

use super::extracted::{Extracted, Tree, files_under, list_files, unlist};
use super::kept::{self, NOTED, beside, file_state, note_of};
use super::{on_disk_stats, sibling_of};
use crate::archive::Change;
use crate::archive::given::{Given, GivenOut};
use crate::archive::index::{ArchiveIndex, IndexEntry, inner_of_staged};
use crate::archive::journal::{Journal, StagedStat, StagedStats};
use crate::archive::read::print::Origin;
use crate::archive::write::{Sums, sum_at};
use crate::state::private;

/// What the folder of an archive's held copies is called, after its staging
/// tree's name.
const HELD: &str = "held";

/// What the folder a re-read extracts to is called, after the staging tree's
/// name, until it takes that one's place.
const NEW: &str = "new";

/// How often [`ReadBack::fill`] tries again when another program saves in the
/// tree's place just before the extracted members take it.
const FILL_TRIES: u32 = 100;

/// What the name of a held copy is followed by once a later save of the same
/// file is held too.
const EARLIER: &str = ".earlier";

/// The note beside that folder ([`Aside`]).
const NOTE: &str = ".note";

/// An archive's changed copies, moved aside: the archive, and each copy.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Aside {
    archive: PathBuf,
    copies: Vec<HeldCopy>,
}

/// A copy moved aside.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HeldCopy {
    /// Its path in the written archive.
    pub inner: String,
    /// Its path under the folder it is held in.
    pub rel: PathBuf,
    /// Whether the archive has no such member.
    added: bool,
    /// The SHA-256 of what the archive has for it, where that is known.
    sum: Option<Vec<u8>>,
    /// Whether a later save of the same file is held too.
    #[serde(skip)]
    pub earlier: bool,
    /// Whether it is of a member that has gone, whose name `inner` was: one that
    /// has it now is another.
    #[serde(skip)]
    pub gone: bool,
}

/// The copies held aside, and the folder they are in.
#[derive(Debug)]
pub struct Held {
    pub root: PathBuf,
    pub copies: Vec<HeldCopy>,
}

/// What a write's re-read needs to tell a changed copy from an untouched one:
/// the written mount's index and changes, its copies' stats as the write was
/// planned from them and as spyc last recorded them, the members an editor
/// has, what the write took for each member, and where each was extracted.
#[derive(Debug)]
pub struct LateEdits {
    pub index: ArchiveIndex,
    pub journal: Journal,
    pub planned: StagedStats,
    pub recorded: StagedStats,
    pub editing: Vec<String>,
    pub sums: Sums,
    /// The paths its members were known by, with the names they have now.
    pub given: GivenOut,
}

/// An archive being read again after its write, from the write's landing until
/// the mount has its late edits back (`Runtime::archive_held`).
#[derive(Debug)]
pub struct ReadBack {
    /// The written mount's staging tree, and the new one's: they are at one
    /// path.
    staging: PathBuf,
    archive: PathBuf,
    /// Locked before `tree` by whoever needs both.
    copies: Mutex<Copies>,
    /// The new tree, from when it is empty until the mount has it.
    tree: Mutex<Option<Tree>>,
}

#[derive(Debug)]
struct Copies {
    /// What tells a changed copy in the old tree, and which member a file saved
    /// in the new one is of, until the extracted members are there.
    late: Option<Box<LateEdits>>,
    /// Whether the changed copies were moved aside.
    moved: bool,
    held: Option<Held>,
}

impl ReadBack {
    pub fn of_write(staging: PathBuf, late: LateEdits) -> Self {
        Self {
            staging,
            archive: late.index.archive.clone(),
            copies: Mutex::new(Copies {
                late: Some(Box::new(late)),
                moved: false,
                held: None,
            }),
            tree: Mutex::new(None),
        }
    }

    fn tree(&self) -> MutexGuard<'_, Option<Tree>> {
        self.tree.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take the old tree away, its changed copies held, and start the new one,
    /// with the folders the old one had for a save to find. Returns the folder
    /// beside it to extract the members to, for [`Self::fill`].
    pub fn empty_tree(&self) -> PathBuf {
        let mut copies = self.holding();
        let Copies { late, held, .. } = &mut *copies;
        let saved = |old: &Path| {
            let late = late.as_deref();
            late.map_or_else(Vec::new, |late| changed_copies(late, old))
        };
        let known = late.as_deref().map_or_default(known_files);
        let gone = self.take_tree(held, &known, &saved);
        *self.tree() = Some(Tree::start(self.staging.clone(), self.archive.clone()));
        if let Some(late) = late {
            make_folders(late, &self.staging);
        }
        drop(copies);
        if let Some(gone) = gone {
            do_away(&gone);
        }
        sibling_of(&self.staging, NEW).expect("a staging tree has a name")
    }

    /// The archive is read as `index`, and its members `extracted` to the folder
    /// `fresh`: put that in the staging tree's place, what was saved there
    /// meanwhile held first. They are listed before they are there: a file that
    /// isn't as its line says is a save.
    pub fn fill(
        &self,
        fresh: &Path,
        index: &ArchiveIndex,
        extracted: &Extracted,
    ) -> anyhow::Result<()> {
        let mut copies = self.holding();
        let mut slot = self.tree();
        let tree = slot.as_mut().context("spyc is ending")?;
        let Copies { late, held, .. } = &mut *copies;
        let saved =
            |tree: &Tree, at: &Path| as_changes(tree.saved_in(at), late.as_deref(), Some(index));
        let early = saved(tree, &self.staging);
        anyhow::ensure!(
            hold_more(held, &self.archive, &self.staging, &self.staging, early),
            "what was saved in {} can't be moved aside",
            self.staging.display()
        );
        for (rel, stat) in extracted {
            tree.put(rel, *stat);
        }
        private::make_dir(fresh).with_context(|| format!("creating {}", fresh.display()))?;
        let mut tries = 0;
        loop {
            if let Some(gone) = self.take_tree(held, tree.files(), &|at| saved(tree, at)) {
                move_others(&gone, fresh);
                do_away(&gone);
            }
            // Not over a folder that another program made there since.
            match private::rename(fresh, &self.staging) {
                Ok(()) => break,
                Err(e) if tries == FILL_TRIES => {
                    return Err(e).with_context(|| format!("filling {}", self.staging.display()));
                }
                Err(_) => tries += 1,
            }
        }
        *late = None;
        drop(slot);
        drop(copies);
        Ok(())
    }

    /// Move the staging tree out of its path, and hold the changes `saved` finds
    /// in it then: those since it was looked at in its place. Its files as spyc
    /// has them, `known`, are listed beside it first, so that a spyc killed
    /// before it looked leaves them to the next start. Returns where it went, for
    /// the caller to [`do_away`] with.
    fn take_tree(
        &self,
        held: &mut Option<Held>,
        known: &Extracted,
        saved: &dyn Fn(&Path) -> Vec<HeldCopy>,
    ) -> Option<PathBuf> {
        let aside = sibling_of(&self.staging, "gone")?;
        list_files(&aside, &self.archive, known);
        let gone = match private::rename(&self.staging, &aside) {
            Ok(()) => aside,
            Err(e) => {
                unlist(&aside);
                if e.kind() == std::io::ErrorKind::NotFound {
                    return None;
                }
                self.staging.clone()
            }
        };
        #[cfg(test)]
        crate::app::archive_ops::moments::reach("archive.aside");
        let mut later = saved(&gone);
        later.retain(|copy| private::look(&gone.join(&copy.rel)).is_ok());
        if !hold_more(held, &self.archive, &self.staging, &gone, later) {
            // The next start keeps what is there.
            if let Some(left) = sibling_of(&self.staging, HELD)
                && private::rename(&gone, &left).is_ok()
            {
                unlist(&gone);
            }
            return None;
        }
        if gone == self.staging {
            let _ = private::remove_tree(&gone);
            return None;
        }
        Some(gone)
    }

    /// spyc puts the file `rel` in the new tree, as `stat` has it.
    pub fn put(&self, rel: &Path, stat: StagedStat) {
        if let Some(tree) = self.tree().as_mut() {
            tree.put(rel, stat);
        }
    }

    /// The mount has the new tree, and its journal what was saved there.
    pub fn end_tree(&self) {
        let tree = self.tree().take();
        if let Some(tree) = tree {
            tree.unlist();
        }
    }

    /// Hold what was saved in the new tree too, and take the tree away: no mount
    /// will have it. Whether all of it is held.
    pub fn hold_saved(&self) -> bool {
        let Some(tree) = self.tree().take() else {
            return true;
        };
        let mut copies = self.holding();
        let Copies { late, held, .. } = &mut *copies;
        let saved = |at: &Path| as_changes(tree.saved_in(at), late.as_deref(), None);
        let there = saved(&self.staging);
        if !hold_more(held, &self.archive, &self.staging, &self.staging, there) {
            return false;
        }
        let gone = self.take_tree(held, tree.files(), &saved);
        drop(copies);
        if let Some(gone) = gone {
            do_away(&gone);
        }
        tree.unlist();
        true
    }

    /// Its read stopped, or never began: hold what the old tree has too, and take
    /// the tree away. Nothing else knows which of its files are spyc's own.
    pub fn give_up(&self) {
        if self.tree().is_none() {
            self.empty_tree();
        }
        self.hold_saved();
    }

    /// The staging tree the copies were in.
    pub fn old_tree(&self) -> &Path {
        &self.staging
    }

    /// Move the changed copies aside, unless that is done.
    pub fn hold_copies(&self) {
        drop(self.holding());
    }

    fn holding(&self) -> MutexGuard<'_, Copies> {
        let mut copies = self.copies.lock().unwrap_or_else(PoisonError::into_inner);
        let Copies { late, moved, held } = &mut *copies;
        if !std::mem::replace(moved, true)
            && let Some(late) = late
        {
            *held = hold_edits(late, &self.staging);
        }
        copies
    }

    /// The copies held, for the caller to do away with. None are from then on.
    pub fn take_copies(&self) -> Option<Held> {
        self.holding().held.take()
    }

    /// Whether nothing is held.
    pub fn holds_none(&self) -> bool {
        self.holding().held.is_none()
    }

    /// Hold `held` again.
    pub fn give_back(&self, held: Held) {
        self.holding().held = Some(held);
    }

    /// Each held file, and each saved in the new tree, as it is now
    /// ([`file_state`]).
    pub fn copy_states(&self) -> Vec<String> {
        let saved = self.tree().as_ref().map_or_else(Vec::new, Tree::saved);
        let mut states: Vec<String> = (saved.iter())
            .filter_map(|rel| file_state(&self.staging.join(rel)))
            .collect();
        states.extend((self.holding().held.iter()).flat_map(Held::states));
        states
    }

    /// Put each copy whose bytes the archive now has, read again as `index`, back
    /// in the staging tree `staging` as spyc's own, leaving the edits the write
    /// didn't carry held. Tells `put` of each before it is there, with its stat
    /// from before its bytes were compared: a write to it since is a change.
    pub fn put_back_carried(
        &self,
        index: &ArchiveIndex,
        staging: &Path,
        put: &mut dyn FnMut(&Path, StagedStat),
    ) {
        let mut copies = self.holding();
        let Some(held) = copies.held.as_mut() else {
            return;
        };
        return_carried(held, index, staging, put);
        if held.copies.is_empty() {
            held.delete_copies();
            copies.held = None;
        }
    }
}

impl Held {
    pub fn states(&self) -> Vec<String> {
        (self.copies.iter())
            .filter_map(|copy| file_state(&self.root.join(&copy.rel)))
            .collect()
    }

    /// Delete the copies, and the note last: one without copies says nothing.
    pub fn delete_copies(&self) {
        let _ = private::remove_tree(&self.root);
        let _ = private::remove(&beside(&self.root, NOTE));
    }
}

/// Move aside each copy in the staging tree `staging` that isn't as spyc
/// extracted it, whoever changed it and whether or not the write carried it,
/// each file brought in, and each copy an editor has: the re-read is about to
/// empty the tree. A member the write removed has only a change made since to
/// keep. Runs right before the tree is emptied, so an edit saved after the
/// write landed is held too.
fn hold_edits(late: &LateEdits, staging: &Path) -> Option<Held> {
    let held = move_aside(changed_copies(late, staging), late, staging);
    // The note beside the folder has them now, and this list what is saved in
    // the tree until it goes.
    list_files(staging, &late.index.archive, &known_files(late));
    let _ = private::remove(&beside(staging, NOTED));
    held
}

/// The files of the old tree as spyc has them, by which [`changed_copies`] tells
/// a change made since.
fn known_files(late: &LateEdits) -> Extracted {
    let members = late.index.entries.iter().filter_map(|e| {
        let stat = went_with_its_member(late, &e.inner).or_else(|| late.recorded.get(&e.inner))?;
        Some((e.staging_rel(), *stat))
    });
    let given = late.given.iter();
    let given = given.filter_map(|(rel, given)| Some((rel.clone(), given.taken?)));
    given.chain(members).collect()
}

/// The copy of `inner`, a member the write removed, that went with it: as the
/// write was planned, unless that is a save made after the removal.
fn went_with_its_member<'a>(late: &'a LateEdits, inner: &str) -> Option<&'a StagedStat> {
    let removed = late.journal.is_deleted(inner) && !late.journal.saved_since_removed(inner);
    late.planned.get(inner).filter(|_| removed)
}

/// Remove the tree `gone`, all that was saved in it held, and its list after it.
pub fn do_away(gone: &Path) {
    let _ = private::remove_tree(gone);
    unlist(gone);
}

fn move_aside(copies: Vec<HeldCopy>, late: &LateEdits, staging: &Path) -> Option<Held> {
    let root = sibling_of(staging, HELD).filter(|_| !copies.is_empty())?;
    let aside = Aside {
        archive: late.index.archive.clone(),
        copies,
    };
    // Before the copies move. Without it the sweep keeps every one.
    if let Ok(note) = serde_json::to_vec(&aside) {
        let _ = private::write(&beside(&root, NOTE), &note);
    }
    let copies = (aside.copies.into_iter())
        .filter(|copy| move_file(&staging.join(&copy.rel), &root.join(&copy.rel)))
        .collect();
    Some(Held { root, copies })
}

/// The copies [`hold_edits`] moves.
fn changed_copies(late: &LateEdits, staging: &Path) -> Vec<HeldCopy> {
    let now = on_disk_stats(&late.index, staging);
    let changed = late.index.entries.iter().filter_map(|e| {
        let stat = now.get(&e.inner)?;
        let edited = late.recorded.get(&e.inner) != Some(stat);
        let deleted = late.journal.is_deleted(&e.inner);
        let hold = if deleted {
            edited && went_with_its_member(late, &e.inner) != Some(stat)
        } else {
            edited || late.editing.contains(&e.inner)
        };
        let rel = e.staging_rel();
        hold.then(|| {
            let inner = late.journal.effective(&e.inner);
            // One nobody changed is what the archive has.
            let sum = late.sums.get(&inner).filter(|_| !deleted).cloned();
            let sum = sum.or_else(|| (!edited).then(|| sum_at(&staging.join(&rel))).flatten());
            HeldCopy {
                inner,
                rel,
                added: deleted,
                sum,
                earlier: false,
                gone: deleted,
            }
        })
    });
    let brought = late.journal.additions().map(|a| {
        let inner = late.journal.effective(a);
        let sum = late.sums.get(&inner).cloned();
        HeldCopy {
            inner,
            rel: late.journal.place_of(a),
            added: sum.is_none(),
            sum,
            earlier: false,
            gone: false,
        }
    });
    let old = late.given.iter();
    let old = old.filter(|&(rel, given)| saved_at_old_path(late, staging, rel, given));
    let old = old.map(|(rel, given)| HeldCopy {
        inner: given.owner.name().to_string(),
        rel: rel.clone(),
        added: given.owner.is_gone(),
        sum: None,
        earlier: false,
        gone: given.owner.is_gone(),
    });
    changed.chain(brought).chain(old).collect()
}

/// Whether another program has saved at `rel`, a path its member had before
/// (`given`), and no check of the mount has taken that.
fn saved_at_old_path(late: &LateEdits, staging: &Path, rel: &Path, given: &Given) -> bool {
    let own = |e: &IndexEntry| e.has_bytes_at(rel);
    let place = inner_of_staged(rel).to_str();
    let member = place.is_some_and(|at| late.index.get(at).is_some_and(own));
    if member || late.journal.addition_at(rel).is_some() {
        return false;
    }
    private::look(&staging.join(rel)).is_ok_and(|now| {
        let taken = given.taken.map(|taken| (taken.size, taken.mtime));
        now.is_file() && taken != Some((now.len(), now.modified()))
    })
}

fn return_carried(
    held: &mut Held,
    index: &ArchiveIndex,
    staging: &Path,
    put: &mut dyn FnMut(&Path, StagedStat),
) {
    let mut read = Origin::of(index);
    let root = &held.root;
    held.copies.retain(|copy| {
        let HeldCopy { inner, rel, .. } = copy;
        if copy.gone {
            return true;
        }
        let from = root.join(rel);
        let (Some(entry), Ok(seen)) = (index.get(inner), private::look(&from)) else {
            return true;
        };
        let to = staging.join(entry.staging_rel());
        if !carried(&from, &mut read, entry, &to) {
            return true;
        }
        if seen.is_file() {
            let stat = StagedStat {
                size: seen.len(),
                mtime: seen.modified(),
                is_dir: false,
            };
            put(&entry.staging_rel(), stat);
        }
        !move_file(&from, &to)
    });
}

/// The files `saved` in a staging tree, as changes. While the archive is read
/// another program knows a member by its path in the old tree, which `late` has,
/// whatever the write named it. Any other file is of the member at its path, and
/// left out when `index`, the archive read again, has none there.
fn as_changes(
    saved: Vec<PathBuf>,
    late: Option<&LateEdits>,
    index: Option<&ArchiveIndex>,
) -> Vec<HeldCopy> {
    let mut old = late.map_or_else(HashMap::new, |late| old_members(late, &saved));
    let change = |rel: PathBuf| {
        let by_place = || (inner_of_staged(&rel).display().to_string(), false);
        let known = old.remove(&rel);
        let other = known.is_none();
        let (inner, gone) = known.unwrap_or_else(by_place);
        let entry = index.map(|index| index.get(&inner).filter(|_| !gone));
        if other && entry.is_some_and(|e| e.is_none_or(|e| e.staging_rel() != rel)) {
            return None;
        }
        Some(HeldCopy {
            added: gone || entry.is_some_and(|e| e.is_none()),
            sum: late.and_then(|late| late.sums.get(&inner).filter(|_| !gone).cloned()),
            inner,
            rel,
            earlier: false,
            gone,
        })
    };
    saved.into_iter().filter_map(change).collect()
}

/// The member each of `saved` was a copy of in the old tree, by the name it has
/// now, or had last, and whether it has gone.
fn old_members(late: &LateEdits, saved: &[PathBuf]) -> HashMap<PathBuf, (String, bool)> {
    if saved.is_empty() {
        return HashMap::new();
    }
    let there: HashSet<&PathBuf> = saved.iter().collect();
    // Those before any the last mount had: its own members' paths win.
    let before = late.given.iter().filter(|(rel, _)| there.contains(rel));
    let mut old: HashMap<PathBuf, (String, bool)> = before
        .map(|(rel, Given { owner, .. })| {
            let known = (owner.name().to_string(), owner.is_gone());
            (rel.clone(), known)
        })
        .collect();
    let members = late.index.entries.iter();
    let members = members.map(|e| (e.staging_rel(), e.inner.as_str()));
    let brought = late.journal.additions();
    let brought = brought.map(|a| (late.journal.place_of(a), a));
    old.extend(
        members
            .chain(brought)
            .filter(|(rel, _)| there.contains(rel))
            .map(|(rel, inner)| {
                let journal = &late.journal;
                (rel, (journal.effective(inner), journal.is_deleted(inner)))
            }),
    );
    old
}

/// Make the folders in `staging` that the old tree had its files in.
fn make_folders(late: &LateEdits, staging: &Path) {
    let extracted = late.recorded.keys().filter_map(|m| late.index.get(m));
    let extracted = extracted.map(IndexEntry::staging_rel);
    let brought = late.journal.additions().map(|a| late.journal.place_of(a));
    let before = late.given.keys().cloned();
    let mut folders: BTreeSet<PathBuf> = (extracted.chain(brought).chain(before))
        .filter_map(|rel| rel.parent().map(Path::to_path_buf))
        .collect();
    folders.insert(PathBuf::new());
    for folder in folders {
        let _ = private::make_dir(&staging.join(folder));
    }
}

/// Move the files still in `gone` to the same place in `fresh`, where nothing is
/// there: they are of no member, as one an editor keeps beside its file is.
fn move_others(gone: &Path, fresh: &Path) {
    for rel in files_under(gone) {
        let to = fresh.join(&rel);
        if private::look(&to).is_err() {
            move_file(&gone.join(&rel), &to);
        }
    }
}

/// Hold the copies `later`, in the folder `from`, with those `held` before of
/// the same `archive`, extracted to `staging`. One held before of the same file
/// is the earlier save: it gives its name to the later one. Of more than two
/// the first and the last stay, as of saves over one file. Whether every one
/// was moved.
fn hold_more(
    held: &mut Option<Held>,
    archive: &Path,
    staging: &Path,
    from: &Path,
    later: Vec<HeldCopy>,
) -> bool {
    if later.is_empty() {
        return true;
    }
    let (root, mut copies) = match held.take() {
        Some(Held { root, copies }) => (root, copies),
        None => match sibling_of(staging, HELD) {
            Some(root) => (root, Vec::new()),
            None => return false,
        },
    };
    let over: HashSet<PathBuf> = later.iter().map(|copy| copy.rel.clone()).collect();
    let first: HashSet<PathBuf> = (copies.iter().filter(|copy| copy.earlier))
        .map(|copy| copy.rel.clone())
        .collect();
    let mut earlier = Vec::new();
    copies.retain_mut(|copy| {
        if !over.contains(&copy.rel) {
            return true;
        }
        let aside = beside(&copy.rel, EARLIER);
        if first.contains(&aside) {
            return false;
        }
        copy.earlier = true;
        earlier.push((std::mem::replace(&mut copy.rel, aside.clone()), aside));
        true
    });
    // The later saves first, for [`App::restore_late_edits`].
    let aside = Aside {
        archive: archive.to_path_buf(),
        copies: later.into_iter().chain(copies).collect(),
    };
    // Before the copies move, as in [`move_aside`].
    if let Ok(note) = serde_json::to_vec(&aside) {
        let _ = private::write(&beside(&root, NOTE), &note);
    }
    for (rel, aside) in earlier {
        move_file(&root.join(rel), &root.join(aside));
    }
    let mut all = true;
    for rel in &over {
        let at = from.join(rel);
        // One its program took away again is no save.
        all &= move_file(&at, &root.join(rel)) || private::look(&at).is_err();
    }
    let there = |copy: &HeldCopy| private::look(&root.join(&copy.rel)).is_ok();
    let copies = aside.copies.into_iter().filter(there).collect();
    *held = Some(Held { root, copies });
    all
}

/// Keep what was saved in the staging tree `root` of a spyc that has gone, as
/// it read the archive again: its list of the files it had put there is at
/// `list`. The tree and the list go, unless a save can't be moved: the next
/// start tries again.
pub fn keep_saved(root: &Path, list: &Path) {
    let tree = Tree::left(root.to_path_buf(), list);
    let at = beside(root, &format!(".{HELD}-saved"));
    let mut held = Some(Held {
        root: at.clone(),
        copies: Vec::new(),
    });
    let saved = as_changes(tree.saved(), None, None);
    let all = hold_more(&mut held, &tree.archive, root, root, saved);
    // What can't be kept now is held for the next start.
    let _ = keep_aside(&at);
    if !all {
        return;
    }
    let _ = private::remove_tree(root);
    let _ = private::remove(list);
}

/// Whether `name` is of the held copies of an archive, or of their note.
pub fn is_held(name: &str) -> bool {
    name.contains(&format!(".{HELD}-"))
}

/// Keep what is held in the folder `at`, or in the one `at` is the note of, by
/// a spyc that ends or has gone: the copies the archive doesn't have, in a
/// folder of kept changes that names them. The rest go. Returns the folder,
/// `None` with nothing to keep. Of two spycs starting at once one moves the
/// copies, and the other keeps nothing.
pub fn keep_aside(at: &Path) -> std::io::Result<Option<PathBuf>> {
    let name = at.file_name().unwrap_or_default().to_string_lossy();
    let root = at.with_file_name(name.strip_suffix(NOTE).unwrap_or(&name));
    let note = beside(&root, NOTE);
    let aside = private::read(&note)
        .ok()
        .and_then(|text| serde_json::from_slice::<Aside>(&text).ok());
    // Looked at after the note, which goes last.
    if private::look(&root).is_err() {
        let _ = private::remove(&note);
        return Ok(None);
    }
    let aside = aside.unwrap_or_else(|| Aside {
        archive: PathBuf::from("an archive"),
        copies: all_under(&root),
    });
    let changes = not_carried(&root, aside.copies);
    let held = Held {
        root,
        copies: Vec::new(),
    };
    if changes.is_empty() {
        held.delete_copies();
        return Ok(None);
    }
    let kept = kept::keep(&held.root, &note_of(&aside.archive, &changes))?;
    let _ = private::remove(&note);
    if private::look(&kept.join(kept::FILES)).is_err() {
        let _ = private::remove_tree(&kept);
        return Ok(None);
    }
    Ok(Some(kept))
}

/// Delete each of `copies` under `root` that is as the archive has it, and
/// return the others as changes to it.
fn not_carried(root: &Path, copies: Vec<HeldCopy>) -> Vec<Change> {
    let within = |rel: &Path| rel.components().all(|c| matches!(c, Component::Normal(_)));
    let mut changes = Vec::new();
    for copy in copies.into_iter().filter(|copy| within(&copy.rel)) {
        let at = root.join(&copy.rel);
        let Ok(found) = private::look(&at) else {
            continue;
        };
        if copy.sum.is_some() && sum_at(&at) == copy.sum {
            // A folder may have other copies in it.
            if !found.is_dir() {
                let _ = private::remove(&at);
            }
            continue;
        }
        let inner = copy.inner;
        changes.push(if copy.added {
            Change::Added { inner }
        } else {
            Change::Replaced { inner }
        });
    }
    changes
}

/// Every file under `root`, for copies whose note couldn't be written.
fn all_under(root: &Path) -> Vec<HeldCopy> {
    let copy = |rel: PathBuf| HeldCopy {
        inner: rel.display().to_string(),
        rel,
        added: false,
        sum: None,
        earlier: false,
        gone: false,
    };
    files_under(root).into_iter().map(copy).collect()
}

/// Whether the archive `read` has the bytes of the copy `from` as
/// `entry`: a compressed tar's were just extracted to `to`, and another
/// archive's are read from it, no more of them than the copy has.
fn carried(from: &Path, read: &mut Origin, entry: &IndexEntry, to: &Path) -> bool {
    use crate::state::private::{look, open_member, read_link};
    if let Ok(target) = read_link(from) {
        return entry.link_target.as_deref().map(Path::new) == Some(target.as_path());
    }
    if look(to).is_ok() {
        return same_bytes(from, to);
    }
    let mut copy = Vec::new();
    let copied = open_member(from).and_then(|mut f| std::io::Read::read_to_end(&mut f, &mut copy));
    copied.is_ok()
        && crate::archive::read::member_bytes_within(read, entry, copy.len() as u64)
            .is_ok_and(|bytes| bytes == copy)
}

/// Move the file `from` to `to`, making `to`'s directory; whether it moved.
/// Both are in the state directory, moved through their folders' handles.
pub fn move_file(from: &Path, to: &Path) -> bool {
    to.parent()
        .is_some_and(|dir| crate::state::private::make_dir(dir).is_ok())
        && crate::state::private::rename(from, to).is_ok()
}

/// Whether the staged files `a` and `b` both exist and hold the same
/// bytes, each looked at and read through the held state root.
pub fn same_bytes(a: &Path, b: &Path) -> bool {
    use crate::state::private::{look, open_member};
    let read = |p: &Path| -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut open_member(p).ok()?, &mut bytes).ok()?;
        Some(bytes)
    };
    match (look(a), look(b)) {
        (Ok(x), Ok(y)) if x.len() == y.len() => {
            matches!((read(a), read(b)), (Some(x), Some(y)) if x == y)
        }
        _ => false,
    }
}
