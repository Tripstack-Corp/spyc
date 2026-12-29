//! Inventory operations that touch the disk (yank into the cache, remove,
//! clear, put back out), run on a detached worker the way `file_ops` runs.

use std::path::{Path, PathBuf};

use super::clipboard::PUT_WAITS;
use super::landing::spawn_worker;
use super::{App, Effect, Wake};
use crate::state::inventory::{Inventory, NotPut, Refused};

/// Inventory operations that involve filesystem IO.
///
/// These run on detached worker threads without serialization, so rapid
/// concurrent operations (double-yanking) can race during the read-modify-write
/// cache update. Accepted: inventory ops are human-driven and sparse, and the
/// loss is one cache entry rather than a file.
/// One file to yank: where its bytes are, and the path the inventory should
/// remember it by.
///
/// The two differ only for an archive member. Its bytes are a staged copy in a
/// per-process cache directory, but what identifies it is the path *into the
/// archive* — that's what the user sees, what a re-yank should refresh, and what
/// survives the mount being dropped. `rewrite_paths` therefore only ever
/// substitutes `read`.
#[derive(Debug, Clone)]
pub struct YankSource {
    pub read: PathBuf,
    pub record_as: PathBuf,
    /// Why the member's bytes couldn't be had from its archive.
    pub unread: Option<String>,
}

impl YankSource {
    /// A file that is what it appears to be — read and remembered by one path.
    pub fn plain(path: PathBuf) -> Self {
        Self {
            record_as: path.clone(),
            read: path,
            unread: None,
        }
    }
}

#[derive(Debug)]
pub enum InventoryOp {
    Yank {
        sources: Vec<YankSource>,
    },
    Remove {
        id: String,
        show_flash: bool,
    },
    Clear,
    Put {
        dest_dir: PathBuf,
        ids: Vec<String>,
        /// Of an item put into an archive whose place there isn't at its own name
        /// (`crate::archive::given::Places`): its name, and the folder it goes in.
        apart: Vec<(String, PathBuf)>,
    },
}

impl InventoryOp {
    /// Put the items `ids` in `dest_dir`, each under its own name.
    pub const fn put(dest_dir: PathBuf, ids: Vec<String>) -> Self {
        Self::Put {
            dest_dir,
            ids,
            apart: Vec::new(),
        }
    }
}

/// The most columns of a name that a message says is hidden.
const HIDDEN_NAME: usize = 24;

/// The most columns that such a name and how to see it have together, on a line of 80
/// that may count the items too.
const NAME_AND_KEY: usize = 47;

/// The folder an item named `name` is put in.
fn folder_of<'a>(dest_dir: &'a Path, apart: &'a [(String, PathBuf)], name: &str) -> &'a Path {
    let own = apart.iter().find(|(of, _)| of == name);
    own.map_or(dest_dir, |(_, folder)| folder)
}

#[derive(Debug)]
pub enum InventoryOutcome {
    Yanked {
        count: usize,
        skipped: usize,
        first_err: Option<String>,
    },
    Removed {
        found: bool,
        show_flash: bool,
    },
    Cleared,
    Put {
        count: usize,
        /// Where each file that was put is.
        put: Vec<PathBuf>,
        /// How many items weren't put, and the first of them and why.
        failed: usize,
        err: Option<String>,
        /// What is there under that one's name, when that is why.
        in_the_way: Option<PathBuf>,
        /// How many were, but without their mode, and the first of them.
        lost: usize,
        refused: Option<Refused>,
        /// The archive they were put into.
        archive: Option<String>,
        dest_dir: PathBuf,
    },
    /// The worker stopped, or none could be started: why.
    Failed(String),
}

/// What a `p` of `put` and `failed` items has to say when one wasn't put, or `lost`
/// its mode: how many, then the first one's cause, which is what a narrow screen
/// cuts.
fn put_trouble(
    put: usize,
    (failed, err): (usize, Option<&str>),
    (lost, refused): (usize, Option<&Refused>),
    archive: Option<&str>,
) -> Option<String> {
    let of = put + failed;
    let into = archive.map_or_else(String::new, |archive| {
        format!(" into {}", crate::ui::status::truncate_middle(archive, 30))
    });
    let whose = if lost == 1 { "its" } else { "their" };
    match (err, refused) {
        (Some(e), _) if of == 1 => Some(format!("not put{into}: {e}")),
        (Some(e), None) => Some(format!("{failed} of {of} not put{into}: {e}")),
        (Some(e), Some(_)) => Some(format!(
            "{failed} of {of} not put{into}, {lost} lost {whose} mode: {e}"
        )),
        (None, Some(Refused { name, mode, why })) if of == 1 => Some(format!(
            "{name} is put, but its mode {mode:o} was refused: {why}"
        )),
        (None, Some(Refused { name, mode, why })) => Some(format!(
            "{lost} of {of} lost {whose} mode: {name} ({mode:o}): {why}"
        )),
        (None, None) => None,
    }
}

pub fn run_inventory_op(op: InventoryOp) -> InventoryOutcome {
    let mut inv = Inventory::load();
    match op {
        InventoryOp::Yank { sources } => {
            let total = sources.len();
            let mut count = 0;
            let mut first_err = None;
            for source in &sources {
                let yanked = match &source.unread {
                    Some(why) => Err(format!("{}: {why}", source.record_as.display())),
                    None => inv.yank_as(&source.read, &source.record_as),
                };
                match yanked {
                    Ok(()) => count += 1,
                    Err(e) => {
                        if first_err.is_none() {
                            first_err = Some(e);
                        }
                    }
                }
            }
            InventoryOutcome::Yanked {
                count,
                skipped: total - count,
                first_err,
            }
        }
        InventoryOp::Remove { id, show_flash } => {
            let found = inv.items().any(|i| i.id == id);
            if found {
                inv.remove_by_id(&id);
            }
            InventoryOutcome::Removed { found, show_flash }
        }
        InventoryOp::Clear => {
            inv.clear();
            InventoryOutcome::Cleared
        }
        InventoryOp::Put {
            dest_dir,
            ids,
            apart,
        } => {
            let mut put = Vec::new();
            let mut removed = Vec::new();
            let mut first_err: Option<NotPut> = None;
            let mut lost = 0;
            let mut refused = None;
            let mut making = crate::fs::ops::Apart::default();
            for id in &ids {
                let item = inv.items().find(|item| item.id == *id);
                let name = item.map_or("", |item| &item.filename);
                let folder = folder_of(&dest_dir, &apart, name);
                match inv.put_item(id, folder, &mut making) {
                    Ok(file) => {
                        lost += usize::from(file.refused.is_some());
                        refused = refused.or(file.refused);
                        put.push(file.at);
                        removed.push(id.clone());
                    }
                    Err(e) => {
                        if first_err.is_none() {
                            first_err = Some(e);
                        }
                    }
                }
            }
            for id in &removed {
                inv.remove_by_id(id);
            }
            InventoryOutcome::Put {
                count: put.len(),
                failed: ids.len() - put.len(),
                put,
                in_the_way: first_err.as_ref().and_then(|e| e.in_the_way.clone()),
                err: first_err.map(|e| e.why),
                lost,
                refused,
                archive: None,
                dest_dir,
            }
        }
    }
}

impl App {
    /// Run `op` on a detached worker, the `spawn_graveyard_op` shape;
    /// `apply_inventory_outcomes` takes what it lands.
    pub(crate) fn spawn_inventory_op(&self, op: InventoryOp) {
        let origin = self.state.active;
        let results = self
            .runtime
            .inventory_results
            .sender_awaited(self.loop_waker(Wake::Inventory));
        let cooking = self.start_file_work(self.named_inventory_op(&op));
        let what = match &op {
            InventoryOp::Yank { .. } => "yank",
            InventoryOp::Put { .. } => "put",
            InventoryOp::Remove { .. } | InventoryOp::Clear => "inventory",
        };
        let work = self.inventory_work(op);
        spawn_worker(
            results,
            crate::state::on_this_root(move || {
                let _cooking = cooking;
                (origin, work())
            }),
            move |why| (origin, InventoryOutcome::Failed(format!("{what}: {why}"))),
        );
    }

    /// `op` in words, for a way out it would be cut short by.
    pub(super) fn named_inventory_op(&self, op: &InventoryOp) -> String {
        match op {
            InventoryOp::Yank { .. } => "the yank".to_string(),
            InventoryOp::Remove { .. } => "the removal from the inventory".to_string(),
            InventoryOp::Clear => "the clearing of the inventory".to_string(),
            InventoryOp::Put { dest_dir, .. } => {
                format!("the put to {}", self.named_dest(dest_dir))
            }
        }
    }

    /// What the worker does for `op`. A put into an archive counts as a copy into it
    /// from now on.
    pub(in crate::app) fn inventory_work(
        &self,
        op: InventoryOp,
    ) -> impl FnOnce() -> InventoryOutcome + Send + use<> {
        let copy_in = match &op {
            InventoryOp::Put {
                dest_dir,
                ids,
                apart,
            } => self.copy_in(dest_dir, || {
                let items = self.state.inventory.items();
                let put = items.filter(|item| ids.contains(&item.id));
                let names = put.map(|item| &item.filename);
                let at = |name| folder_of(dest_dir, apart, name).join(name);
                names.map(|name| at(name)).collect()
            }),
            _ => None,
        };
        move || {
            let mut outcome = run_inventory_op(op);
            if let (InventoryOutcome::Put { put, archive, .. }, Some(copy_in)) =
                (&mut outcome, &copy_in)
            {
                copy_in.brought(put);
                *archive = Some(copy_in.archive.clone());
            }
            drop(copy_in);
            outcome
        }
    }

    pub(crate) fn apply_inventory_outcomes(&mut self) -> bool {
        let landed = self.runtime.inventory_results.drain();
        if landed.is_empty() {
            return false;
        }
        self.settle_copies_in();
        for (origin, outcome) in landed {
            // In the project that started it, as a graveyard op lands.
            if !self.state.has_project(origin) {
                self.land_closed(origin, |app| app.apply_one_inventory_outcome(outcome));
            } else if origin == self.state.active {
                self.apply_one_inventory_outcome(outcome);
            } else {
                self.land_in(origin, |app| app.apply_one_inventory_outcome(outcome));
                // The inventory is everyone's, so a view of it here changes too.
                self.reload_inventory_rows(false);
            }
        }
        true
    }

    /// The put of a `p` pressed while the inventory was still being changed,
    /// once all of that has landed: into the folder it was pressed in. One that
    /// has nothing to put leaves the word on what landed: why the yank failed,
    /// or that another `p` put it all.
    pub(super) fn take_due_put(&mut self) -> Vec<Effect> {
        if self.runtime.inventory_results.awaited() > 0 {
            return Vec::new();
        }
        let Some((project, dest)) = self.state.put_waits.take() else {
            return Vec::new();
        };
        if project != self.state.active {
            self.state
                .flash_error("nothing was put: you left the project before the yank was done");
            return Vec::new();
        }
        let said = self.state.flash.as_ref();
        if said.is_some_and(|said| said.text != PUT_WAITS) && self.state.inventory.is_empty() {
            return Vec::new();
        }
        self.put_inventory_in(dest)
    }

    fn apply_one_inventory_outcome(&mut self, outcome: InventoryOutcome) {
        let is_put = matches!(outcome, InventoryOutcome::Put { .. });
        match outcome {
            InventoryOutcome::Yanked {
                count,
                skipped,
                first_err,
            } => {
                if count > 0 {
                    self.state
                        .flash_info(format!("yanked {count} file(s) to inventory"));
                }
                match (first_err, count + skipped) {
                    (Some(e), 1) => self.state.flash_error(e),
                    (Some(e), of) => {
                        let said = format!("{skipped} of {of} not yanked: {e}");
                        self.state.flash_error(said);
                    }
                    (None, _) => {}
                }
            }
            InventoryOutcome::Removed { found, show_flash } => {
                if show_flash {
                    if found {
                        self.state.flash_info("removed from inventory");
                    } else {
                        self.state.flash_error("not in inventory");
                    }
                }
            }
            InventoryOutcome::Cleared => {}
            InventoryOutcome::Failed(why) => self.state.flash_error(why),
            InventoryOutcome::Put {
                count,
                failed,
                err,
                in_the_way,
                lost,
                refused,
                archive,
                dest_dir,
                ..
            } => {
                let hidden = in_the_way.and_then(|at| {
                    let name = at.file_name()?.to_string_lossy();
                    let how = self.how_a_put_is_hidden(&at)?;
                    let room = NAME_AND_KEY.saturating_sub(crate::ui::display_width(&how));
                    let name = crate::ui::status::truncate_middle(&name, room.min(HIDDEN_NAME));
                    Some(format!("{name} already exists, {how}"))
                });
                let err = hidden.or(err);
                if count > 0 {
                    let dest = self.shown_dest(&dest_dir);
                    self.state
                        .flash_info(format!("put {count} file(s) to {}", dest.display()));
                }
                let failed = (failed, err.as_deref());
                let lost = (lost, refused.as_ref());
                if let Some(said) = put_trouble(count, failed, lost, archive.as_deref()) {
                    self.state.flash_error(said);
                }
            }
        }
        self.reload_inventory_rows(is_put);
    }

    fn reload_inventory_rows(&mut self, is_put: bool) {
        let mut picks = std::mem::take(&mut self.state.inventory.picks);
        self.state.inventory = Inventory::load();
        // An item that was put, removed or cleared, here or by another spyc,
        // takes its tag along: the next `p` would ask for it.
        let there: std::collections::HashSet<&str> =
            (self.state.inventory.items().map(|item| item.id.as_str())).collect();
        picks.retain(|id| there.contains(id.as_str()));
        self.state.inventory.picks = picks;
        // Every column: a directory's rows mark the files that are taken.
        for side in self.state.active_sides() {
            self.state.rebuild_rows_keeping_cursor_for(side);
        }
        if is_put {
            // A put into a mount lands in staging, which is where an addition's
            // row gets its size — before the listing is rebuilt, not after.
            self.record_staged_additions();
            self.state.refresh_listing(); // Only Put updates the directory listing
            self.state.show_mounts();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{App, InventoryOp, InventoryOutcome, run_inventory_op};
    use crate::state::inventory::Inventory;
    use std::path::PathBuf;
    use tempfile::tempdir;

    fn write_file(dir: &std::path::Path, name: &str, content: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, content).unwrap();
        p
    }

    #[test]
    fn yank_op_caches_files_and_counts_skips() {
        let root = tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let a = write_file(work.path(), "a.txt", "alpha");
            let subdir = work.path().join("sub");
            std::fs::create_dir(&subdir).unwrap();
            let out = run_inventory_op(InventoryOp::Yank {
                sources: vec![a, subdir]
                    .into_iter()
                    .map(super::YankSource::plain)
                    .collect(),
            });
            let InventoryOutcome::Yanked {
                count,
                skipped,
                first_err,
            } = out
            else {
                panic!("expected Yanked");
            };
            assert_eq!(count, 1, "the regular file is yanked");
            assert_eq!(skipped, 1, "the directory is skipped");
            assert!(first_err.is_some(), "the directory rejection is reported");
            assert_eq!(Inventory::load().len(), 1);
        });
    }

    #[test]
    fn remove_op_moves_item_out_of_inventory() {
        let root = tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let a = write_file(work.path(), "a.txt", "alpha");
            let mut inv = Inventory::load();
            inv.yank(&a).unwrap();
            let id = inv.items().next().unwrap().id.clone();
            let out = run_inventory_op(InventoryOp::Remove {
                id,
                show_flash: true,
            });
            assert!(matches!(
                out,
                InventoryOutcome::Removed {
                    found: true,
                    show_flash: true
                }
            ));
            assert_eq!(Inventory::load().len(), 0);
        });
    }

    #[test]
    fn remove_op_reports_missing_id() {
        let root = tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let out = run_inventory_op(InventoryOp::Remove {
                id: "deadbeef".into(),
                show_flash: false,
            });
            assert!(matches!(
                out,
                InventoryOutcome::Removed { found: false, .. }
            ));
        });
    }

    #[test]
    fn clear_op_empties_inventory() {
        let root = tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let mut inv = Inventory::load();
            inv.yank(&write_file(work.path(), "a.txt", "a")).unwrap();
            inv.yank(&write_file(work.path(), "b.txt", "b")).unwrap();
            assert_eq!(Inventory::load().len(), 2);
            let out = run_inventory_op(InventoryOp::Clear);
            assert!(matches!(out, InventoryOutcome::Cleared));
            assert_eq!(Inventory::load().len(), 0);
        });
    }

    #[test]
    fn put_op_copies_to_dest_and_drops_item() {
        let root = tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let a = write_file(work.path(), "a.txt", "payload");
            let mut inv = Inventory::load();
            inv.yank(&a).unwrap();
            let id = inv.items().next().unwrap().id.clone();
            let dest = work.path().join("dest");
            std::fs::create_dir(&dest).unwrap();
            let out = run_inventory_op(InventoryOp::put(dest.clone(), vec![id]));
            let InventoryOutcome::Put { count, err, .. } = out else {
                panic!("expected Put");
            };
            assert_eq!(count, 1);
            assert!(err.is_none(), "{err:?}");
            assert_eq!(
                std::fs::read_to_string(dest.join("a.txt")).unwrap(),
                "payload"
            );
            assert_eq!(
                Inventory::load().len(),
                0,
                "put removes the item from inventory"
            );
        });
    }

    #[test]
    fn a_put_whose_mode_is_refused_leaves_the_file_whole_and_says_so() {
        let root = tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let mut inv = Inventory::load();
            let a = write_file(work.path(), "a.txt", "all of it");
            let mode = std::os::unix::fs::PermissionsExt::from_mode(SET_USER);
            std::fs::set_permissions(&a, mode).unwrap();
            inv.yank(&a).unwrap();
            let dest_dir = work.path().join("dest");
            std::fs::create_dir(&dest_dir).unwrap();
            let put = InventoryOp::put(dest_dir.clone(), inv.selected_ids());
            let mut app = App::test_app(root.path().to_path_buf());
            let work = app.inventory_work(put);
            app.file_inventory_outcome(crate::state::inventory::refusing_modes(work));
            app.apply_inventory_outcomes();
            let there = std::fs::read_to_string(dest_dir.join("a.txt"));
            assert_eq!(there.ok().as_deref(), Some("all of it"));
            let said = app.flash_text().unwrap();
            assert!(said.contains("a.txt is put, but its mode"), "{said}");
            assert!(said.contains("not permitted"), "{said}");
            assert_eq!(Inventory::load().len(), 0, "it is put, so not kept");
        });
    }

    /// What spyc says of one `p` of `files`, each a name and its mode, where the
    /// names `taken` are there already and, if `refused`, the disk refuses a mode.
    fn said_of(files: &[(&str, u32)], taken: &[&str], refused: bool) -> String {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let mut inv = Inventory::load();
            for (name, mode) in files {
                let file = write_file(work.path(), name, "text");
                let mode = std::fs::Permissions::from_mode(*mode);
                std::fs::set_permissions(&file, mode).unwrap();
                inv.yank(&file).unwrap();
            }
            let dest_dir = work.path().join("dest");
            std::fs::create_dir(&dest_dir).unwrap();
            for name in taken {
                write_file(&dest_dir, name, "there");
            }
            let ids = inv.selected_ids();
            let mut app = App::test_app(root.path().to_path_buf());
            let work = app.inventory_work(InventoryOp::put(dest_dir, ids));
            app.file_inventory_outcome(if refused {
                crate::state::inventory::refusing_modes(work)
            } else {
                work()
            });
            app.apply_inventory_outcomes();
            assert_eq!(Inventory::load().len(), taken.len(), "those not put stay");
            app.flash_text().unwrap().to_string()
        })
    }

    /// An item that has left the inventory keeps no tag, whether a put or `x`
    /// took it: the next `p` puts what is left. One not put stays tagged.
    #[test]
    fn an_item_that_is_gone_keeps_no_tag() {
        let root = tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let mut inv = Inventory::load();
            for name in ["a.txt", "b.txt", "c.txt"] {
                inv.yank(&write_file(work.path(), name, name)).unwrap();
            }
            let id = |name: &str| {
                let inv = Inventory::load();
                let item = inv.items().find(|i| i.filename == name);
                item.expect("an item").id.clone()
            };
            let dest = work.path().join("dest");
            std::fs::create_dir(&dest).unwrap();
            write_file(&dest, "b.txt", "there");
            let mut app = App::test_app(dest.clone());
            let run = |app: &mut App, op| {
                app.file_inventory_outcome(run_inventory_op(op));
                app.apply_inventory_outcomes();
            };
            let tags = |app: &App| app.state.inventory.picks.clone();

            app.state.inventory.picks = [id("a.txt"), id("b.txt")].into();
            run(
                &mut app,
                InventoryOp::put(dest, vec![id("a.txt"), id("b.txt")]),
            );
            assert_eq!(tags(&app), [id("b.txt")].into(), "after the put");

            let op = InventoryOp::Remove {
                id: id("b.txt"),
                show_flash: true,
            };
            run(&mut app, op);
            assert_eq!(tags(&app), [].into(), "after x");
            let next = app.put_inventory_to_cwd();
            assert!(
                matches!(&next[..], [crate::app::Effect::Inventory(InventoryOp::Put { ids, .. })]
                    if *ids == [id("c.txt")]),
                "{next:?}"
            );
        });
    }

    /// The set-user bit is never given as a file is made, so a refusal costs it.
    const SET_USER: u32 = 0o4755;

    #[test]
    fn a_put_of_several_items_says_how_many_failed_and_how_many_lost_their_mode() {
        let three = [("a.txt", 0o644), ("b.txt", SET_USER), ("c.txt", SET_USER)];
        let both = said_of(&three, &["a.txt"], true);
        assert_eq!(
            both,
            "1 of 3 not put, 2 lost their mode: a.txt already exists"
        );
        let failed = said_of(&three, &["a.txt", "c.txt"], false);
        assert_eq!(failed, "2 of 3 not put: a.txt already exists");
        let lost = said_of(&three, &[], true);
        assert!(
            lost.starts_with("2 of 3 lost their mode: b.txt (4755): "),
            "{lost}"
        );
        assert!(lost.contains("not permitted"), "{lost}");
        for said in [both, failed, lost] {
            assert!(said.len() <= 80, "{} columns: {said}", said.len());
        }
    }

    /// The counts and the cause fit a line whatever the first name's length.
    #[test]
    fn a_put_of_several_items_shortens_a_long_name() {
        let long = format!("{}.txt", "n".repeat(120));
        let said = said_of(&[(&long, 0o644), ("b.txt", 0o644)], &[&long], false);
        assert!(said.starts_with("1 of 2 not put: nnn"), "{said}");
        assert!(said.ends_with("n.txt already exists"), "{said}");
        assert!(crate::ui::display_width(&said) <= 80, "{said}");
    }

    /// One made with the mode it is to have lost nothing.
    #[test]
    fn a_put_whose_file_has_its_mode_anyway_says_no_mode_was_refused() {
        let said = said_of(&[("key.txt", 0o600)], &[], true);
        assert!(said.starts_with("put 1 file(s) to "), "{said}");
    }

    #[test]
    fn apply_inventory_outcome_drains_slot_and_flashes() {
        let root = tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let mut app = App::test_app(root.path().to_path_buf());
            assert!(
                !app.apply_inventory_outcomes(),
                "empty slot applies nothing"
            );
            app.file_inventory_outcome(InventoryOutcome::Yanked {
                count: 2,
                skipped: 0,
                first_err: None,
            });
            assert!(app.apply_inventory_outcomes());
            assert!(app.flash_text().unwrap().contains("yanked 2"));
        });
    }
}
