//! File operations that touch the disk, run on a detached worker: copy, move
//! and per-file rename, piping file contents to a pane, restoring from git, the
//! `:longlist` / `:filetype` reports, opening a special file into a pager, and
//! re-reading listings. A result lands on its Runtime slot and wakes the loop.

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::archive::CopyOut;
use super::navigate::Reread;
use super::state::folder::{FolderOpen, Found};
use super::state::worked_on::WorkedOn;
use super::state::{PagerRequest, ProjectId, Side};
use super::{App, Effect, PaneInput, PaneTarget, Wake, pager_handler};
use crate::fs::listing::Listing;
use crate::state::inventory::Inventory;
use crate::ui::pager::PagerView;

mod asks;
pub mod copying;
mod skips;

use asks::Count;
pub(in crate::app) use asks::{Allowed, Asks, Replacing, with_yes, without_yes};
use copying::{copied, copies_to, run_copy_in};
pub use skips::Skips;

/// Where an opened file's pager view should be installed — carried from the
/// open site, through the (possibly off-thread) build, to the install. `Copy`
/// so it rides a [`FileOp::OpenSpecialFile`] out to the worker and back without
/// ceremony.
#[derive(Debug, Clone, Copy)]
pub enum PagerDest {
    /// Centred overlay (Enter / `gF`). `scroll`, when set, overrides the
    /// landing line (`gF`'s referenced line, 0-indexed); `None` keeps the
    /// builder's default position.
    Overlay { scroll: Option<usize> },
    /// Top-pane mount (`D`): the bottom pane stays visible. Installed with
    /// `no_history` (a fresh open, not a navigation the user might revisit).
    TopPane,
}

#[derive(Debug)]
pub enum FileOp {
    Copy {
        paths: Vec<PathBuf>,
        dest: PathBuf,
    },
    Move {
        paths: Vec<PathBuf>,
        dest: PathBuf,
    },
    /// Per-file copy/move: each `(src, dest)` pair is handled independently.
    /// Produced when a copy/move destination references the source name via
    /// `%` (expanded per source to that file's basename), so a multi-pick
    /// `%.bak` batch-renames each selected file to its own target. A single
    /// pair stays on the plain `Copy`/`Move` op above (keeps the "to <dest>"
    /// flash); this variant carries the fan-out.
    RenameEach {
        pairs: Vec<(PathBuf, PathBuf)>,
        is_move: bool,
    },
    /// A `Copy` or a copying `RenameEach` with sources in an archive.
    CopyOut(Box<CopyOut>),
    /// One of those above, which may replace the files the user said yes to.
    Allowed(Box<Allowed>),
    PipeContent {
        use_inventory: bool,
        inventory_ids: Vec<String>,
        paths: Vec<PathBuf>,
    },
    /// Restore a git-deleted file back into the worktree from the index/HEAD
    /// (in-process gix). `rela_path` is repo-relative; the op writes the blob
    /// and refuses to clobber an existing file.
    GitRestore {
        repo_root: PathBuf,
        rela_path: String,
    },
    /// Build the `L` long-listing table (one `symlink_metadata` + owner/group
    /// resolution per path) off the input thread — the pure `apply` dispatcher
    /// just hands over the selected paths. `title` is precomputed (it only
    /// needs the listing dir, which `apply` has).
    LongList {
        paths: Vec<PathBuf>,
        title: String,
    },
    /// Classify the file type of each path (`symlink_metadata` + a 512-byte
    /// magic read per path) off the input thread.
    FileType {
        paths: Vec<PathBuf>,
    },
    /// Read + render a **non-regular** file (char/block device, etc.) into a
    /// `PagerView` on the worker. The read this performs (`looks_like_text` +
    /// `read_truncated`/`read_hex_window`) is byte-capped, but on an exotic
    /// blocking-read device (`/dev/input/*`) it can block forever — so it must
    /// not run on the input thread. A *readable* device (`/dev/zero`,
    /// `/dev/urandom`) samples and lands a pager; a truly-blocking one parks
    /// this worker, never the UI. Regular files never reach here (the open
    /// sites build them inline — no thread/flicker for the common case). The
    /// builder inputs are captured on the main thread (the tty-size query
    /// behind `wrap`, the theme); `dest` rides back out to the install.
    OpenSpecialFile {
        path: PathBuf,
        theme: crate::ui::theme::Theme,
        open_as_rendered: bool,
        wrap: Option<u16>,
        dest: PagerDest,
    },
    /// Read a directory listing off the input thread for the WATCHER-driven
    /// refresh — a 50k-entry walk + sort would otherwise block the event loop
    /// on every debounced fs-event burst. `side`/`gen` are the staleness tag:
    /// the result is applied only if column `side` is still focused at the same
    /// `list_generation` (no chdir / sync refresh / focus switch since the spawn).
    RefreshListing {
        side: Side,
        dir: PathBuf,
        generation: u64,
    },
    /// Read a column's folder again, where a change in it may have gone unheard
    /// ([`super::navigate::Reread`]).
    Relist {
        side: Side,
        dir: PathBuf,
        /// Not if this is still the folder's time.
        unless: Option<SystemTime>,
    },
    /// Finish the `:why-git` report with what the repositories' files say.
    WhyGit(Box<super::commands::Dump>),
    /// Read the folder a column is opening ([`super::state::folder`]).
    OpenFolder(Box<FolderOpen>),
    /// Find whether the folder a column shows has gone
    /// (`App::settle_gone_columns`).
    FindGone {
        side: Side,
        dir: PathBuf,
        /// Read it if it is there: the column never was.
        unread: bool,
    },
}

impl FileOp {
    /// The files a copy or a move reads; `None` for any other.
    pub fn reads(&self) -> Option<Vec<&Path>> {
        match self {
            Self::Copy { paths, .. } | Self::Move { paths, .. } => {
                Some(paths.iter().map(PathBuf::as_path).collect())
            }
            Self::RenameEach { pairs, .. } => {
                Some(pairs.iter().map(|(from, _)| from.as_path()).collect())
            }
            Self::CopyOut(copy) => copy.op().reads(),
            Self::Allowed(yes) => yes.op.reads(),
            _ => None,
        }
    }
}

/// What a look for a column's folder found.
pub struct Look {
    pub side: Side,
    pub dir: PathBuf,
    pub gone: bool,
    /// The folder, for a column that had never shown it.
    pub listing: Option<Listing>,
}

impl Look {
    /// Whether it leaves the column as it is.
    pub const fn found_nothing(&self) -> bool {
        !self.gone && self.listing.is_none()
    }
}

// No `derive(Debug)`: `SpecialFileOpened` carries a `PagerView`, which isn't
// `Debug` (it holds styled `ratatui::text::Line`s). Same call as
// `preview_ops::PreviewOutcome`, the other off-thread carrier of a built view.
pub enum FileOutcome {
    Copied {
        count: usize,
        dest: PathBuf,
        /// The sources that are there whole.
        arrived: Vec<PathBuf>,
        skips: Skips,
        result: Result<(), String>,
    },
    Moved {
        count: usize,
        dest: PathBuf,
        skips: Skips,
        result: Result<(), String>,
    },
    /// Outcome of a [`FileOp::RenameEach`] fan-out: `verb_move` picks the
    /// flash wording, `count` is how many pairs were attempted, and `result`
    /// is the first failure (stops at the first error) or Ok.
    RenamedEach {
        count: usize,
        is_move: bool,
        /// The sources that are there whole.
        arrived: Vec<PathBuf>,
        skips: Skips,
        result: Result<(), String>,
    },
    PipedContent {
        payload: Vec<u8>,
        count: usize,
        skipped: usize,
    },
    Restored {
        rela_path: String,
        result: Result<(), String>,
    },
    /// Computed `L` long-listing lines, ready to open in a fit-to-content pager.
    LongListReady { title: String, lines: Vec<String> },
    /// The lines of the `:why-git` report.
    WhyGitReady(Vec<String>),
    /// Computed file-type classification: `flash` is set for a single path
    /// (shown in the status line), otherwise `pager_lines` holds the
    /// `name: type` rows for a multi-file pager.
    FileTypeReady {
        flash: Option<String>,
        pager_lines: Vec<String>,
    },
    /// Result of a [`FileOp::OpenSpecialFile`] build. `Ok` carries the built
    /// view (boxed — `PagerView` is large) to install at `dest`; `Err` is the
    /// builder's reason string (the refusal for a tty/FIFO/socket, or a read
    /// error), flashed on the status bar.
    SpecialFileOpened {
        result: Result<Box<PagerView>, String>,
        dest: PagerDest,
    },
    /// A watcher-driven listing read ([`FileOp::RefreshListing`]). `side`/`gen`
    /// are the staleness tag carried from the spawn; `result` is the read (`Err`
    /// is logged and dropped). Applied by `apply_one_file_outcome`.
    ListingRefreshed {
        side: Side,
        generation: u64,
        result: Result<Listing, String>,
    },
    /// The read of a [`FileOp::Relist`], for `App::land_relist`: `None` when
    /// the folder hadn't changed.
    Relisted {
        side: Side,
        dir: PathBuf,
        read: Option<Result<Listing, String>>,
    },
    /// The read of the opening `number`, landed by `App::land_folder`.
    FolderOpened {
        number: u64,
        read: Result<Found, String>,
    },
    /// What a [`FileOp::FindGone`] found, for `App::land_look`.
    FoundGone(Look),
    /// A copy or a move that failed, and the picks it was of.
    OfPicks { failed: Box<Self>, picks: WorkedOn },
    /// A copy or a move that would replace files: it waits for the user's yes.
    Asks(Box<Asks>),
    /// One the user stopped before it began.
    NotBegun,
    /// The operation's worker stopped before it finished (it panicked), with
    /// the panic's message: what it had done is on disk, the rest isn't.
    Stopped(String),
}

impl FileOutcome {
    /// Whether it leaves everything as it is: a folder was where it was, and
    /// as it was.
    pub const fn changes_nothing(&self) -> bool {
        match self {
            Self::FoundGone(look) => look.found_nothing(),
            Self::Relisted { read, .. } => read.is_none(),
            Self::NotBegun => true,
            _ => false,
        }
    }

    /// With `picks`, what of them is still to do, if it is a copy or move that
    /// failed. Asks the disk which are left.
    fn of(self, picks: Option<WorkedOn>) -> Self {
        if let Self::Asks(mut asks) = self {
            asks.picks = picks;
            return Self::Asks(asks);
        }
        let (failed, arrived) = match &self {
            Self::Copied {
                result, arrived, ..
            }
            | Self::RenamedEach {
                result, arrived, ..
            } => (result.is_err(), &arrived[..]),
            Self::Moved { result, .. } => (result.is_err(), &[][..]),
            Self::Stopped(_) => (true, &[][..]),
            _ => (false, &[][..]),
        };
        match picks {
            Some(picks) if failed => Self::OfPicks {
                picks: picks.still_there().without(arrived),
                failed: Box::new(self),
            },
            _ => self,
        }
    }
}

/// What a file operation whose worker stopped lands as: a listing or folder
/// read as a failed read, so what waits for it ends, and anything else as
/// stopped.
fn stopped_outcome(op: &FileOp) -> impl FnOnce(String) -> FileOutcome + Send + 'static + use<> {
    enum Read {
        Listing(Side, u64),
        Folder(u64),
        Gone(Side, PathBuf),
        Again(Side, PathBuf),
    }
    let read = match op {
        FileOp::RefreshListing {
            side, generation, ..
        } => Some(Read::Listing(*side, *generation)),
        FileOp::OpenFolder(open) => Some(Read::Folder(open.number)),
        FileOp::FindGone { side, dir, .. } => Some(Read::Gone(*side, dir.clone())),
        FileOp::Relist { side, dir, .. } => Some(Read::Again(*side, dir.clone())),
        _ => None,
    };
    move |message| match read {
        Some(Read::Listing(side, generation)) => FileOutcome::ListingRefreshed {
            side,
            generation,
            result: Err(message),
        },
        Some(Read::Folder(number)) => FileOutcome::FolderOpened {
            number,
            read: Err(message),
        },
        Some(Read::Gone(side, dir)) => FileOutcome::FoundGone(Look {
            side,
            dir,
            gone: false,
            listing: None,
        }),
        Some(Read::Again(side, dir)) => FileOutcome::Relisted {
            side,
            dir,
            read: Some(Err(message)),
        },
        None => FileOutcome::Stopped(message),
    }
}

/// Read `dir`'s listing: the heavy 50k-entry walk + sort, off the input thread.
fn read_listing(dir: &Path) -> Result<Listing, String> {
    Listing::read(dir).map_err(|e| e.to_string())
}

/// Read a listing for a [`FileOp::RefreshListing`].
fn refreshed(side: Side, dir: &Path, generation: u64) -> FileOutcome {
    FileOutcome::ListingRefreshed {
        side,
        generation,
        result: read_listing(dir),
    }
}

/// Read a folder for a [`FileOp::OpenFolder`].
fn opened(open: FolderOpen) -> FileOutcome {
    FileOutcome::FolderOpened {
        number: open.number,
        read: open.read(),
    }
}

/// Look for a column's folder, for a [`FileOp::FindGone`].
fn find_gone(side: Side, dir: PathBuf, unread: bool) -> FileOutcome {
    let gone = !crate::fs::folder_is_there(&dir);
    let listing = (unread && !gone).then(|| read_listing(&dir).ok()).flatten();
    FileOutcome::FoundGone(Look {
        side,
        dir,
        gone,
        listing,
    })
}

/// Read a column's folder again for a [`FileOp::Relist`].
fn relist(side: Side, dir: PathBuf, unless: Option<SystemTime>) -> FileOutcome {
    let same = unless.is_some() && crate::fs::listing::time_to_go_by(&dir) == unless;
    let read = (!same).then(|| read_listing(&dir));
    FileOutcome::Relisted { side, dir, read }
}

pub fn run_file_op(op: FileOp) -> FileOutcome {
    match op {
        FileOp::Copy { .. }
        | FileOp::CopyOut(_)
        | FileOp::Move { .. }
        | FileOp::RenameEach { .. }
        | FileOp::Allowed(_) => asks::run(op, &Count::default()),
        FileOp::GitRestore {
            repo_root,
            rela_path,
        } => {
            let result = crate::git::restore::restore_to_worktree(&repo_root, &rela_path).map(drop);
            FileOutcome::Restored { rela_path, result }
        }
        FileOp::LongList { paths, title } => {
            let refs: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
            let lines = crate::fs::long_listing::format_long_listing(&refs);
            FileOutcome::LongListReady { title, lines }
        }
        FileOp::WhyGit(dump) => FileOutcome::WhyGitReady(dump.lines()),
        FileOp::FileType { paths } => {
            // Single path → a status flash; multiple → a pager table. Mirrors
            // the synchronous behaviour the pure `apply` arm used to produce.
            if let [only] = paths.as_slice() {
                let label = crate::fs::ops::file_type_label(only);
                FileOutcome::FileTypeReady {
                    flash: Some(format!("{}: {label}", file_name_of(only))),
                    pager_lines: Vec::new(),
                }
            } else {
                let pager_lines = paths
                    .iter()
                    .map(|p| {
                        format!(
                            "{}: {}",
                            file_name_of(p),
                            crate::fs::ops::file_type_label(p)
                        )
                    })
                    .collect();
                FileOutcome::FileTypeReady {
                    flash: None,
                    pager_lines,
                }
            }
        }
        FileOp::OpenSpecialFile {
            path,
            theme,
            open_as_rendered,
            wrap,
            dest,
        } => {
            // The blocking read lives here, off the input thread. Reuse the
            // exact pure builder the inline path uses, so a device's pager
            // (sample, hex-dump, line numbers) is byte-identical to a regular
            // file's. Scroll-position restore is the `&mut self` wrapper's job
            // and is skipped here — a device has no meaningful saved offset.
            let result = pager_handler::build_pager_view(&path, &theme, open_as_rendered, wrap)
                .map(Box::new);
            FileOutcome::SpecialFileOpened { result, dest }
        }
        FileOp::RefreshListing {
            side,
            dir,
            generation,
        } => refreshed(side, &dir, generation),
        FileOp::Relist { side, dir, unless } => relist(side, dir, unless),
        FileOp::OpenFolder(open) => opened(*open),
        FileOp::FindGone { side, dir, unread } => find_gone(side, dir, unread),
        FileOp::PipeContent {
            use_inventory,
            inventory_ids,
            paths,
        } => {
            let mut payload = String::new();
            let mut count = 0usize;
            let mut skipped = 0usize;

            if use_inventory {
                let inv = Inventory::load();
                for id in &inventory_ids {
                    if let Some(item) = inv.items().find(|i| &i.id == id) {
                        if let Some(bytes) = inv.read_content(id) {
                            if let Ok(text) = String::from_utf8(bytes) {
                                if !payload.is_empty() {
                                    payload.push('\n');
                                }
                                let _ = write!(
                                    payload,
                                    "[file: {}]\n{}",
                                    item.orig_path.display(),
                                    text
                                );
                                count += 1;
                            } else {
                                skipped += 1;
                            }
                        } else {
                            skipped += 1;
                        }
                    }
                }
            } else {
                for path in &paths {
                    let Ok(contents) = std::fs::read_to_string(path) else {
                        skipped += 1;
                        continue;
                    };
                    if !payload.is_empty() {
                        payload.push('\n');
                    }
                    let _ = write!(payload, "[file: {}]\n{}", path.display(), contents);
                    count += 1;
                }
            }

            let mut buf = Vec::new();
            if count > 0 {
                // Send as bracketed paste so it arrives as a single block.
                buf.reserve(payload.len() + 12);
                buf.extend_from_slice(b"\x1b[200~");
                buf.extend_from_slice(payload.as_bytes());
                buf.extend_from_slice(b"\x1b[201~");
            }
            FileOutcome::PipedContent {
                payload: buf,
                count,
                skipped,
            }
        }
    }
}

/// A path's basename for display, falling back to the full path string.
fn file_name_of(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

impl App {
    pub(crate) fn apply_file_outcomes(&mut self) -> (bool, Vec<Effect>) {
        let landed = self.runtime.file_results.drain();
        if landed.is_empty() {
            return (false, Vec::new());
        }
        let changed = !(landed.iter()).all(|(_, outcome)| outcome.changes_nothing());
        self.settle_copies_in();
        let mut effects = Vec::new();
        for (origin, outcome) in landed {
            let outcome = self.for_its_opening(outcome);
            if origin == self.state.active {
                self.apply_one_file_outcome(outcome, &mut effects);
            } else {
                self.apply_file_outcome_elsewhere(origin, outcome);
            }
        }
        (changed, effects)
    }

    fn show_file_types(&mut self, flash: Option<String>, pager_lines: Vec<String>) {
        if let Some(msg) = flash {
            self.state.flash_info(msg);
        } else {
            self.open_pager_request(PagerRequest {
                title: "file types".to_string(),
                lines: pager_lines,
                columns: 1,
                fit_to_content: false,
            });
        }
    }

    /// A result for a project the user isn't in. What it changes lands in
    /// that project ([`App::land_in`]); what would act on the view in front of
    /// the user is dropped and said so. A project that has closed gets nothing,
    /// but what failed there is said (#2680): the user left it believing the
    /// files were on their way.
    fn apply_file_outcome_elsewhere(&mut self, origin: ProjectId, outcome: FileOutcome) {
        match outcome {
            // One read is in flight for the whole process, so its bookkeeping
            // settles whichever project it was for. The listing is dropped:
            // activation re-lists the project's columns anyway.
            FileOutcome::ListingRefreshed { .. } => {
                self.runtime.listing_refresh.inflight = false;
                if std::mem::take(&mut self.runtime.listing_refresh.dirty) {
                    self.spawn_listing_refresh();
                }
            }
            // `PaneTarget::Active` names no tab: delivered now, it would type
            // into the agent the user is looking at.
            FileOutcome::PipedContent { .. } => self.drop_landing(origin, "pipe dropped"),
            other if !self.state.has_project(origin) => {
                if let Some(why) = self.named_failure(&other) {
                    let did = match &other {
                        FileOutcome::OfPicks { failed, .. } => &**failed,
                        other => other,
                    };
                    let skipped = did.skipped_in_full();
                    self.land_closed(origin, |app| {
                        for line in &skipped {
                            app.state.note_event(line);
                        }
                        app.state.flash_error(why);
                    });
                }
            }
            FileOutcome::Asks(asks) => {
                self.land_in(origin, |app| {
                    let goes_on = app.land_asks(*asks);
                    let goes_on = goes_on.and_then(|effect| app.screen_archive_effect(effect));
                    if let Some(Effect::FileOp(op)) = goes_on {
                        app.spawn_file_op(op);
                    }
                });
            }
            other => {
                self.land_in(origin, |app| {
                    let mut effects = Vec::new();
                    app.apply_one_file_outcome(other, &mut effects);
                    // A folder's next steps are the user's, in the project in view.
                    debug_assert!(effects.is_empty(), "an outcome's effects out of view");
                });
            }
        }
    }

    fn apply_one_file_outcome(&mut self, outcome: FileOutcome, effects: &mut Vec<Effect>) {
        for line in outcome.skipped_in_full() {
            self.state.note_event(&line);
        }
        match outcome {
            FileOutcome::Copied {
                count,
                dest,
                result,
                ..
            } => {
                match result {
                    Ok(()) => {
                        let dest = self.shown_dest(&dest);
                        self.state
                            .flash_info(format!("copied {count} item(s) to {}", dest.display()));
                    }
                    Err(e) => self.state.flash_error(format!("error: {e:#}")),
                }
                // A copy-in lands in staging, which is where an addition's row
                // gets its size — before the listing is rebuilt, not after.
                self.record_staged_additions();
                self.state.refresh_listing();
                self.state.show_mounts();
            }
            FileOutcome::Moved {
                count,
                dest,
                result,
                ..
            } => {
                match result {
                    Ok(()) => self
                        .state
                        .flash_info(format!("moved {count} item(s) to {}", dest.display())),
                    Err(e) => self.state.flash_error(format!("error: {e:#}")),
                }
                self.state.refresh_listing();
            }
            FileOutcome::RenamedEach {
                count,
                is_move,
                result,
                ..
            } => {
                let verb = if is_move { "renamed" } else { "copied" };
                match result {
                    Ok(()) => self.state.flash_info(format!("{verb} {count} item(s)")),
                    Err(e) => self.state.flash_error(format!("error: {e:#}")),
                }
                // Files copied into an archive come this way too, when one goes
                // over a member whose copy isn't at its name.
                self.record_staged_additions();
                self.state.refresh_listing();
                self.state.show_mounts();
            }
            FileOutcome::Restored { rela_path, result } => {
                match result {
                    Ok(()) => self.state.flash_info(format!("restored {rela_path}")),
                    Err(e) => self.state.flash_error(format!("restore failed: {e:#}")),
                }
                // The file is back on disk (so its ghost row clears) and the
                // git status changes — refresh both.
                self.state.refresh_listing();
            }
            FileOutcome::PipedContent {
                payload,
                count,
                skipped,
            } => self.apply_piped_content(payload, count, skipped, effects),
            FileOutcome::LongListReady { title, lines } => {
                self.open_pager_request(PagerRequest {
                    title,
                    lines,
                    columns: 1,
                    fit_to_content: true,
                });
            }
            FileOutcome::WhyGitReady(lines) => self.show_why_git(lines),
            FileOutcome::FileTypeReady { flash, pager_lines } => {
                self.show_file_types(flash, pager_lines);
            }
            FileOutcome::SpecialFileOpened { result, dest } => match result {
                Ok(view) => self.install_pager_at_dest(*view, dest),
                Err(e) => self.state.flash_error(e),
            },
            FileOutcome::ListingRefreshed {
                side,
                generation,
                result,
            } => self.apply_listing_refreshed(side, generation, result),
            FileOutcome::FolderOpened { number, read } => {
                effects.extend(self.land_folder(number, read));
            }
            FileOutcome::Relisted { side, dir, read } => self.land_relist(side, &dir, read),
            FileOutcome::FoundGone(look) => self.land_look(look),
            FileOutcome::OfPicks { failed, picks } => {
                self.apply_one_file_outcome(*failed, effects);
                self.pick_again(&picks);
            }
            FileOutcome::Asks(asks) => effects.extend(self.land_asks(*asks)),
            FileOutcome::NotBegun => {}
            FileOutcome::Stopped(message) => self
                .state
                .flash_error(format!("a file operation stopped unexpectedly: {message}")),
        }
    }

    /// [`super::state::AppState::pick_again`]. A chord half typed ends, as by an
    /// agent's picks.
    pub(super) fn pick_again(&mut self, picks: &WorkedOn) {
        if self.state.pick_again(picks) {
            self.end_chord_of(picks.side());
        }
    }

    /// Deliver piped file content to the pane in view: sent now, or, when it's
    /// over the input cap, held behind a `[y/N]`.
    fn apply_piped_content(
        &mut self,
        payload: Vec<u8>,
        count: usize,
        skipped: usize,
        effects: &mut Vec<Effect>,
    ) {
        if count == 0 {
            self.state
                .flash_error("no readable text files in selection");
            return;
        }
        let msg = if skipped > 0 {
            format!("piped {count} file(s), skipped {skipped} binary/unreadable")
        } else {
            format!("piped {count} file(s) to pane")
        };
        if payload.len() > crate::pane::pty_host::MAX_INPUT_BYTES {
            let Some(info) = self.active_tab_info() else {
                self.state.flash_error("pipe failed: no pane open");
                return;
            };
            if !matches!(self.state.mode, super::Mode::Normal) {
                self.state
                    .flash_error("pipe failed: finish the current prompt, then retry");
                return;
            }
            let prefix = format!(
                "Pipe {:.1} MiB from {count} file(s) to pane? [y/N] ",
                payload.len() as f64 / 1_048_576.0
            );
            self.state.mode = super::Mode::Prompting(super::Prompt::simple(
                super::PromptKind::PipeConfirm {
                    payload,
                    tab_id: info.id.clone(),
                    on_ok: msg.into(),
                },
                prefix,
            ));
            return;
        }
        effects.push(Effect::SendToPane {
            target: PaneTarget::Active,
            input: PaneInput::Bytes(payload),
            on_ok: Some(msg),
            err_prefix: Some("pipe failed"),
        });
    }

    /// Land a watcher-driven listing read ([`FileOp::RefreshListing`]).
    fn apply_listing_refreshed(
        &mut self,
        side: Side,
        generation: u64,
        result: Result<Listing, String>,
    ) {
        self.runtime.listing_refresh.inflight = false;
        if let Ok(listing) = result {
            // Apply only if nothing changed this column's view since the
            // read was spawned — a chdir / sync `refresh_listing` / focus
            // switch all bump `list_generation` (or move focus), and the
            // fresh read would otherwise clobber that newer state.
            if self.state.focused_side() == side
                && self.state.col(side).list_generation == generation
            {
                self.state.apply_refreshed_listing(listing);
                // The fs-driven refresh may have shifted cursor_file /
                // git_branch — mirror the old inline `context_dirty`.
                self.view.project_mut().context_dirty = true;
            } else if (self.state.get_col(side)).is_some_and(|col| col.listing.dir == listing.dir) {
                // Its rows were rebuilt meanwhile, by a git result or by a
                // newer read, and nothing tells which, or the user has gone to
                // the other column. The change this read was for must be shown,
                // so read the directory again.
                if self.state.focused_side() == side {
                    self.runtime.listing_refresh.dirty = true;
                } else {
                    self.reread(side, Reread::Always);
                }
            }
        }
        // A refresh requested while this read was in flight → re-spawn
        // so the latest on-disk state is eventually shown.
        if std::mem::take(&mut self.runtime.listing_refresh.dirty) {
            self.spawn_listing_refresh();
        }
    }

    /// Kick the watcher-driven listing refresh off the input thread: ask
    /// whether a column's folder has gone, then spawn a worker for the heavy
    /// `Listing::read`. Single-in-flight: a request arriving while a read
    /// is running just marks `dirty`, and the result handler re-spawns — so a
    /// burst of fs events can't pile up overlapping reads. The result is
    /// staleness-tagged with the focused column's `list_generation`.
    ///
    /// Behind a read of another folder than the focused column's, which may
    /// never end, that column is read by itself ([`Self::reread`]).
    pub(crate) fn spawn_listing_refresh(&mut self) {
        self.state.check_columns();
        let side = self.state.focused_side();
        let dir = self.state.col(side).listing.dir.clone();
        let generation = self.state.col(side).list_generation;
        let unread = self.state.col(side).unread;
        let of = Some((self.state.active, side, dir.clone()));
        let refresh = &mut self.runtime.listing_refresh;
        if refresh.inflight {
            if refresh.of.is_none() || refresh.of == of {
                refresh.dirty = true;
            } else if !unread && self.state.dir_on_disk(side).is_some() {
                self.reread(side, Reread::Always);
            }
            return;
        }
        // One never read is read by its opening, or by the look flagged above.
        if unread {
            return;
        }
        refresh.inflight = true;
        refresh.of = of;
        self.spawn_file_op(FileOp::RefreshListing {
            side,
            dir,
            generation,
        });
    }

    /// What `op` does to the user's files, in words; `None` when it only reads.
    fn named_file_op(&self, op: &FileOp) -> Option<String> {
        let work = |is_move: bool| if is_move { "move" } else { "copy" };
        match op {
            FileOp::Copy { dest, .. } => Some(format!("the copy to {}", self.named_dest(dest))),
            FileOp::Move { dest, .. } => Some(format!("the move to {}", self.named_dest(dest))),
            FileOp::RenameEach { pairs, is_move } => {
                Some(format!("the {} of {} files", work(*is_move), pairs.len()))
            }
            FileOp::CopyOut(copy) => self.named_file_op(copy.op()),
            FileOp::Allowed(yes) => self.named_file_op(&yes.op),
            FileOp::GitRestore { rela_path, .. } => {
                let name = spyc_jar::clean::shown_path(rela_path, 40);
                Some(format!("the restore of {name}"))
            }
            FileOp::PipeContent { .. }
            | FileOp::LongList { .. }
            | FileOp::FileType { .. }
            | FileOp::OpenSpecialFile { .. }
            | FileOp::RefreshListing { .. }
            | FileOp::Relist { .. }
            | FileOp::OpenFolder(_)
            | FileOp::FindGone { .. }
            | FileOp::WhyGit(_) => None,
        }
    }

    /// What went wrong with the user's files, in words; `None` for what went
    /// well and for a read.
    fn named_failure(&self, outcome: &FileOutcome) -> Option<String> {
        let failed = |what: String, result: &Result<(), String>| {
            (result.as_ref().err()).map(|e| format!("{what} failed: {e}"))
        };
        match outcome {
            FileOutcome::Copied { dest, result, .. } => {
                failed(format!("the copy to {}", self.named_dest(dest)), result)
            }
            FileOutcome::Moved { dest, result, .. } => {
                failed(format!("the move to {}", self.named_dest(dest)), result)
            }
            FileOutcome::RenamedEach {
                count,
                is_move,
                result,
                ..
            } => {
                let work = if *is_move { "move" } else { "copy" };
                failed(format!("the {work} of {count} file(s)"), result)
            }
            FileOutcome::Restored { rela_path, result } => {
                let name = spyc_jar::clean::shown_path(rela_path, 40);
                failed(format!("the restore of {name}"), result)
            }
            FileOutcome::OfPicks { failed, .. } => self.named_failure(failed),
            FileOutcome::Asks(asks) => Some(self.why_not_begun(asks)),
            FileOutcome::Stopped(message) => {
                Some(format!("a file operation stopped unexpectedly: {message}"))
            }
            _ => None,
        }
    }

    /// Spawn the detached file-op worker: run `op`, land its outcome on
    /// `runtime.file_results`, and wake the loop. The single spawn site shared
    /// by the [`Effect::FileOp`] executor arm and the executor-layer `gF` open
    /// (`goto_file_navigate`), so the landing/wake wiring can't drift.
    ///
    /// The outcome is tagged with the active project, which is the one whose
    /// handler asked: `run_effects` runs in the user's project, and an MCP call
    /// in its caller's (`App::in_project`).
    ///
    /// A folder's read may be another's to make, or not be made
    /// ([`Self::let_out`]).
    pub(crate) fn spawn_file_op(&mut self, op: FileOp) {
        let op = match op {
            FileOp::OpenFolder(open) => match self.let_out(open) {
                Some(op) => op,
                None => return,
            },
            op => op,
        };
        let results = self
            .runtime
            .file_results
            .sender(self.runtime.pane_wake_tx.clone(), Wake::FileOp);
        let (work, stopped) = self.file_work(op);
        super::landing::spawn_worker(results, work, stopped);
    }

    /// What the worker does for `op`, and what lands when it panics. A copy into an
    /// archive runs from now on.
    pub(in crate::app) fn file_work(
        &mut self,
        op: FileOp,
    ) -> (
        impl FnOnce() -> Landed + Send + use<>,
        impl FnOnce(String) -> Landed + Send + use<>,
    ) {
        let work = op
            .reads()
            .and_then(|reads| self.state.folders.work.take(&reads));
        let picks = work.and_then(|on| self.state.unpick_worked_on(on));
        let at_a_stop = picks.clone();
        let origin = self.state.active;
        let stopped = stopped_outcome(&op);
        // The user waits on none of these, and one of a dead disk may never end.
        let cooks = !matches!(
            op,
            FileOp::OpenFolder(_) | FileOp::FindGone { .. } | FileOp::Relist { .. }
        );
        let cooking = match self.named_file_op(&op) {
            Some(what) => Some(self.start_file_work(what)),
            None => cooks.then(|| self.start_cooking()),
        };
        let places = || copied(&op).into_iter().map(|(_, at)| at).collect();
        let copy_in = copies_to(&op).and_then(|dest| self.copy_in(dest, places));
        let comes_back = self.look_comes_back(&op);
        let count = Count::new(cooking, comes_back);
        if copy_in.is_none() {
            self.follow_look(&op, &count, picks.as_ref());
        }
        let held = count.held();
        let work = move || {
            let outcome = match copy_in {
                Some(copy_in) => run_copy_in(&op, &copy_in),
                None if op.reads().is_some() => asks::run(op, &held.0),
                None => run_file_op(op),
            };
            (origin, outcome.of(picks))
        };
        let stopped = move |message| (origin, stopped(message).of(at_a_stop));
        (work, stopped)
    }
}

/// What came of an op, and the project it was asked in.
type Landed = (super::state::ProjectId, FileOutcome);

#[cfg(test)]
mod own_source_tests;

#[cfg(test)]
mod tests {
    use super::super::state::Side;
    use super::{App, Effect, FileOp, FileOutcome, PagerDest, asks, run_file_op};
    use crate::ui::pager::PagerView;
    use crate::ui::theme::Theme;
    use std::path::PathBuf;
    use tempfile::tempdir;

    fn write_file(dir: &std::path::Path, name: &str, content: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, content).unwrap();
        p
    }

    #[test]
    fn copy_op_copies_files_into_dest_dir() {
        let work = tempdir().unwrap();
        let a = write_file(work.path(), "a.txt", "alpha");
        let dest = work.path().join("dest");
        std::fs::create_dir(&dest).unwrap();
        let out = run_file_op(FileOp::Copy {
            paths: vec![a.clone()],
            dest: dest.clone(),
        });
        let FileOutcome::Copied { count, result, .. } = out else {
            panic!("expected Copied");
        };
        assert_eq!(count, 1);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            std::fs::read_to_string(dest.join("a.txt")).unwrap(),
            "alpha"
        );
        assert!(a.exists(), "copy leaves the source in place");
    }

    /// A folder with a socket in it isn't whole there, and stays picked. What is picked
    /// after it is copied.
    #[test]
    fn a_copy_goes_past_what_it_leaves_out_and_says_so() {
        let work = tempdir().unwrap();
        let [folder, dest] = ["d", "dest"].map(|name| work.path().join(name));
        for at in [&folder, &dest] {
            std::fs::create_dir(at).unwrap();
        }
        let _socket = std::os::unix::net::UnixListener::bind(folder.join("s")).unwrap();
        let after = write_file(work.path(), "z.txt", "zeta");
        let pairs = [&folder, &after].map(|at| (at.clone(), dest.clone()));
        let ops = [
            FileOp::Copy {
                paths: vec![folder, after.clone()],
                dest: dest.clone(),
            },
            FileOp::RenameEach {
                pairs: pairs.to_vec(),
                is_move: false,
            },
        ];
        for op in ops {
            let (FileOutcome::Copied {
                arrived, result, ..
            }
            | FileOutcome::RenamedEach {
                arrived, result, ..
            }) = run_file_op(op)
            else {
                panic!("expected a copy");
            };
            let why = result.unwrap_err();
            assert!(why.contains("d/s") && why.contains("a socket"), "{why}");
            assert_eq!(arrived, std::slice::from_ref(&after));
            assert_eq!(std::fs::read(dest.join("z.txt")).unwrap(), b"zeta");
            std::fs::remove_file(dest.join("z.txt")).unwrap();
        }
    }

    #[test]
    fn move_op_relocates_files() {
        let work = tempdir().unwrap();
        let a = write_file(work.path(), "a.txt", "alpha");
        let dest = work.path().join("dest");
        std::fs::create_dir(&dest).unwrap();
        let out = run_file_op(FileOp::Move {
            paths: vec![a.clone()],
            dest: dest.clone(),
        });
        let FileOutcome::Moved { count, result, .. } = out else {
            panic!("expected Moved");
        };
        assert_eq!(count, 1);
        assert!(result.is_ok(), "{result:?}");
        assert!(dest.join("a.txt").exists());
        assert!(!a.exists(), "move removes the source");
    }

    /// Two files of one name have one place there: the second stays where it is, and what
    /// is after it goes.
    #[test]
    fn a_move_goes_past_a_name_that_is_taken_and_removes_nothing_it_skipped() {
        for each in [false, true] {
            let work = tempdir().unwrap();
            let [one, two, dest] = ["one", "two", "dest"].map(|name| work.path().join(name));
            for at in [&one, &two, &dest] {
                std::fs::create_dir(at).unwrap();
            }
            let paths = vec![
                write_file(&one, "a.txt", "one"),
                write_file(&two, "a.txt", "two"),
                write_file(&two, "z.txt", "zeta"),
            ];
            let pairs = paths.iter().map(|path| (path.clone(), dest.clone()));
            let op = if each {
                FileOp::RenameEach {
                    pairs: pairs.collect(),
                    is_move: true,
                }
            } else {
                FileOp::Move {
                    paths: paths.clone(),
                    dest: dest.clone(),
                }
            };
            let mut app = App::test_app(work.path().to_path_buf());
            let origin = app.state.active;
            app.runtime.file_results.land((origin, run_file_op(op)));
            app.apply_file_outcomes();
            let said = app.flash_text().unwrap_or_default();
            assert!(said.contains("1 not moved: "), "{said}");
            assert!(said.contains("two/a.txt"), "{said}");
            let there: Vec<_> = paths.iter().map(|path| path.exists()).collect();
            assert_eq!(there, [false, true, false], "each {each}: {said}");
            assert_eq!(std::fs::read(dest.join("a.txt")).unwrap(), b"one");
            assert_eq!(std::fs::read(dest.join("z.txt")).unwrap(), b"zeta");
        }
    }

    /// `Notes` and `notes`, one name on this disk: the one skipped is skipped again when
    /// the same `M` or `c` is made of it alone, to a folder and to a name for each.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_same_move_again_never_puts_one_file_over_the_other() {
        for (is_move, each) in [(true, false), (false, false), (true, true), (false, true)] {
            let how = format!("move {is_move}, each {each}");
            let work = tempdir().unwrap();
            let [one, two, dest] = ["one", "two", "dest"].map(|name| work.path().join(name));
            for folder in [&one, &two, &dest] {
                std::fs::create_dir(folder).unwrap();
            }
            let first = write_file(&one, "Notes", "upper");
            let second = write_file(&two, "notes", "lower");
            for picked in [vec![&first, &second], vec![&second], vec![&second]] {
                let paths: Vec<PathBuf> = picked.into_iter().cloned().collect();
                let to = |at: &PathBuf| dest.join(at.file_name().unwrap());
                let pairs = paths.iter().map(|at| (at.clone(), to(at))).collect();
                let to = dest.clone();
                let out = run_file_op(match (each, is_move) {
                    (true, _) => FileOp::RenameEach { pairs, is_move },
                    (false, true) => FileOp::Move { paths, dest: to },
                    (false, false) => FileOp::Copy { paths, dest: to },
                });
                let (FileOutcome::Copied { result, .. }
                | FileOutcome::Moved { result, .. }
                | FileOutcome::RenamedEach { result, .. }) = out
                else {
                    panic!("{how}: another outcome");
                };
                let said = result.expect_err(&how);
                assert!(said.starts_with("1 not "), "{how}: {said}");
                assert!(said.contains("(Notes is in its place)"), "{how}: {said}");
                let there = std::fs::read(dest.join("Notes")).unwrap();
                assert_eq!(there, b"upper", "{how}");
                assert_eq!(std::fs::read(&second).unwrap(), b"lower", "{how}");
            }
        }
    }

    /// As `c %.bak` of `A`, `a` and `z`, where `a.bak` is `A.bak`: a link stands for that.
    /// A second folder isn't put in the first either.
    #[test]
    fn each_to_a_name_goes_past_one_that_is_taken() {
        for (is_move, folders) in [(false, false), (true, false), (false, true), (true, true)] {
            let how = format!("move {is_move}, folders {folders}");
            let work = tempdir().unwrap();
            let dest = work.path().join("dest");
            std::fs::create_dir(&dest).unwrap();
            let names = ["one", "two", "z"];
            let from = names.map(|name| work.path().join(name));
            for (at, name) in from.iter().zip(names) {
                if folders {
                    std::fs::create_dir(at).unwrap();
                    write_file(at, "in", name);
                } else {
                    std::fs::write(at, name).unwrap();
                }
            }
            std::os::unix::fs::symlink("one.bak", dest.join("two.bak")).unwrap();
            let to = names.map(|name| dest.join(format!("{name}.bak")));
            // A move takes the place of a link itself, which it asks about.
            let out = asks::run_agreed(FileOp::RenameEach {
                pairs: from.iter().cloned().zip(to.iter().cloned()).collect(),
                is_move,
            });
            let FileOutcome::RenamedEach {
                arrived, result, ..
            } = out
            else {
                panic!("expected RenamedEach");
            };
            let said = result.expect_err(&how);
            assert!(said.starts_with("1 not ") && said.contains("two"), "{said}");
            assert_eq!(arrived, [from[0].clone(), from[2].clone()], "{how}");
            assert!(from[1].exists(), "{how}");
            for (at, name) in [(&to[0], "one"), (&to[2], "z")] {
                let held = if folders { at.join("in") } else { at.clone() };
                assert_eq!(std::fs::read_to_string(held).unwrap(), name, "{how}");
            }
            assert!(!to[0].join("two").exists(), "{how}");
        }
    }

    #[test]
    fn rename_each_renames_every_pair_to_its_own_dest() {
        let work = tempdir().unwrap();
        let a = write_file(work.path(), "a.txt", "alpha");
        let b = write_file(work.path(), "b.txt", "beta");
        let out = run_file_op(FileOp::RenameEach {
            pairs: vec![
                (a.clone(), work.path().join("a.txt.bak")),
                (b.clone(), work.path().join("b.txt.bak")),
            ],
            is_move: true,
        });
        let FileOutcome::RenamedEach {
            count,
            is_move,
            result,
            ..
        } = out
        else {
            panic!("expected RenamedEach");
        };
        assert_eq!(count, 2);
        assert!(is_move);
        assert!(result.is_ok(), "{result:?}");
        assert!(work.path().join("a.txt.bak").exists());
        assert!(work.path().join("b.txt.bak").exists());
        assert!(!a.exists() && !b.exists(), "move removes the sources");
    }

    #[test]
    fn pipe_content_from_selection_wraps_bracketed_paste() {
        let work = tempdir().unwrap();
        let a = write_file(work.path(), "a.txt", "hello");
        let missing = work.path().join("nope.txt");
        let out = run_file_op(FileOp::PipeContent {
            use_inventory: false,
            inventory_ids: Vec::new(),
            paths: vec![a, missing],
        });
        let FileOutcome::PipedContent {
            payload,
            count,
            skipped,
        } = out
        else {
            panic!("expected PipedContent");
        };
        assert_eq!(count, 1);
        assert_eq!(skipped, 1, "the missing file is skipped");
        assert!(payload.starts_with(b"\x1b[200~"));
        assert!(payload.ends_with(b"\x1b[201~"));
        assert!(String::from_utf8_lossy(&payload).contains("[file: "));
    }

    #[test]
    fn pipe_content_with_nothing_readable_yields_empty_payload() {
        let work = tempdir().unwrap();
        let missing = work.path().join("nope.txt");
        let out = run_file_op(FileOp::PipeContent {
            use_inventory: false,
            inventory_ids: Vec::new(),
            paths: vec![missing],
        });
        let FileOutcome::PipedContent {
            payload,
            count,
            skipped,
        } = out
        else {
            panic!("expected PipedContent");
        };
        assert_eq!(count, 0);
        assert_eq!(skipped, 1);
        assert!(
            payload.is_empty(),
            "no bracketed-paste wrapper when nothing is readable"
        );
    }

    #[test]
    fn apply_piped_content_drains_slot_and_returns_send_effect() {
        let work = tempdir().unwrap();
        let mut app = App::test_app(work.path().to_path_buf());
        // Empty slot → nothing applied, no effects.
        let (drew, fx) = app.apply_file_outcomes();
        assert!(!drew);
        assert!(fx.is_empty());
        // A landed PipedContent outcome is drained and surfaced as a SendToPane
        // effect for the run loop to execute (no executor bypass).
        app.runtime.file_results.land((
            app.state.active,
            FileOutcome::PipedContent {
                payload: b"\x1b[200~hi\x1b[201~".to_vec(),
                count: 1,
                skipped: 0,
            },
        ));
        let (drew, fx) = app.apply_file_outcomes();
        assert!(drew);
        assert_eq!(fx.len(), 1);
        assert!(matches!(fx[0], Effect::SendToPane { .. }));
    }

    #[test]
    fn long_list_op_builds_table_off_thread() {
        let work = tempdir().unwrap();
        let a = write_file(work.path(), "hello.txt", "hi");
        let out = run_file_op(FileOp::LongList {
            paths: vec![a],
            title: "long listing — x".to_string(),
        });
        let FileOutcome::LongListReady { title, lines } = out else {
            panic!("expected LongListReady");
        };
        assert_eq!(title, "long listing — x");
        assert!(lines[0].contains("MODE"), "header row: {lines:?}");
        assert!(
            lines.iter().any(|l| l.contains("hello.txt")),
            "filename row: {lines:?}"
        );
    }

    #[test]
    fn refresh_listing_op_reads_dir_off_thread() {
        let work = tempdir().unwrap();
        write_file(work.path(), "alpha.txt", "a");
        write_file(work.path(), "beta.txt", "b");
        let out = run_file_op(FileOp::RefreshListing {
            side: Side::Left,
            dir: work.path().to_path_buf(),
            generation: 7,
        });
        let FileOutcome::ListingRefreshed {
            side,
            generation,
            result,
        } = out
        else {
            panic!("expected ListingRefreshed");
        };
        assert_eq!(side, Side::Left);
        assert_eq!(generation, 7, "staleness tag rides through the worker");
        let listing = result.expect("read ok");
        assert!(listing.entries.iter().any(|e| e.name == "alpha.txt"));
        assert!(listing.entries.iter().any(|e| e.name == "beta.txt"));
    }

    /// A file operation whose worker stopped says so: a copy that panicked
    /// partway isn't left looking as if it never ran, or ran in full.
    #[test]
    fn a_file_op_whose_worker_stopped_says_so() {
        let work = tempdir().unwrap();
        let mut app = App::test_app(work.path().to_path_buf());
        app.runtime.file_results.land((
            app.state.active,
            FileOutcome::Stopped("the copy went wrong".to_string()),
        ));
        let (drew, _fx) = app.apply_file_outcomes();
        assert!(drew);
        let flash = app.flash_text().unwrap_or_default().to_owned();
        assert!(
            flash.contains("stopped unexpectedly: the copy went wrong"),
            "{flash}"
        );
    }

    /// A listing read whose worker stopped carries its staleness tag into the
    /// failed read it lands as; any other operation lands as stopped.
    #[test]
    fn a_stopped_listing_read_lands_as_a_failed_read_and_any_other_op_as_stopped() {
        let read = FileOp::RefreshListing {
            side: Side::Left,
            dir: PathBuf::from("/nowhere"),
            generation: 7,
        };
        assert!(matches!(
            super::stopped_outcome(&read)("boom".to_string()),
            FileOutcome::ListingRefreshed { side: Side::Left, generation: 7, result: Err(m) } if m == "boom"
        ));
        let copy = FileOp::Copy {
            paths: Vec::new(),
            dest: PathBuf::from("/nowhere"),
        };
        assert!(matches!(
            super::stopped_outcome(&copy)("boom".to_string()),
            FileOutcome::Stopped(m) if m == "boom"
        ));
    }

    /// A listing read whose worker stopped lands as a failed read, which ends
    /// the refresh in flight, so the column follows the disk again.
    #[test]
    fn a_listing_read_that_stopped_ends_its_flight() {
        let work = tempdir().unwrap();
        let mut app = App::test_app(work.path().to_path_buf());
        let side = app.state.focused_side();
        let generation = app.state.col(side).list_generation;
        app.runtime.listing_refresh.inflight = true;
        app.runtime.file_results.land((
            app.state.active,
            FileOutcome::ListingRefreshed {
                side,
                generation,
                result: Err("the read went wrong".to_string()),
            },
        ));
        app.apply_file_outcomes();
        assert!(!app.runtime.listing_refresh.inflight, "in-flight cleared");
    }

    #[test]
    fn fresh_listing_refresh_applies_to_focused_column() {
        let work = tempdir().unwrap();
        let mut app = App::test_app(work.path().to_path_buf());
        let side = app.state.focused_side();
        let generation = app.state.col(side).list_generation;
        let listing = crate::fs::listing::Listing::read(work.path()).unwrap();
        app.runtime.listing_refresh.inflight = true;
        app.runtime.file_results.land((
            app.state.active,
            FileOutcome::ListingRefreshed {
                side,
                generation,
                result: Ok(listing),
            },
        ));
        let (drew, _fx) = app.apply_file_outcomes();
        assert!(drew, "applying a refreshed listing redraws");
        assert!(!app.runtime.listing_refresh.inflight, "in-flight cleared");
        // apply ran → rebuild_rows bumped the generation.
        assert_ne!(app.state.col(side).list_generation, generation);
    }

    #[test]
    fn stale_listing_refresh_is_discarded() {
        let work = tempdir().unwrap();
        let mut app = App::test_app(work.path().to_path_buf());
        let side = app.state.focused_side();
        let generation = app.state.col(side).list_generation;
        let listing = crate::fs::listing::Listing::read(work.path()).unwrap();
        app.runtime.listing_refresh.inflight = true;
        // Tag with a generation that no longer matches (a chdir / sync refresh
        // happened since the read was spawned) → the read must be dropped.
        app.runtime.file_results.land((
            app.state.active,
            FileOutcome::ListingRefreshed {
                side,
                generation: generation.wrapping_sub(1),
                result: Ok(listing),
            },
        ));
        app.apply_file_outcomes();
        // Discarded → apply_refreshed_listing never ran, so no generation bump;
        // and the directory, still shown, is read again.
        assert_eq!(app.state.col(side).list_generation, generation);
        assert!(app.runtime.listing_refresh.inflight, "read again");
    }

    #[test]
    fn file_type_op_single_yields_flash_not_pager() {
        let work = tempdir().unwrap();
        let a = write_file(work.path(), "a.txt", "plain text");
        let out = run_file_op(FileOp::FileType { paths: vec![a] });
        let FileOutcome::FileTypeReady { flash, pager_lines } = out else {
            panic!("expected FileTypeReady");
        };
        let flash = flash.expect("single path flashes");
        assert!(flash.starts_with("a.txt: "), "got {flash}");
        assert!(pager_lines.is_empty(), "single path has no pager lines");
    }

    #[test]
    fn file_type_op_multi_yields_pager_lines() {
        let work = tempdir().unwrap();
        let a = write_file(work.path(), "a.txt", "x");
        let b = write_file(work.path(), "b.txt", "y");
        let out = run_file_op(FileOp::FileType { paths: vec![a, b] });
        let FileOutcome::FileTypeReady { flash, pager_lines } = out else {
            panic!("expected FileTypeReady");
        };
        assert!(flash.is_none(), "multi path opens a pager, no flash");
        assert_eq!(pager_lines.len(), 2);
        assert!(pager_lines[0].starts_with("a.txt: "));
        assert!(pager_lines[1].starts_with("b.txt: "));
    }

    #[test]
    fn long_list_outcome_drains_into_a_pager() {
        let work = tempdir().unwrap();
        let mut app = App::test_app(work.path().to_path_buf());
        app.runtime.file_results.land((
            app.state.active,
            FileOutcome::LongListReady {
                title: "long listing — x".to_string(),
                lines: vec!["INODE  MODE".to_string(), "1  -rw-".to_string()],
            },
        ));
        let (drew, fx) = app.apply_file_outcomes();
        assert!(drew);
        assert!(fx.is_empty(), "opening a pager emits no follow-on effect");
        let pager = app
            .view
            .project()
            .pager
            .as_ref()
            .expect("pager opened from outcome");
        assert_eq!(pager.title, "long listing — x");
        assert!(pager.fit_to_content, "L pager is fit-to-content");
    }

    #[test]
    fn open_special_file_op_builds_a_view_off_thread() {
        // The worker reuses the regular open path's builder, so a *readable*
        // special file (here a plain file standing in for `/dev/zero`) yields a
        // pager view titled by the file name — the sample the user wants.
        let work = tempdir().unwrap();
        let a = write_file(work.path(), "sample.bin", "zeros\n");
        let out = run_file_op(FileOp::OpenSpecialFile {
            path: a,
            theme: Theme::default(),
            open_as_rendered: false,
            wrap: None,
            dest: PagerDest::Overlay { scroll: Some(0) },
        });
        let FileOutcome::SpecialFileOpened { result, dest } = out else {
            panic!("expected SpecialFileOpened");
        };
        assert!(matches!(dest, PagerDest::Overlay { scroll: Some(0) }));
        let view = result.expect("a readable file builds a view");
        assert_eq!(view.title, "sample.bin");
    }

    /// The worker carries the build *failure* back as `Err` (instead of
    /// blocking or panicking): a socket is refused by `build_pager_view`'s
    /// special-file guard. A unix socket is a portable non-regular stand-in.
    #[cfg(unix)]
    #[test]
    fn open_special_file_op_refuses_a_socket() {
        let work = tempdir().unwrap();
        let sock = work.path().join("s.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let out = run_file_op(FileOp::OpenSpecialFile {
            path: sock,
            theme: Theme::default(),
            open_as_rendered: false,
            wrap: None,
            dest: PagerDest::Overlay { scroll: None },
        });
        let FileOutcome::SpecialFileOpened { result, .. } = out else {
            panic!("expected SpecialFileOpened");
        };
        let err = result.err().expect("a socket is refused, not paged");
        assert!(err.contains("not a readable file"), "got {err}");
    }

    #[test]
    fn special_file_outcome_installs_overlay_pager_at_scroll() {
        let work = tempdir().unwrap();
        let mut app = App::test_app(work.path().to_path_buf());
        let view = PagerView::new_plain(
            "dev".to_string(),
            vec!["a".to_string(), "b".to_string(), "c".to_string()],
        );
        app.runtime.file_results.land((
            app.state.active,
            FileOutcome::SpecialFileOpened {
                result: Ok(Box::new(view)),
                dest: PagerDest::Overlay { scroll: Some(2) },
            },
        ));
        let (drew, fx) = app.apply_file_outcomes();
        assert!(drew);
        assert!(
            fx.is_empty(),
            "installing a pager emits no follow-on effect"
        );
        let pager = app
            .view
            .project()
            .pager
            .as_ref()
            .expect("overlay pager installed");
        assert_eq!(
            pager.scroll, 2,
            "the dest's scroll override (gF line) applied"
        );
    }

    #[test]
    fn special_file_outcome_installs_top_pane_pager() {
        let work = tempdir().unwrap();
        let mut app = App::test_app(work.path().to_path_buf());
        let view = PagerView::new_plain("dev".to_string(), vec!["x".to_string()]);
        app.runtime.file_results.land((
            app.state.active,
            FileOutcome::SpecialFileOpened {
                result: Ok(Box::new(view)),
                dest: PagerDest::TopPane,
            },
        ));
        let (drew, _) = app.apply_file_outcomes();
        assert!(drew);
        let pager = app
            .view
            .project()
            .pager
            .as_ref()
            .expect("top-pane pager installed");
        assert!(matches!(pager.mount, crate::ui::pager::Mount::TopPane));
        assert!(pager.no_history, "D opens are not pushed to buffer history");
    }

    #[test]
    fn special_file_outcome_flashes_on_build_error() {
        let work = tempdir().unwrap();
        let mut app = App::test_app(work.path().to_path_buf());
        app.runtime.file_results.land((
            app.state.active,
            FileOutcome::SpecialFileOpened {
                result: Err("s.sock: not a readable file".to_string()),
                dest: PagerDest::Overlay { scroll: None },
            },
        ));
        let (drew, fx) = app.apply_file_outcomes();
        assert!(drew);
        assert!(fx.is_empty());
        assert!(
            app.view.project().pager.is_none(),
            "a refused open leaves no pager"
        );
        assert!(
            app.state
                .flash
                .as_ref()
                .is_some_and(|f| f.text.contains("not a readable file")),
            "the refusal is flashed, got {:?}",
            app.state.flash
        );
    }
}
