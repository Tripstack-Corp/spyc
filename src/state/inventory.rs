//! File-backed inventory cache.
//!
//! Yank (`y`) copies file content into `~/.local/state/spyc/inventory/`.
//! Each item is stored as a UUID pair: `<uuid>.json` (metadata) and
//! `<uuid>.dat` (file content). Put (`p`) copies from the cache to the
//! destination. Removed items go to a graveyard for undo safety.
//!
//! Only regular files are accepted — no directories or special files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fs::ops::Apart;
use crate::state::graveyard::Graveyard;

/// Metadata for a single cached inventory item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedItem {
    pub id: String,
    /// Original absolute path when yanked.
    pub orig_path: PathBuf,
    /// Original filename (for display and put).
    pub filename: String,
    /// Epoch seconds when yanked.
    pub timestamp: u64,
    /// File size in bytes.
    pub size: u64,
    /// The file's permission bits when yanked, given back to it on put: the
    /// kept copy itself is `0600`.
    #[serde(default)]
    pub mode: Option<u32>,
}

/// An item's file, whole, where it was put.
#[derive(Debug)]
pub struct Put {
    pub at: PathBuf,
    /// Set when the file hasn't the item's mode, as the disk refused it.
    pub refused: Option<Refused>,
}

/// The mode a disk refused a file, and why.
#[derive(Debug)]
pub struct Refused {
    pub name: String,
    pub mode: u32,
    pub why: String,
}

/// `name` as a one-line message has room for it.
fn shown(name: &str) -> String {
    crate::ui::status::truncate_middle(name, 30)
}

/// Why an item wasn't put.
#[derive(Debug)]
pub struct NotPut {
    pub why: String,
    /// What has its name there, when that is why.
    pub in_the_way: Option<PathBuf>,
}

/// Why the item `name` failed at `path`, which the system's own words don't name.
fn failed_at(name: &str, e: &std::io::Error, path: &Path) -> String {
    if e.get_ref().is_some() {
        return format!("{name}: {e}");
    }
    format!("{name}: {e}: '{}'", path.display())
}

impl From<String> for NotPut {
    fn from(why: String) -> Self {
        Self {
            why,
            in_the_way: None,
        }
    }
}

/// File-backed inventory. Items live in the cache directory as
/// `<id>.json` + `<id>.dat` pairs.
#[derive(Debug, Clone)]
pub struct Inventory {
    /// Items keyed by UUIDv7 id, so iteration order is roughly creation time.
    items: BTreeMap<String, CachedItem>,
    /// Picks within inventory view (set of IDs).
    pub picks: std::collections::HashSet<String>,
}

fn inventory_dir() -> Option<PathBuf> {
    state_base().map(|b| b.join("inventory"))
}

fn state_base() -> Option<PathBuf> {
    crate::state::state_root()
}

fn now_secs() -> u64 {
    crate::sysinfo::epoch_secs()
}

/// `item` as an entry of the graveyard, from `file`, its stored copy, which `was` the mode
/// it has if the item records none.
fn archived(
    item: &CachedItem,
    file: &mut std::fs::File,
    was: u32,
) -> std::io::Result<crate::state::graveyard::Entry> {
    let mode = item.mode.unwrap_or(was);
    Graveyard::write_file_entry_as(file, &item.filename, item.orig_path.clone(), mode)
}

fn not_archived(item: &CachedItem, e: &std::io::Error) {
    let (id, name) = (&item.id, &item.filename);
    crate::spyc_debug!("inventory→graveyard archive failed for {id} ({name}): {e}");
}

/// Whether `file` is the one that was `seen`, not written since: a disk may give a file's
/// inode to a later one.
fn is_still(seen: &crate::state::private::Listed, file: &std::fs::File) -> bool {
    let written = file.metadata().and_then(|now| now.modified());
    seen.is_open_in(file).unwrap_or(false) && written.is_ok_and(|now| now == seen.modified())
}

/// Remove what the inventory's folder `dir` has of the item `id`, if its stored copy is
/// still the one `file` has open: the same file may have been yanked again meanwhile.
fn remove_pair(dir: &Path, id: &str, file: &std::fs::File) {
    let dat = dir.join(format!("{id}.dat"));
    let stored = crate::state::private::look(&dat);
    if !stored.is_ok_and(|it| it.is_open_in(file).unwrap_or(false)) {
        return;
    }
    let _ = crate::state::private::remove(&dat);
    let _ = crate::state::private::remove(&dir.join(format!("{id}.json")));
}

impl Inventory {
    pub fn new() -> Self {
        Self {
            items: BTreeMap::new(),
            picks: std::collections::HashSet::new(),
        }
    }

    pub fn load() -> Self {
        let Some(dir) = inventory_dir() else {
            return Self::new();
        };
        Self {
            items: load_items(&dir),
            picks: std::collections::HashSet::new(),
        }
    }

    /// Yank a file into the inventory cache. Returns an error message
    /// if the file can't be yanked (not a regular file, too large, etc.).
    /// Read and remember one path. Test-only: production always knows both halves
    /// (they're simply equal for a file that isn't an archive member), so it goes
    /// through [`Self::yank_as`].
    #[cfg(test)]
    pub fn yank(&mut self, path: &Path) -> Result<(), String> {
        self.yank_as(path, path)
    }

    /// Cache `read`'s bytes, remembered under `record_as`.
    ///
    /// They differ for an archive member: the bytes come from a staged copy in a
    /// per-process cache, but the item is remembered by its path *into the
    /// archive*. Recording the staging path instead meant the row never showed as
    /// taken (its path is the member's), a later re-yank made a second entry
    /// rather than refreshing the first (the cache dir is keyed on pid), and the
    /// inventory kept a path that stopped existing when the session did.
    pub fn yank_as(&mut self, read: &Path, record_as: &Path) -> Result<(), String> {
        let Some(dir) = inventory_dir() else {
            return Err("no state directory".into());
        };
        let meta = std::fs::metadata(read)
            .map_err(|e| format!("can't read {}: {e}", record_as.display()))?;
        if !meta.is_file() {
            return Err(format!("{}: not a regular file", record_as.display()));
        }
        // Filename only, as for any other yank: a member deep inside an archive
        // puts as its basename.
        let filename = record_as
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        // Reuse the existing entry for this path so re-yanking a modified file
        // refreshes its cached content (size + bytes) instead of keeping the
        // stale copy. A path not yet cached gets a fresh time-ordered UUIDv7
        // (no collision risk on rapid yanks).
        let id = self
            .items
            .values()
            .find(|item| item.orig_path == record_as)
            .map_or_else(
                || uuid::Uuid::now_v7().simple().to_string(),
                |item| item.id.clone(),
            );
        let item = CachedItem {
            id: id.clone(),
            orig_path: record_as.to_path_buf(),
            filename,
            timestamp: now_secs(),
            size: meta.len(),
            mode: Some(std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o7777),
        };
        let _ = crate::state::private::make_dir(&dir);
        let dat_path = dir.join(format!("{id}.dat"));
        let json_path = dir.join(format!("{id}.json"));
        // Replaced, not written into: a new `0600` copy renamed into place.
        crate::state::private::copy_in(read, &dat_path)
            .map_err(|e| format!("can't copy {} to the inventory: {e}", record_as.display()))?;
        crate::fs::ops::reached("inventory.copied");
        let json = serde_json::to_string_pretty(&item).map_err(|e| format!("json: {e}"))?;
        crate::state::private::write(&json_path, json.as_bytes())
            .map_err(|e| format!("write meta: {e}"))?;
        self.items.insert(id, item);
        Ok(())
    }

    /// Put a cached item to a destination directory. Copies the cached
    /// content with the original filename, which is there once all of it is. The error
    /// starts with that name, or with the one its folder lists for it. The puts of one
    /// operation share `apart`.
    ///
    /// The item's pair on the disk goes to the graveyard with it, or stays when it can't.
    /// One that was yanked again meanwhile stays too, with what it has now.
    pub fn put_item(&self, id: &str, dest_dir: &Path, apart: &mut Apart) -> Result<Put, NotPut> {
        let item = self
            .items
            .get(id)
            .ok_or_else(|| "item not found".to_string())?;
        let Some(dir) = inventory_dir() else {
            return Err("no state directory".to_string().into());
        };
        use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
        let src = dir.join(format!("{id}.dat"));
        let dst = dest_dir.join(&item.filename);
        let name = shown(&item.filename);
        // This user's own plain file, checked on the handle read from.
        let (mut from, was) =
            crate::state::private::open_stored(&src).map_err(|e| failed_at(&name, &e, &src))?;
        // An item 2.4.0 yanked records no mode: its copy kept the file's.
        let mode = item.mode.unwrap_or(was) & 0o7777;
        let mut kept = None;
        let refused = crate::fs::ops::new_file(&dst, apart, |made, there| {
            // No wider than the item from the first byte, and for good on a disk that
            // refuses the mode below.
            let mut options = std::fs::OpenOptions::new();
            let options = options.write(true).create_new(true).mode(mode & 0o777);
            let mut to = there.map_or_else(|| options.open(made), Ok)?;
            crate::pause::at_once_made("copy.begun");
            std::io::copy(&mut from, &mut to)?;
            // A file made with its mode has it, though the disk lets nobody give one.
            let has_it = || to.metadata().is_ok_and(|m| m.mode() & 0o7777 == mode);
            let refused = give_mode(&to, mode).err().filter(|_| !has_it());
            // Before the file has its name: only the item's removal is left to do then.
            kept = std::io::Seek::rewind(&mut from)
                .and_then(|()| archived(item, &mut from, was))
                .inspect_err(|e| not_archived(item, e))
                .ok();
            Ok(refused)
        });
        match &kept {
            Some(_) if refused.is_ok() => remove_pair(&dir, id, &from),
            Some(entry) => Graveyard::delete_entry(entry),
            None => {}
        }
        let refused = refused.map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => {
                let at = crate::fs::ops::as_listed(&dst, dest_dir);
                let listed = at.file_name().unwrap_or_default().to_string_lossy();
                NotPut {
                    why: format!("{} already exists", shown(&listed)),
                    in_the_way: Some(at),
                }
            }
            _ => failed_at(&name, &e, &dst).into(),
        })?;
        let refused = refused.map(|e| Refused {
            name,
            mode,
            why: e.to_string(),
        });
        Ok(Put { at: dst, refused })
    }

    /// Put items to dest_dir: picked items if any, else all.
    /// Returns (put_count, removed_ids, first_error).
    #[cfg(test)]
    pub fn put_to(&mut self, dest_dir: &Path) -> (usize, Vec<String>, Option<String>) {
        let ids: Vec<String> = if self.picks.is_empty() {
            self.items.keys().cloned().collect()
        } else {
            self.picks.iter().cloned().collect()
        };
        let mut count = 0;
        let mut removed = Vec::new();
        let mut first_err = None;
        let mut apart = Apart::default();
        for id in &ids {
            match self.put_item(id, dest_dir, &mut apart) {
                Ok(_) => {
                    count += 1;
                    removed.push(id.clone());
                }
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(e.why);
                    }
                }
            }
        }
        for id in &removed {
            self.items.remove(id);
        }
        self.picks.clear();
        (count, removed, first_err)
    }

    /// Read the cached content of an item (for piping to pane).
    pub fn read_content(&self, id: &str) -> Option<Vec<u8>> {
        let dir = inventory_dir()?;
        let path = dir.join(format!("{id}.dat"));
        let (mut file, _) = crate::state::private::open_stored(&path).ok()?;
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut out).ok()?;
        Some(out)
    }

    /// Remove an item by ID, moving it to the graveyard. One that is yanked again
    /// meanwhile stays on the disk, with what it has now.
    pub fn remove_by_id(&mut self, id: &str) {
        self.move_to_graveyard(id, None);
        self.picks.remove(id);
    }

    #[cfg(test)]
    pub fn remove_at(&mut self, index: usize) -> Option<CachedItem> {
        let id = self.items.keys().nth(index)?.clone();
        let item = self.items.get(&id).cloned();
        self.remove_by_id(&id);
        item
    }

    /// Move an item from inventory to graveyard. Reads the
    /// inventory `.dat` blob, archives it through the graveyard's
    /// uniform tar.zst pipeline so the schema stays consistent
    /// with `R`-driven entries (single restore code path), and
    /// then removes the inventory pair on success.
    ///
    /// Failures here are logged via the debug log (no return value
    /// — the inventory mutation has already happened, and the
    /// callers don't have a place to surface a flash). The .dat
    /// file is left in place if archiving fails so manual recovery
    /// is still possible.
    ///
    /// With `seen`, what was there earlier, a stored copy that isn't that one any more
    /// is left as it is.
    fn move_to_graveyard(&mut self, id: &str, seen: Option<&crate::state::private::Listed>) {
        let Some(item) = self.items.remove(id) else {
            return;
        };
        let Some(inv_dir) = inventory_dir() else {
            return;
        };
        // Archived from the handle `private` checked, never by its path.
        let stored = crate::state::private::open_stored(&inv_dir.join(format!("{id}.dat")));
        let (mut file, was) = match stored {
            Ok(stored) => stored,
            Err(e) => return not_archived(&item, &e),
        };
        if seen.is_some_and(|seen| !is_still(seen, &file)) {
            return;
        }
        match archived(&item, &mut file, was) {
            Ok(_entry) => remove_pair(&inv_dir, id, &file),
            Err(e) => not_archived(&item, &e),
        }
    }

    /// Clear all inventory items (move everything to graveyard). One that is yanked
    /// again before the clear is done stays on the disk, with what it has now.
    pub fn clear(&mut self) {
        let dir = inventory_dir();
        let look = |id: &String| {
            let dat = dir.as_ref()?.join(format!("{id}.dat"));
            crate::state::private::look(&dat).ok()
        };
        // All of them first: each waits for those before it.
        let seen: Vec<_> = (self.items.keys().map(|id| (id.clone(), look(id)))).collect();
        for (id, seen) in seen {
            self.move_to_graveyard(&id, seen.as_ref());
        }
        self.picks.clear();
    }

    pub fn toggle_pick(&mut self, index: usize) {
        if let Some(id) = self.items.keys().nth(index).cloned()
            && !self.picks.remove(&id)
        {
            self.picks.insert(id);
        }
    }

    #[allow(dead_code)]
    pub fn is_picked(&self, index: usize) -> bool {
        self.items
            .keys()
            .nth(index)
            .is_some_and(|id| self.picks.contains(id))
    }

    // ── Query API (compatible with old Inventory) ────────────────

    pub fn len(&self) -> usize {
        self.items.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Check if a path is in the inventory (by original path).
    pub fn contains(&self, path: &Path) -> bool {
        self.items.values().any(|item| item.orig_path == path)
    }

    /// Iterate original paths (for display, MCP context, etc.).
    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.items.values().map(|item| &item.orig_path)
    }

    /// Iterate items in order.
    pub fn items(&self) -> impl Iterator<Item = &CachedItem> {
        self.items.values()
    }

    /// Get IDs of picked items (or all if no picks).
    pub fn selected_ids(&self) -> Vec<String> {
        if self.picks.is_empty() {
            self.items.keys().cloned().collect()
        } else {
            self.picks.iter().cloned().collect()
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Whether this thread's puts are to a disk that refuses a file's mode, as
    /// one mounted as another user may.
    static REFUSES_MODES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Test-only: run `body` with every put's mode refused.
#[cfg(test)]
pub fn refusing_modes<R>(body: impl FnOnce() -> R) -> R {
    REFUSES_MODES.set(true);
    let _g = std::mem::DropGuard::new((), |()| REFUSES_MODES.set(false));
    body()
}

fn give_mode(file: &std::fs::File, mode: u32) -> std::io::Result<()> {
    #[cfg(test)]
    if REFUSES_MODES.get() {
        return Err(rustix::io::Errno::PERM.into());
    }
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))
}

/// The id of the item file `path`, `<id>.json`: its stem, when that is one
/// plain file name.
fn item_id(path: &Path) -> Option<&str> {
    if path.extension()? != "json" {
        return None;
    }
    let id = path.file_stem()?.to_str()?;
    plain_name(id).then_some(id)
}

/// Whether `name` is one file name: no `/`, and not `.` or `..`.
fn plain_name(name: &str) -> bool {
    matches!(
        Path::new(name).components().collect::<Vec<_>>()[..],
        [std::path::Component::Normal(n)] if n == name
    )
}

/// Load all items from a cache directory: this user's plain `<id>.json` whose
/// body says that same `id` and a plain `filename`, beside its `<id>.dat`, a
/// plain file of this user's.
fn load_items(dir: &Path) -> BTreeMap<String, CachedItem> {
    let mut items = BTreeMap::new();
    let Ok(entries) = crate::state::private::list(dir) else {
        return items;
    };
    for entry in entries {
        let path = entry.path;
        let Some(id) = item_id(&path) else {
            continue;
        };
        let Ok(text) = crate::state::private::read_to_string(&path) else {
            continue;
        };
        let Ok(mut item) = serde_json::from_str::<CachedItem>(&text) else {
            continue;
        };
        if item.id != id || !plain_name(&item.filename) {
            continue;
        }
        let dat = path.with_extension("dat");
        match crate::state::private::look(&dat) {
            Ok(d) if d.is_file() && d.is_own() => {
                if item.mode.is_none() {
                    record_mode(&path, &mut item, d.mode());
                }
                items.insert(item.id.clone(), item);
            }
            Ok(_) => say_unlisted(&item, &dat, &path),
            Err(_) => say_moved_aside(&item, &dat, &path),
        }
    }
    items
}

/// An item 2.4.0 yanked records no `mode`: its copy kept the file's, which
/// a put gives back. It is written into the item's file first, since
/// [`crate::state::private::open_stored`] closes the copy.
fn record_mode(path: &Path, item: &mut CachedItem, mode: u32) {
    item.mode = Some(mode);
    if let Ok(json) = serde_json::to_string(item) {
        let _ = crate::state::private::write(path, json.as_bytes());
    }
}

/// Say on stderr that `item` isn't listed: its copy `dat` is refused, and
/// it and its item file `json` are left as they are.
fn say_unlisted(item: &CachedItem, dat: &Path, json: &Path) {
    let why = crate::state::private::stored_refused(dat).unwrap_or_else(|| "changed".into());
    crate::state::private::say_refused(
        dat,
        &format!(
            "spyc: inventory item {} isn't listed: {} {why}. It and {} are still on the disk",
            item.filename,
            dat.display(),
            json.display()
        ),
    );
}

/// Say on stderr where the bytes of `item` are when an earlier spyc moved
/// its copy `dat` aside (`<id>.dat.open-to-others`), left with its item
/// file `json`.
fn say_moved_aside(item: &CachedItem, dat: &Path, json: &Path) {
    let mut aside = dat.as_os_str().to_os_string();
    aside.push(".open-to-others");
    let aside = PathBuf::from(aside);
    if crate::state::private::look(&aside).is_err() {
        return;
    }
    crate::state::private::say_refused(
        dat,
        &format!(
            "spyc: inventory item {} isn't listed: other users could write to its copy, which is \
             now at {}, beside {}",
            item.filename,
            aside.display(),
            json.display()
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork_lock::Fork as _;

    fn make_test_file(dir: &Path, name: &str, content: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    /// The cached copy carries the source's mode, so a read-only file leaves a
    /// read-only `.dat`, which the next yank of the same path has to replace.
    #[test]
    fn a_read_only_file_yanks_again_and_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let set_mode = |p: &Path, mode| {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut inv = Inventory::new();
            let file = make_test_file(tmp.path(), "ro.txt", "first");
            set_mode(&file, 0o444);
            inv.yank(&file).unwrap();

            set_mode(&file, 0o644);
            std::fs::write(&file, "second").unwrap();
            set_mode(&file, 0o444);
            inv.yank(&file).unwrap();
            assert_eq!(inv.len(), 1);

            let dest = tmp.path().join("dest");
            std::fs::create_dir(&dest).unwrap();
            let (count, _, err) = inv.put_to(&dest);
            assert_eq!((count, err), (1, None));
            let put = dest.join("ro.txt");
            assert_eq!(std::fs::read_to_string(&put).unwrap(), "second");
            let mode = std::fs::metadata(&put).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o444);
        });
    }

    /// On a disk that refuses a file's mode, what is put lets nobody do more with
    /// it than the item did.
    #[test]
    fn a_put_whose_mode_is_refused_is_no_wider_than_the_item() {
        use std::os::unix::fs::PermissionsExt;
        for mode in [0o600, 0o400, 0o640, 0o711] {
            let tmp = tempfile::tempdir().unwrap();
            crate::state::with_state_root(tmp.path(), || {
                let mut inv = Inventory::new();
                let file = make_test_file(tmp.path(), "key.txt", "secret");
                set_mode(&file, mode);
                inv.yank(&file).unwrap();
                let dest = tmp.path().join("dest");
                std::fs::create_dir(&dest).unwrap();
                let id = &inv.selected_ids()[0];
                let put = refusing_modes(|| inv.put_item(id, &dest, &mut Apart::default()));
                let put = put.unwrap();
                let text = std::fs::read_to_string(&put.at).unwrap();
                assert_eq!(text, "secret", "{mode:o}");
                let has = std::fs::metadata(&put.at).unwrap().permissions().mode() & 0o7777;
                assert_eq!(has & !mode, 0, "{has:o}, and the item is {mode:o}");
            });
        }
    }

    /// Not once all are put: a spyc that ends between two of them would keep the item
    /// of a file that is there, for the next `p` to be refused.
    #[test]
    fn a_put_lets_go_of_its_item_as_the_file_arrives() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut inv = Inventory::new();
            for name in ["a.txt", "b.txt"] {
                inv.yank(&make_test_file(tmp.path(), name, name)).unwrap();
            }
            let dest = tmp.path().join("dest");
            std::fs::create_dir(&dest).unwrap();
            let mut apart = Apart::default();
            for (n, id) in inv.selected_ids().iter().enumerate() {
                let put = inv.put_item(id, &dest, &mut apart).unwrap();
                assert!(put.at.exists());
                assert!(!Inventory::load().items.contains_key(id));
                assert_eq!(Graveyard::load().entries.len(), n + 1);
            }
        });
    }

    /// One that is refused keeps its item, and the graveyard gets nothing: also when
    /// another program takes the name once the file is whole.
    #[test]
    fn a_refused_put_keeps_its_item() {
        for meanwhile in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            crate::state::with_state_root(tmp.path(), || {
                let mut inv = Inventory::new();
                inv.yank(&make_test_file(tmp.path(), "a.txt", "old"))
                    .unwrap();
                let dest = tmp.path().join("dest");
                std::fs::create_dir(&dest).unwrap();
                let there = dest.join("a.txt");
                let taken = {
                    let there = there.clone();
                    move || std::fs::write(there, "newer").unwrap()
                };
                if meanwhile {
                    crate::fs::ops::meanwhile("copy.made", taken);
                } else {
                    taken();
                }
                let id = &inv.selected_ids()[0];
                assert!(inv.put_item(id, &dest, &mut Apart::default()).is_err());
                assert_eq!(std::fs::read_to_string(&there).unwrap(), "newer");
                assert!(Inventory::load().items.contains_key(id));
                assert!(Graveyard::load().entries.is_empty(), "{meanwhile}");
            });
        }
    }

    /// The file yanked again while its item is put: the put lets go of what it put alone.
    #[test]
    fn a_put_leaves_what_was_yanked_meanwhile() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let file = make_test_file(tmp.path(), "a.txt", "old");
            let mut inv = Inventory::new();
            inv.yank(&file).unwrap();
            let id = &inv.selected_ids()[0];
            let dest = tmp.path().join("dest");
            std::fs::create_dir(&dest).unwrap();
            crate::fs::ops::meanwhile("copy.made", move || {
                std::fs::write(&file, "newer").unwrap();
                Inventory::load().yank(&file).unwrap();
            });
            let put = inv.put_item(id, &dest, &mut Apart::default()).unwrap();
            assert_eq!(std::fs::read_to_string(put.at).unwrap(), "old");
            let kept = Inventory::load().read_content(id);
            assert_eq!(kept.as_deref(), Some(&b"newer"[..]));
        });
    }

    /// Run `take_out` on an inventory of `a.txt` and `b.txt`, each yanked again as the
    /// first of them goes to the graveyard: what the inventory and the graveyard have then.
    fn yanked_again_as(take_out: impl FnOnce(&mut Inventory)) -> (Vec<String>, Vec<String>) {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let files = ["a.txt", "b.txt"].map(|name| make_test_file(tmp.path(), name, "old"));
            let mut inv = Inventory::new();
            for file in &files {
                inv.yank(file).unwrap();
            }
            crate::fs::ops::meanwhile("graveyard.packed", move || {
                let mut again = Inventory::load();
                for file in &files {
                    std::fs::write(file, "newer").unwrap();
                    again.yank(file).unwrap();
                }
            });
            take_out(&mut inv);
            let now = Inventory::load();
            let has = |item: &CachedItem| {
                let text = String::from_utf8(now.read_content(&item.id).unwrap()).unwrap();
                format!("{} {text}", item.filename)
            };
            let back = tmp.path().join("back");
            let went = Graveyard::load().entries.into_iter().map(|entry| {
                let to = back.join(&entry.id);
                Graveyard::restore(&entry, &to).unwrap();
                let text = std::fs::read_to_string(to.join(&entry.filename)).unwrap();
                format!("{} {text}", entry.filename)
            });
            (now.items().map(has).collect(), went.collect())
        })
    }

    /// `x` on a row whose file is yanked again meanwhile.
    #[test]
    fn an_item_taken_out_leaves_what_was_yanked_meanwhile() {
        let (kept, went) = yanked_again_as(|inv| {
            let id = inv.items().next().unwrap().id.clone();
            inv.remove_by_id(&id);
        });
        assert_eq!(kept, ["a.txt newer", "b.txt newer"]);
        assert_eq!(went, ["a.txt old"]);
    }

    /// A clear takes what was there as it began: neither the file it was at when that was
    /// yanked again, nor one it had still to come to.
    #[test]
    fn a_clear_leaves_what_was_yanked_meanwhile() {
        let (kept, went) = yanked_again_as(Inventory::clear);
        assert_eq!(kept, ["a.txt newer", "b.txt newer"]);
        assert_eq!(went, ["a.txt old"]);
    }

    /// Another spyc that starts looks for what a killed one left, as this one has the copy
    /// there and its `.json` still to write.
    #[test]
    fn a_spyc_that_starts_leaves_an_item_that_is_being_yanked() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let file = make_test_file(tmp.path(), "a.txt", "mine");
            let state = tmp.path().to_path_buf();
            crate::fs::ops::meanwhile("inventory.copied", move || {
                crate::state::health::check(&state);
            });
            Inventory::new().yank(&file).unwrap();
            let now = Inventory::load();
            let id = &now.selected_ids()[0];
            assert_eq!(now.read_content(id).as_deref(), Some(&b"mine"[..]));
        });
    }

    #[test]
    fn a_failed_yank_names_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let file = make_test_file(tmp.path(), "sealed.txt", "x");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
            let err = Inventory::new().yank(&file).unwrap_err();
            assert!(err.contains("sealed.txt"), "{err}");
        });
    }

    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// The names in `dir`, sorted, or none when `dir` is missing.
    fn names_in(dir: &Path) -> Vec<String> {
        let Ok(listed) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = listed
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// An item `<stem>.json` whose body says `id` and `filename`, beside a
    /// `<stem>.dat` of its own: as a planted file would be.
    fn plant(dir: &Path, stem: &str, id: &str, filename: &str) {
        let item = CachedItem {
            id: id.to_string(),
            orig_path: PathBuf::from("/nowhere").join(stem),
            filename: filename.to_string(),
            timestamp: 1,
            size: 4,
            mode: Some(0o644),
        };
        crate::state::private::make_dir(dir).unwrap();
        crate::state::private::write(
            &dir.join(format!("{stem}.dat")),
            format!("{stem} bytes").as_bytes(),
        )
        .unwrap();
        crate::state::private::write(
            &dir.join(format!("{stem}.json")),
            serde_json::to_string(&item).unwrap().as_bytes(),
        )
        .unwrap();
    }

    /// The stored copy of `inv`'s first item.
    fn stored_copy(tmp: &Path, inv: &Inventory) -> PathBuf {
        let id = &inv.items().next().unwrap().id;
        tmp.join("inventory").join(format!("{id}.dat"))
    }

    /// A stored copy that is a link, a folder or a FIFO isn't an item: it
    /// isn't listed, and stays as it is.
    #[test]
    fn a_stored_copy_that_is_no_plain_file_is_not_listed() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = make_test_file(outside.path(), "secret.txt", "secret");
        crate::state::with_state_root(tmp.path(), || {
            for kind in ["link", "folder", "fifo"] {
                let mut inv = Inventory::new();
                let file = make_test_file(tmp.path(), "a.txt", "mine");
                inv.yank(&file).unwrap();
                let dat = stored_copy(tmp.path(), &inv);
                std::fs::remove_file(&dat).unwrap();
                match kind {
                    "link" => std::os::unix::fs::symlink(&secret, &dat).unwrap(),
                    "folder" => std::fs::create_dir(&dat).unwrap(),
                    _ => assert!(
                        std::process::Command::new("mkfifo")
                            .arg(&dat)
                            .fork_status()
                            .unwrap()
                            .success()
                    ),
                }
                let listed = Inventory::load();
                assert_eq!(listed.len(), 0, "an item whose copy is a {kind} was listed");
                let seen = dat.symlink_metadata().unwrap().file_type();
                let kept = match kind {
                    "link" => seen.is_symlink(),
                    "folder" => seen.is_dir(),
                    _ => std::os::unix::fs::FileTypeExt::is_fifo(&seen),
                };
                assert!(kept, "the {kind} didn't stay as it was");
                crate::state::private::remove_tree(&tmp.path().join("inventory")).unwrap();
            }
            assert_eq!(std::fs::read_to_string(&secret).unwrap(), "secret");
        });
    }

    /// A stored copy that, once listed, is swapped for a link or a folder,
    /// or reads as another user's, is neither put nor deleted, and the
    /// item's files stay as they are: the check is on what put and delete
    /// open, not only on what the listing saw.
    #[test]
    fn a_stored_copy_not_this_users_own_plain_file_is_neither_put_nor_deleted() {
        let other = rustix::process::getuid().as_raw() + 1;
        let outside = tempfile::tempdir().unwrap();
        let secret = make_test_file(outside.path(), "secret.txt", "secret");
        for kind in ["link", "folder", "another user's"] {
            let tmp = tempfile::tempdir().unwrap();
            crate::state::with_state_root(tmp.path(), || {
                let mut inv = Inventory::new();
                let file = make_test_file(tmp.path(), "a.txt", "mine");
                inv.yank(&file).unwrap();
                let dat = stored_copy(tmp.path(), &inv);
                match kind {
                    "link" => {
                        std::fs::remove_file(&dat).unwrap();
                        std::os::unix::fs::symlink(&secret, &dat).unwrap();
                    }
                    "folder" => {
                        std::fs::remove_file(&dat).unwrap();
                        std::fs::create_dir(&dat).unwrap();
                    }
                    _ => {}
                }
                let inv_dir = tmp.path().join("inventory");
                let before = names_in(&inv_dir);
                let dest = tmp.path().join("dest");
                std::fs::create_dir(&dest).unwrap();
                let as_who = if kind == "another user's" {
                    Some(other)
                } else {
                    None
                };
                let run = |body: &mut dyn FnMut()| match as_who {
                    Some(uid) => crate::state::private::as_uid(uid, body),
                    None => body(),
                };
                let mut put = None;
                let id = inv.selected_ids()[0].clone();
                run(&mut || put = Some(inv.put_item(&id, &dest, &mut Apart::default())));
                assert!(put.unwrap().is_err(), "a {kind} copy was put");
                assert_eq!(names_in(&dest), [] as [String; 0], "a {kind} copy was put");
                run(&mut || inv.remove_by_id(&id));
                assert_eq!(
                    names_in(&inv_dir),
                    before,
                    "a {kind} copy's item was deleted"
                );
                assert_eq!(
                    names_in(&tmp.path().join("graveyard")),
                    [] as [String; 0],
                    "a {kind} copy went to the graveyard"
                );
            });
        }
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "secret");
    }

    /// An item whose `id` isn't its file's name, or whose file name isn't
    /// one plain name, reaches nothing outside the inventory: nothing is
    /// read from or removed there, and nothing put lands outside the
    /// destination.
    #[test]
    fn an_item_whose_id_or_name_leaves_its_folder_reaches_nothing_outside() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let far = outside.path().join("x");
        make_test_file(outside.path(), "x.dat", "outside");
        make_test_file(outside.path(), "x.json", "{}");
        crate::state::with_state_root(tmp.path(), || {
            let dir = tmp.path().join("inventory");
            plant(&dir, "p", far.to_str().unwrap(), "p.txt");
            plant(&dir, "q", "../q", "q.txt");
            plant(&dir, "r", "r", "../escaped.txt");
            plant(&dir, "s", "s", "sub/s.txt");
            plant(&dir, "t", "t", "..");
            let dest = tmp.path().join("dest");
            let inner = dest.join("inner");
            std::fs::create_dir_all(inner.join("sub")).unwrap();
            let mut inv = Inventory::load();
            inv.put_to(&inner);
            inv.clear();
            assert_eq!(names_in(outside.path()), ["x.dat", "x.json"]);
            assert_eq!(
                std::fs::read_to_string(outside.path().join("x.dat")).unwrap(),
                "outside"
            );
            assert_eq!(names_in(&dest), ["inner"], "a put left its destination");
            assert_eq!(names_in(&inner), ["sub"], "a planted item was put");
            assert_eq!(names_in(&inner.join("sub")), [] as [String; 0]);
            assert_eq!(names_in(tmp.path()), ["dest", "inventory"]);
        });
    }

    /// An item a 2.4.0 spyc yanked has no `mode` in its file and keeps the
    /// file's own mode on its copy: it still lists, and puts with that mode.
    #[test]
    fn an_item_yanked_by_2_4_0_still_lists_and_puts_with_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let dir = tmp.path().join("inventory");
            crate::state::private::make_dir(&dir).unwrap();
            let id = "0190a0a0a0a07000800000000000abcd";
            let json = format!(
                r#"{{"id":"{id}","orig_path":"/somewhere/run.sh","filename":"run.sh","timestamp":1,"size":6}}"#
            );
            let json_path = dir.join(format!("{id}.json"));
            std::fs::write(&json_path, json).unwrap();
            set_mode(&json_path, 0o644);
            let dat = dir.join(format!("{id}.dat"));
            std::fs::write(&dat, "run me").unwrap();
            set_mode(&dat, 0o755);
            let mut inv = Inventory::load();
            assert_eq!(inv.len(), 1, "a 2.4.0 item wasn't listed");
            let dest = tmp.path().join("dest");
            std::fs::create_dir(&dest).unwrap();
            let (count, _, err) = inv.put_to(&dest);
            assert_eq!((count, err), (1, None));
            let put = dest.join("run.sh");
            assert_eq!(std::fs::read_to_string(&put).unwrap(), "run me");
            let mode = std::fs::metadata(&put).unwrap().permissions().mode();
            assert_eq!(mode & 0o7777, 0o755);
        });
    }

    /// An item 2.4.0 yanked at umask 002 or 007 keeps the file's `0664` or
    /// `0660` on its copy, and may be hard-linked from outside: after the
    /// upgrade it lists, is read and puts with that mode. Its copy is then
    /// closed to its owner's bits through every name, and its item file
    /// stays.
    #[test]
    fn an_item_yanked_by_2_4_0_at_an_open_umask_puts_and_is_closed() {
        use std::os::unix::fs::PermissionsExt;
        for (mode, linked) in [(0o664, false), (0o660, false), (0o664, true)] {
            let tmp = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            crate::state::with_state_root(tmp.path(), || {
                let dir = tmp.path().join("inventory");
                crate::state::private::make_dir(&dir).unwrap();
                let id = "0190a0a0a0a07000800000000000abcd";
                let json = format!(
                    r#"{{"id":"{id}","orig_path":"/somewhere/run.sh","filename":"run.sh","timestamp":1,"size":6}}"#
                );
                let json_path = dir.join(format!("{id}.json"));
                std::fs::write(&json_path, json).unwrap();
                set_mode(&json_path, 0o600);
                let dat = dir.join(format!("{id}.dat"));
                std::fs::write(&dat, "run me").unwrap();
                set_mode(&dat, mode);
                let other_name = outside.path().join("peek");
                if linked {
                    std::fs::hard_link(&dat, &other_name).unwrap();
                }
                let case = format!("a {mode:o} copy{}", if linked { ", linked" } else { "" });
                let inv = Inventory::load();
                assert_eq!(inv.len(), 1, "{case} wasn't listed");
                assert_eq!(
                    inv.read_content(id).as_deref(),
                    Some(&b"run me"[..]),
                    "{case} wasn't read"
                );
                let closed = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
                assert_eq!(closed(&dat), mode & 0o700, "{case} wasn't closed");
                if linked {
                    assert_eq!(
                        closed(&other_name),
                        mode & 0o700,
                        "{case}'s other name is open"
                    );
                }
                let mut inv = Inventory::load();
                assert_eq!(inv.len(), 1, "{case} wasn't listed again");
                let dest = tmp.path().join("dest");
                std::fs::create_dir(&dest).unwrap();
                let (count, _, err) = inv.put_to(&dest);
                assert_eq!((count, err), (1, None), "{case} wasn't put");
                let put = dest.join("run.sh");
                assert_eq!(std::fs::read_to_string(&put).unwrap(), "run me");
                assert_eq!(closed(&put), mode, "{case} put without its mode");
                assert_eq!(
                    names_in(&tmp.path().join("graveyard")).len(),
                    2,
                    "{case}'s put didn't move it to the graveyard"
                );
            });
        }
    }

    /// An item sent to the graveyard, by a put or a remove, restores with
    /// the mode its file had: this spyc's item, whose copy is `0600`, and a
    /// 2.4.0 item whose `0664` copy is closed on the way.
    #[test]
    fn an_item_sent_to_the_graveyard_restores_with_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let mode_of = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut inv = Inventory::new();
            let file = make_test_file(tmp.path(), "run.sh", "run me");
            set_mode(&file, 0o755);
            inv.yank(&file).unwrap();
            let id = inv.selected_ids()[0].clone();
            inv.remove_by_id(&id);

            let dir = tmp.path().join("inventory");
            let old = "0190a0a0a0a07000800000000000abcd";
            std::fs::write(
                dir.join(format!("{old}.json")),
                format!(
                    r#"{{"id":"{old}","orig_path":"/somewhere/a.txt","filename":"a.txt","timestamp":1,"size":5}}"#
                ),
            )
            .unwrap();
            set_mode(&dir.join(format!("{old}.json")), 0o600);
            let dat = dir.join(format!("{old}.dat"));
            std::fs::write(&dat, "alpha").unwrap();
            set_mode(&dat, 0o664);
            let mut inv = Inventory::load();
            let dest = tmp.path().join("dest");
            std::fs::create_dir(&dest).unwrap();
            assert_eq!(inv.put_to(&dest).2, None);

            let back = tmp.path().join("back");
            for entry in crate::state::graveyard::Graveyard::load().entries {
                crate::state::graveyard::Graveyard::restore(&entry, &back).unwrap();
            }
            assert_eq!(mode_of(&back.join("run.sh")), 0o755, "this spyc's item");
            assert_eq!(mode_of(&back.join("a.txt")), 0o664, "the 2.4.0 item");
        });
    }

    /// An item whose copy is refused (a link, a folder) or was moved aside
    /// keeps its item file through the start's health check, and a put
    /// says it was refused, why, and where its bytes are, never that spyc
    /// starts anew.
    #[test]
    fn a_refused_copy_keeps_its_item_file_and_says_so() {
        let outside = tempfile::tempdir().unwrap();
        let secret = make_test_file(outside.path(), "secret.txt", "secret");
        for kind in ["link", "folder", "moved aside"] {
            let tmp = tempfile::tempdir().unwrap();
            crate::state::with_state_root(tmp.path(), || {
                let mut inv = Inventory::new();
                let file = make_test_file(tmp.path(), "a.txt", "mine");
                inv.yank(&file).unwrap();
                let dat = stored_copy(tmp.path(), &inv);
                let json = dat.with_extension("json");
                match kind {
                    "link" => {
                        std::fs::remove_file(&dat).unwrap();
                        std::os::unix::fs::symlink(&secret, &dat).unwrap();
                    }
                    "folder" => {
                        std::fs::remove_file(&dat).unwrap();
                        std::fs::create_dir(&dat).unwrap();
                    }
                    _ => {
                        let mut aside = dat.clone().into_os_string();
                        aside.push(".open-to-others");
                        std::fs::rename(&dat, aside).unwrap();
                    }
                }
                if kind != "moved aside" {
                    let dest = tmp.path().join("dest");
                    std::fs::create_dir(&dest).unwrap();
                    let id = &inv.selected_ids()[0];
                    let put = inv.put_item(id, &dest, &mut Apart::default());
                    let err = put.unwrap_err().why;
                    assert!(
                        err.contains("spyc won't use it") && err.contains(&*dat.to_string_lossy()),
                        "a {kind} copy's put says {err:?}"
                    );
                    assert!(
                        !err.contains("moved it aside"),
                        "a {kind} copy's put says {err:?}"
                    );
                }
                crate::state::health::check(tmp.path());
                assert!(json.exists(), "a {kind} copy's item file was swept");
            });
        }
    }

    // All sub-cases share one tempdir/Inventory to keep state contiguous.
    // Per-thread `with_state_root` isolates this test from siblings without
    // touching process-global env vars.
    #[test]
    fn cached_inventory_operations() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut inv = Inventory::new();

            // --- yank and contains ---
            let file = make_test_file(tmp.path(), "test.txt", "hello");
            inv.yank(&file).unwrap();
            assert!(inv.contains(&file));
            assert_eq!(inv.len(), 1);
            inv.clear();

            // --- yank rejects directory ---
            let subdir = tmp.path().join("subdir");
            std::fs::create_dir(&subdir).unwrap();
            let err = inv.yank(&subdir).unwrap_err();
            assert!(err.contains("not a regular file"));

            // --- re-yank keeps one entry per path but refreshes content ---
            let dedup = make_test_file(tmp.path(), "dedup.txt", "dup");
            inv.yank(&dedup).unwrap();
            std::fs::write(&dedup, "modified-and-longer").unwrap();
            inv.yank(&dedup).unwrap(); // no error, no duplicate, refreshes cache
            assert_eq!(inv.len(), 1);
            // The cached size tracks the new content, not the stale yank.
            assert_eq!(
                inv.items().next().unwrap().size,
                "modified-and-longer".len() as u64
            );
            // And `put` delivers the refreshed bytes, not the stale copy.
            let refresh_dest = tmp.path().join("refresh");
            std::fs::create_dir(&refresh_dest).unwrap();
            inv.put_to(&refresh_dest);
            assert_eq!(
                std::fs::read_to_string(refresh_dest.join("dedup.txt")).unwrap(),
                "modified-and-longer"
            );
            inv.clear();

            // --- put copies to dest ---
            let file = make_test_file(tmp.path(), "src.txt", "content");
            inv.yank(&file).unwrap();
            let dest = tmp.path().join("dest");
            std::fs::create_dir(&dest).unwrap();
            let (count, removed, err) = inv.put_to(&dest);
            assert_eq!(count, 1);
            assert!(err.is_none());
            assert_ne!(removed, [] as [String; 0]);
            assert!(dest.join("src.txt").exists());
            assert_eq!(
                std::fs::read_to_string(dest.join("src.txt")).unwrap(),
                "content"
            );
            assert!(inv.is_empty()); // removed after put

            // --- put refuses overwrite ---
            let clash = make_test_file(tmp.path(), "clash.txt", "original");
            inv.yank(&clash).unwrap();
            let dest2 = tmp.path().join("dest2");
            std::fs::create_dir(&dest2).unwrap();
            std::fs::write(dest2.join("clash.txt"), "existing").unwrap();
            let (count, _, err) = inv.put_to(&dest2);
            assert_eq!(count, 0);
            assert!(err.unwrap().contains("already exists"));
            assert_eq!(inv.len(), 1); // stays
            inv.clear(); // clean up

            // --- remove moves to graveyard ---
            let rm_file = make_test_file(tmp.path(), "rm.txt", "bye");
            inv.yank(&rm_file).unwrap();
            assert_eq!(inv.len(), 1);
            inv.remove_at(0);
            assert!(inv.is_empty());
            let gy = tmp.path().join("graveyard");
            let gy_files: Vec<_> = std::fs::read_dir(&gy)
                .unwrap()
                .filter_map(Result::ok)
                .collect();
            assert!(gy_files.len() >= 2); // .json + .dat (may have more from clear above)

            // --- clear moves all to graveyard ---
            let f1 = make_test_file(tmp.path(), "c1.txt", "c1");
            let f2 = make_test_file(tmp.path(), "c2.txt", "c2");
            inv.yank(&f1).unwrap();
            inv.yank(&f2).unwrap();
            inv.clear();
            assert!(inv.is_empty());

            // --- toggle pick ---
            let p1 = make_test_file(tmp.path(), "p1.txt", "p1");
            let p2 = make_test_file(tmp.path(), "p2.txt", "p2");
            inv.yank(&p1).unwrap();
            inv.yank(&p2).unwrap();
            inv.toggle_pick(0);
            assert!(inv.is_picked(0));
            assert!(!inv.is_picked(1));
            inv.toggle_pick(0);
            assert!(!inv.is_picked(0));

            // --- partial put ---
            inv.toggle_pick(0); // pick only first
            let out = tmp.path().join("out");
            std::fs::create_dir(&out).unwrap();
            let (count, _, _) = inv.put_to(&out);
            assert_eq!(count, 1);
            assert_eq!(inv.len(), 1); // only unpicked remains
            inv.clear();

            // --- load round trip ---
            let persist = make_test_file(tmp.path(), "persist.txt", "data");
            inv.yank(&persist).unwrap();
            assert_eq!(inv.len(), 1);
            let dir = tmp.path().join("inventory");
            let loaded = super::load_items(&dir);
            assert_eq!(loaded.len(), 1);
            assert!(loaded.values().any(|i| i.orig_path == persist));
            inv.clear();

            // --- paths iterates orig paths ---
            let x = make_test_file(tmp.path(), "x.txt", "x");
            inv.yank(&x).unwrap();
            let paths: Vec<_> = inv.paths().collect();
            assert_eq!(paths, vec![&x]);
        });
    }
}
