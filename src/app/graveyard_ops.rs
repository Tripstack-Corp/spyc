//! The `R`-delete archive, the `:undo`, `p` and `P` restores, and the graveyard's `dd`, `x` and
//! `Z` purges run their tar+zstd / trash IO OFF the input thread.
//!
//! `handle_remove_confirm_key` / `undo_last_remove` /
//! `handle_graveyard_purge_all_confirm` used to call `Graveyard::write_entry` +
//! `remove_tree` / `restore` / `cascade_entry_to_trash` INLINE in the
//! key-dispatch path — seconds-to-minutes of blocking CPU+disk IO on the single
//! event-loop thread (deleting a `target/` or `node_modules/` froze the whole
//! app with no redraw, no input, no flash). They now emit `Effect::Graveyard`;
//! `run_effects` runs the op on a detached worker (the same one-shot off-thread
//! pattern as the agent-status / live-cwd resolvers) and wakes the loop with
//! `Message::Wake(Wake::Graveyard)`. `apply_graveyard_outcomes` drains the landed
//! outcomes in the pre-recv scan and does the flash + listing / graveyard
//! refresh — re-deriving the current view, since it may have changed since the
//! op was kicked.

mod counts;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use self::counts::{Begun, Counts};
use super::landing::{Landing, spawn_worker};
use super::state::removal::Removal;
use super::state::worked_on::WorkedOn;
use super::state::{ProjectId, Side};
use super::{App, View, Wake};
use crate::fs::entry::{AsSeen, Seen};
use crate::state::graveyard::{Entry, Graveyard, NotBack, Purge};

/// The graveyard's work off the loop.
#[derive(Default)]
pub(super) struct GraveyardWork {
    /// Where each `Effect::Graveyard` worker lands its outcome, tagged with the
    /// project that started it, before it wakes the loop with
    /// `Message::Wake(Wake::Graveyard)`; `apply_graveyard_outcomes` drains it
    /// every pre-recv scan. Concurrent ops each land their own.
    pub(super) results: Landing<(ProjectId, GraveyardOutcome)>,
    /// The counts for a delete's question.
    counts: Counts,
}

impl GraveyardWork {
    /// Whether a worker changes files or the graveyard: every one does but
    /// those that count for a question.
    pub(super) const fn changes_files(&self) -> bool {
        self.results.awaited() > self.counts.out()
    }
}

/// A graveyard mutation to run off-thread, or the count its question names. The cheap parts (picking the latest
/// entry to restore, cloning the in-memory entry list) happen on the main
/// thread at kick time; only the tar+zstd / trash IO — proportional to the tree
/// size — is deferred here.
#[derive(Debug)]
pub enum GraveyardOp {
    /// `R`'s question, the `ask`th: count what deleting `paths` takes
    /// (`state::removal`).
    Count { ask: u64, paths: Arc<Vec<PathBuf>> },
    /// `R` delete: archive each path into `<uuid>.tar.zst`, then unlink it. A
    /// per-path archive failure leaves that file in place (the user expects
    /// undo); per-path failures don't stop the batch.
    Archive { paths: Vec<PathBuf> },
    /// `:undo`, and the graveyard's `p` and `P`: un-tar `entry` back to `dest`,
    /// then drop the entry on success. `Entry` is boxed so it isn't the enum's
    /// large variant.
    Restore {
        entry: Box<Entry>,
        dest: PathBuf,
        by: RestoredBy,
    },
    /// graveyard `dd` and `x`: `entry` to the system trash.
    Purge { entry: Box<Entry> },
    /// graveyard `Z`: cascade every entry to the system trash.
    PurgeAll { entries: Vec<Entry> },
    /// Startup cap enforcement: walk the graveyard once and, if it is over
    /// `cap`, evict oldest-first until under.
    ///
    /// The *decision* runs on the worker too — unlike the other variants, the
    /// main thread doesn't even walk the directory to find out whether there is
    /// work, because that walk is itself the cost we are moving off the startup
    /// path.
    CascadeToCap { cap: u64 },
}

/// What the user restored an entry with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoredBy {
    Undo,
    /// The graveyard's `p`, to the column's directory.
    ToCwd,
    /// The graveyard's `P`, to where it was.
    ToOriginal,
}

impl RestoredBy {
    /// What is said of `filename`, back in `dest`, the user being in `cwd` by now.
    fn done(self, filename: &str, dest: &Path, cwd: &Path) -> String {
        match self {
            Self::Undo => format!("undo: restored {filename} → {}", dest.display()),
            Self::ToCwd if dest != cwd => format!("restored {filename} → {}", dest.display()),
            Self::ToCwd => format!("restored {filename} (cwd)"),
            Self::ToOriginal => format!("restored {filename} (original)"),
        }
    }

    /// What is said of one that isn't back, and `why`.
    fn failed(self, why: &NotBack) -> String {
        match self {
            Self::Undo if matches!(why, NotBack::Taken(_)) => format!("undo: {why}"),
            Self::Undo => format!("undo: {why}; try `:graveyard`, then `p` to restore it here"),
            Self::ToCwd | Self::ToOriginal => format!("couldn't restore: {why}"),
        }
    }
}

/// The result of a [`GraveyardOp`], applied by [`App::apply_graveyard_outcomes`].
#[derive(Debug)]
pub enum GraveyardOutcome {
    /// `None` when the count stopped, its question closed or on a panic.
    Counted { ask: u64, removal: Option<Removal> },
    Archived {
        archived: usize,
        failures: Vec<String>,
    },
    Restored {
        filename: String,
        dest: PathBuf,
        by: RestoredBy,
        result: Result<(), NotBack>,
    },
    PurgedOne {
        filename: String,
        result: Result<Purge, String>,
    },
    /// `why` is what the first that failed says, and `underway` how many another purge has.
    Purged {
        trashed: usize,
        underway: usize,
        errors: usize,
        why: Option<String>,
    },
    /// Result of the startup cap cascade. `(0, 0)` — under cap, nothing to do —
    /// is the overwhelmingly common case and is applied silently.
    Cascaded { trashed: usize, errors: usize },
    /// A removal that left something, and the picks among that.
    OfPicks { failed: Box<Self>, picks: WorkedOn },
    /// The worker stopped, or none could be started: why.
    Failed(String),
}

impl GraveyardOutcome {
    /// What came of a removal, with those of its `picks` that are to be picked again.
    fn of(self, picks: Option<WorkedOn>) -> Self {
        match picks {
            Some(picks) => Self::OfPicks {
                failed: Box::new(self),
                picks,
            },
            None => self,
        }
    }
}

/// Remove `paths` for [`GraveyardOp::Archive`], each only while it is what was `seen` there:
/// what came of it, and those that aren't removed, or not whole.
fn remove_each(paths: &[PathBuf], seen: &Seen) -> (GraveyardOutcome, Vec<PathBuf>) {
    let mut left = Vec::new();
    let mut failures = Vec::new();
    for p in paths {
        let done = match left_alone(p) {
            Some(why) => Err(format!("not removed: {}: {why}", p.display())),
            None => bury(p, seen.get(p)),
        };
        if let Err(said) = done {
            // On one row, whatever the names in it hold.
            failures.push(spyc_jar::clean::shown(&said, usize::MAX));
            left.push(p.clone());
        }
    }
    let archived = paths.len() - left.len();
    (GraveyardOutcome::Archived { archived, failures }, left)
}

/// [`run_graveyard_op`], of `picks` and of what was `seen` when it is a removal: the picks
/// it leaves are picked again.
fn run_for(op: GraveyardOp, picks: Option<WorkedOn>, seen: &Seen) -> GraveyardOutcome {
    match op {
        GraveyardOp::Archive { paths } => {
            let (outcome, left) = remove_each(&paths, seen);
            outcome.of(picks.and_then(|picks| picks.left_by_removal(&left)))
        }
        op => run_graveyard_op(op),
    }
}

/// Run a graveyard op to completion (BLOCKING tar / trash IO). Called only on
/// the `Effect::Graveyard` worker thread — never the event loop.
pub fn run_graveyard_op(op: GraveyardOp) -> GraveyardOutcome {
    match op {
        GraveyardOp::Count { ask, paths } => GraveyardOutcome::Counted {
            ask,
            removal: Removal::count(&paths, &AtomicBool::new(false)),
        },
        GraveyardOp::Archive { paths } => remove_each(&paths, &Seen::new()).0,
        GraveyardOp::Restore { entry, dest, by } => GraveyardOutcome::Restored {
            result: Graveyard::take_back(&entry, &dest),
            filename: entry.filename,
            dest,
            by,
        },
        GraveyardOp::Purge { entry } => GraveyardOutcome::PurgedOne {
            result: Graveyard::cascade_entry_to_trash(&entry).map_err(|e| format!("{e:#}")),
            filename: entry.filename,
        },
        GraveyardOp::PurgeAll { entries } => {
            let (mut trashed, mut underway, mut errors) = (0usize, 0usize, 0usize);
            let mut why = None;
            for entry in &entries {
                match Graveyard::cascade_entry_to_trash(entry) {
                    Ok(Purge::Moved) => trashed += 1,
                    Ok(Purge::Underway | Purge::Restoring) => underway += 1,
                    Ok(Purge::Gone) => {}
                    Err(e) => {
                        errors += 1;
                        why.get_or_insert_with(|| e.to_string());
                    }
                }
            }
            GraveyardOutcome::Purged {
                trashed,
                underway,
                errors,
                why,
            }
        }
        GraveyardOp::CascadeToCap { cap } => {
            let (trashed, errors) = Graveyard::cascade_until_under(cap);
            GraveyardOutcome::Cascaded { trashed, errors }
        }
    }
}

/// Why `path` isn't to be removed at all, as far as that can be told before.
fn left_alone(path: &std::path::Path) -> Option<String> {
    use crate::fs::ops::{kept_where_it_is, too_deep_to_remove};
    if Graveyard::is_in(path) {
        return Some("spyc's own graveyard is in it".into());
    }
    if let Some(why) = kept_where_it_is(path) {
        return Some(format!("can't take it out of its folder: {why}"));
    }
    too_deep_to_remove(path).then(|| "too many read-only folders, one in another".into())
}

/// Put `path` in the graveyard and remove it, or what is said when either fails, or when it
/// isn't what was `seen` there. That is asked again before the removal: a large folder is
/// long on its way to the graveyard.
fn bury(path: &Path, seen: Option<&AsSeen>) -> Result<(), String> {
    bury_by(path, seen, Graveyard::write_held)
}

/// [`bury`], where `keep` puts it in the graveyard. What that gives is held until the
/// removal is over.
fn bury_by<K>(
    path: &Path,
    seen: Option<&AsSeen>,
    keep: impl FnOnce(&Path) -> std::io::Result<K>,
) -> Result<(), String> {
    let another = || seen.and_then(|seen| seen.another_at(path));
    // What was not done comes first, where a long path can't push it off the row.
    let not_removed = |why: String| {
        let at = spyc_jar::clean::shown_path(&path.to_string_lossy(), 40);
        format!("not removed: {at}: {why}")
    };
    if let Some(why) = another() {
        return Err(not_removed(why));
    }
    let _held = keep(path).map_err(|e| {
        let at = path.display();
        format!("not removed: {at}: couldn't put it in the graveyard: {e}")
    })?;
    if let Some(why) = another() {
        return Err(not_removed(format!("{why}; a copy is in the graveyard")));
    }
    crate::fs::ops::reached("graveyard.removes");
    crate::fs::ops::remove_tree(path).map_err(|e| half_done(path, &e))
}

/// What is said of `path`, which is in the graveyard whole, and which `why` kept from being
/// removed whole.
fn half_done(path: &std::path::Path, why: &std::io::Error) -> String {
    let at = path.display();
    if std::fs::symlink_metadata(path).is_ok_and(|md| md.is_dir()) {
        format!(
            "part of the folder couldn't be removed; the graveyard has all of it, and the rest is \
             still in {at}: {why}"
        )
    } else {
        format!(
            "the file couldn't be removed; the graveyard has a copy, and it is still at {at}: {why}"
        )
    }
}

fn items(count: usize) -> String {
    crate::words::counted(count, "item")
}

impl App {
    /// Run `op` on a detached worker. Its outcome lands on `graveyard.results`
    /// and wakes the loop; `apply_graveyard_outcomes` (pre-recv scan) does the
    /// flash + refresh. A count may have to wait for its turn
    /// ([`Counts::begin`]).
    pub(crate) fn spawn_graveyard_op(&mut self, op: GraveyardOp) {
        if let GraveyardOp::Count { ask, paths } = op {
            let disks = self.state.disks_of(&paths);
            self.runtime.graveyard.counts.want(ask, paths, disks);
            self.begin_count();
            return;
        }
        let origin = self.state.active;
        let results = self
            .runtime
            .graveyard
            .results
            .sender_awaited(self.loop_waker(Wake::Graveyard));
        let what = match &op {
            GraveyardOp::Archive { paths } => {
                Some(format!("the removal of {}", items(paths.len())))
            }
            GraveyardOp::Restore { entry, .. } => {
                let name = spyc_jar::clean::shown_name(&entry.filename);
                Some(format!("the restore of {name}"))
            }
            GraveyardOp::Purge { entry } => {
                let name = spyc_jar::clean::shown_name(&entry.filename);
                Some(format!("the move of {name} to the system trash"))
            }
            GraveyardOp::PurgeAll { .. } => Some("the emptying of the graveyard".to_string()),
            // A count only reads, and has gone its own way. The trimming is spyc's
            // own, at its start: the next one goes on with it.
            GraveyardOp::Count { .. } | GraveyardOp::CascadeToCap { .. } => None,
        };
        let cooking = what.map_or_else(|| self.start_cooking(), |what| self.start_file_work(what));
        let asked = match &op {
            GraveyardOp::Archive { .. } => "R",
            GraveyardOp::Restore {
                by: RestoredBy::Undo,
                ..
            } => "undo",
            GraveyardOp::Restore { .. } => "restore",
            _ => "graveyard",
        };
        let (picks, seen, removes) = match &op {
            GraveyardOp::Archive { paths } => {
                let removes: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
                let work = &mut self.state.folders.work;
                let seen = work.take_seen(removes.iter().copied());
                (work.take(&removes), seen, paths.clone())
            }
            _ => (None, Seen::new(), Vec::new()),
        };
        let at_a_stop = picks.clone();
        let work = crate::state::on_this_root(move || {
            let _cooking = cooking;
            (origin, run_for(op, picks, &seen))
        });
        spawn_worker(results, work, move |why| {
            let picks = at_a_stop.and_then(|picks| picks.left_by_removal(&removes));
            let failed = GraveyardOutcome::Failed(format!("{asked}: {why}"));
            (origin, failed.of(picks))
        });
    }

    /// Start the count that a delete's question wants, if it can be started
    /// now.
    fn begin_count(&mut self) {
        let Some(Begun { ask, paths, stop }) = self.runtime.graveyard.counts.begin() else {
            return;
        };
        let origin = self.state.active;
        let results = self
            .runtime
            .graveyard
            .results
            .sender_awaited(self.loop_waker(Wake::Graveyard));
        let cooking = self.start_cooking();
        let counted = move |removal| (origin, GraveyardOutcome::Counted { ask, removal });
        let work = crate::state::on_this_root(move || {
            let _cooking = cooking;
            counted(Removal::count(&paths, &stop))
        });
        // One that panics, or gets no thread, lands too, or it would keep its place.
        spawn_worker(results, work, move |_| counted(None));
    }

    /// Drain + apply every landed graveyard outcome (flash + listing / graveyard
    /// refresh). Called every pre-recv scan, so the landing is ALWAYS emptied
    /// regardless of which wake survived coalescing. Returns whether anything
    /// was applied (the caller marks the frame dirty). View-dependent refreshes
    /// re-derive `self.state.left.view` HERE — the view may have changed since the op
    /// was kicked.
    pub(crate) fn apply_graveyard_outcomes(&mut self) -> bool {
        let mut applied = false;
        let up = self.state.removal_up();
        self.runtime.graveyard.counts.only_for(up);
        for (origin, outcome) in self.runtime.graveyard.results.drain() {
            // The question is the user's, whichever project is in view.
            if let GraveyardOutcome::Counted { ask, removal } = outcome {
                self.runtime.graveyard.counts.landed(ask);
                applied |= match removal {
                    Some(removal) => self.state.show_removal(ask, removal),
                    None => self.state.show_uncounted(ask),
                };
                continue;
            }
            applied = true;
            // In the project that started it, its listing and its flash; one
            // that has closed still says what happened to its files.
            if !self.state.has_project(origin) {
                self.land_closed(origin, |app| app.apply_one_graveyard_outcome(outcome));
            } else if origin == self.state.active {
                self.apply_one_graveyard_outcome(outcome);
            } else {
                self.land_in(origin, |app| app.apply_one_graveyard_outcome(outcome));
                // The graveyard is everyone's, so a view of it here changes too.
                self.reload_graveyard_rows();
            }
        }
        self.begin_count();
        applied
    }

    fn apply_one_graveyard_outcome(&mut self, outcome: GraveyardOutcome) {
        match outcome {
            GraveyardOutcome::Counted { .. } => {}
            GraveyardOutcome::Archived { archived, failures } => {
                if failures.is_empty() {
                    self.state.flash_info(format!(
                        "removed {} (:undo or :graveyard brings {} back)",
                        items(archived),
                        crate::words::plural(archived, "it", "them")
                    ));
                } else {
                    // First failure in the flash; the rest in the debug log.
                    self.state.flash_error(failures[0].clone());
                    for msg in &failures[1..] {
                        crate::spyc_debug!("R: {msg}");
                    }
                }
                self.reload_graveyard_rows();
                self.state.refresh_listing();
            }
            GraveyardOutcome::Restored {
                filename,
                dest,
                by,
                result,
            } => match result {
                Ok(()) => {
                    let said = by.done(&filename, &dest, &self.state.cur().listing.dir);
                    self.state.flash_info(said);
                    self.reload_graveyard_rows();
                    self.state.refresh_listing();
                }
                Err(e) => {
                    let said = self.restore_in_sight(by.failed(&e), &e);
                    self.state.flash_error(said);
                    // Another spyc may have taken the entry.
                    self.reload_graveyard_rows();
                }
            },
            GraveyardOutcome::PurgedOne { filename, result } => {
                self.flash_purged_one(&filename, result);
                self.reload_graveyard_rows();
            }
            GraveyardOutcome::Purged {
                trashed,
                underway,
                errors,
                why,
            } => {
                let already = if underway > 0 {
                    format!(", {underway} on its way there already")
                } else {
                    String::new()
                };
                if errors > 0 {
                    let why = why.map_or_else(String::new, |why| format!(": {why}"));
                    self.state.flash_error(format!(
                        "graveyard: moved {} to the system trash{already}; couldn't move \
                         {errors}{why}",
                        items(trashed)
                    ));
                } else {
                    self.state.flash_info(format!(
                        "graveyard: moved {} to the system trash{already}",
                        items(trashed)
                    ));
                }
                self.reload_graveyard_rows();
            }
            GraveyardOutcome::Cascaded { trashed, errors } => {
                // Under cap: nothing happened, so say nothing. This is the path
                // every ordinary launch takes.
                if trashed == 0 && errors == 0 {
                    return;
                }
                if errors > 0 {
                    // The pre-move code discarded this count, so a cascade that
                    // could never succeed (no system trash, unrestorable legacy
                    // entries) retried every entry on every launch in silence.
                    // Name it, because the user has to act to clear it.
                    self.state.flash_error(format!(
                        "graveyard: moved {} to the system trash, but couldn't move {errors}; \
                         it is still over its limit (see :graveyard)",
                        items(trashed)
                    ));
                } else {
                    self.state.flash_info(format!(
                        "the graveyard was full: moved {} to the system trash",
                        items(trashed)
                    ));
                }
                self.reload_graveyard_rows();
            }
            GraveyardOutcome::OfPicks { failed, picks } => {
                self.apply_one_graveyard_outcome(*failed);
                self.pick_again(&picks);
            }
            GraveyardOutcome::Failed(why) => {
                self.state.flash_error(why);
                // A worker that panicked may have done some of it.
                self.reload_graveyard_rows();
                self.state.refresh_listing();
            }
        }
    }

    /// Say what became of `filename`, purged from the graveyard.
    fn flash_purged_one(&mut self, filename: &str, result: Result<Purge, String>) {
        let said = match result {
            Ok(Purge::Moved) => format!("moved to the system trash: {filename}"),
            Ok(Purge::Underway) => {
                format!("{filename} is already being moved to the system trash")
            }
            Ok(Purge::Restoring) => format!("{filename} is being restored"),
            Ok(Purge::Gone) => format!("{filename} has left the graveyard already"),
            Err(e) => {
                return (self.state)
                    .flash_error(format!("couldn't move it to the system trash: {e:#}"));
            }
        };
        self.state.flash_info(said);
    }

    /// Reload the graveyard from disk into every column showing it, each
    /// cursor staying on its entry. A column listing a directory is not
    /// touched: its cursor indexes files, not graveyard entries.
    pub(super) fn reload_graveyard_rows(&mut self) {
        let showing: Vec<Side> = self
            .state
            .active_sides()
            .filter(|&s| self.state.col(s).view == View::Graveyard)
            .collect();
        if showing.is_empty() {
            return;
        }
        self.state.graveyard = Graveyard::load().entries;
        for side in showing {
            self.state.rebuild_rows_for(side);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{App, GraveyardOp, GraveyardOutcome, RestoredBy, run_graveyard_op};
    use crate::state::graveyard::Graveyard;
    use std::io::Write;
    use tempfile::tempdir;

    #[test]
    fn archive_then_restore_roundtrips_in_the_worker_body() {
        let root = tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let src = work.path().join("doomed.txt");
            writeln!(std::fs::File::create(&src).unwrap(), "delete me").unwrap();

            // Archive: the file is tarred into the graveyard then unlinked.
            let out = run_graveyard_op(GraveyardOp::Archive {
                paths: vec![src.clone()],
            });
            let GraveyardOutcome::Archived { archived, failures } = out else {
                panic!("expected Archived");
            };
            assert_eq!(archived, 1);
            assert!(failures.is_empty(), "{failures:?}");
            assert!(!src.exists(), "source should be unlinked after archive");

            // Restore the just-archived entry into a fresh dir.
            let entry = Graveyard::load()
                .entries
                .into_iter()
                .next()
                .expect("one entry");
            let dest = tempdir().unwrap();
            let out = run_graveyard_op(GraveyardOp::Restore {
                entry: Box::new(entry),
                dest: dest.path().to_path_buf(),
                by: RestoredBy::Undo,
            });
            let GraveyardOutcome::Restored {
                result, filename, ..
            } = out
            else {
                panic!("expected Restored");
            };
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(filename, "doomed.txt");
            assert!(dest.path().join("doomed.txt").exists());
            // The entry is dropped from the graveyard on a successful restore.
            assert!(Graveyard::load().entries.is_empty());
        });
    }

    /// `R` on a read-only folder, a copy of one say, and its undo.
    #[cfg(unix)]
    #[test]
    fn a_read_only_folder_is_removed_and_comes_back_read_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempdir().unwrap();
        let folder = tmp.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("a"), "a").unwrap();
        let set = |mode| {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        set(0o555);
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let out = run_graveyard_op(GraveyardOp::Archive {
                paths: vec![folder.clone()],
            });
            let there = folder.exists();
            if there {
                set(0o755);
            }
            let GraveyardOutcome::Archived { archived, failures } = out else {
                panic!("expected Archived");
            };
            assert_eq!((archived, there), (1, false), "{failures:?}");
            let entry = Graveyard::load().entries.remove(0);
            Graveyard::restore(&entry, tmp.path()).unwrap();
        });
        let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
        set(0o755);
        assert_eq!(mode & 0o777, 0o555);
    }

    #[cfg(unix)]
    fn set_mode(at: &std::path::Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(at, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// `R` on `path`: how many went, and what is said of the others.
    #[cfg(unix)]
    fn remove(path: &std::path::Path) -> (usize, Vec<String>) {
        let paths = vec![path.to_path_buf()];
        match run_graveyard_op(GraveyardOp::Archive { paths }) {
            GraveyardOutcome::Archived { archived, failures } => (archived, failures),
            other => panic!("{other:?}"),
        }
    }

    /// Something else is at `at` now. The old one is kept, so that no disk gives its number
    /// again.
    #[cfg(unix)]
    fn another_comes(at: &std::path::Path, folder: bool) {
        std::fs::rename(at, at.with_extension("was")).unwrap();
        if folder {
            std::fs::create_dir(at).unwrap();
        }
        let file = if folder { at.join("in") } else { at.into() };
        std::fs::write(file, "theirs").unwrap();
    }

    /// Before the graveyard has a copy, none is made. Once it has one, as a large folder is
    /// long on its way there, what came meanwhile stays too, and the copy is named.
    #[cfg(unix)]
    #[test]
    fn what_comes_to_the_path_on_the_way_to_the_graveyard_is_not_removed() {
        use crate::fs::entry::AsSeen;
        for (folder, while_kept) in [(true, true), (false, true), (true, false), (false, false)] {
            let tmp = tempdir().unwrap();
            let at = tmp.path().join("y");
            std::fs::write(&at, "mine").unwrap();
            let seen = AsSeen::now(&at);
            let (said, kept) = crate::state::with_state_root(&tmp.path().join("state"), || {
                if !while_kept {
                    another_comes(&at, folder);
                }
                let done = super::bury_by(&at, seen.as_ref(), |path| {
                    Graveyard::write_entry(path)?;
                    if while_kept {
                        another_comes(path, folder);
                    }
                    Ok(())
                });
                (done.unwrap_err(), Graveyard::load().entries.len())
            });
            let theirs = if folder { at.join("in") } else { at };
            assert_eq!(std::fs::read_to_string(theirs).unwrap(), "theirs", "{said}");
            assert_eq!(kept, usize::from(while_kept), "{said}");
            assert_eq!(said.contains("a copy is in the graveyard"), while_kept);
            assert!(said.starts_with("not removed: "), "{said}");
        }
    }

    /// An `:undo`, here or in another spyc, as its removal goes on: it would take what is
    /// still there for restored already, and give up the entry.
    #[test]
    fn an_undo_while_its_removal_goes_on_loses_nothing() {
        for folder in [false, true] {
            let tmp = tempdir().unwrap();
            let at = tmp.path().join("y");
            let file = if folder { at.join("in") } else { at.clone() };
            if folder {
                std::fs::create_dir(&at).unwrap();
            }
            std::fs::write(&file, "mine").unwrap();
            // On a whole second, as what came out of an archive has it: a restore takes
            // the file for one it brought.
            let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
            let opened = std::fs::File::options().write(true).open(&file);
            opened.unwrap().set_modified(then).unwrap();
            crate::state::with_state_root(&tmp.path().join("state"), || {
                let dest = tmp.path().to_path_buf();
                crate::fs::ops::meanwhile("graveyard.removes", move || {
                    let entry = Graveyard::load().entries.remove(0);
                    let _ = Graveyard::take_back(&entry, &dest);
                });
                super::bury(&at, None).unwrap();
                assert!(!at.exists());
                let entries = Graveyard::load().entries;
                assert_eq!(entries.len(), 1, "folder: {folder}");
                Graveyard::take_back(&entries[0], tmp.path()).unwrap();
            });
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");
        }
    }

    /// In a folder that lets nothing go any more once it was asked, a folder is emptied and
    /// stays, and a file stays.
    #[cfg(unix)]
    #[test]
    fn a_removal_that_stops_half_way_says_what_is_where() {
        let tmp = tempdir().unwrap();
        let closed = tmp.path().join("closed");
        let (folder, file) = (closed.join("folder"), closed.join("file"));
        std::fs::create_dir_all(&folder).unwrap();
        for at in [&folder.join("a"), &file] {
            std::fs::write(at, "a").unwrap();
        }
        set_mode(&closed, 0o555);
        let (done, kept) = crate::state::with_state_root(&tmp.path().join("state"), || {
            let done = [&folder, &file].map(|at| super::bury(at, None));
            (done, Graveyard::load().entries.len())
        });
        set_mode(&closed, 0o755);
        assert_eq!(kept, 2);
        assert!(folder.exists() && file.exists());
        let starts = [
            "part of the folder couldn't be removed; the graveyard has all of it, and the rest is \
             still in ",
            "the file couldn't be removed; the graveyard has a copy, and it is still at ",
        ];
        for (done, (at, starts)) in done.iter().zip([&folder, &file].iter().zip(starts)) {
            let said = done.as_ref().unwrap_err();
            assert!(said.starts_with(starts), "{said}");
            assert!(said.contains(&at.display().to_string()), "{said}");
            assert!(!said.contains('\n'), "{said}");
        }
    }

    /// Held by each test that needs most of the places there are for opened folders: they
    /// are the process's, so two such trees at once would leave each other none.
    #[cfg(unix)]
    static MOST_PLACES: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Read-only folders one in another, each with a file, in one that isn't. More than can
    /// be open at once are left as they are, with all beside them.
    #[cfg(unix)]
    #[test]
    fn a_read_only_tree_too_deep_to_remove_loses_nothing() {
        let _places = MOST_PLACES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (depth, goes) in [(90, true), (140, false)] {
            let tmp = tempdir().unwrap();
            let folder = tmp.path().join("folder");
            let mut each = vec![folder.clone()];
            for nth in 1..depth {
                each.push(each[nth - 1].join("d"));
            }
            let open = folder.join("open");
            std::fs::create_dir_all(&each[depth - 1]).unwrap();
            std::fs::create_dir(&open).unwrap();
            let mut files = vec![open.join("f")];
            files.extend(each.iter().map(|at| at.join("f")));
            for file in &files {
                std::fs::write(file, "f").unwrap();
            }
            for at in each[1..].iter().rev() {
                set_mode(at, 0o555);
            }
            let ((archived, said), kept) =
                crate::state::with_state_root(&tmp.path().join("state"), || {
                    (remove(&folder), Graveyard::load().entries.len())
                });
            let left = files.iter().filter(|file| file.exists()).count();
            for at in each.iter().filter(|at| at.exists()) {
                set_mode(at, 0o755);
            }
            if goes {
                assert_eq!((archived, left, kept), (1, 0, 1), "{said:?}");
            } else {
                assert_eq!((archived, left, kept), (0, files.len(), 0), "{said:?}");
                assert!(said[0].contains("not removed"), "{said:?}");
            }
        }
    }

    /// 120 closed folders one in another, nearly as many as the 128 places: the rest are for
    /// what other tests open meanwhile. Each is held by more than one handle, so what may be
    /// open at once in this process decides too.
    #[cfg(unix)]
    #[test]
    fn a_read_only_tree_just_deep_enough_goes_whole_or_not_at_all() {
        let _places = MOST_PLACES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tmp = tempdir().unwrap();
        let folder = tmp.path().join("folder");
        let mut each = vec![folder.clone()];
        for nth in 1..=120 {
            each.push(each[nth - 1].join("d"));
        }
        std::fs::create_dir_all(&each[120]).unwrap();
        std::fs::create_dir(folder.join("open")).unwrap();
        let mut files = vec![folder.join("open/f")];
        files.extend(each.iter().map(|at| at.join("f")));
        for file in &files {
            std::fs::write(file, "f").unwrap();
        }
        for at in each[1..].iter().rev() {
            set_mode(at, 0o555);
        }
        let (archived, said) =
            crate::state::with_state_root(&tmp.path().join("state"), || remove(&folder));
        let left = files.iter().filter(|file| file.exists()).count();
        for at in each.iter().filter(|at| at.exists()) {
            set_mode(at, 0o755);
        }
        let limit = rustix::process::getrlimit(rustix::process::Resource::Nofile).current;
        let all = files.len();
        let whole = (archived, left) == (1, 0) || (archived, left) == (0, all);
        assert!(whole, "{left} of {all} left, limit {limit:?}: {said:?}");
        if limit.is_none_or(|limit| limit > 1024) {
            assert_eq!(archived, 1, "{said:?}");
        }
    }

    /// The folder it is in lets nothing go, which can be told before: nothing in it goes.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cant_go_from_where_it_is_keeps_what_it_holds() {
        let tmp = tempdir().unwrap();
        let closed = tmp.path().join("closed");
        let folder = closed.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a"), "a").unwrap();
        set_mode(&closed, 0o555);
        let ((archived, said), kept) =
            crate::state::with_state_root(&tmp.path().join("state"), || {
                (remove(&folder), Graveyard::load().entries.len())
            });
        set_mode(&closed, 0o755);
        assert_eq!(archived, 0);
        assert!(folder.join("a").exists(), "{said:?}");
        assert_eq!(kept, 0, "a copy of what is still there");
        assert!(said[0].contains("not removed"), "{said:?}");
    }

    /// What is left is said on one row, whatever the name has in it.
    #[cfg(unix)]
    #[test]
    fn a_line_break_in_a_name_is_none_in_what_is_said() {
        let tmp = tempdir().unwrap();
        let closed = tmp.path().join("closed");
        let [folder, file] = ["fol\nder", "fi\nle"].map(|name| closed.join(name));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&file, "f").unwrap();
        set_mode(&closed, 0o555);
        let said = crate::state::with_state_root(&tmp.path().join("state"), || {
            [&folder, &file].map(|at| remove(at).1.concat())
        });
        set_mode(&closed, 0o755);
        for said in said {
            assert_ne!(said, "");
            assert!(!said.contains(char::is_control), "{said:?}");
        }
    }

    /// Ten picks, links that lead nowhere among them, where the fourth can't go: the other
    /// nine are in the graveyard and gone, and the fourth is where it was and nowhere else.
    #[cfg(unix)]
    #[test]
    fn the_one_of_ten_that_cant_go_is_the_one_that_is_said() {
        let tmp = tempdir().unwrap();
        let closed = tmp.path().join("closed");
        let mut paths = ["p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8", "p9"]
            .map(|name| tmp.path().join(name));
        paths[3] = closed.join("p3");
        for (nth, path) in paths.iter().enumerate() {
            match nth % 3 {
                0 => {
                    std::fs::create_dir_all(path.join("in")).unwrap();
                    std::fs::write(path.join("in/f"), "f").unwrap();
                }
                1 => std::fs::write(path, "f").unwrap(),
                _ => std::os::unix::fs::symlink("nowhere", path).unwrap(),
            }
        }
        set_mode(&closed, 0o555);
        let (out, kept) = crate::state::with_state_root(&tmp.path().join("state"), || {
            let paths = paths.to_vec();
            let out = run_graveyard_op(GraveyardOp::Archive { paths });
            (out, Graveyard::load().entries)
        });
        set_mode(&closed, 0o755);
        let GraveyardOutcome::Archived { archived, failures } = out else {
            panic!("expected Archived");
        };
        let mut kept: Vec<_> = kept.into_iter().map(|entry| entry.filename).collect();
        kept.sort();
        let gone = ["p0", "p1", "p2", "p4", "p5", "p6", "p7", "p8", "p9"];
        assert_eq!(archived, 9);
        assert_eq!(kept, gone);
        let there = paths.iter().filter(|at| at.symlink_metadata().is_ok());
        assert_eq!(there.collect::<Vec<_>>(), [&paths[3]]);
        assert!(paths[3].join("in/f").exists());
        let [said] = &failures[..] else {
            panic!("{failures:?}");
        };
        assert!(said.contains("closed/p3"), "{said}");
        assert!(said.contains("not removed"), "{said}");
    }

    /// The folder that has the graveyard in it can't go, and is picked again by itself.
    #[test]
    fn what_a_removal_leaves_is_picked_again_and_what_went_isnt() {
        let tmp = tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let paths = ["a", "state", "z"].map(|name| root.join(name)).to_vec();
        std::fs::create_dir(&paths[1]).unwrap();
        for file in [&paths[0], &paths[2]] {
            std::fs::write(file, "f").unwrap();
        }
        crate::state::with_state_root(&root.join("state/spyc"), || {
            let mut app = App::test_app(root.clone());
            app.state.refresh_listing();
            for path in &paths {
                app.state.cur_mut().picks.insert(path);
            }
            let side = app.state.focused_side();
            app.state.will_remove(side, &paths);
            assert!(app.state.cur().picks.is_empty(), "they go as it starts");
            let removes: Vec<_> = paths.iter().map(std::path::PathBuf::as_path).collect();
            let picks = app.state.folders.work.take(&removes);
            let op = GraveyardOp::Archive {
                paths: paths.clone(),
            };
            app.file_graveyard_outcome(super::run_for(op, picks, &super::Seen::new()));
            app.apply_graveyard_outcomes();
            let there: Vec<_> = paths.iter().map(|path| path.exists()).collect();
            assert_eq!(there, [false, true, false], "{:?}", app.flash_text());
            assert_eq!(app.state.cur().picks.sorted(), [paths[1].clone()]);
        });
    }

    /// What is removed goes to the graveyard first, and would go with a folder that
    /// has it: by its own path, through a link above it or by the link that leads to it.
    #[cfg(unix)]
    #[test]
    fn what_holds_the_graveyard_is_not_removed() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let tmp = tempdir().unwrap();
        let (state, elsewhere) = (tmp.path().join("local/state"), tmp.path().join("far"));
        for dir in [&tmp.path().join("local"), &elsewhere.join("spyc")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let private = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(elsewhere.join("spyc"), private).unwrap();
        for dir in [tmp.path().join("local"), elsewhere.clone()] {
            std::fs::write(dir.join("mine"), "mine").unwrap();
        }
        symlink(&elsewhere, &state).unwrap();
        symlink(tmp.path(), tmp.path().join("round")).unwrap();
        crate::state::with_state_root(&state.join("spyc"), || {
            // Once with no graveyard yet, once with one.
            for _ in 0..2 {
                for holds in ["local", "round/local", "far", "local/state", "far/spyc"] {
                    let out = run_graveyard_op(GraveyardOp::Archive {
                        paths: vec![tmp.path().join(holds)],
                    });
                    let GraveyardOutcome::Archived { archived, failures } = out else {
                        panic!("expected Archived");
                    };
                    assert_eq!(archived, 0, "{holds}");
                    assert!(
                        failures[0].contains("own graveyard"),
                        "{holds}: {failures:?}"
                    );
                    for mine in ["local/mine", "far/mine", "local/state/spyc"] {
                        assert!(tmp.path().join(mine).exists(), "{holds}: {mine} went");
                    }
                }
                // A link to a folder that has it, and what is beside it, may go.
                symlink(tmp.path().join("local"), tmp.path().join("link")).unwrap();
                std::fs::create_dir(tmp.path().join("local/beside")).unwrap();
                let goes = ["link", "local/beside"].map(|at| tmp.path().join(at));
                let out = run_graveyard_op(GraveyardOp::Archive { paths: goes.into() });
                let GraveyardOutcome::Archived { archived, failures } = out else {
                    panic!("expected Archived");
                };
                assert_eq!(archived, 2, "{failures:?}");
            }
            assert_eq!(Graveyard::load().entries.len(), 4);
            // The graveyard itself, which has none of the sockets that fail the others.
            let out = run_graveyard_op(GraveyardOp::Archive {
                paths: vec![elsewhere.join("spyc/graveyard")],
            });
            let GraveyardOutcome::Archived { archived: 0, .. } = out else {
                panic!("{out:?}");
            };
            assert_eq!(Graveyard::load().entries.len(), 4);
        });
    }

    #[test]
    fn archive_op_reports_per_path_failure_for_missing_source() {
        let root = tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let missing = root.path().join("nope.txt");
            let out = run_graveyard_op(GraveyardOp::Archive {
                paths: vec![missing],
            });
            let GraveyardOutcome::Archived { archived, failures } = out else {
                panic!("expected Archived");
            };
            assert_eq!(archived, 0);
            assert_eq!(failures.len(), 1);
            assert!(failures[0].contains("not removed"), "{}", failures[0]);
        });
    }

    #[test]
    fn apply_drains_the_slot_and_flashes_the_count() {
        let mut app = App::test_app(std::env::temp_dir());
        // Empty slot → nothing applied.
        assert!(!app.apply_graveyard_outcomes());
        // A landed outcome is drained, flashed, and the slot emptied.
        app.file_graveyard_outcome(GraveyardOutcome::Archived {
            archived: 3,
            failures: Vec::new(),
        });
        assert!(app.apply_graveyard_outcomes());
        assert_eq!(
            app.flash_text(),
            Some("removed 3 items (:undo or :graveyard brings them back)")
        );
        assert!(!app.apply_graveyard_outcomes());
    }

    // ── startup cap cascade, off-thread ───────────────────────────

    /// Under cap — what every ordinary launch does. The worker still runs, but
    /// it evicts nothing, and the user must not be told about a non-event.
    #[test]
    fn cascade_to_cap_under_cap_is_a_silent_no_op() {
        let root = tempdir().unwrap();
        crate::state::with_state_root(root.path(), || {
            let work = tempdir().unwrap();
            let src = work.path().join("small.txt");
            writeln!(std::fs::File::create(&src).unwrap(), "tiny").unwrap();
            let _ = run_graveyard_op(GraveyardOp::Archive { paths: vec![src] });

            let out = run_graveyard_op(GraveyardOp::CascadeToCap {
                cap: crate::state::graveyard::GRAVEYARD_CAP_BYTES,
            });
            let GraveyardOutcome::Cascaded { trashed, errors } = out else {
                panic!("expected Cascaded");
            };
            assert_eq!((trashed, errors), (0, 0), "one tiny file is under cap");

            let mut app = App::test_app(std::env::temp_dir());
            app.file_graveyard_outcome(GraveyardOutcome::Cascaded {
                trashed: 0,
                errors: 0,
            });
            assert!(app.apply_graveyard_outcomes(), "outcome is still drained");
            assert!(
                app.flash_text().is_none(),
                "a no-op cascade must not flash: {:?}",
                app.flash_text()
            );
            // The entry is untouched — nothing was evicted.
            assert_eq!(Graveyard::load().entries.len(), 1);
        });
    }

    /// A cascade whose evictions all fail must SAY so. The pre-move code
    /// discarded the error count, so a graveyard that could never drain below
    /// cap retried every entry on every launch with no way for the user to tell.
    #[test]
    fn a_failing_cascade_reports_instead_of_failing_silently() {
        let mut app = App::test_app(std::env::temp_dir());
        app.file_graveyard_outcome(GraveyardOutcome::Cascaded {
            trashed: 2,
            errors: 5,
        });
        assert!(app.apply_graveyard_outcomes());
        let flash = app.flash_text().expect("a failing cascade must flash");
        assert!(
            flash.contains('5'),
            "should name the failure count: {flash}"
        );
        assert!(
            flash.contains("still over its limit"),
            "should say the state persists: {flash}"
        );
    }

    /// `Z` while a `dd` is on its way: the entry stays, and spyc says why.
    #[test]
    fn a_purge_of_all_says_what_is_on_its_way_already() {
        let root = tempdir().unwrap();
        crate::state::with_state_root(&root.path().join("state"), || {
            let file = root.path().join("a.txt");
            std::fs::write(&file, "alpha").unwrap();
            let entry = Graveyard::write_entry(&file).unwrap();
            let _first = crate::state::graveyard::on_its_way(&entry);
            let entries = vec![entry];
            let mut app = App::test_app(root.path().to_path_buf());
            app.file_graveyard_outcome(run_graveyard_op(GraveyardOp::PurgeAll { entries }));
            app.apply_graveyard_outcomes();
            assert_eq!(
                app.flash_text(),
                Some("graveyard: moved 0 items to the system trash, 1 on its way there already")
            );
        });
    }

    /// `:undo` of an entry that is on its way elsewhere, or gone: `p` would be refused as
    /// well, so isn't offered. It is where only the file's own place is taken.
    #[test]
    fn a_refused_undo_offers_the_graveyard_only_where_that_helps() {
        let root = tempdir().unwrap();
        crate::state::with_state_root(&root.path().join("state"), || {
            let file = root.path().join("a.txt");
            std::fs::write(&file, "alpha").unwrap();
            let entry = Graveyard::write_entry(&file).unwrap();
            std::fs::write(&file, "another").unwrap();
            let mut app = App::test_app(root.path().to_path_buf());
            let mut undo = || {
                let op = GraveyardOp::Restore {
                    entry: Box::new(entry.clone()),
                    dest: root.path().to_path_buf(),
                    by: RestoredBy::Undo,
                };
                app.file_graveyard_outcome(run_graveyard_op(op));
                app.apply_graveyard_outcomes();
                app.flash_text().unwrap_or_default().to_owned()
            };
            let taken = undo();
            assert!(taken.contains("then `p` to restore it here"), "{taken}");
            let first = crate::state::graveyard::on_its_way(&entry);
            assert_eq!(
                undo(),
                "undo: it is already being moved to the system trash"
            );
            drop(first);
            Graveyard::delete_entry(&entry);
            assert_eq!(undo(), "undo: it has left the graveyard already");
        });
    }

    /// A successful cascade names what it moved, so the user can find the files
    /// in the OS trash.
    #[test]
    fn a_successful_cascade_names_what_it_moved() {
        let mut app = App::test_app(std::env::temp_dir());
        app.file_graveyard_outcome(GraveyardOutcome::Cascaded {
            trashed: 3,
            errors: 0,
        });
        assert!(app.apply_graveyard_outcomes());
        let flash = app.flash_text().expect("flash expected");
        assert!(
            flash.contains('3') && flash.contains("system trash"),
            "{flash}"
        );
    }
}
