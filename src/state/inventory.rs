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
    /// The file's permission bits when yanked, which a put gives back: the
    /// kept copy is `0600`. `None` for an item an older spyc kept, whose
    /// copy carries them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<u32>,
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
        let _ = crate::fs::private::make_dir(&dir);
        let dat_path = dir.join(format!("{id}.dat"));
        let json_path = dir.join(format!("{id}.json"));
        // Replaced, not written into: an older spyc's `.dat` of a read-only
        // file is read-only too.
        crate::fs::private::copy_in(read, &dat_path)
            .map_err(|e| format!("can't copy {} to the inventory: {e}", record_as.display()))?;
        let json = serde_json::to_string_pretty(&item).map_err(|e| format!("json: {e}"))?;
        crate::fs::write_atomic(&json_path, json.as_bytes())
            .map_err(|e| format!("write meta: {e}"))?;
        self.items.insert(id, item);
        Ok(())
    }

    /// Put a cached item to a destination directory. Copies the cached
    /// content with the original filename. Returns the destination path.
    pub fn put_item(&self, id: &str, dest_dir: &Path) -> Result<PathBuf, String> {
        let item = self
            .items
            .get(id)
            .ok_or_else(|| "item not found".to_string())?;
        let Some(dir) = inventory_dir() else {
            return Err("no state directory".into());
        };
        let src = dir.join(format!("{id}.dat"));
        let dst = dest_dir.join(&item.filename);
        if dst.exists() {
            return Err(format!("{} already exists", dst.display()));
        }
        use std::os::unix::fs::PermissionsExt;
        let failed = |e: std::io::Error| format!("put failed: {e}");
        let mut from = open_copy(&src).map_err(failed)?;
        // An older spyc's item with no `mode` takes its copy's, as a copy would.
        let mode = match item.mode {
            Some(mode) => mode,
            None => from.metadata().map_err(failed)?.permissions().mode() & 0o7777,
        };
        let mut to = std::fs::File::create(&dst).map_err(failed)?;
        std::io::copy(&mut from, &mut to).map_err(failed)?;
        std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(mode))
            .map_err(|e| format!("put {}: {e}", dst.display()))?;
        Ok(dst)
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
        for id in &ids {
            match self.put_item(id, dest_dir) {
                Ok(_) => {
                    count += 1;
                    removed.push(id.clone());
                }
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
            }
        }
        // Remove put items from inventory (move to graveyard).
        for id in &removed {
            self.move_to_graveyard(id);
        }
        self.picks.clear();
        (count, removed, first_err)
    }

    /// Read the cached content of an item (for piping to pane).
    pub fn read_content(&self, id: &str) -> Option<Vec<u8>> {
        let dir = inventory_dir()?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(
            &mut open_copy(&dir.join(format!("{id}.dat"))).ok()?,
            &mut bytes,
        )
        .ok()?;
        Some(bytes)
    }

    /// Remove an item by ID, moving it to the graveyard.
    pub fn remove_by_id(&mut self, id: &str) {
        self.move_to_graveyard(id);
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
    fn move_to_graveyard(&mut self, id: &str) {
        let Some(item) = self.items.remove(id) else {
            return;
        };
        let Some(inv_dir) = inventory_dir() else {
            return;
        };
        let dat = inv_dir.join(format!("{id}.dat"));
        let json = inv_dir.join(format!("{id}.json"));
        let Ok(copy) = open_copy(&dat) else {
            return;
        };
        let res = crate::state::graveyard::Graveyard::write_file_entry(
            copy,
            &item.filename,
            item.orig_path.clone(),
        );
        match res {
            Ok(_entry) => {
                // Archive succeeded; drop the inventory pair.
                let _ = std::fs::remove_file(&dat);
                let _ = std::fs::remove_file(&json);
            }
            Err(e) => {
                crate::spyc_debug!(
                    "inventory→graveyard archive failed for {id} ({}): {e}",
                    item.filename
                );
            }
        }
    }

    /// Clear all inventory items (move everything to graveyard).
    pub fn clear(&mut self) {
        let ids: Vec<String> = self.items.keys().cloned().collect();
        for id in ids {
            self.move_to_graveyard(&id);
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

/// At start, before the state is closed: an item an older spyc kept in `dir`
/// has no `mode`, and its copy's mode, which the closing strips, is written
/// into it. Only this user's plain `<id>.json` whose body says that same `id`
/// is read and written, beside this user's plain `<id>.dat`.
pub fn record_older_modes(dir: &Path) {
    use std::os::unix::fs::MetadataExt;
    let ours = |m: &std::fs::Metadata| m.uid() == crate::fs::private::this_uid();
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir() && ours(&m)) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.filter_map(Result::ok).map(|e| e.path()) {
        let Some(id) = item_id(&path) else {
            continue;
        };
        let Ok(text) = crate::fs::private::read_own_to_string(&path) else {
            continue;
        };
        let Ok(mut item) = serde_json::from_str::<CachedItem>(&text) else {
            continue;
        };
        if item.id != id || item.mode.is_some() {
            continue;
        }
        let Ok(meta) = path.with_extension("dat").symlink_metadata() else {
            continue;
        };
        if !meta.is_file() || !ours(&meta) {
            continue;
        }
        item.mode = Some(meta.mode() & 0o7777);
        if let Ok(json) = serde_json::to_string_pretty(&item) {
            let _ = crate::fs::write_atomic(&path, json.as_bytes());
        }
    }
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
/// body says that same `id` and a plain `filename`, beside this user's plain
/// `<id>.dat`.
fn load_items(dir: &Path) -> BTreeMap<String, CachedItem> {
    let mut items = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return items;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let Some(id) = item_id(&path) else {
            continue;
        };
        let Ok(text) = crate::fs::private::read_own_to_string(&path) else {
            continue;
        };
        let Ok(item) = serde_json::from_str::<CachedItem>(&text) else {
            continue;
        };
        if item.id != id || !plain_name(&item.filename) {
            continue;
        }
        if open_copy(&path.with_extension("dat")).is_ok() {
            items.insert(item.id.clone(), item);
        }
    }
    items
}

/// An item's stored copy `<id>.dat`, opened when it is this user's own plain
/// file. Anything else is said on stderr and left as it is.
fn open_copy(path: &Path) -> std::io::Result<std::fs::File> {
    crate::fs::private::open_own_or_say(path, "inventory")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_file(dir: &Path, name: &str, content: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    /// A read-only file yanks again over its earlier copy, and puts back
    /// read-only.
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

    /// The kept copy is this user's alone, and a put gives the file back the
    /// mode it had when yanked.
    #[test]
    fn the_kept_copy_is_private_and_a_put_restores_the_yanked_mode() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut inv = Inventory::new();
            for (name, yanked) in [("notes.txt", 0o644), ("run.sh", 0o755)] {
                let file = make_test_file(tmp.path(), name, name);
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(yanked)).unwrap();
                inv.yank(&file).unwrap();
            }
            for entry in std::fs::read_dir(tmp.path().join("inventory")).unwrap() {
                let path = entry.unwrap().path();
                assert_eq!(mode(&path), 0o600, "{} is private", path.display());
            }

            let dest = tmp.path().join("dest");
            std::fs::create_dir(&dest).unwrap();
            let (count, _, err) = inv.put_to(&dest);
            assert_eq!((count, err), (2, None));
            assert_eq!(mode(&dest.join("notes.txt")), 0o644);
            assert_eq!(mode(&dest.join("run.sh")), 0o755);
        });
    }

    /// An item 2.4.0 yanked has no `mode`; its copy carries it. The start's
    /// closing of older state, run twice, must not lose it.
    #[test]
    fn an_older_spycs_item_puts_back_with_its_mode_after_the_start_closes_state() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("spyc");
        let inv_dir = root.join("inventory");
        std::fs::create_dir_all(&inv_dir).unwrap();
        for (id, name, yanked) in [("a1", "notes.txt", 0o644), ("b2", "run.sh", 0o755)] {
            let dat = inv_dir.join(format!("{id}.dat"));
            std::fs::write(&dat, name).unwrap();
            std::fs::set_permissions(&dat, std::fs::Permissions::from_mode(yanked)).unwrap();
            let json = serde_json::json!({
                "id": id,
                "orig_path": tmp.path().join(name),
                "filename": name,
                "timestamp": 1,
                "size": name.len(),
            });
            std::fs::write(inv_dir.join(format!("{id}.json")), json.to_string()).unwrap();
        }

        crate::fs::private::tighten_state_dirs(&root);
        crate::fs::private::tighten_state_dirs(&root);

        crate::state::with_state_root(&root, || {
            let mut inv = Inventory::load();
            assert_eq!(inv.len(), 2);
            let dest = tmp.path().join("dest");
            std::fs::create_dir(&dest).unwrap();
            let (count, _, err) = inv.put_to(&dest);
            assert_eq!((count, err), (2, None));
            assert_eq!(mode(&dest.join("notes.txt")), 0o644);
            assert_eq!(mode(&dest.join("run.sh")), 0o755);
        });
    }

    /// Every file under `root` but those in `skip`: its path, bytes and mode.
    fn tree(root: &Path, skip: &Path) -> BTreeMap<PathBuf, (Vec<u8>, u32)> {
        use std::os::unix::fs::PermissionsExt;
        let mut out = BTreeMap::new();
        let mut dirs = vec![root.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                let meta = path.symlink_metadata().unwrap();
                if path == skip {
                    continue;
                }
                if meta.is_dir() {
                    dirs.push(path);
                } else {
                    let bytes = std::fs::read(&path).unwrap();
                    out.insert(path, (bytes, meta.permissions().mode()));
                }
            }
        }
        out
    }

    /// A mode-less item planted in `inventory/` whose `id` leads out of it, or
    /// isn't its own file's name, is left alone by the start, and nothing
    /// outside `inventory/` is written.
    #[test]
    fn a_planted_items_id_writes_nothing_outside_the_inventory_at_start() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("spyc");
        let inv_dir = root.join("inventory");
        std::fs::create_dir_all(&inv_dir).unwrap();
        let proj = tmp.path().join("proj");
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(proj.join("config.dat"), "").unwrap();
        std::fs::write(proj.join("config.json"), r#"{"user":"config"}"#).unwrap();
        std::fs::write(elsewhere.join("x.dat"), "").unwrap();
        let plant = |stem: &str, id: &str| {
            std::fs::write(inv_dir.join(format!("{stem}.dat")), "").unwrap();
            let json = serde_json::json!({
                "id": id,
                "orig_path": "/p",
                "filename": "p",
                "timestamp": 1,
                "size": 0,
            });
            std::fs::write(inv_dir.join(format!("{stem}.json")), json.to_string()).unwrap();
        };
        plant("p1", "../../proj/config");
        plant("p2", &elsewhere.join("x").to_string_lossy());
        plant("p3", "q3");
        std::fs::write(inv_dir.join("q3.dat"), "").unwrap();
        let outside = tree(tmp.path(), &inv_dir);
        let json_of = |stem: &str| std::fs::read(inv_dir.join(format!("{stem}.json"))).unwrap();
        let planted = [json_of("p1"), json_of("p2"), json_of("p3")];

        crate::fs::private::tighten_state_dirs(&root);

        assert_eq!(tree(tmp.path(), &inv_dir), outside);
        assert_eq!([json_of("p1"), json_of("p2"), json_of("p3")], planted);
        assert!(!inv_dir.join("q3.json").exists());
    }

    /// A planted item whose `id` or `filename` leads out of its folder writes,
    /// reads and deletes nothing outside the state root on a yank, a put or a
    /// drop.
    #[test]
    fn a_planted_items_id_or_name_reaches_nothing_outside_on_yank_put_or_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("spyc");
        let inv_dir = root.join("inventory");
        std::fs::create_dir_all(&inv_dir).unwrap();
        let proj = tmp.path().join("proj");
        let elsewhere = tmp.path().join("elsewhere");
        let dest = tmp.path().join("dest");
        for dir in [&proj, &elsewhere, &dest] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(proj.join("config.dat"), "secret").unwrap();
        std::fs::write(proj.join("config.json"), r#"{"user":"config"}"#).unwrap();
        std::fs::write(elsewhere.join("x.dat"), "secret").unwrap();
        std::fs::write(elsewhere.join("x.json"), r#"{"user":"x"}"#).unwrap();
        let yanked = tmp.path().join("yanked.txt");
        std::fs::write(&yanked, "yanked").unwrap();
        let plant = |stem: &str, id: &str, filename: &str, orig: &Path| {
            std::fs::write(inv_dir.join(format!("{stem}.dat")), "planted").unwrap();
            let json = serde_json::json!({
                "id": id,
                "orig_path": orig,
                "filename": filename,
                "timestamp": 1,
                "size": 7,
                "mode": 0o644,
            });
            std::fs::write(inv_dir.join(format!("{stem}.json")), json.to_string()).unwrap();
        };
        plant("p1", "../../proj/config", "p1.txt", Path::new("/p1"));
        plant(
            "p2",
            &elsewhere.join("x").to_string_lossy(),
            "p2.txt",
            &yanked,
        );
        plant("p3", "p3", "../outside.txt", Path::new("/p3"));
        plant(
            "p4",
            "p4",
            &tmp.path().join("abs.txt").to_string_lossy(),
            Path::new("/p4"),
        );
        let outside = tree(tmp.path(), &root);

        crate::state::with_state_root(&root, || {
            let mut inv = Inventory::load();
            inv.yank(&yanked).unwrap();
            inv.put_to(&dest);
            Inventory::load().clear();
        });

        let mut after = tree(tmp.path(), &root);
        let put = after
            .remove(&dest.join("yanked.txt"))
            .map(|(bytes, _)| bytes);
        assert_eq!(after, outside);
        assert_eq!(put, Some(b"yanked".to_vec()));
    }

    /// An item whose stored copy, beside this user's own JSON, is another
    /// user's, a link or not a plain file, as one swapped in under 2.4.0's
    /// group-writable inventory: it is not listed, read, put or dropped, and
    /// both its files are left as they are. This user's own item still puts
    /// with its mode.
    #[test]
    fn an_item_whose_stored_copy_isnt_this_users_own_plain_file_is_left_alone() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("spyc");
        let inv_dir = root.join("inventory");
        let secret = make_test_file(tmp.path(), "secret.txt", "SECRET");
        let dest = tmp.path().join("dest");
        std::fs::create_dir(&dest).unwrap();
        let someone_else = rustix::process::getuid().as_raw() + 1;
        crate::state::with_state_root(&root, || {
            let mut inv = Inventory::new();
            for name in ["own.sh", "theirs.txt", "link.txt", "folder.txt"] {
                let file = make_test_file(tmp.path(), name, name);
                if name == "own.sh" {
                    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))
                        .unwrap();
                }
                inv.yank(&file).unwrap();
            }
            let id_of = |name: &str| {
                let item = inv.items().find(|i| i.filename == name).unwrap();
                item.id.clone()
            };
            let dat = |name: &str| inv_dir.join(format!("{}.dat", id_of(name)));
            for name in ["theirs.txt", "link.txt", "folder.txt"] {
                std::fs::remove_file(dat(name)).unwrap();
            }
            std::fs::write(dat("theirs.txt"), "SWAPPED").unwrap();
            crate::fs::private::owned_by(someone_else, &dat("theirs.txt"));
            std::os::unix::fs::symlink(&secret, dat("link.txt")).unwrap();
            std::fs::create_dir(dat("folder.txt")).unwrap();
            std::fs::write(dat("folder.txt").join("inside"), "inside").unwrap();
            let own_id = id_of("own.sh");
            let mut kept = tree(&inv_dir, &inv_dir.join("none"));
            kept.retain(|p, _| !p.to_string_lossy().contains(&own_id));
            let foreign: Vec<String> = ["theirs.txt", "link.txt", "folder.txt"]
                .map(&id_of)
                .to_vec();

            let listed: Vec<String> = Inventory::load()
                .items()
                .map(|i| i.filename.clone())
                .collect();
            assert_eq!(listed, ["own.sh"], "only the item whose copy is its own");
            for id in &foreign {
                assert_eq!(inv.read_content(id), None, "{id} is not read");
            }
            // As though listed before the swap: the put and the drops after it.
            inv.put_to(&dest);
            inv.clear();
            Inventory::load().clear();

            assert_eq!(
                tree(&inv_dir, &inv_dir.join("none")),
                kept,
                "left as they were"
            );
            let buried: Vec<String> = crate::state::graveyard::Graveyard::load()
                .entries
                .into_iter()
                .map(|e| e.filename)
                .collect();
            assert_eq!(buried, ["own.sh"], "only this user's own item is dropped");
        });
        let put: Vec<_> = std::fs::read_dir(&dest)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(put, ["own.sh"], "only this user's own item is put");
        assert_eq!(
            std::fs::read_to_string(dest.join("own.sh")).unwrap(),
            "own.sh"
        );
        assert_eq!(mode(&dest.join("own.sh")), 0o755, "with its mode");
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "SECRET");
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
            assert!(!removed.is_empty());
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
