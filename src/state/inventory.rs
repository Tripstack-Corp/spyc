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
    /// The file's permission bits when yanked, given back to it on put: the
    /// kept copy itself is `0600`.
    #[serde(default)]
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
        let _ = crate::state::private::make_dir(&dir);
        let dat_path = dir.join(format!("{id}.dat"));
        let json_path = dir.join(format!("{id}.json"));
        // Replaced, not written into: a new `0600` copy renamed into place.
        crate::state::private::copy_in(read, &dat_path)
            .map_err(|e| format!("can't copy {} to the inventory: {e}", record_as.display()))?;
        let json = serde_json::to_string_pretty(&item).map_err(|e| format!("json: {e}"))?;
        crate::state::private::write(&json_path, json.as_bytes())
            .map_err(|e| format!("write meta: {e}"))?;
        self.items.insert(id, item);
        Ok(())
    }

    /// Where item `id`'s bytes are kept, with the item.
    pub fn stored(&self, id: &str) -> Option<(PathBuf, &CachedItem)> {
        let item = self.items.get(id)?;
        Some((inventory_dir()?.join(format!("{id}.dat")), item))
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
        std::fs::copy(&src, &dst).map_err(|e| format!("put failed: {e}"))?;
        if let Some(mode) = item.mode {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(mode))
                .map_err(|e| format!("put failed: {}: {e}", dst.display()))?;
        }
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
        let path = dir.join(format!("{id}.dat"));
        crate::state::private::read(&path).ok()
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
        let res = crate::state::graveyard::Graveyard::write_entry_as(
            &dat,
            &item.filename,
            item.orig_path.clone(),
        );
        match res {
            Ok(_entry) => {
                // Archive succeeded; drop the inventory pair.
                let _ = crate::state::private::remove(&dat);
                let _ = crate::state::private::remove(&json);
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

/// Load all items from a cache directory.
fn load_items(dir: &Path) -> BTreeMap<String, CachedItem> {
    let mut items = BTreeMap::new();
    let Ok(entries) = crate::state::private::list(dir) else {
        return items;
    };
    for entry in entries {
        let path = entry.path;
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = crate::state::private::read_to_string(&path) else {
            continue;
        };
        let Ok(item) = serde_json::from_str::<CachedItem>(&text) else {
            continue;
        };
        // Verify the .dat file still exists.
        let dat = path.with_extension("dat");
        if crate::state::private::look(&dat).is_ok() {
            items.insert(item.id.clone(), item);
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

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
