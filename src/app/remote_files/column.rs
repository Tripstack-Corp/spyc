//! A file column that browses a remote host (#2182, ruling 67).
//!
//! `:cd host:dir`, or `Enter` on a far directory (`J`, `gf`), shows it in
//! the focused column: its directory is the far path under
//! [`remote_dir::ROOT`], its listing read on a worker by spyc's own build on
//! the host (`spyc --far-list`) through the host's one connection, which is
//! connected again first when it has gone, as a remote tab's is. Browsing,
//! picks, sort and the filter work on its rows as on any column's; `Enter`
//! on a file opens the read-only remote view, `yy` takes copies of far files
//! into the inventory as `host:path` items, and `p` puts the inventory into
//! the far directory through spyc's far write, never over a file already
//! there. Every other write is refused, saying the files are the host's
//! (`AppState::remote_refusal`), and an effect that still names a far path
//! is refused by [`App::screen_remote_effect`] before it can reach this
//! machine's files.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::app::effect::ClipMsg;
use crate::app::file_ops::FileOp;
use crate::app::inventory_ops::{InventoryOp, InventoryOutcome, YankSource, run_inventory_op};
use crate::app::state::{Side, remote_dir};
use crate::app::{App, Effect, View, Wake};
use crate::fs::EntryKind;
use crate::keymap::Action;
use crate::pane::jar::remote::files::{self as far, FarFiles, Hosts, Kind};
use crate::remote::far_list::FarListing;

/// The most of a far file `yy` takes into the inventory.
pub(super) const TAKE_LIMIT: usize = 64 * 1024 * 1024;

/// A far directory's listing, read for column `side`, which asked for
/// `want` (a column path), the cursor to go to `focus`.
#[derive(Debug)]
pub(in crate::app) struct Listed {
    pub(super) seq: u64,
    pub(super) side: Side,
    pub(super) want: PathBuf,
    pub(super) focus: Option<PathBuf>,
    pub(super) outcome: anyhow::Result<FarListing>,
}

/// `host`'s files, connecting it again first when its connection has gone.
fn connected(hosts: &dyn Hosts, host: &str) -> anyhow::Result<Arc<dyn FarFiles>> {
    hosts
        .reconnect(host)
        .ok_or_else(|| anyhow::anyhow!("no connection to {host}"))
}

/// Far files `paths` on `host` copied into the inventory, each recorded as
/// `host:path`; what isn't a file is skipped, as a local `yy` skips it.
pub(super) fn take(hosts: &dyn Hosts, host: &str, paths: &[String]) -> InventoryOutcome {
    let failed = |e: anyhow::Error| InventoryOutcome::Yanked {
        count: 0,
        skipped: paths.len(),
        first_err: Some(format!("{host}: {e:#}")),
    };
    let far = match connected(hosts, host) {
        Ok(far) => far,
        Err(e) => return failed(e),
    };
    let words: Vec<&str> = paths.iter().map(String::as_str).collect();
    let kinds = match far.stat(&words) {
        Ok(kinds) => kinds,
        Err(e) => return failed(e),
    };
    let mut staged = Vec::new();
    let mut first_err = None;
    for (path, kind) in paths.iter().zip(kinds) {
        if kind != Kind::File {
            continue;
        }
        let shown = far::host_path(host, path);
        let copy = far.read(path, TAKE_LIMIT).and_then(|(bytes, more)| {
            anyhow::ensure!(
                !more,
                "{shown} is larger than {} MiB, so no copy was taken",
                TAKE_LIMIT / (1024 * 1024)
            );
            super::staged(path, &bytes)
        });
        match copy {
            Ok(copy) => staged.push((copy, shown)),
            Err(e) => {
                first_err.get_or_insert(format!("{host}: {e:#}"));
            }
        }
    }
    let sources = staged
        .iter()
        .map(|(copy, shown)| YankSource {
            read: copy.file.clone(),
            record_as: PathBuf::from(shown),
        })
        .collect();
    match run_inventory_op(InventoryOp::Yank { sources }) {
        InventoryOutcome::Yanked {
            count,
            first_err: err,
            ..
        } => InventoryOutcome::Yanked {
            count,
            skipped: paths.len() - count,
            first_err: first_err.or(err),
        },
        other => other,
    }
}

/// Inventory items `ids` written into far directory `dir` on `host`, and
/// taken out of the inventory as a local put takes them; a name already
/// there is refused, as a local put refuses it.
pub(super) fn put(hosts: &dyn Hosts, host: &str, dir: &str, ids: &[String], dest: PathBuf) -> InventoryOutcome {
    let mut inv = crate::state::inventory::Inventory::load();
    let mut count = 0;
    let mut first_err = None;
    let mut done = Vec::new();
    match connected(hosts, host) {
        Ok(far) => {
            for id in ids {
                let Some((stored, item)) = inv.stored(id) else {
                    first_err.get_or_insert_with(|| "item not found".to_string());
                    continue;
                };
                let name = item.filename.clone();
                match far.put_into(&stored, dir, &name, item.mode) {
                    Ok(Some(_)) => {
                        count += 1;
                        done.push(id.clone());
                    }
                    Ok(None) => {
                        first_err.get_or_insert_with(|| {
                            format!("{} already exists", far::host_path(host, &join(dir, &name)))
                        });
                    }
                    Err(e) => {
                        first_err.get_or_insert_with(|| format!("{host}: {e:#}"));
                    }
                }
            }
        }
        Err(e) => first_err = Some(format!("{host}: {e:#}")),
    }
    for id in &done {
        inv.remove_by_id(id);
    }
    InventoryOutcome::Put {
        count,
        err: first_err,
        dest_dir: dest,
    }
}

/// `name` in far directory `dir`.
fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Whether `path` is a remote column's.
fn is_far(path: &Path) -> bool {
    remote_dir::parse(path).is_some()
}

/// Whether `effect` names a remote column's path where this machine's file
/// is meant. While a column is on a remote host (`browsing`), an effect this
/// doesn't name whose fields hold such a path is refused too, so a new
/// effect that carries a path fails closed here.
fn names_far(effect: &Effect, browsing: bool) -> bool {
    let any = |paths: &[PathBuf]| paths.iter().any(|p| is_far(p));
    match effect {
        Effect::FileOp(op) => match op {
            FileOp::Copy { paths, dest } | FileOp::Move { paths, dest } => any(paths) || is_far(dest),
            FileOp::RenameEach { pairs, .. } => pairs.iter().any(|(a, b)| is_far(a) || is_far(b)),
            FileOp::PipeContent { paths, .. }
            | FileOp::LongList { paths, .. }
            | FileOp::FileType { paths } => any(paths),
            FileOp::GitRestore { repo_root, .. } => is_far(repo_root),
            FileOp::OpenSpecialFile { path, .. } => is_far(path),
            FileOp::RefreshListing { dir, .. } => is_far(dir),
            FileOp::RelistColumns { reads } => reads.iter().any(|(_, d)| is_far(d)),
        },
        Effect::Inventory(InventoryOp::Yank { sources }) => sources.iter().any(|s| is_far(&s.read)),
        Effect::Inventory(InventoryOp::Put { dest_dir, .. }) => is_far(dest_dir),
        Effect::OpenDiskTree { root } => is_far(root),
        Effect::ChangeDir { path, .. } => is_far(path),
        _ => browsing && format!("{effect:?}").contains(remote_dir::ROOT),
    }
}

impl App {
    /// The hosts whose files this project reaches.
    fn far_hosts(&self) -> Arc<dyn Hosts> {
        self.runtime
            .project()
            .remote_files
            .hosts
            .clone()
            .unwrap_or_else(|| Arc::new(far::Connected))
    }

    /// `:cd host:dir`, `J` or `gf` on a far directory: show far `dir` on
    /// `host` in the focused column.
    pub(in crate::app) fn open_remote_column(&mut self, host: &str, dir: &str) {
        let Some(path) = remote_dir::local_path(host, dir) else {
            self.state
                .flash_error(format!("{host}:{dir} isn't a directory spyc can show"));
            return;
        };
        self.list_remote(self.state.focused_side(), path, None);
    }

    /// Read column path `want`'s far directory on a worker, for column
    /// `side`, the cursor to go to `focus` once it lands.
    pub(in crate::app) fn list_remote(&mut self, side: Side, want: PathBuf, focus: Option<PathBuf>) {
        let Some((host, dir)) = remote_dir::parse(&want) else {
            return;
        };
        let config = &self.state.active_project().config.remote.hosts;
        let Some(alias) = config.get(&host).cloned() else {
            self.state.flash_error(format!(
                "{host} isn't one of [remote.hosts]: spyc reaches only the hosts it names"
            ));
            return;
        };
        self.runtime
            .project()
            .remote_via
            .clone()
            .unwrap_or_else(crate::remote::Via::system)
            .offer(crate::remote::ssh::hosts(), &host, &alias);
        if self.state.get_col(side).is_some_and(|c| c.listing.dir == want) {
            self.state.col_mut(side).far_note = Some("listing…".into());
        } else {
            self.state
                .flash_progress(format!("listing {}…", far::host_path(&host, &dir)));
        }
        let hosts = self.far_hosts();
        let results = self
            .runtime
            .project()
            .remote_files
            .landed
            .sender(self.runtime.pane_wake_tx.clone(), Wake::RemoteFiles);
        let remote = &mut self.runtime.project_mut().remote_files;
        remote.column_seq += 1;
        let seq = remote.column_seq;
        let cooking = self.start_cooking();
        let stopped = (want.clone(), focus.clone());
        super::super::landing::spawn_worker(
            results,
            move || {
                let _cooking = cooking;
                let outcome = connected(&*hosts, &host).and_then(|far| far.list(&dir));
                super::Landed::Column(Listed {
                    seq,
                    side,
                    want,
                    focus,
                    outcome,
                })
            },
            move |why| {
                super::Landed::Column(Listed {
                    seq,
                    side,
                    want: stopped.0,
                    focus: stopped.1,
                    outcome: Err(anyhow::anyhow!("{why}")),
                })
            },
        );
    }

    /// A far listing landed: into its column, unless a newer one was asked
    /// for since or the column has gone.
    pub(super) fn land_far_listing(&mut self, listed: Listed) {
        if listed.seq != self.runtime.project().remote_files.column_seq
            || self.state.get_col(listed.side).is_none()
        {
            return;
        }
        let Some((host, _)) = remote_dir::parse(&listed.want) else {
            return;
        };
        let shows = self.state.col(listed.side).listing.dir == listed.want;
        match listed.outcome {
            Ok(far) => match remote_dir::listing_of(&host, &far) {
                Some(listing) => {
                    self.state
                        .install_far_listing(listed.side, listing, listed.focus.as_deref());
                }
                None => self.state.flash_error(format!(
                    "{host} named {:?}, which isn't a directory spyc can show",
                    far.dir
                )),
            },
            Err(e) => {
                if shows {
                    self.state.col_mut(listed.side).far_note = Some("not read".into());
                }
                self.state.flash_error(format!("{host}: {e:#}"));
            }
        }
    }

    /// List again every column that shows far directory `dir`.
    pub(in crate::app) fn relist_far(&mut self, dir: &Path) {
        if !is_far(dir) {
            return;
        }
        for side in self.state.active_sides() {
            if self.state.col(side).listing.dir == dir {
                self.list_remote(side, dir.to_path_buf(), None);
            }
        }
    }

    /// Run an outgoing effect past the remote screen: a `ChangeDir` or a
    /// re-read to a far directory lists it on its host, a `yy` of far files
    /// copies them from there, a `p` into one writes there, and any other
    /// effect that names a far path is refused. `None` when it was taken.
    pub(in crate::app) fn screen_remote_effect(&mut self, effect: Effect) -> Option<Effect> {
        let browsing = self
            .state
            .active_sides()
            .into_iter()
            .any(|side| is_far(&self.state.col(side).listing.dir));
        if !names_far(&effect, browsing) {
            return Some(effect);
        }
        match effect {
            Effect::ChangeDir { path, focus, .. } => {
                self.list_remote(self.state.focused_side(), path, focus);
            }
            Effect::FileOp(FileOp::RefreshListing { side, dir, .. }) => {
                self.list_remote(side, dir, None);
            }
            Effect::FileOp(FileOp::RelistColumns { reads }) => {
                let (far, here): (Vec<_>, Vec<_>) = reads.into_iter().partition(|(_, d)| is_far(d));
                for (side, dir) in far {
                    self.list_remote(side, dir, None);
                }
                if !here.is_empty() {
                    return Some(Effect::FileOp(FileOp::RelistColumns { reads: here }));
                }
            }
            Effect::Inventory(InventoryOp::Yank { sources }) => self.take_far(&sources),
            Effect::Inventory(InventoryOp::Put { dest_dir, ids }) => self.put_far(dest_dir, ids),
            _ => self.state.flash_error(
                "another host's files: that works on this machine's files only",
            ),
        }
        None
    }

    /// `yy` of far files: copied into the inventory on a worker.
    fn take_far(&mut self, sources: &[YankSource]) {
        let far: Option<Vec<(String, String)>> =
            sources.iter().map(|s| remote_dir::parse(&s.read)).collect();
        let Some(far) = far.filter(|f| !f.is_empty()) else {
            self.state
                .flash_error("take this machine's files and another host's apart");
            return;
        };
        let host = far[0].0.clone();
        if far.iter().any(|(h, _)| *h != host) {
            self.state.flash_error("take one host's files at a time");
            return;
        }
        let paths: Vec<String> = far.into_iter().map(|(_, p)| p).collect();
        self.state
            .flash_progress(format!("copying {} file(s) from {host}…", paths.len()));
        let hosts = self.far_hosts();
        self.spawn_far_inventory(move || take(&*hosts, &host, &paths));
    }

    /// `p` into a far directory: the inventory written there on a worker.
    fn put_far(&mut self, dest: PathBuf, ids: Vec<String>) {
        let Some((host, dir)) = remote_dir::parse(&dest) else {
            return;
        };
        self.state.flash_progress(format!(
            "putting {} file(s) to {}…",
            ids.len(),
            far::host_path(&host, &dir)
        ));
        let hosts = self.far_hosts();
        self.spawn_far_inventory(move || put(&*hosts, &host, &dir, &ids, dest));
    }

    /// Run `work` on a worker that lands as an inventory op does.
    fn spawn_far_inventory(&self, work: impl FnOnce() -> InventoryOutcome + Send + 'static) {
        let origin = self.state.active;
        let results = self
            .runtime
            .inventory_results
            .sender(self.runtime.pane_wake_tx.clone(), Wake::Inventory);
        let cooking = self.start_cooking();
        super::super::landing::spawn_worker(
            results,
            move || {
                let _cooking = cooking;
                (origin, work())
            },
            move |why| {
                (
                    origin,
                    InventoryOutcome::Yanked {
                        count: 0,
                        skipped: 0,
                        first_err: Some(why),
                    },
                )
            },
        );
    }

    /// What a key does in a column on a remote host, before the Model sees
    /// it: refused when it works on this machine's files; `Enter`, `h`,
    /// `yf`, `yd`, `^L` and `^a s` done here. `None` passes it on.
    pub(in crate::app) fn remote_column_action(&mut self, action: &Action) -> Option<Vec<Effect>> {
        let side = self.state.focused_side();
        let (host, dir) = self.state.remote_at(side)?;
        if self.state.cur().view != View::Dir {
            return None;
        }
        if let Some(why) = self.state.remote_refusal(action) {
            self.state.flash_error(why);
            return Some(Vec::new());
        }
        let cursor = self
            .state
            .cur()
            .rows
            .get(self.state.cur().cursor.index)
            .map(|r| (r.path.clone(), r.kind));
        match action {
            Action::EnterOrDisplay | Action::EnterOrEdit => {
                let (path, kind) = cursor?;
                if kind == EntryKind::Dir {
                    self.list_remote(side, path, None);
                } else if let Some(shown) = remote_dir::shown(&path)
                    && !self.jump_to_far(&shown)
                {
                    self.state.flash_error(format!("no connection to {host}"));
                }
                Some(Vec::new())
            }
            Action::Climb => {
                if let Some(parent) = Path::new(&dir).parent().and_then(Path::to_str)
                    && let Some(up) = remote_dir::local_path(&host, parent)
                {
                    let here = self.state.cur().listing.dir.clone();
                    self.list_remote(side, up, Some(here));
                }
                Some(Vec::new())
            }
            Action::Redraw => {
                self.list_remote(side, self.state.cur().listing.dir.clone(), None);
                None
            }
            Action::YankPaths => {
                let picks: Vec<PathBuf> = self.state.cur().picks.iter().cloned().collect();
                let paths = if picks.is_empty() {
                    cursor.map_or_default(|(p, _)| vec![p])
                } else {
                    picks
                };
                let shown: Vec<String> = paths.iter().filter_map(|p| remote_dir::shown(p)).collect();
                if shown.is_empty() {
                    return None;
                }
                let ok = if shown.len() == 1 {
                    ClipMsg::SinglePath
                } else {
                    ClipMsg::MultiPath { count: shown.len() }
                };
                Some(vec![Effect::CopyToClipboard {
                    text: shown.join("\n"),
                    ok,
                }])
            }
            Action::YankDir => Some(vec![Effect::CopyToClipboard {
                text: far::host_path(&host, &dir),
                ok: ClipMsg::SinglePath,
            }]),
            Action::PaneSendSelection => {
                let tab_host = self.active_remote().map(|(h, _)| h);
                if tab_host.as_deref() == Some(host.as_str()) {
                    return None;
                }
                self.state.flash_error(format!(
                    "{host}'s files: ^a s types them only into a tab on {host}"
                ));
                Some(Vec::new())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "column_tests.rs"]
mod tests;
