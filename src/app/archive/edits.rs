//! Staged copies and the edits made to them: watching each mount's staging
//! folder and what spyc hands an editor, mapping a staged file back to its
//! member, recording a change as pending, and checking a mount for changes,
//! so the badge, the entry menu, `:archive info` and the write all agree.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};

use super::given::{Placed, added_again, is_saved, unrecorded_save};
use crate::app::archive_ops::MaterializeThen;
use crate::app::file_ops::PagerDest;
use crate::app::{App, Effect, Message, Wake};
use crate::archive::Change;
use crate::archive::given::{Given, Owner};
use crate::archive::index::ArchiveEntryKind;
use crate::archive::journal::{StagedStat, StagedStats};
use crate::archive::mount::ArchiveMount;

/// A watch on a mount's staging folder, started on the mount's worker before
/// it records the folder, so every edit after the record is seen. Each member
/// the watch names waits in `touched` for the next check, which stats those
/// instead of every member the mount recorded. Dropping it stops the watch.
pub struct StagingWatch {
    _watcher: notify::RecommendedWatcher,
    /// The folder as the watch names paths under it: canonical, as FSEvents
    /// reports real paths.
    root: PathBuf,
    seen: Receiver<Seen>,
    /// Members the watch named that no check has looked at yet.
    touched: HashSet<String>,
    /// The same of paths a member had before (`ArchiveMount::given`).
    pub(super) old_paths: HashSet<PathBuf>,
    #[cfg(test)]
    tx: Sender<Seen>,
}

/// A member's staged copy handed to an editor as a copy in a private folder
/// under the state root that spyc holds open (`App::editor_target`). The
/// folder goes when this does.
#[derive(Debug)]
pub struct EditorCopy {
    archive: PathBuf,
    staged: PathBuf,
    /// The member's journal path.
    inner: String,
    /// The editor's path in `ArchiveMount::given`: no file in the staging tree,
    /// but what follows the member through each write as one there does.
    known: PathBuf,
    /// The archive was written and is being read again: its mount is gone for
    /// the moment, so the copy waits for it (`App::rejoin_editor_copies`).
    rereading: bool,
    /// The copy's path, by which a failed put-back names it.
    copy: PathBuf,
    /// The copy's name in `folder`.
    name: std::ffi::OsString,
    /// The copy's size and modification time when spyc last looked.
    seen: Option<(u64, std::time::SystemTime)>,
    /// What was last saved to it couldn't be put back, and is nowhere else.
    pub(super) only_here: bool,
    /// What it held when the staged copy last held the same.
    pub(super) taken: super::kept::Taken,
    /// Whether the note beside `folder` says so.
    pub(super) noted: bool,
    pub(super) folder: crate::state::private::HeldFolder,
}

/// What a staging watch saw.
pub(in crate::app) enum Seen {
    /// These paths changed.
    Paths(Vec<PathBuf>),
    /// It dropped events or failed, so it can no longer say what changed.
    Lost,
}

impl std::fmt::Debug for StagingWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StagingWatch")
            .field("root", &self.root)
            .field("touched", &self.touched.len())
            .finish_non_exhaustive()
    }
}

impl StagingWatch {
    /// Watch `staging_root`, making it first, waking the loop through `wake`
    /// on each change. `None` when no watch can be set up, as when inotify
    /// runs out of watches: the mount's checks then stat every member it
    /// recorded.
    pub(in crate::app) fn start(staging_root: &Path, wake: Sender<Message>) -> Option<Self> {
        crate::state::private::make_dir(staging_root).ok()?;
        let root = std::fs::canonicalize(staging_root).ok()?;
        let (tx, seen) = std::sync::mpsc::channel();
        #[cfg(test)]
        let inject = tx.clone();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let event = match res {
                Ok(ev) if ev.need_rescan() => Seen::Lost,
                // spyc reading a copy is not a change to it.
                Ok(ev) if crate::app::watch::is_readonly_access(ev.kind) => return,
                Ok(ev) => Seen::Paths(ev.paths),
                Err(_) => Seen::Lost,
            };
            let _ = tx.send(event);
            let _ = wake.send(Message::Wake(Wake::Archive));
        })
        .ok()?;
        notify::Watcher::watch(&mut watcher, &root, notify::RecursiveMode::Recursive).ok()?;
        Some(Self {
            _watcher: watcher,
            root,
            seen,
            touched: HashSet::new(),
            old_paths: HashSet::new(),
            #[cfg(test)]
            tx: inject,
        })
    }

    /// The members named and not yet checked.
    #[cfg(test)]
    pub(in crate::app) const fn touched(&self) -> &HashSet<String> {
        &self.touched
    }

    /// Have the next check look at `inner` as though the watch named it.
    pub(in crate::app) fn touch(&mut self, inner: &str) {
        self.touched.insert(inner.to_string());
    }

    /// Hand the watch `event` as though it saw it.
    #[cfg(test)]
    pub(in crate::app) fn inject(&self, event: Seen) {
        let _ = self.tx.send(event);
    }
}

impl EditorCopy {
    /// The archive whose member it is.
    pub(super) fn archive(&self) -> &Path {
        &self.archive
    }

    /// Whether the member has gone from `mount`, its own archive's.
    fn has_gone(&self, mount: &ArchiveMount) -> bool {
        (mount.given.get(&self.known)).is_some_and(|given| given.owner.is_gone())
    }

    /// Be of the member as `mount` has it now.
    fn follow(&mut self, mount: &ArchiveMount) {
        if let Some(Owner::Here(inner)) = mount.given.get(&self.known).map(|given| &given.owner) {
            self.inner.clone_from(inner);
            self.staged = mount.staging_root.join(mount.place_of(inner));
        }
    }
}

impl App {
    /// Whether a mount has anything a write would change — the journal, or a
    /// staged file that no longer matches what spyc wrote.
    pub(in crate::app) fn mount_is_dirty(&self, archive: &Path) -> bool {
        let Some(mount) = self.state.mounts.get(archive) else {
            return false;
        };
        mount.is_dirty() || differs(&mount.staged, &self.staged_now(mount))
    }

    /// Stat the members of `mount` a change could be in, keyed as the
    /// recorded stats are. With a watch on its staging folder, those are the
    /// members handed to an editor and the ones the watch named since the
    /// last check; without one, every member spyc recorded. Either way, the
    /// ones whose change is already pending too: noticing an edit ends the
    /// watch for it, and a write is planned from these. A file no record is of
    /// is there only as another program's save (`given`).
    pub(super) fn staged_now(&self, mount: &ArchiveMount) -> StagedStats {
        let mut now = self.staged_candidates_now(mount);
        now.retain(|inner, stat| {
            mount.staged.contains_key(inner)
                || mount.journal.is_replaced(inner)
                || unrecorded_save(mount, inner, stat, &self.runtime.archive_shared.placed)
        });
        now
    }

    fn staged_candidates_now(&self, mount: &ArchiveMount) -> StagedStats {
        let pending = mount.journal.changes().iter().filter_map(|c| match c {
            Change::Replaced { inner } => mount.index.get(inner),
            _ => None,
        });
        let Some(watch) = self.runtime.staging_watches.get(mount.archive()) else {
            let known = recorded_members(mount).chain(mount.unrecorded());
            return stats_of(&mount.staging_root, known.chain(pending));
        };
        stats_of(
            &mount.staging_root,
            mount
                .editing
                .iter()
                .chain(&watch.touched)
                .filter_map(|inner| mount.index.get(inner))
                .chain(pending),
        )
    }

    /// Archives carrying changes nobody has written back. Read at quit time, so
    /// the warning names them rather than counting silently.
    pub(in crate::app) fn dirty_mounts(&self) -> Vec<PathBuf> {
        self.state
            .mounts
            .iter()
            .map(|m| m.archive().to_path_buf())
            .filter(|a| self.mount_is_dirty(a))
            .collect()
    }

    /// Start watching a staged copy for a change spyc won't make itself.
    pub(in crate::app) fn watch_for_edits(&mut self, real: &Path) {
        let Some((archive, inner)) = self.staged_owner(real) else {
            return;
        };
        if let Some(mount) = self.state.mounts.get_mut(&archive)
            && !mount.editing.contains(&inner)
        {
            mount.editing.push(inner);
        }
    }

    /// The file an editor is handed for `real`. A member's staged copy is
    /// copied, read through the held state root, into a new private folder
    /// under the state root that spyc holds open
    /// (`state::private::edit_folder`), and named for the editor as the
    /// pager names a member (`state::private::member_path`);
    /// [`Self::put_back_edits`] reads what it saves there back through the
    /// held folder. A member over `state::private::MAX_READ_BACK` bytes,
    /// whose save spyc wouldn't read back, is refused. Any other file is
    /// itself.
    pub(in crate::app) fn editor_target(&mut self, real: &Path) -> anyhow::Result<PathBuf> {
        use crate::state::private::{self, MAX_READ_BACK};
        use anyhow::Context as _;
        let Some((archive, inner)) = self.staged_owner(real) else {
            return Ok(real.to_path_buf());
        };
        // What an editor still open on it has saved goes back first.
        self.put_back_edits();
        let name = real.file_name().context("a staged copy has a name")?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(
            &mut std::io::Read::take(private::open_member(real)?, MAX_READ_BACK + 1),
            &mut bytes,
        )
        .with_context(|| format!("reading {}", real.display()))?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_READ_BACK {
            anyhow::bail!(
                "{} is more than {MAX_READ_BACK} bytes, more than spyc reads back from an editor",
                real.display()
            );
        }
        // The file an editor has already, unless its text is no longer the
        // member's: the edit was discarded, or an agent saved another. That one
        // stays, as its editor may be open.
        let open = self.runtime.editor_copies.iter().find(|c| {
            c.staged == real
                && (c.folder.read(&c.name, MAX_READ_BACK)).is_ok_and(|had| had == bytes)
        });
        if let Some(open) = open {
            return Ok(private::member_path(&open.copy)?);
        }
        let folder = private::edit_folder()?;
        let copy = folder.path().join(name);
        crate::state::private::write(&copy, &bytes)
            .with_context(|| format!("writing {}", copy.display()))?;
        let named = private::member_path(&copy)?;
        let seen = folder.stamp(name);
        let taken = super::kept::Taken::new(&archive, inner.clone(), name, seen, &bytes);
        // Before the editor has it: `e` stops the loop until the editor
        // exits, and a spyc killed meanwhile writes nothing more.
        folder
            .note(&taken.to_note())
            .with_context(|| format!("writing the note beside {}", copy.display()))?;
        let known = known_to_an_editor(name);
        if let Some(mount) = self.state.mounts.get_mut(&archive) {
            let given = Given::of(inner.clone());
            mount.given.insert(known.clone(), given);
        }
        self.runtime.editor_copies.push(EditorCopy {
            archive,
            staged: real.to_path_buf(),
            inner,
            known,
            rereading: false,
            seen,
            only_here: false,
            taken,
            noted: true,
            copy,
            name: name.to_os_string(),
            folder,
        });
        Ok(named)
    }

    /// The file an editor is handed for `real`, watched for edits when it is
    /// a member's staged copy ([`Self::editor_target`]); `None`, and why
    /// flashed, when it can't be made.
    pub(in crate::app) fn editor_file(&mut self, real: &Path) -> Option<PathBuf> {
        self.watch_for_edits(real);
        match self.editor_target(real) {
            Ok(target) => Some(target),
            Err(e) => {
                self.state.flash_error(format!("archive: {e:#}"));
                None
            }
        }
    }

    /// Put each editor's copy whose size or time changed since spyc last
    /// looked back in its staged copy, through the held state root, when
    /// its bytes differ from the staged ones, and record the member as
    /// changed; whether any was, or something is said of one. The copy is
    /// read through its held folder (`state::private::HeldFolder::read`): a
    /// link, a FIFO, a file of another user's or one past its limit there is
    /// refused and said, never read. A copy whose mount is gone is dropped
    /// with its folder, unless the archive is only being read again after a
    /// write: what the editor saves meanwhile waits for the new mount.
    pub(in crate::app) fn put_back_edits(&mut self) -> bool {
        if self.runtime.editor_copies.is_empty() {
            return false;
        }
        let mounts = &mut self.state.mounts;
        self.runtime
            .editor_copies
            .retain(|c| c.rereading || mounts.get(&c.archive).is_some());
        let mut failed = Vec::new();
        let mut said = Vec::new();
        let mut put: Vec<(PathBuf, Vec<String>)> = Vec::new();
        for c in &mut self.runtime.editor_copies {
            if c.rereading {
                continue;
            }
            let now = c.folder.stamp(&c.name);
            if now == c.seen {
                continue;
            }
            c.seen = now;
            c.only_here = now.is_some();
            if now.is_none() {
                continue;
            }
            let saved = match c.folder.read(&c.name, crate::state::private::MAX_READ_BACK) {
                Ok(saved) => saved,
                Err(e) => {
                    failed.push(format!(
                        "archive: {} isn't put back: {e:#}",
                        c.copy.display()
                    ));
                    continue;
                }
            };
            if let Some(mount) = mounts.get_mut(&c.archive) {
                if c.has_gone(mount) {
                    let was = mount.given[&c.known].owner.name().to_string();
                    let inner = mount.bring_back(&c.known, &was);
                    said.push(added_again(&c.archive, &was, &inner));
                }
                c.follow(mount);
            }
            let mut staged = Vec::new();
            let same = crate::state::private::open_member(&c.staged)
                .and_then(|mut f| std::io::Read::read_to_end(&mut f, &mut staged))
                .is_ok()
                && staged == saved;
            if !same {
                // Its folder is gone when the archive was read again since.
                let folder = c.staged.parent().map(crate::state::private::make_dir);
                let written = folder
                    .unwrap_or(Ok(()))
                    .and_then(|()| crate::state::private::write(&c.staged, &saved));
                if let Err(e) = written {
                    failed.push(format!(
                        "archive: putting back {}: {e:#}; the edit is at {}",
                        c.staged.display(),
                        c.copy.display()
                    ));
                    continue;
                }
                put.push((c.archive.clone(), vec![c.inner.clone()]));
            }
            c.taken.now(now, &saved);
            c.only_here = false;
            c.noted = false;
        }
        let told = !said.is_empty() || !failed.is_empty();
        for what in said {
            self.state.flash_info(what);
        }
        for why in failed {
            self.state.flash_error(why);
        }
        self.record_replacements(put) || told
    }

    /// Drop each copy an editor has of a member of an archive just closed to make
    /// room, and say so: spyc can't tell whether that editor is still open, and one
    /// that is has nowhere left to save to. A copy whose archive went in another way
    /// had gone before ([`Self::put_back_edits`]). As an error, so that what the archive
    /// that opens has to say doesn't take its place unseen.
    pub(super) fn say_what_editors_lost(&mut self) {
        let mounts = &self.state.mounts;
        let (kept, lost): (Vec<_>, Vec<_>) = std::mem::take(&mut self.runtime.editor_copies)
            .into_iter()
            .partition(|c| c.rereading || mounts.get(&c.archive).is_some());
        self.runtime.editor_copies = kept;
        let Some(first) = lost.first() else {
            return;
        };
        let more = match lost.len() - 1 {
            0 => String::new(),
            n => format!(" (+{n} more)"),
        };
        self.state.flash_error(format!(
            "closed {} to make room; save any open edit of {}{more} elsewhere",
            super::display_name(&first.archive),
            first.name.to_string_lossy(),
        ));
    }

    /// `archive` was written and its mount goes for the re-read: each copy an
    /// editor has of its members waits for the new mount.
    pub(super) fn part_editor_copies(&mut self, archive: &Path) {
        for c in &mut self.runtime.editor_copies {
            if c.archive == archive {
                c.rereading = true;
            }
        }
    }

    /// `archive` is mounted again after a write: what an editor saves to a
    /// copy of one of its members goes back in the new staging tree.
    pub(super) fn rejoin_editor_copies(&mut self, archive: &Path) {
        let Some(mount) = self.state.mounts.get(archive) else {
            return;
        };
        for c in &mut self.runtime.editor_copies {
            if c.rereading && c.archive == archive {
                c.follow(mount);
                if c.has_gone(mount) {
                    // Another's place by now, perhaps.
                    c.staged = mount.staging_root.join(&c.known);
                }
                c.rereading = false;
            }
        }
    }

    /// The members of `archive` an editor has a copy of.
    pub(super) fn in_editors(&self, archive: &Path) -> impl Iterator<Item = String> {
        let copies = self.runtime.editor_copies.iter();
        copies
            .filter(move |c| c.archive == archive)
            .map(|c| c.inner.clone())
    }

    /// Why the staged file `real` can't go to an editor: it is a member of a
    /// read-only mount, which could never take the edit back. `None` for any
    /// other file.
    pub(in crate::app) fn staged_edit_refusal(&self, real: &Path) -> Option<String> {
        let at = self.mount_path_for_staged(real)?;
        let (mount, _) = self.state.mounts.resolve(&at)?;
        crate::app::state::archive::read_only_refusal(&mount.capability)
    }

    /// The mount and journal path a staged file stands for: by where the member
    /// is staged, whatever a pending rename shows at that name, and whether or
    /// not it is an archive open itself.
    pub(super) fn staged_owner(&self, real: &Path) -> Option<(PathBuf, String)> {
        let mut mounts = self.state.mounts.iter();
        let mount = mounts.find(|m| real.starts_with(&m.staging_root))?;
        let entry = mount.placed_at(real.strip_prefix(&mount.staging_root).ok()?)?;
        Some((mount.archive().to_path_buf(), entry.inner.clone()))
    }

    /// Where an op that wrote to `dest` wrote, as the user named it: the place
    /// in a mount a staging path stands for, else `dest`. A copy or put into a
    /// mount is pointed at the staging tree, and its message names the place.
    pub(in crate::app) fn shown_dest(&self, dest: &Path) -> PathBuf {
        self.mount_path_for_staged(dest)
            .unwrap_or_else(|| dest.to_path_buf())
    }

    /// The mount path a staged file stands in for — the inverse of
    /// `ArchiveMount::staging_path`, used to rewrite a held-back effect.
    pub(super) fn mount_path_for_staged(&self, real: &Path) -> Option<PathBuf> {
        let mount = self
            .state
            .mounts
            .iter()
            .find(|m| real.starts_with(&m.staging_root))?;
        let rel = real.strip_prefix(&mount.staging_root).ok()?;
        // A case-colliding member stages under the reserved directory.
        let rel = crate::archive::index::inner_of_staged(rel);
        // The staging root stands for the archive itself, named without the
        // trailing `/` an empty join adds.
        if rel.is_empty() {
            return Some(mount.archive().to_path_buf());
        }
        Some(mount.archive().join(rel))
    }

    /// Do `then` with a member whose bytes are there already. The user is still
    /// where they asked, so it opens as a file outside an archive does.
    pub(super) fn do_with_staged(&mut self, then: MaterializeThen, staged: &Path) -> Vec<Effect> {
        match then {
            MaterializeThen::OpenPager(dest) => self.open_where_asked(staged, dest),
            then => self.do_after_materialize(then, staged),
        }
    }

    /// Open an already-extracted member, or a file that is no archive after
    /// all, as `Enter` and `D` do any file. It is read through the held state
    /// root (`FileSeek::read`).
    pub(super) fn open_staged_in_pager(&mut self, real: &Path, dest: PagerDest) {
        let op = self.page_file(real, dest);
        #[cfg(test)]
        {
            self.runtime.listing_refresh.paging += 1;
        }
        self.spawn_file_op(op);
    }

    /// Stat every pending addition into its mount's `staged` map.
    ///
    /// An addition's bytes arrive by a *copy* the effect layer runs, so neither
    /// filler of that map ever sees one: `on_disk_stats` walks the index,
    /// which an addition is by definition not in, and `record_staged` runs off a
    /// materialize outcome, which a copy doesn't produce. The listing reads the
    /// map, so every put member listed as `size = 0, mtime = epoch` — an empty
    /// file, in the one listing with no on-disk row to compare it against.
    ///
    /// Re-stat rather than insert-once: a put member can be edited afterwards, and
    /// there is no reason for its row to keep describing the file it arrived as.
    /// Additions are user puts, so this is a handful of stats, not a walk.
    pub(in crate::app) fn record_staged_additions(&mut self) {
        if self.state.mounts.is_empty() {
            return;
        }
        let archives: Vec<PathBuf> = self
            .state
            .mounts
            .iter()
            .map(|m| m.archive().to_path_buf())
            .collect();
        for archive in archives {
            let Some(mount) = self.state.mounts.get_mut(&archive) else {
                continue;
            };
            let additions: Vec<String> =
                mount.journal.additions().map(ToString::to_string).collect();
            for inner in additions {
                let at = mount.staging_root.join(mount.journal.place_of(&inner));
                let Ok(md) = std::fs::metadata(at) else {
                    continue;
                };
                mount.staged.insert(
                    inner,
                    crate::archive::journal::StagedStat {
                        size: md.len(),
                        mtime: md.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH),
                        is_dir: md.is_dir(),
                    },
                );
            }
        }
    }

    /// A late save is a file to add: give it its row, and record where it is, a path
    /// given out from then on.
    pub(super) fn show_additions(&mut self) {
        self.record_staged_additions();
        self.state.show_mounts();
    }

    /// Take what each staging watch saw since the loop last looked: each
    /// member it named waits in its `touched` for a check. A watch that can
    /// no longer say what changed is dropped, and its mount is checked by
    /// statting every member it recorded again; so is a watch whose mount is
    /// gone.
    pub(in crate::app) fn note_staging_edits(&mut self) {
        if self.runtime.staging_watches.is_empty() {
            return;
        }
        let mut named: Vec<(PathBuf, String)> = Vec::new();
        let mut old: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut dropped: Vec<PathBuf> = Vec::new();
        for (archive, watch) in &self.runtime.staging_watches {
            let Some(mount) = self.state.mounts.get(archive) else {
                dropped.push(archive.clone());
                continue;
            };
            for event in watch.seen.try_iter() {
                let Seen::Paths(paths) = event else {
                    dropped.push(archive.clone());
                    break;
                };
                for path in paths {
                    let Ok(rel) = path.strip_prefix(&watch.root) else {
                        continue;
                    };
                    if mount.given.contains_key(rel) {
                        old.push((archive.clone(), rel.to_path_buf()));
                    }
                    if let Some((owner, inner)) = self.staged_owner(&mount.staging_root.join(rel))
                        && owner == *archive
                    {
                        named.push((owner, inner));
                    }
                }
            }
        }
        for archive in dropped {
            self.runtime.staging_watches.remove(&archive);
        }
        for (archive, inner) in named {
            if let Some(watch) = self.runtime.staging_watches.get_mut(&archive) {
                watch.touched.insert(inner);
            }
        }
        for (archive, rel) in old {
            if let Some(watch) = self.runtime.staging_watches.get_mut(&archive) {
                watch.old_paths.insert(rel);
            }
        }
    }

    /// Each mount's members worth a stat, by archive: those handed to an
    /// editor, and, for a mount whose staging folder is watched, those the
    /// watch named, which this takes. A mount that isn't watched adds every
    /// member it recorded, and those at a path given out before, when `every`
    /// is set, or there are at most [`AUTO_SCAN_MAX`].
    fn edit_candidates(&mut self, every: bool) -> Vec<(PathBuf, Vec<String>)> {
        self.note_staging_edits();
        let mut out = Vec::new();
        for m in self.state.mounts.iter() {
            let mut candidates: Vec<String> = m.editing.clone();
            let more: Vec<String> = match self.runtime.staging_watches.get_mut(m.archive()) {
                Some(watch) => watch.touched.drain().collect(),
                None if every || m.staged.len() + m.given.len() <= AUTO_SCAN_MAX => {
                    let unrecorded = m.unrecorded().map(|entry| &entry.inner);
                    m.staged.keys().chain(unrecorded).cloned().collect()
                }
                None => Vec::new(),
            };
            for inner in more {
                if !candidates.contains(&inner) {
                    candidates.push(inner);
                }
            }
            out.push((m.archive().to_path_buf(), candidates));
        }
        out
    }

    /// Notice a staged member that changed, and record it as a pending change.
    ///
    /// Runs on every loop wake. An edit is otherwise invisible until something
    /// asks the disk, and the *draw* pass can't: a staged copy that supersedes its
    /// archived bytes has to be in the Model for the badge, `:archive info` and
    /// the repack to agree about it.
    ///
    /// Deliberately **not** limited to members spyc handed to an editor. There are
    /// several routes to the same staged file — the pager's `v` edits its own
    /// `source_path`, an agent in the pane can write it, so can `!vim` — and a fix
    /// that only watched the ones spyc knew about left the badge blank for all of
    /// them. What bounds the cost instead is the watch on each mount's staging
    /// folder, which names the members that changed, so only those are
    /// statted, however large the archive. A mount without a watch is bounded
    /// by the size of its staged set: it holds only members that have
    /// actually been extracted, which for a zip is whatever the user has read.
    /// Past [`AUTO_SCAN_MAX`] — a streamed tarball, where mounting extracts
    /// everything — statting it on every keypress would be visible jank, so
    /// those fall back to [`Self::scan_archive_edits`] at the moments
    /// something reports or writes, plus the `editing` set, which stays cheap
    /// however large the archive is.
    pub(in crate::app) fn settle_archive_edits(&mut self) -> bool {
        if self.state.mounts.is_empty() {
            return false;
        }
        self.look_for_edits(false)
    }

    /// The same over every staged member of a mount that isn't watched — for
    /// the moments something is about to *report* on an archive or write it,
    /// where an agent's edit to a member the user never opened has to be
    /// caught too. Costs a stat per staged member of each such mount, so it
    /// runs on those moments rather than on a timer. A watched mount costs
    /// what [`Self::settle_archive_edits`] does: its watch names that edit.
    pub(in crate::app) fn scan_archive_edits(&mut self) -> bool {
        if self.state.mounts.is_empty() {
            return false;
        }
        self.look_for_edits(true)
    }

    fn look_for_edits(&mut self, every: bool) -> bool {
        let taken_back = self.put_back_edits();
        let candidates = self.edit_candidates(every);
        let changed = self.record_changed(candidates);
        let old = self.take_old_path_saves(every);
        taken_back || changed || old
    }

    /// Record which of each mount's `candidates` changed.
    fn record_changed(&mut self, candidates: Vec<(PathBuf, Vec<String>)>) -> bool {
        let found: Vec<(PathBuf, Vec<String>)> = candidates
            .into_iter()
            .filter_map(|(archive, candidates)| {
                let mount = self.state.mounts.get(&archive)?;
                let changed =
                    changed_among(mount, &candidates, &self.runtime.archive_shared.placed);
                (!changed.is_empty()).then_some((archive, changed))
            })
            .collect();
        self.record_replacements(found)
    }

    /// Enter the detected changes into each journal, and stop watching them.
    /// One already there isn't entered twice, and a member the archive no
    /// longer holds, removed while an editor had it open, is one to add.
    pub(super) fn record_replacements(&mut self, found: Vec<(PathBuf, Vec<String>)>) -> bool {
        let any = !found.is_empty();
        let mut added = false;
        for (archive, changed) in found {
            let Some(mount) = self.state.mounts.get_mut(&archive) else {
                continue;
            };
            for inner in changed {
                let known = mount.journal.has_change(&inner) || mount.journal.is_addition(&inner);
                if !known && mount.index.get(&inner).is_some() {
                    mount.journal.replace(&inner);
                } else if !known {
                    mount.journal.add(&inner);
                    added = true;
                }
                mount.editing.retain(|w| *w != inner);
            }
        }
        if added {
            self.show_additions();
        } else if any {
            // The rows are cached against `list_generation`, and an edit doesn't
            // change which rows exist — only what one of them should now say. The
            // rebuild is what makes the marker appear rather than waiting for the
            // next unrelated listing change. Either column may show the archive,
            // or the directory it lives in.
            for side in self.state.active_sides() {
                self.state.rebuild_rows_keeping_cursor_for(side);
            }
        }
        any
    }
}

/// A path no member's copy has, for the one an editor is handed as `name`.
fn known_to_an_editor(name: &std::ffi::OsStr) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Path::new(crate::archive::index::STAGING_RESERVED)
        .join(format!("editor-{n}"))
        .join(name)
}

/// The members spyc extracted, by what it recorded: statting only these costs
/// a stat per extracted member however large the archive.
fn recorded_members(mount: &ArchiveMount) -> impl Iterator<Item = &crate::archive::IndexEntry> {
    mount
        .staged
        .keys()
        .filter_map(|inner| mount.index.get(inner))
}

/// Stat every member of `index` with a file in the staging tree `staging_root`,
/// whoever put it there: what a new mount records as spyc's own, and what a
/// write's re-read would otherwise wipe. Both run on the archive worker, as a
/// stat per member is a walk of the whole archive. A tree with nothing in it,
/// as a seekable mount's is when it is read, has no member to stat, and one
/// look says so.
pub(in crate::app) fn on_disk_stats(
    index: &crate::archive::index::ArchiveIndex,
    staging_root: &Path,
) -> StagedStats {
    if holds_nothing(staging_root) {
        return StagedStats::new();
    }
    stats_of(staging_root, index.entries.iter())
}

/// Whether `dir` is missing or empty. A read that fails otherwise says
/// neither, so the walk still runs.
fn holds_nothing(dir: &Path) -> bool {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_none(),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

fn stats_of<'a>(
    staging_root: &Path,
    entries: impl Iterator<Item = &'a crate::archive::IndexEntry>,
) -> StagedStats {
    let mut now = StagedStats::new();
    // A file where a folder of the archive's would be is another member's
    // (`IndexEntry::has_bytes_at`).
    for entry in entries.filter(|e| e.kind != ArchiveEntryKind::Dir) {
        let path = crate::archive::listing::staging_path(staging_root, entry);
        let Ok(md) = stat_staged(&path) else {
            continue;
        };
        // Directories are skipped: a staging directory's mtime moves whenever
        // *any* member inside it is written, so counting it would report a change
        // to a member nobody touched.
        if md.is_dir() {
            continue;
        }
        now.insert(
            entry.inner.clone(),
            crate::archive::journal::StagedStat {
                size: md.len(),
                mtime: md.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH),
                is_dir: md.is_dir(),
            },
        );
    }
    now
}

/// Stat a staged copy. A test counts them on its own thread: a check for
/// changes costs one per member it looks at.
fn stat_staged(path: &Path) -> std::io::Result<std::fs::Metadata> {
    #[cfg(test)]
    STAGED_STATS.update(|n| n + 1);
    std::fs::metadata(path)
}

/// The same as a record of it has it; `None` with nothing there.
pub(super) fn stat_file(path: &Path) -> Option<StagedStat> {
    let md = stat_staged(path).ok()?;
    Some(StagedStat {
        size: md.len(),
        mtime: md.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH),
        is_dir: md.is_dir(),
    })
}

#[cfg(test)]
thread_local! {
    static STAGED_STATS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many staged copies this thread has statted since it last asked.
#[cfg(test)]
pub(in crate::app) fn staged_stats_taken() -> usize {
    STAGED_STATS.with(|n| n.replace(0))
}

/// How many staged members spyc will stat on every loop wake to notice an edit.
///
/// A handful of reads costs nothing; a streamed tarball's whole member list would
/// cost tens of milliseconds per keypress.
pub(super) const AUTO_SCAN_MAX: usize = 256;

/// Which of `candidates` has a staged copy that no longer matches what spyc
/// recorded, or that no record is of and isn't spyc's own ([`unrecorded_save`])
/// — skipping any whose change is already recorded.
fn changed_among(mount: &ArchiveMount, candidates: &[String], placed: &Placed) -> Vec<String> {
    candidates
        .iter()
        .filter(|inner| !mount.journal.has_change(inner))
        .filter(|inner| {
            let Some(entry) = mount.index.get(inner) else {
                return false;
            };
            let Some(now) = stat_file(&mount.staging_path(entry)).filter(|now| !now.is_dir) else {
                return false;
            };
            is_saved(mount, inner, &now, placed)
        })
        .cloned()
        .collect()
}

/// `inner`, a member or a folder of them, was removed from `mount`: a change
/// pending to one goes with it, so that only a save made since is another.
pub(super) fn let_changes_go(mount: &mut ArchiveMount, inner: &str) {
    let ArchiveMount { index, journal, .. } = &*mount;
    let changes = journal.changes().iter();
    let went = changes.filter_map(|change| match change {
        Change::Replaced { inner: changed } if Path::new(changed).starts_with(inner) => {
            index.get(changed)
        }
        _ => None,
    });
    let went: Vec<_> = went
        .map(|entry| (entry.inner.clone(), stat_file(&mount.staging_path(entry))))
        .collect();
    for (member, now) in went {
        match now {
            Some(now) => mount.staged.insert(member, now),
            None => mount.staged.remove(&member),
        };
    }
}

/// Whether anything staged differs from what spyc recorded when it wrote it.
pub(super) fn differs(
    recorded: &crate::archive::journal::StagedStats,
    now: &crate::archive::journal::StagedStats,
) -> bool {
    now.iter()
        .any(|(inner, current)| recorded.get(inner) != Some(current))
}
