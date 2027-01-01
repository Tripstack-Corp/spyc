//! What becomes of an archive's unwritten changes as spyc ends. They live in
//! this process and its staging trees, and no saved session carries a mount,
//! so a spyc that ends drops them. Every way out that has someone to ask asks
//! first, naming the archives ([`App::ask_about_unwritten`]); a yes lets go
//! the changes there were as it asked ([`App::agree_to_drop`]) and no more. An
//! archive changed since, as by an agent saving a member while the question
//! waits or `^d`'s session jar starts, is found as the staging trees go
//! ([`App::clean_all_staging`]), whether or not the question named it: its tree
//! is moved to a folder of its own, under [`KEPT`], which no start's sweep
//! deletes, with a list of the changes beside it. An archive that is read again
//! after its write has its later changes held aside, in no journal and no list
//! ([`super::held`]): it counts as one with unwritten changes until they are back.
//!
//! A spyc that is killed, terminated or loses its terminal can ask nobody and
//! may run nothing more, so the list is kept up as the changes are made:
//! [`App::settle_unwritten_notes`] writes each changed archive's beside its
//! staging tree ([`NOTED`]) and removes it once nothing is unwritten. The next
//! start's sweep moves a dead spyc's tree with such a list to a kept folder,
//! and every start says which are there ([`App::say_kept_archives`]) until the
//! person deletes them.
//!
//! An editor has a private copy of its member, and `e` stops the loop until it
//! exits, so spyc may be gone before it hears of a save there. The note beside
//! the copy's folder says what the copy held when spyc last had all of it
//! ([`Taken`]); the next start's sweep keeps a dead spyc's copy that holds
//! something else since ([`keep_left_saves`]).

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use super::held::{Held, do_away, keep_aside};
use crate::app::App;
use crate::archive::Change;
use crate::archive::mount::ArchiveMount;
use crate::mcp_cmd::UnwrittenArchive;

/// What the folder of an archive's kept changes is called, before what its
/// staging tree was. No process id opens it, so no spyc's sweep of the trees
/// of dead processes takes it.
const KEPT: &str = "unwritten-";

/// The most columns of the archives' names in a refusal.
const NAMED_COLS: usize = 80;

/// The extracted files in a kept folder, the changed ones among them.
pub(super) const FILES: &str = "files";

/// The archive's path and its changes, in a kept folder.
const NOTE: &str = "changes.txt";

/// What a staging tree's name is followed by in its list of unwritten
/// changes, a file beside it while its spyc runs.
pub(super) const NOTED: &str = ".changed";

/// The archives whose unwritten changes the person was asked about, and the
/// lists of those there are.
#[derive(Debug, Default)]
pub struct Unwritten {
    /// Those the last question named, as they were then.
    named: Vec<UnwrittenArchive>,
    /// Those a yes let go, for the spyc that ends now.
    agreed: Vec<UnwrittenArchive>,
    /// Each changed archive's staging tree, and what its list has.
    noted: HashMap<PathBuf, (PathBuf, Listed)>,
    /// The archives whose list can't be written, each said once.
    unnoted: HashSet<PathBuf>,
}

impl Unwritten {
    /// Those the last question named, while it is asked again.
    pub(in crate::app) fn take_named(&mut self) -> Vec<UnwrittenArchive> {
        std::mem::take(&mut self.named)
    }

    /// The question was asked again: these are what it named at first.
    pub(in crate::app) fn put_back_named(&mut self, named: Vec<UnwrittenArchive>) {
        self.named = named;
    }
}

/// The changes in an archive's list, and the files that were still being copied in
/// as it was written.
type Listed = (Vec<Change>, Vec<PathBuf>);

/// What an editor's copy of a member held when spyc last had all of it: as
/// spyc wrote it, or as it last put a save back in the staged copy. Kept in
/// the note beside the copy's folder, for the start after a kill.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Taken {
    archive: String,
    /// The member's journal path.
    inner: String,
    /// The copy's name in its folder.
    name: String,
    /// Its size and modification time.
    stamp: Option<(u64, std::time::SystemTime)>,
    /// The SHA-256 of its bytes.
    sum: Vec<u8>,
}

impl Taken {
    pub(super) fn new(
        archive: &Path,
        inner: String,
        name: &std::ffi::OsStr,
        stamp: Option<(u64, std::time::SystemTime)>,
        bytes: &[u8],
    ) -> Self {
        Self {
            archive: archive.display().to_string(),
            inner,
            name: name.to_string_lossy().into_owned(),
            stamp,
            sum: sum_of(bytes),
        }
    }

    /// The staged copy now has the copy's `bytes`, which `stamp` stats.
    pub(super) fn now(&mut self, stamp: Option<(u64, std::time::SystemTime)>, bytes: &[u8]) {
        self.stamp = stamp;
        self.sum = sum_of(bytes);
    }

    pub(super) fn to_note(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Whether the copy in `folder` holds something spyc never took: only a
    /// file saved since is read. One that can't be read counts as saved.
    fn saved_since(&self, folder: &Path) -> bool {
        use crate::state::private;
        let at = folder.join(&self.name);
        let Some(now) = private::look(&at).ok().filter(private::Listed::is_file) else {
            return false;
        };
        if self.stamp == Some((now.len(), now.modified())) {
            return false;
        }
        let mut bytes = Vec::new();
        let read = private::open_member(&at).and_then(|file| {
            std::io::Read::read_to_end(
                &mut std::io::Read::take(file, private::MAX_READ_BACK),
                &mut bytes,
            )
        });
        read.is_err() || sum_of(&bytes) != self.sum
    }
}

fn sum_of(bytes: &[u8]) -> Vec<u8> {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes).to_vec()
}

impl App {
    /// What leaving spyc for good would drop, for a refusal to say: how many
    /// archives have changes nobody has written back, one an agent just made
    /// among them.
    pub(in crate::app) fn unwritten_archives(&mut self) -> Option<String> {
        self.scan_archive_edits();
        self.said_unwritten()
    }

    /// [`Self::unwritten_archives`], for someone who can't see this screen: the
    /// archives named.
    pub(in crate::app) fn unwritten_by_name(&mut self) -> Option<String> {
        let said = self.unwritten_archives()?;
        let named: Vec<String> = (self.dirty_mounts().iter())
            .map(|archive| super::display_name(archive))
            .collect();
        if named.is_empty() {
            return Some(said);
        }
        let named = spyc_jar::clean::shown(&named.join(", "), NAMED_COLS);
        Some(format!("{said}: {named}"))
    }

    /// [`Self::unwritten_archives`], for a question whose yes drops them.
    pub(in crate::app) fn ask_about_unwritten(&mut self) -> Option<String> {
        self.runtime.handover_state.unwritten.named = self.unwritten_named();
        self.said_unwritten()
    }

    /// The archives with unwritten changes, in words, those read again after a
    /// write by themselves: whether they have some isn't known yet, or a write
    /// can't help while they aren't open.
    fn said_unwritten(&self) -> Option<String> {
        let dirty = self.dirty_mounts();
        let later: Vec<&PathBuf> = (self.runtime.archive_held.keys())
            .filter(|archive| !dirty.contains(archive))
            .collect();
        let dirty = (!dirty.is_empty()).then(|| {
            let n = dirty.len();
            format!("{n} archive(s) have unwritten changes (:archive write)")
        });
        let later = match later[..] {
            [] => None,
            [one] => Some(format!(
                "{}, just written, may have later changes",
                spyc_jar::clean::shown_name(&super::display_name(one))
            )),
            _ => Some(format!(
                "{} archives, just written, may have later changes",
                later.len()
            )),
        };
        match (dirty, later) {
            (Some(dirty), Some(later)) => Some(format!("{dirty}, and {later}")),
            (dirty, later) => dirty.or(later),
        }
    }

    /// spyc ends, the last question answered yes or with nothing to name:
    /// the changes there were as it asked may go.
    pub(in crate::app) fn agree_to_drop(&mut self) {
        let unwritten = &mut self.runtime.handover_state.unwritten;
        unwritten.agreed = std::mem::take(&mut unwritten.named);
    }

    /// The archives with unwritten changes and which those are now, for a
    /// question to name, `spyc shutdown`'s too.
    pub(in crate::app) fn unwritten_named(&mut self) -> Vec<UnwrittenArchive> {
        self.scan_archive_edits();
        let mut states: std::collections::BTreeMap<PathBuf, Vec<String>> = (self.dirty_mounts())
            .into_iter()
            .filter_map(|archive| {
                let state = unwritten_now(self.state.mounts.get(&archive)?);
                Some((archive, state))
            })
            .collect();
        for (archive, reading) in &self.runtime.archive_held {
            let state = states.entry(archive.clone()).or_default();
            state.extend(reading.copy_states());
        }
        (states.iter())
            .map(|(archive, state)| unwritten(archive, state))
            .collect()
    }

    /// `spyc shutdown` ends the session, its user having let go the unwritten
    /// changes `drop`, as [`Self::unwritten_named`] gave them.
    pub(in crate::app) fn let_go_of(&mut self, drop: Vec<UnwrittenArchive>) {
        self.runtime.handover_state.unwritten.agreed = drop;
    }

    /// spyc stays after all: a later end drops nothing on this yes.
    pub(in crate::app) fn withdraw_agreement(&mut self) {
        self.runtime.handover_state.unwritten.agreed.clear();
    }

    /// Bring each archive's list of unwritten changes up to its journal, for
    /// the spyc that starts after this one was killed. Writes only what
    /// changed since the last pass, and what couldn't be written then, which
    /// it says once. Whether it said so.
    pub(in crate::app) fn settle_unwritten_notes(&mut self) -> bool {
        use crate::state::private;
        let Unwritten { noted, unnoted, .. } = &mut self.runtime.handover_state.unwritten;
        let mounts = &self.state.mounts;
        let copies = &self.runtime.archive_shared.copies;
        noted.retain(|archive, (root, _)| {
            let still = mounts.get(archive).is_some_and(ArchiveMount::is_dirty);
            if !still {
                let _ = private::remove(&note_beside(root));
            }
            still
        });
        unnoted.retain(|archive| mounts.get(archive).is_some_and(ArchiveMount::is_dirty));
        let mut failed = None;
        for mount in mounts.iter().filter(|m| m.is_dirty()) {
            let (archive, changes) = (mount.archive(), mount.journal.changes());
            let coming = copies.coming_to(&mount.staging_root);
            let had = noted.get(archive).map(|(_, had)| had);
            if had.is_some_and(|(had, were)| had == changes && *were == coming) {
                continue;
            }
            let root = mount.staging_root.clone();
            let note = note_in(mount, &coming);
            if let Err(e) = private::write(&note_beside(&root), note.as_bytes()) {
                if unnoted.insert(archive.to_path_buf()) {
                    failed = Some(format!(
                        "archive: can't list {}'s unwritten changes in {}, so a spyc that is \
                         killed loses them (:archive write): {e:#}",
                        super::display_name(archive),
                        shown(&note_beside(&root)),
                    ));
                }
                continue;
            }
            unnoted.remove(archive);
            noted.insert(archive.to_path_buf(), (root, (changes.to_vec(), coming)));
        }
        // After the lists: a save spyc took is then in one of the two.
        for copy in &mut self.runtime.editor_copies {
            if !copy.noted && !unnoted.contains(copy.archive()) {
                copy.noted = copy.folder.note(&copy.taken.to_note()).is_ok();
            }
        }
        let said = failed.is_some();
        if let Some(why) = failed {
            self.state.flash_error(why);
        }
        said
    }

    /// spyc ends with nobody to ask, its terminal gone: the staging trees
    /// stay, and their lists have every change made until now.
    pub(in crate::app) fn leave_unwritten_noted(&mut self) {
        for reading in self.runtime.archive_held.values() {
            reading.hold_copies();
        }
        self.look_once_more();
        self.settle_unwritten_notes();
    }

    /// The last look for changes as spyc ends: at every extracted copy, since
    /// a watch may not have named one saved a moment ago yet.
    fn look_once_more(&mut self) {
        self.runtime.staging_watches.clear();
        self.scan_archive_edits();
    }

    /// `archive`'s unwritten changes as they are now, for the question before it
    /// is unmounted; `None` when there are none. Looks at every extracted copy,
    /// as [`Self::look_once_more`] does.
    pub(super) fn unwritten_in(&mut self, archive: &Path) -> Option<UnwrittenArchive> {
        self.runtime.staging_watches.remove(archive);
        self.scan_archive_edits();
        let mount = self.state.mounts.get(archive).filter(|m| m.is_dirty())?;
        Some(unwritten(archive, &unwritten_now(mount)))
    }

    /// Say which archives' unwritten changes are kept from a spyc that ended,
    /// at every start until their folders are deleted: the flash that they
    /// are, the event log where.
    pub(in crate::app) fn say_kept_archives(&mut self) {
        let kept = kept_folders();
        let Some((_, first)) = kept.first() else {
            return;
        };
        for (folder, archive) in &kept {
            self.state.note_event(&format!(
                "unwritten changes to {} are kept in {}: copy out what you need, then delete it",
                shown(archive),
                shown(folder)
            ));
        }
        // One archive has two folders when an editor's copy was kept too.
        let archives: HashSet<&PathBuf> = kept.iter().map(|(_, archive)| archive).collect();
        let of = match archives.len() {
            1 => spyc_jar::clean::shown_name(&super::display_name(first)),
            n => format!("{n} archives"),
        };
        let mut said = format!(
            "unwritten changes to {of}, from a spyc that ended, are kept (:events says where)"
        );
        // The restore's own word came first, and isn't lost under this one.
        if let Some(before) = self.state.flash.take() {
            said = format!("{said}; {}", before.text);
        }
        self.state.flash_error(said);
    }

    /// Remove every staging tree this process created, as it ends; the
    /// startup sweep is the backstop for a process that died. Looks for
    /// changes once more first: an archive with some that nobody let go, or
    /// with more than were let go, is kept, and spyc says where.
    pub(in crate::app) fn clean_all_staging(&mut self) {
        self.look_once_more();
        // A tree that can't be moved stays, its list beside it, for the next
        // start to try again.
        self.settle_unwritten_notes();
        let Unwritten { agreed, noted, .. } =
            std::mem::take(&mut self.runtime.handover_state.unwritten);
        let mut stay = Vec::new();
        for archive in self.dirty_mounts() {
            let Some(mount) = self.state.mounts.get(&archive) else {
                continue;
            };
            if were_let_go(&agreed, &archive, &unwritten_now(mount)) {
                continue;
            }
            let root = mount.staging_root.clone();
            let coming = self.runtime.archive_shared.copies.coming_to(&root);
            let said = match keep(&root, &note_in(mount, &coming)) {
                Ok(kept) => format!("are kept in {}", shown(&kept)),
                Err(e) => {
                    stay.push(root.clone());
                    let next = if noted.contains_key(&archive) {
                        "the next spyc you start tries again"
                    } else {
                        "copy them out before you start spyc again, which deletes them"
                    };
                    format!(
                        "are left in {}, not moved to a folder of their own ({e:#}): {next}",
                        shown(&root)
                    )
                }
            };
            self.say_unwritten(&archive, &said);
        }
        for (archive, reading) in std::mem::take(&mut self.runtime.archive_held) {
            let all = reading.hold_saved();
            if let Some(held) = reading.take_copies() {
                if were_let_go(&agreed, &archive, &held.states()) {
                    held.delete_copies();
                } else {
                    self.keep_held(&archive, &held);
                }
            }
            if all {
                do_away(reading.old_tree());
            }
        }
        for root in self.state.mounts.drain_all() {
            if !stay.contains(&root) {
                let _ = crate::state::private::remove(&note_beside(&root));
                let _ = crate::state::private::remove_tree(&root);
            }
        }
    }

    /// Keep the copies `held` aside from `archive` that it doesn't have, and
    /// say where they are. Whether there were any.
    pub(super) fn keep_held(&mut self, archive: &Path, held: &Held) -> bool {
        match keep_aside(&held.root) {
            Ok(None) => false,
            Ok(Some(kept)) => {
                self.say_unwritten(archive, &format!("are kept in {}", shown(&kept)));
                true
            }
            Err(e) => {
                let left = shown(&held.root);
                self.say_unwritten(
                    archive,
                    &format!(
                        "are left in {left}, not moved to a folder of their own ({e:#}): the \
                         next spyc you start tries again"
                    ),
                );
                true
            }
        }
    }

    fn say_unwritten(&mut self, archive: &Path, said: &str) {
        let said = format!("unwritten changes to {} {said}", shown(archive));
        self.state.note_event(&said);
        let _ = writeln!(std::io::stderr(), "spyc: {said}");
    }
}

impl Unwritten {
    /// `archive`'s list of unwritten changes goes with its staging tree, on the
    /// worker that empties it.
    pub(super) fn unlist(&mut self, archive: &Path) {
        self.noted.remove(archive);
        self.unnoted.remove(archive);
    }
}

/// The unwritten changes to `mount` as they are now: each changed file by its
/// state ([`file_state`]), and a change with no file to show by what it says.
fn unwritten_now(mount: &ArchiveMount) -> Vec<String> {
    let change_state = |change: &Change| {
        let at = changed_file(mount, change);
        at.and_then(|at| file_state(&at))
            .unwrap_or_else(|| hashed(&said_change(change)))
    };
    mount.journal.changes().iter().map(change_state).collect()
}

/// Where the staging tree has the file of `change`, for one that has a file.
fn changed_file(mount: &ArchiveMount, change: &Change) -> Option<PathBuf> {
    match change {
        Change::Added { inner } => Some(mount.staging_root.join(mount.journal.place_of(inner))),
        Change::Replaced { inner } => mount.index.get(inner).map(|e| mount.staging_path(e)),
        Change::Deleted { .. } | Change::Renamed { .. } => None,
    }
}

/// The state of the changed file `at`: its identity, size and time, so that
/// another save over it is another state. Where it is isn't part of that: a
/// re-read after a write moves it.
pub(super) fn file_state(at: &Path) -> Option<String> {
    let file = crate::state::private::look(at).ok()?;
    Some(hashed(&(file.ino(), file.len(), file.modified())))
}

fn hashed(what: &impl std::hash::Hash) -> String {
    use std::hash::Hasher as _;
    let mut hasher = std::hash::DefaultHasher::new();
    what.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// `archive` and the `state` of its changes, for a question to name. An archive
/// with very many has one state for them all, to keep a request short.
fn unwritten(archive: &Path, state: &[String]) -> UnwrittenArchive {
    let state = if state.len() > MOST_STATES {
        hashed(&state)
    } else {
        state.join(",")
    };
    UnwrittenArchive {
        path: archive.display().to_string(),
        state,
    }
}

/// The most changes [`unwritten`] states one by one.
const MOST_STATES: usize = 1000;

/// Whether the changes `agreed` to go have every one of `archive`'s, whose
/// `state` is as [`unwritten`] has it. A write that landed since may have left
/// fewer than were named; one more, or another save, is none that was.
fn were_let_go(agreed: &[UnwrittenArchive], archive: &Path, state: &[String]) -> bool {
    let now = unwritten(archive, state);
    (agreed.iter().filter(|named| named.path == now.path)).any(|named| all_named(named, &now))
}

/// Whether the question that `named` an archive's changes named each there is
/// `now`.
pub(super) fn all_named(named: &UnwrittenArchive, now: &UnwrittenArchive) -> bool {
    let named: HashSet<&str> = named.state.split(',').collect();
    now.state.split(',').all(|one| named.contains(one))
}

/// A path, for a line of text.
fn shown(path: &Path) -> String {
    spyc_jar::clean::shown_path(&crate::paths::display_tilde(path), PATH_SHOWN)
}

/// How much of a path a line shows.
const PATH_SHOWN: usize = 400;

/// What [`NOTE`] says: the archive's path on its first line, then a line for
/// each change, a delete or a rename having no file to show for it.
pub(super) fn note_of(archive: &Path, changes: &[Change]) -> String {
    let mut lines = vec![archive.display().to_string(), String::new()];
    lines.extend(changes.iter().map(said_change));
    lines.join("\n") + "\n"
}

/// The same of `mount`'s changes. One whose file is somewhere other than at its own
/// name says where, and one whose file is among `coming`, still being copied in,
/// says that. It is listed all the same: the list is what keeps the tree, and the
/// file may arrive before the next one is written.
fn note_in(mount: &ArchiveMount, coming: &[PathBuf]) -> String {
    let mut lines = vec![mount.archive().display().to_string(), String::new()];
    lines.extend(mount.journal.changes().iter().map(|change| {
        let said = said_change(change);
        let place = match change {
            Change::Added { inner } | Change::Replaced { inner } => {
                Some(mount.place_of(inner)).filter(|at| at != inner)
            }
            _ => None,
        };
        let at = changed_file(mount, change);
        if at.is_some_and(|at| coming.iter().any(|coming| at.starts_with(coming))) {
            return format!("{said} (its copy hadn't finished when this was written)");
        }
        place.map_or(said.clone(), |at| format!("{said} (in {})", at.display()))
    }));
    lines.join("\n") + "\n"
}

fn said_change(change: &Change) -> String {
    match change {
        Change::Added { inner } => format!("added {inner}"),
        Change::Replaced { inner } => format!("changed {inner}"),
        Change::Deleted { inner } => format!("deleted {inner}"),
        Change::Renamed { from, to } => format!("renamed {from} to {to}"),
    }
}

/// Where the list of the staging tree `root`'s unwritten changes is.
fn note_beside(root: &Path) -> PathBuf {
    beside(root, NOTED)
}

/// The path of the folder `root`, its name followed by `what`.
pub(super) fn beside(root: &Path, what: &str) -> PathBuf {
    let mut name = root.file_name().unwrap_or_default().to_os_string();
    name.push(what);
    root.with_file_name(name)
}

/// Write the list of `changes` about to be made in the staging tree `root` of
/// `archive`. With none, or on a failure, the next
/// [`App::settle_unwritten_notes`] has the say.
pub(super) fn list_beside(root: &Path, archive: &Path, changes: &[Change]) {
    if !changes.is_empty() {
        let note = note_of(archive, changes);
        let _ = crate::state::private::write(&note_beside(root), note.as_bytes());
    }
}

/// Keep the staging tree `root` of a spyc that has gone, whose list of
/// unwritten changes is at `note`. The list goes last, so a start that sweeps
/// at the same moment never sees the tree without it. A tree that can't be
/// moved stays, with its list, for the next start.
pub(super) fn keep_left(root: &Path, note: &Path) {
    use crate::state::private;
    let Ok(text) = private::read_to_string(note) else {
        return;
    };
    let had_tree = private::look(root).is_ok();
    let Ok(kept) = keep(root, &text) else {
        return;
    };
    if private::remove(note).is_err() && !had_tree {
        // Another spyc starting now kept it first.
        let _ = private::remove_tree(&kept);
    }
}

/// Keep what an editor saved to its copy of a member and the spyc that handed
/// it the copy, gone since, never took back: the whole folder, what the editor
/// itself left there with it. A copy that holds nothing new stays where it is:
/// its editor may still be open.
pub(super) fn keep_left_saves() {
    use crate::state::private;
    let Some(root) = crate::state::state_root() else {
        return;
    };
    for entry in private::list(&root.join("edits")).unwrap_or_default() {
        if !entry.is_dir() || !super::left_by_one_gone(&entry.name.to_string_lossy()) {
            continue;
        }
        let note = private::note_beside(&entry.path);
        let taken = private::read_to_string(&note)
            .ok()
            .and_then(|text| serde_json::from_str::<Taken>(&text).ok());
        if let Some(taken) = taken.filter(|t| t.saved_since(&entry.path))
            && keep_save(&entry.path, &taken).is_ok()
        {
            let _ = private::remove(&note);
        }
    }
}

/// Move the editor's `folder` to a kept folder of its own, where its member's
/// folder is in the archive. Of two spycs starting at once one moves it, and
/// the other keeps nothing.
fn keep_save(folder: &Path, taken: &Taken) -> std::io::Result<()> {
    use crate::state::private;
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let kept = super::archives_root()
        .ok_or(std::io::ErrorKind::NotFound)?
        .join(format!("{KEPT}{}-{name}", crate::sysinfo::epoch_nanos()));
    // As the archive has it, unless the note was changed to lead elsewhere.
    let within = Path::new(&taken.inner)
        .parent()
        .filter(|p| {
            p.components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        })
        .unwrap_or_else(|| Path::new(""));
    let changes = [Change::Replaced {
        inner: taken.inner.clone(),
    }];
    let to = if within.as_os_str().is_empty() {
        kept.join(FILES)
    } else {
        kept.join(FILES).join(within)
    };
    let moved = private::make_dir(to.parent().unwrap_or(&kept))
        .and_then(|()| {
            let note = note_of(Path::new(&taken.archive), &changes);
            private::write(&kept.join(NOTE), note.as_bytes())
        })
        .and_then(|()| private::rename(folder, &to));
    if moved.is_err() {
        let _ = private::remove_tree(&kept);
    }
    moved
}

/// The folders of kept changes, each with its archive's path, oldest first.
fn kept_folders() -> Vec<(PathBuf, PathBuf)> {
    let Some(root) = super::archives_root() else {
        return Vec::new();
    };
    let mut kept: Vec<(PathBuf, PathBuf)> = crate::state::private::list(&root)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.is_dir() && e.name.to_string_lossy().starts_with(KEPT))
        .map(|e| {
            let note = crate::state::private::read_to_string(&e.path.join(NOTE));
            let archive = note.ok().and_then(|n| n.lines().next().map(PathBuf::from));
            let archive = archive.unwrap_or_else(|| PathBuf::from("an archive"));
            (e.path, archive)
        })
        .collect();
    kept.sort();
    kept
}

/// Move the staging tree `root` to a kept folder with `note` in it, and
/// return the folder. The note is written first: a crash in between leaves
/// the tree where it was. A mount that extracted nothing has no tree.
pub(super) fn keep(root: &Path, note: &str) -> std::io::Result<PathBuf> {
    use crate::state::private;
    let name = root.file_name().unwrap_or_default().to_string_lossy();
    let kept = root.with_file_name(format!("{KEPT}{}-{name}", crate::sysinfo::epoch_nanos()));
    private::make_dir(&kept)?;
    let moved = private::write(&kept.join(NOTE), note.as_bytes()).and_then(|()| {
        match private::rename(root, &kept.join(FILES)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    });
    if let Err(e) = moved {
        let _ = private::remove_tree(&kept);
        return Err(e);
    }
    Ok(kept)
}
