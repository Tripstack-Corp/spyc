//! Harpoon — a small, hand-curated, worktree-scoped list of file
//! pointers for muscle-memory navigation.
//!
//! The model is borrowed directly from ThePrimeagen's neovim plugin:
//! you "harpoon" a file (`Ha`), then jump back to it instantly via
//! its slot number (`H1`..`H9`). The whole point is single-keystroke
//! recall of the 3-5 files you're cycling between *right now* — not
//! a bookmarks system, not a fuzzy finder, not an MRU.
//!
//! Spyc-specific tweaks vs. the original:
//!   - **Files OR directories** — harpoon was files-only, but spyc is
//!     a file manager. Harpooning a directory is a useful "the place
//!     I'm working in" primitive; jumping into it chdirs there.
//!   - **9 slots** (vs. harpoon's typical 4) since `H<digit>` only
//!     costs one chord regardless of count.
//!   - **Cursor-land semantics**: jumping to a file places the cursor
//!     on it in its parent dir, leaving the verb (`Enter` / `V` /
//!     `^a s`) to the user. Spyc is "navigate first, decide second."
//!
//! Persistence: `$XDG_STATE_HOME/spyc/harpoon/<basename>.<hash>.toml`,
//! one file per worktree keyed by the column's worktree root (the App
//! layer picks the key via `AppState::harpoon_root` — repo root, else
//! `PROJECT_HOME`). Auto-saved on every mutation. The hash component is a
//! 64-bit `DefaultHasher` digest of the absolute key path, hex-encoded; the
//! `<basename>` prefix is a human-readable disambiguator. If `DefaultHasher`
//! ever changes across Rust versions, users will see a fresh empty list
//! rather than a corrupt one — the old file becomes an orphan.
//!
//! This struct is key-agnostic: it persists keyed by whatever `project` path
//! it's handed. `App::reconcile_harpoon` swaps a column's list (per-column,
//! on `Commander`) whenever that column's worktree root shifts — so `b` in a
//! separate worktree gets its own bookmarks, never `a`'s. Several may hold one
//! worktree's list (two columns, two projects, two spycs), so a change is made
//! through [`Harpoon::change`], to the list as it is saved, never to an older
//! copy; `App::change_harpoon` hands the result to this spyc's other columns
//! there, and a second spyc takes it up at its own next change, `Hh`, `=h` or
//! `H1`..`H9`. Missing files are *not* auto-pruned (the user may have just reverted a deletion); `Hjump`
//! flashes "gone" if the path no longer resolves and bails.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Hard cap on slots — matches `H1`..`H9` chord coverage.
pub const MAX_SLOTS: usize = 9;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Harpoon {
    /// Ordered absolute paths. Index 0 is slot 1 (`H1`), index 8 is
    /// slot 9 (`H9`). Empty slots are simply absent (no `None` holes).
    #[serde(default)]
    pub slots: Vec<PathBuf>,
    /// `PROJECT_HOME` this list is scoped to. Stored for sanity-check
    /// on load — if it disagrees with the active project, treat the
    /// list as empty (defensive; shouldn't happen given filename
    /// keying).
    #[serde(default)]
    pub project: PathBuf,

    /// Cached set of slot paths plus all their ancestor directories,
    /// used by `=h` to filter the listing. Recomputed on every
    /// mutation. Not persisted.
    #[serde(skip)]
    ancestor_cache: HashSet<PathBuf>,

    /// The last save failed, so this copy holds a change the file doesn't.
    #[serde(skip)]
    unsaved: bool,
}

impl Harpoon {
    /// Slot index `n` (1-based, `H1`..`H9`). Returns `None` if empty
    /// or out of range.
    pub fn get(&self, n: u8) -> Option<&Path> {
        if n == 0 || n as usize > MAX_SLOTS {
            return None;
        }
        self.slots.get((n - 1) as usize).map(PathBuf::as_path)
    }

    pub const fn is_full(&self) -> bool {
        self.slots.len() >= MAX_SLOTS
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.position(path).is_some()
    }

    /// Append a path to the list. Idempotent (already-harpooned paths
    /// are no-ops). Returns `Added(slot)` with the 1-based slot number
    /// on success, `AlreadyPresent` if the path was already harpooned,
    /// or `Full` if all slots are taken.
    pub fn append(&mut self, path: PathBuf) -> AppendResult {
        if self.contains(&path) {
            return AppendResult::AlreadyPresent;
        }
        if self.is_full() {
            return AppendResult::Full;
        }
        self.slots.push(path);
        self.rebuild_ancestors();
        AppendResult::Added(self.slots.len() as u8)
    }

    /// Remove the first slot matching `path`. Returns the slot number
    /// that was removed (1-based), or `None` if not present.
    pub fn remove(&mut self, path: &Path) -> Option<u8> {
        let idx = self.position(path)?;
        self.slots.remove(idx);
        self.rebuild_ancestors();
        Some((idx + 1) as u8)
    }

    /// The 0-based index of `path`, if it is in the list.
    pub fn position(&self, path: &Path) -> Option<usize> {
        self.slots.iter().position(|p| p == path)
    }

    /// Put `first` ahead of `then`, the two trading places when it is behind.
    /// Used by the menu's reorder bindings. By path, so what a second spyc
    /// moved since the menu was drawn stays moved; no-op if either is gone.
    pub fn put_ahead(&mut self, first: &Path, then: &Path) {
        if let (Some(f), Some(t)) = (self.position(first), self.position(then))
            && f > t
        {
            self.swap(f, t);
        }
    }

    /// Swap two slots (0-based). No-op if either index is out of range.
    pub fn swap(&mut self, a: usize, b: usize) {
        if a < self.slots.len() && b < self.slots.len() && a != b {
            self.slots.swap(a, b);
            // Ancestors don't change on swap, but cache rebuild is
            // cheap and keeps semantics clean.
        }
    }

    /// Set of paths that should match `=h`: every slot path plus
    /// every ancestor directory of every slot path, all the way to
    /// the filesystem root. Used to render `foo/` when `src/foo/bar`
    /// is harpooned and you're viewing `src/`.
    pub const fn ancestor_set(&self) -> &HashSet<PathBuf> {
        &self.ancestor_cache
    }

    fn rebuild_ancestors(&mut self) {
        let mut set = HashSet::with_capacity(self.slots.len() * 4);
        for path in &self.slots {
            set.insert(path.clone());
            for ancestor in path.ancestors().skip(1) {
                set.insert(ancestor.to_path_buf());
            }
        }
        self.ancestor_cache = set;
    }

    // ---- persistence ------------------------------------------------

    /// On-disk path for the harpoon file scoped to `project`. Returns
    /// `None` on exotic systems with no `$HOME` or `$XDG_STATE_HOME`.
    pub fn disk_path(project: &Path) -> Option<PathBuf> {
        let dir = state_dir()?.join("harpoon");
        let basename = project
            .file_name()
            .map_or_else(|| "_root".to_string(), |n| sanitize(&n.to_string_lossy()));
        // Hash of the absolute project path so two projects with the
        // same basename don't collide (e.g. `~/work/spyc` vs `~/play/spyc`).
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        project.hash(&mut hasher);
        let hash = hasher.finish();
        Some(dir.join(format!("{basename}.{hash:016x}.toml")))
    }

    /// Best-effort load. Missing or malformed file → empty harpoon
    /// scoped to `project`. The on-disk `project` field is rechecked
    /// against the caller's `project` for sanity; if they disagree
    /// (shouldn't happen given filename keying) we discard the loaded
    /// list rather than apply someone else's slots.
    pub fn load(project: &Path) -> Self {
        let mut h = Self::read(project).unwrap_or_else(|| Self {
            project: project.to_path_buf(),
            ..Default::default()
        });
        h.project = project.to_path_buf(); // ensure set even on fallback
        h.rebuild_ancestors();
        h
    }

    /// The saved list of `project`; `None` when there is none to read.
    fn read(project: &Path) -> Option<Self> {
        let path = Self::disk_path(project)?;
        let text = crate::state::private::read_to_string(&path).ok()?;
        let parsed: Self = toml::from_str(&text).ok()?;
        (parsed.project == project).then_some(parsed)
    }

    /// Make `edit` to the list as it is saved now, not to this copy, since a
    /// second spyc may have changed the file meanwhile, and save it. The file
    /// is read, changed and written under a lock, so two spycs' changes at once
    /// are both kept.
    ///
    /// `Err` when it couldn't be saved. This copy then keeps the change, and
    /// the next one starts from it; only a lock another spyc still holds
    /// ([`LOCK_WAIT`]) leaves the list as it was. With no saved list to read,
    /// this copy is what is changed and saved.
    pub fn change<R>(&mut self, edit: impl FnOnce(&mut Self) -> R) -> std::io::Result<R> {
        let lock = match lock_lists() {
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Err(e),
            lock => lock,
        };
        self.refresh();
        let before = self.slots.clone();
        let done = edit(self);
        if self.unsaved || self.slots != before {
            self.unsaved = true;
            let _held = lock?;
            self.save()?;
            self.unsaved = false;
        }
        Ok(done)
    }

    /// Take up the list as it is saved now, for a key that shows it or goes to
    /// a slot: a second spyc may have changed it. A copy holding an unsaved
    /// change stays as it is.
    pub fn refresh(&mut self) {
        if !self.unsaved
            && let Some(saved) = Self::read(&self.project)
        {
            self.slots = saved.slots;
            self.rebuild_ancestors();
        }
    }

    /// Whether this copy holds a change the saved list doesn't.
    pub const fn is_unsaved(&self) -> bool {
        self.unsaved
    }

    /// Try again to save a change whose save failed; nothing to do otherwise.
    pub fn save_unsaved(&mut self) -> std::io::Result<()> {
        if self.unsaved {
            self.change(|_| ())?;
        }
        Ok(())
    }

    /// Serialize and write. Creates the parent directory if needed.
    /// Errors are returned to the caller so the App can flash them.
    fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::disk_path(&self.project) else {
            return Ok(());
        };
        let text = toml::to_string(self).unwrap_or_default();
        #[cfg(test)]
        if let Some(look) = tests::SAVING.take() {
            look();
        }
        crate::state::private::write(&path, text.as_bytes())
    }
}

/// How long a change waits for the lists' lock: far past the longest a peer
/// holds it, one small file read and written.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// How often a change asks for a lock a peer holds.
const LOCK_RETRY: std::time::Duration = std::time::Duration::from_millis(2);

/// A lock [`locked`] took, let go when dropped.
#[derive(Debug)]
pub(super) struct Locked(std::fs::File);

#[cfg(test)]
impl Locked {
    /// Another handle on its file, as a child being started has one until it
    /// execs.
    pub(super) fn copy(&self) -> std::fs::File {
        self.0.try_clone().expect("a copy of the file")
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        // A child forked meanwhile and not yet exec'd has a copy of the file,
        // and with it the lock (#2661).
        let _ = rustix::fs::flock(&self.0, rustix::fs::FlockOperation::Unlock);
    }
}

/// Take the lock every change to a saved list is made under: one `flock` for
/// every worktree's list, which the kernel lets go when its spyc dies.
/// `WouldBlock` when another spyc holds it past [`LOCK_WAIT`]; `None` with no
/// state directory, or no locks in it.
fn lock_lists() -> std::io::Result<Option<Locked>> {
    use rustix::fs::{FlockOperation, OFlags, flock};
    let Some(dir) = state_dir() else {
        return Ok(None);
    };
    let file =
        crate::state::private::open_file(&dir.join("harpoon/changing.lock"), OFlags::empty())?;
    locked(file, |file| {
        flock(file, FlockOperation::NonBlockingLockExclusive)
    })
}

/// `file` once `lock` has locked it, asked again while a peer holds it; `None`
/// where the file system has no `flock`, as a list is then changed without it.
pub(super) fn locked(
    file: std::fs::File,
    lock: impl Fn(&std::fs::File) -> rustix::io::Result<()>,
) -> std::io::Result<Option<Locked>> {
    use rustix::io::Errno;
    let until = std::time::Instant::now() + LOCK_WAIT;
    loop {
        match lock(&file) {
            Ok(()) => return Ok(Some(Locked(file))),
            Err(Errno::WOULDBLOCK) if std::time::Instant::now() < until => {
                std::thread::sleep(LOCK_RETRY);
            }
            Err(Errno::WOULDBLOCK) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "another spyc is changing a harpoon list; nothing was changed",
                ));
            }
            Err(e) if no_locks_here(e) => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    }
}

/// Whether `e` says the file system has no `flock`. Two of these are one number
/// on Linux, so they can't be arms of a `match`.
fn no_locks_here(e: rustix::io::Errno) -> bool {
    use rustix::io::Errno;
    [Errno::NOTSUP, Errno::OPNOTSUPP, Errno::NOLCK, Errno::NOSYS].contains(&e)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppendResult {
    Added(u8), // slot number (1-based)
    AlreadyPresent,
    Full,
}

fn state_dir() -> Option<PathBuf> {
    crate::state::state_root()
}

/// Replace filesystem-unsafe characters in the basename component
/// of the harpoon filename. The hash suffix already disambiguates,
/// so this is purely cosmetic.
fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use tempfile::tempdir;

    type Look = RefCell<Option<Box<dyn FnOnce()>>>;

    thread_local! {
        /// Run once, on this thread, as a list is about to be written.
        pub(super) static SAVING: Look = const { RefCell::new(None) };
    }

    /// Returns a tempdir that callers pass to `with_state_root` to
    /// isolate persistence to a per-test directory. The tempdir's
    /// path becomes `state_root()` for the closure body.
    fn fresh_root() -> tempfile::TempDir {
        tempdir().unwrap()
    }

    #[test]
    fn append_assigns_slots_in_order() {
        let mut h = Harpoon::default();
        assert_eq!(h.append(PathBuf::from("/a")), AppendResult::Added(1));
        assert_eq!(h.append(PathBuf::from("/b")), AppendResult::Added(2));
        assert_eq!(h.append(PathBuf::from("/c")), AppendResult::Added(3));
        assert_eq!(h.get(1), Some(Path::new("/a")));
        assert_eq!(h.get(2), Some(Path::new("/b")));
        assert_eq!(h.get(3), Some(Path::new("/c")));
        assert_eq!(h.get(4), None);
    }

    #[test]
    fn append_idempotent() {
        let mut h = Harpoon::default();
        h.append(PathBuf::from("/a"));
        assert_eq!(h.append(PathBuf::from("/a")), AppendResult::AlreadyPresent);
        assert_eq!(h.slots.len(), 1);
    }

    #[test]
    fn append_full_returns_full() {
        let mut h = Harpoon::default();
        for i in 0..MAX_SLOTS {
            h.append(PathBuf::from(format!("/f{i}")));
        }
        assert_eq!(h.append(PathBuf::from("/extra")), AppendResult::Full);
    }

    #[test]
    fn remove_returns_slot_number() {
        let mut h = Harpoon::default();
        h.append(PathBuf::from("/a"));
        h.append(PathBuf::from("/b"));
        h.append(PathBuf::from("/c"));
        assert_eq!(h.remove(Path::new("/b")), Some(2));
        assert_eq!(h.slots, vec![PathBuf::from("/a"), PathBuf::from("/c")]);
        assert_eq!(h.remove(Path::new("/missing")), None);
    }

    #[test]
    fn swap_reorders() {
        let mut h = Harpoon::default();
        h.append(PathBuf::from("/a"));
        h.append(PathBuf::from("/b"));
        h.swap(0, 1);
        assert_eq!(h.slots[0], PathBuf::from("/b"));
        assert_eq!(h.slots[1], PathBuf::from("/a"));
    }

    #[test]
    fn ancestor_set_includes_all_parents() {
        let mut h = Harpoon::default();
        h.append(PathBuf::from("/Users/x/src/foo/bar/hello.c"));
        let set = h.ancestor_set();
        assert!(set.contains(Path::new("/Users/x/src/foo/bar/hello.c")));
        assert!(set.contains(Path::new("/Users/x/src/foo/bar")));
        assert!(set.contains(Path::new("/Users/x/src/foo")));
        assert!(set.contains(Path::new("/Users/x/src")));
        assert!(set.contains(Path::new("/Users/x")));
        assert!(set.contains(Path::new("/Users")));
        assert!(set.contains(Path::new("/")));
    }

    #[test]
    fn ancestor_set_unions_across_slots() {
        let mut h = Harpoon::default();
        h.append(PathBuf::from("/a/b/c"));
        h.append(PathBuf::from("/a/x/y"));
        let set = h.ancestor_set();
        assert!(set.contains(Path::new("/a")));
        assert!(set.contains(Path::new("/a/b")));
        assert!(set.contains(Path::new("/a/b/c")));
        assert!(set.contains(Path::new("/a/x")));
        assert!(set.contains(Path::new("/a/x/y")));
    }

    #[test]
    fn roundtrip_persistence() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let project = PathBuf::from("/tmp/myproj");
            let mut h = Harpoon::load(&project);
            h.append(PathBuf::from("/tmp/myproj/src/main.rs"));
            h.append(PathBuf::from("/tmp/myproj/Cargo.toml"));
            h.save().unwrap();

            let loaded = Harpoon::load(&project);
            assert_eq!(loaded.slots, h.slots);
            assert_eq!(loaded.project, project);
            // Ancestor cache rebuilt on load.
            assert!(loaded.ancestor_set().contains(Path::new("/tmp/myproj/src")));
        });
    }

    /// A change whose save failed isn't dropped by the next one, which reads
    /// the file again only when this copy holds nothing it lacks.
    #[test]
    fn a_change_that_could_not_be_saved_is_saved_with_the_next() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let project = Path::new("/tmp/myproj");
            let mut h = Harpoon::load(project);
            h.change(|h| h.append(PathBuf::from("/a"))).unwrap();
            let path = Harpoon::disk_path(project).unwrap();
            let saved = path.with_extension("kept");
            std::fs::rename(&path, &saved).unwrap();
            std::fs::create_dir(&path).unwrap();
            h.change(|h| h.append(PathBuf::from("/b"))).unwrap_err();
            assert!(h.contains(Path::new("/b")), "kept in this copy");
            std::fs::remove_dir(&path).unwrap();
            std::fs::rename(&saved, &path).unwrap();
            assert_eq!(Harpoon::load(project).slots, [PathBuf::from("/a")]);

            h.change(|h| h.append(PathBuf::from("/c"))).unwrap();
            assert_eq!(
                Harpoon::load(project).slots,
                ["/a", "/b", "/c"].map(PathBuf::from)
            );
        });
    }

    /// With the saved list gone, or not readable as one, a change keeps what
    /// this copy holds.
    #[test]
    fn a_change_with_no_saved_list_to_read_keeps_this_copys() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let project = Path::new("/tmp/myproj");
            let path = Harpoon::disk_path(project).unwrap();
            let mut h = Harpoon::load(project);
            h.change(|h| h.append(PathBuf::from("/a"))).unwrap();
            std::fs::remove_file(&path).unwrap();
            h.change(|h| h.append(PathBuf::from("/b"))).unwrap();
            std::fs::write(&path, "slots = [\"/half").unwrap();
            h.change(|h| h.append(PathBuf::from("/c"))).unwrap();
            assert_eq!(
                Harpoon::load(project).slots,
                ["/a", "/b", "/c"].map(PathBuf::from)
            );
        });
    }

    /// While another spyc holds the lock a change is refused, whole, and it
    /// goes through once the lock is let go.
    #[test]
    fn a_change_is_refused_while_another_spyc_holds_the_lock() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let project = Path::new("/tmp/myproj");
            let mut h = Harpoon::load(project);
            let held = lock_lists().unwrap().expect("a lock");
            let refused = h.change(|h| h.append(PathBuf::from("/a"))).unwrap_err();
            assert_eq!(refused.kind(), std::io::ErrorKind::WouldBlock);
            assert!(h.slots.is_empty(), "nothing changed: {:?}", h.slots);
            drop(held);
            h.change(|h| h.append(PathBuf::from("/a"))).unwrap();
            assert_eq!(Harpoon::load(project).slots, [PathBuf::from("/a")]);
        });
    }

    /// #2661: a lock let go is free at once, though a copy of its file is
    /// open, as a program being started holds one until it runs.
    #[test]
    fn a_lock_let_go_is_free_while_a_copy_of_its_file_is_open() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let held = lock_lists().unwrap().expect("a lock");
            let copy = held.copy();
            drop(held);
            let mut h = Harpoon::load(Path::new("/tmp/myproj"));
            let changed = h.change(|h| h.append(PathBuf::from("/a")));
            drop(copy);
            assert!(changed.is_ok(), "refused: {changed:?}");
        });
    }

    /// #2661: one that already waits for the lock gets it as it is let go, a copy
    /// of its file still open.
    #[test]
    fn a_lock_let_go_goes_to_the_one_that_waits_for_it() {
        use rustix::fs::{FlockOperation, flock};
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let held = lock_lists().unwrap().expect("a lock");
            let copy = held.copy();
            let path = root.path().join("harpoon/changing.lock");
            let (refused, waits) = std::sync::mpsc::channel();
            let waiter = std::thread::spawn(move || {
                let file = std::fs::File::open(path).expect("the lists' lock");
                locked(file, |file| {
                    let asked = flock(file, FlockOperation::NonBlockingLockExclusive);
                    if asked.is_err() {
                        let _ = refused.send(());
                    }
                    asked
                })
                .map(|lock| lock.is_some())
            });
            waits.recv().expect("it is refused while the lock is held");
            drop(held);
            let got = waiter.join().unwrap();
            drop(copy);
            assert!(matches!(got, Ok(true)), "{got:?}");
        });
    }

    /// A file system with no `flock` lets a change be made without the lock,
    /// as with no state directory; any other failure refuses it.
    #[test]
    fn a_file_system_without_locks_refuses_no_change() {
        use rustix::io::Errno;
        let asked = |e: Errno| locked(tempfile::tempfile().unwrap(), move |_| Err(e));
        for e in [Errno::NOTSUP, Errno::OPNOTSUPP, Errno::NOLCK, Errno::NOSYS] {
            assert!(matches!(asked(e), Ok(None)), "{e:?}: {:?}", asked(e));
        }
        assert!(asked(Errno::IO).is_err(), "a real failure is still one");
    }

    /// The lock is held until the changed list is written, or a second spyc
    /// reads the old one in between and writes over the change.
    #[test]
    fn the_lock_is_held_as_the_change_is_saved() {
        use rustix::fs::{FlockOperation, flock};
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let mut h = Harpoon::load(Path::new("/tmp/myproj"));
            let lock = root.path().join("harpoon/changing.lock");
            let free = Rc::new(Cell::new(None));
            let seen = Rc::clone(&free);
            SAVING.set(Some(Box::new(move || {
                let file = std::fs::File::open(lock).expect("the lists' lock");
                seen.set(Some(
                    flock(&file, FlockOperation::NonBlockingLockExclusive).is_ok(),
                ));
            })));
            h.change(|h| h.append(PathBuf::from("/a"))).unwrap();
            assert_eq!(free.get(), Some(false), "whether another could lock it");
        });
    }

    /// A lock that can't be made at all is a save that failed: this copy keeps
    /// the change, and the next one saves it.
    #[test]
    fn a_change_whose_lock_could_not_be_made_is_saved_with_the_next() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let project = Path::new("/tmp/myproj");
            let mut h = Harpoon::load(project);
            let lock = root.path().join("harpoon/changing.lock");
            std::fs::create_dir_all(&lock).unwrap();
            h.change(|h| h.append(PathBuf::from("/a"))).unwrap_err();
            assert!(h.contains(Path::new("/a")), "kept in this copy");
            std::fs::remove_dir(&lock).unwrap();
            h.change(|h| h.append(PathBuf::from("/b"))).unwrap();
            assert_eq!(
                Harpoon::load(project).slots,
                ["/a", "/b"].map(PathBuf::from)
            );
        });
    }

    /// A list read again brings its `=h` set with it.
    #[test]
    fn a_refreshed_lists_ancestors_are_the_saved_lists() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let project = Path::new("/tmp/myproj");
            let (mut here, mut there) = (Harpoon::load(project), Harpoon::load(project));
            there.change(|h| h.append(PathBuf::from("/a/b/c"))).unwrap();
            here.refresh();
            assert_eq!(here.slots, [PathBuf::from("/a/b/c")], "premise");
            assert_eq!(here.ancestor_set(), there.ancestor_set());
        });
    }

    /// The menu's reorder says which goes ahead, so one a second spyc already
    /// made isn't undone.
    #[test]
    fn put_ahead_trades_places_only_when_behind() {
        let mut h = Harpoon::default();
        for p in ["/a", "/b", "/c"] {
            h.append(PathBuf::from(p));
        }
        h.put_ahead(Path::new("/c"), Path::new("/b"));
        assert_eq!(h.slots, ["/a", "/c", "/b"].map(PathBuf::from));
        h.put_ahead(Path::new("/c"), Path::new("/b"));
        h.put_ahead(Path::new("/gone"), Path::new("/a"));
        assert_eq!(h.slots, ["/a", "/c", "/b"].map(PathBuf::from));
    }

    #[test]
    fn load_missing_file_yields_empty() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let h = Harpoon::load(Path::new("/tmp/never-saved"));
            assert_eq!(h.slots, [] as [std::path::PathBuf; 0]);
            assert_eq!(h.project, Path::new("/tmp/never-saved"));
        });
    }

    #[test]
    fn project_path_collision_resistant() {
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let a = Harpoon::disk_path(Path::new("/work/spyc")).unwrap();
            let b = Harpoon::disk_path(Path::new("/play/spyc")).unwrap();
            assert_ne!(a, b);
        });
    }

    #[test]
    fn project_mismatch_yields_empty() {
        // Pre-write a file claiming a different project; load should
        // discard it rather than serve someone else's slots.
        let root = fresh_root();
        crate::state::with_state_root(root.path(), || {
            let real = PathBuf::from("/tmp/realproj");
            let mut wrong = Harpoon::load(&real);
            wrong.append(PathBuf::from("/tmp/realproj/foo"));
            // Save under real's path but mutate `project` field to lie.
            wrong.project = PathBuf::from("/tmp/imposter");
            let path = Harpoon::disk_path(&real).unwrap();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, toml::to_string(&wrong).unwrap()).unwrap();

            let loaded = Harpoon::load(&real);
            assert!(loaded.slots.is_empty(), "imposter slots were applied");
            assert_eq!(loaded.project, real);
        });
    }
}
