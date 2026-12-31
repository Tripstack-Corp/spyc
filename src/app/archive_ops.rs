//! Archive IO on a worker thread: mounting (indexing, or streaming a compressed
//! tar into staging, and recording what is staged), materializing one member,
//! and writing back, whose re-read keeps the edits the write didn't carry.
//!
//! Indexing a `.tar.gz` means decompressing it end to end, so none of this may
//! touch the event loop. Same shape as `graveyard_ops`: an [`ArchiveOp`] rides
//! `Effect::Archive` out to a detached thread, the [`ArchiveOutcome`] lands in a
//! `Runtime` slot, and `Message::Wake(Wake::Archive)` wakes the loop to drain it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::archive::budget::{BudgetLimits, MountDecision, MountFacts, decide_mount};
use crate::archive::given::GivenOut;
use crate::archive::index::{
    ArchiveEntryKind, ArchiveIndex, IndexBuilder, IndexEntry, STAGING_RESERVED,
};
use crate::archive::journal::{RepackStep, StagedStat, StagedStats};
use crate::archive::read::print::{Changed, Origin};
use crate::archive::scan::{Capability, assess, warnings};
use crate::archive::write::{RepackOptions, RepackReport};
use crate::archive::{detect_at, read};

use super::archive::{Extracted, Placed};
use super::file_ops::PagerDest;

/// What to do with a member once its bytes are on disk.
#[derive(Debug)]
pub enum MaterializeThen {
    /// Open it in the pager at `dest` — `Enter` / `D` on a member.
    OpenPager(PagerDest),
    /// Re-run the effect that was held back, against the extracted copies. The
    /// op it carries never learns its inputs came out of an archive.
    Retry(Box<super::Effect>),
    /// Open the extracted copy in `$EDITOR`. Whatever the editor saves is picked
    /// up by the next write-back, which compares each staged file against what
    /// spyc wrote when it extracted it.
    Edit { in_pane: bool },
    /// Mount the extracted copy as an archive in its own right — a container
    /// inside a container. `at` is where it's addressed (its member path), which
    /// is what the column browses; the extracted copy is only where the bytes are.
    /// `then` carries an effect that was waiting for that mount, so a path several
    /// containers deep resolves one level at a time.
    Mount {
        at: PathBuf,
        then: Option<Box<super::Effect>>,
    },
}

impl MaterializeThen {
    /// Whether there is something to do when none of the `missing` members it waits
    /// for can be extracted: a yank names them, and the others may have more to read.
    pub fn goes_on_without(&self, missing: usize) -> bool {
        use super::{Effect, file_ops::FileOp, inventory_ops::InventoryOp};
        let Self::Retry(effect) = self else {
            return false;
        };
        match &**effect {
            Effect::Inventory(InventoryOp::Yank { .. }) => true,
            Effect::FileOp(
                FileOp::PipeContent { paths, .. }
                | FileOp::LongList { paths, .. }
                | FileOp::FileType { paths },
            ) => paths.len() > missing,
            _ => false,
        }
    }
}

#[derive(Debug)]
pub enum ArchiveOp {
    /// Identify, index, and (for a compressed tar) extract an archive.
    ///
    /// `confirmed` is the second pass after the user answered a size prompt: the
    /// decision runs again rather than being carried across the round trip, so
    /// the worker stays stateless and a changed archive can't slip past it.
    Mount {
        path: PathBuf,
        staging_root: PathBuf,
        limits: BudgetLimits,
        max_entries: usize,
        confirmed: bool,
        cancel: Arc<AtomicBool>,
        /// An effect that was waiting for this archive to be mounted — a
        /// `ChangeDir` naming a path inside it, held back because the mount
        /// didn't exist yet. Re-issued once it does, so the original keeps its
        /// cursor target and its message. `None` for an ordinary `Enter`.
        then: Option<Box<super::Effect>>,
        /// Where to address the mount, when that isn't `path`: a nested archive
        /// is read from its staged copy (`path`) but browsed at its member path.
        address: Option<PathBuf>,
        /// Nesting depth to record on the mount — 0 for a file on disk.
        depth: usize,
        /// Empty the staging tree before reading, for a re-read of an archive
        /// whose bytes changed underneath it (a write-back).
        ///
        /// It rides *inside* this op rather than arriving as a separate
        /// [`ArchiveOp::Clean`] because every archive op gets its own thread: a
        /// clean issued beside a mount races `remove_dir_all` against the
        /// extraction filling the same directory. Doing both here is the only
        /// ordering guarantee available.
        reset_staging: bool,
        /// For a re-read after a write: the changed copies are moved out of the
        /// tree before `reset_staging` empties it, on this thread, so an edit
        /// saved after the write landed is kept. Those the write carried go
        /// back once the archive is read. Its members are extracted beside the
        /// tree, and put there once what was saved in it meanwhile is held too.
        hold: Option<Arc<super::archive::ReadBack>>,
        /// The paths in the staging tree that programs know its members by, from
        /// before the archive was written: no other member goes there.
        given: GivenOut,
        /// Watch the staging folder once it is read, waking the loop through
        /// this sender on each change; `None` before the loop runs. The watch
        /// starts before the read records the folder, so an edit after the
        /// record is one the watch names.
        watch: Option<std::sync::mpsc::Sender<super::Message>>,
    },
    /// Extract one member so something can read it.
    Materialize {
        from: Origin,
        entry: Box<IndexEntry>,
        staging_root: PathBuf,
        then: MaterializeThen,
        /// Told of the file before it is there.
        placed: Placed,
    },
    /// Extract several members — one held-back op's whole selection.
    MaterializeMany {
        from: Origin,
        /// `(mount path, member)` pairs, so the reply can say which extracted
        /// copy stands in for which row.
        entries: Vec<(PathBuf, IndexEntry)>,
        staging_root: PathBuf,
        then: MaterializeThen,
        /// Told of each file before it is there.
        placed: Placed,
    },
    /// Write pending changes back over the archive.
    ///
    /// Carries a clone of the index because the worker needs it to resolve which
    /// stored member each carried-across step refers to. A 200k-member clone is
    /// not cheap, but a write is rare and user-initiated, and re-indexing on the
    /// worker would be wrong for a streamed mount whose members only exist in
    /// staging.
    Write {
        /// The archives it is inside, nearest first.
        within: Vec<Origin>,
        index: Box<ArchiveIndex>,
        steps: Vec<RepackStep>,
        staging_root: PathBuf,
        opts: RepackOptions,
    },
    /// Delete staging trees — an unmount, an eviction, or the quit sweep.
    Clean { staging_roots: Vec<PathBuf> },
    /// Remove what archives that spyc moved or removed left, but for a tree somebody
    /// saved in since.
    CleanLeft { trees: Vec<super::archive::Tree> },
}

/// A member that couldn't be extracted.
#[derive(Debug)]
pub struct Unread {
    pub member: PathBuf,
    /// Where no file is. What waits for the members is given this in its place: by
    /// its path in the archive it would be extracted again.
    pub at: PathBuf,
    pub why: String,
}

impl Unread {
    fn new(member: &Path, entry: &IndexEntry, staging_root: &Path, e: &anyhow::Error) -> Self {
        let name = member.file_name().unwrap_or_default();
        let why = format!("{e:#}");
        // Some name the member themselves.
        let why = why
            .strip_prefix(&format!("{}: ", entry.inner))
            .unwrap_or(&why);
        Self {
            member: member.to_path_buf(),
            at: staging_root
                .join(STAGING_RESERVED)
                .join("unread")
                .join(name),
            why: why.to_string(),
        }
    }
}

#[derive(Debug)]
pub enum ArchiveOutcome {
    Mounted {
        /// Boxed: an index with 200k members is much larger than every other
        /// variant, and this enum is moved through a channel.
        index: Box<ArchiveIndex>,
        capability: Capability,
        warnings: Vec<String>,
        staging_root: PathBuf,
        /// Each member with a file in the staging tree, statted as the read
        /// left it: what the mount records as spyc's own. A compressed tar's
        /// read extracts every member, so this is a stat per member, taken
        /// here rather than on the event loop.
        staged: StagedStats,
        /// The watch on the staging folder, when the op asked for one and it
        /// could be set up.
        watch: Option<Box<super::archive::StagingWatch>>,
        /// The held-back effect from [`ArchiveOp::Mount`], to run now that the
        /// mount exists.
        then: Option<Box<super::Effect>>,
        depth: usize,
    },
    /// The outcome of a re-read of `archive` after its write, unwrapped as it
    /// lands: the edits it held aside that the write didn't carry wait for the
    /// mount.
    ReadBack {
        archive: PathBuf,
        outcome: Box<Self>,
    },
    /// Big enough to ask about first. Answering `y` re-issues the op.
    NeedsConfirm {
        path: PathBuf,
        question: String,
        then: Option<Box<super::Effect>>,
    },
    /// The magic bytes say this isn't a container after all — the name filter
    /// admitted it, so fall back to opening it as a file.
    NotAnArchive {
        path: PathBuf,
        then: MaterializeThen,
    },
    Failed {
        path: PathBuf,
        error: String,
    },
    Materialized {
        real: PathBuf,
        then: MaterializeThen,
    },
    /// Several members landed. `staged` maps each mount path to the extracted
    /// copy standing in for it.
    MaterializedMany {
        staged: Vec<(PathBuf, PathBuf)>,
        unread: Vec<Unread>,
        then: MaterializeThen,
        /// Counts as work on the user's files until `then` is done with them.
        work: Option<super::cooking::CookingGuard>,
    },
    /// `staged` is what of the selection was extracted before the failure:
    /// spyc's own, though nothing is done with it.
    MaterializeFailed {
        error: String,
        staged: Vec<PathBuf>,
    },
    /// The archive was replaced. `archive` identifies the mount whose journal
    /// should now be considered clean.
    Written {
        archive: PathBuf,
        report: RepackReport,
    },
    WriteFailed {
        archive: PathBuf,
        error: String,
    },
    Cleaned,
}

/// Run an archive op to completion (BLOCKING decompression / disk IO). Only ever
/// called on the `Effect::Archive` worker thread.
pub fn run_archive_op(op: ArchiveOp) -> ArchiveOutcome {
    match op {
        ArchiveOp::Mount {
            path,
            staging_root,
            limits,
            max_entries,
            confirmed,
            cancel,
            then,
            address,
            depth,
            reset_staging,
            hold,
            given,
            watch,
        } => {
            let into = tree_for(hold.as_deref(), reset_staging, &staging_root);
            let written = address.clone().filter(|_| hold.is_some());
            let builder = IndexBuilder::new(max_entries).apart_from(&given);
            let read = mount(&path, &into, &limits, builder, confirmed, &cancel);
            let read = match hold.as_deref() {
                Some(hold) => filled(read, hold, &path, &into),
                None => read,
            };
            let outcome = carry_then(
                readdress(
                    read.map_or_else(
                        |stop| stopped(*stop, hold.as_deref()),
                        |read| mounted(read, &staging_root, watch, hold.as_deref()),
                    ),
                    &path,
                    address,
                    depth,
                ),
                then,
            );
            match written {
                Some(archive) => ArchiveOutcome::ReadBack {
                    archive,
                    outcome: Box::new(outcome),
                },
                None => outcome,
            }
        }
        ArchiveOp::Materialize {
            mut from,
            entry,
            staging_root,
            then,
            placed,
        } => match extract(&mut from, &entry, &staging_root, &placed) {
            Ok(real) => ArchiveOutcome::Materialized { real, then },
            Err(e) => ArchiveOutcome::MaterializeFailed {
                error: format!("{}: {e:#}", entry.inner),
                staged: Vec::new(),
            },
        },
        ArchiveOp::MaterializeMany {
            from,
            entries,
            staging_root,
            then,
            placed,
        } => materialize_many(from, &entries, &staging_root, then, &placed),
        ArchiveOp::Write {
            within,
            index,
            steps,
            staging_root,
            opts,
        } => {
            use crate::archive::write::{each_is_there, repack};
            let written =
                each_is_there(within).and_then(|()| repack(&index, &steps, &staging_root, &opts));
            crate::pause::at("archive.written");
            written_as(index.archive, written)
        }
        ArchiveOp::Clean { staging_roots } => {
            for root in staging_roots {
                let _ = crate::state::private::remove_tree(&root);
            }
            ArchiveOutcome::Cleaned
        }
        ArchiveOp::CleanLeft { trees } => {
            for tree in trees {
                tree.remove_unless_saved_in();
            }
            ArchiveOutcome::Cleaned
        }
    }
}

/// What `op` lands as when its worker stops, or none can be started, made of why.
/// A re-read after a write then holds what was saved, as one that fails does.
pub fn undone(op: &ArchiveOp) -> Box<dyn FnOnce(String) -> ArchiveOutcome + Send> {
    match op {
        ArchiveOp::Mount {
            path,
            address,
            hold,
            ..
        } => {
            let (path, address, hold) = (path.clone(), address.clone(), hold.clone());
            Box::new(move |error| {
                let failed = ArchiveOutcome::Failed { path, error };
                let Some(hold) = hold else {
                    return failed;
                };
                hold.give_up();
                match address {
                    Some(archive) => ArchiveOutcome::ReadBack {
                        archive,
                        outcome: Box::new(failed),
                    },
                    None => failed,
                }
            })
        }
        ArchiveOp::Materialize { entry, .. } => none_extracted(entry.inner.clone()),
        ArchiveOp::MaterializeMany { .. } => none_extracted("archive".to_string()),
        ArchiveOp::Write { index, .. } => {
            let archive = index.archive.clone();
            Box::new(move |error| ArchiveOutcome::WriteFailed { archive, error })
        }
        // The next start's sweep takes what is left.
        ArchiveOp::Clean { .. } | ArchiveOp::CleanLeft { .. } => {
            Box::new(|_| ArchiveOutcome::Cleaned)
        }
    }
}

fn none_extracted(what: String) -> Box<dyn FnOnce(String) -> ArchiveOutcome + Send> {
    Box::new(move |why| ArchiveOutcome::MaterializeFailed {
        error: format!("{what}: {why}"),
        staged: Vec::new(),
    })
}

/// What a test does as this thread's next re-read of an archive reaches one of
/// its pause points.
#[cfg(test)]
pub mod moments {
    type Moment = (&'static str, Box<dyn FnOnce()>);

    thread_local! {
        static NEXT: std::cell::Cell<Option<Moment>> = const { std::cell::Cell::new(None) };
    }

    pub fn once_at(point: &'static str, then: impl FnOnce() + 'static) {
        NEXT.set(Some((point, Box::new(then))));
    }

    pub fn reach(point: &'static str) {
        match NEXT.take() {
            Some((at, then)) if at == point => then(),
            other => NEXT.set(other),
        }
    }
}

/// The members a re-read extracted to the folder `into`, put in the staging
/// tree's place. A read that failed leaves nothing of them.
fn filled(
    read: Result<Read, Box<ArchiveOutcome>>,
    hold: &super::archive::ReadBack,
    path: &Path,
    into: &Path,
) -> Result<Read, Box<ArchiveOutcome>> {
    let read =
        read.and_then(
            |(indexed, extracted)| match hold.fill(into, &indexed.index, &extracted) {
                Ok(()) => Ok((indexed, extracted)),
                Err(e) => Err(Box::new(failed(path, &e))),
            },
        );
    if read.is_err() {
        let _ = crate::state::private::remove_tree(into);
    }
    read
}

/// Where a read extracts to, emptied first where it must be: before the read, on
/// its thread (see `reset_staging` and `hold` of [`ArchiveOp::Mount`]).
fn tree_for(
    hold: Option<&super::archive::ReadBack>,
    reset_staging: bool,
    staging_root: &Path,
) -> PathBuf {
    if let Some(hold) = hold {
        hold.hold_copies();
        crate::pause::at("archive.held");
        #[cfg(test)]
        moments::reach("archive.held");
        let into = hold.empty_tree();
        crate::pause::at("archive.read-back");
        #[cfg(test)]
        moments::reach("archive.read-back");
        return into;
    }
    if reset_staging {
        let _ = crate::state::private::remove_tree(staging_root);
    }
    staging_root.to_path_buf()
}

/// What a read that made no mount says, what was saved meanwhile held.
fn stopped(why: ArchiveOutcome, hold: Option<&super::archive::ReadBack>) -> ArchiveOutcome {
    if let Some(hold) = hold {
        hold.hold_saved();
    }
    why
}

fn written_as(archive: PathBuf, written: anyhow::Result<RepackReport>) -> ArchiveOutcome {
    match written {
        Ok(report) => ArchiveOutcome::Written { archive, report },
        Err(e) => ArchiveOutcome::WriteFailed {
            archive,
            error: format!("{e:#}"),
        },
    }
}

/// Extract `entry` to the staging tree, telling `placed` of the file first.
fn extract(
    from: &mut Origin,
    entry: &IndexEntry,
    staging_root: &Path,
    placed: &Placed,
) -> anyhow::Result<PathBuf> {
    read::materialize_telling(from, entry, staging_root, &mut |at, stat| {
        placed.note(at, stat);
    })
}

/// Extract each of `entries` of the archive `from`, for `then` to act on what
/// came out.
fn materialize_many(
    mut from: Origin,
    entries: &[(PathBuf, IndexEntry)],
    staging_root: &Path,
    then: MaterializeThen,
    placed: &Placed,
) -> ArchiveOutcome {
    let mut staged = Vec::with_capacity(entries.len());
    let mut unread = Vec::new();
    for (mount_path, entry) in entries {
        match extract(&mut from, entry, staging_root, placed) {
            Ok(real) => staged.push((mount_path.clone(), real)),
            // No later member would come out either: say so rather than act on
            // a part of the selection.
            Err(e) if e.is::<Changed>() => {
                return ArchiveOutcome::MaterializeFailed {
                    error: format!("{e:#}"),
                    staged: staged.into_iter().map(|(_, real)| real).collect(),
                };
            }
            // One unreadable member must not sink the whole selection:
            // the retry runs with what came out.
            Err(e) => {
                crate::spyc_debug!("archive: materialize {}: {e:#}", entry.inner);
                unread.push(Unread::new(mount_path, entry, staging_root, &e));
            }
        }
    }
    if staged.is_empty() && !then.goes_on_without(entries.len()) {
        ArchiveOutcome::MaterializeFailed {
            error: unread.first().map_or_else(
                || "archive: nothing could be extracted".to_string(),
                |first| format!("{}: {}", first.member.display(), first.why),
            ),
            staged: Vec::new(),
        }
    } else {
        ArchiveOutcome::MaterializedMany {
            staged,
            unread,
            then,
            work: None,
        }
    }
}

/// Attach the held-back effect to a mount outcome.
///
/// Done here rather than inside [`mount`] so the decision to carry something
/// lives at the op boundary and `mount` keeps its one job. Only the two outcomes
/// that lead somewhere carry it: a mount that failed, or turned out not to be an
/// archive, has nowhere for a `ChangeDir` to land — and re-issuing it would find
/// no mount, hold it back again, and mount in a circle.
/// Point a freshly-built index at the address the mount will be browsed under.
///
/// [`mount`] indexes a *file*, so the index it hands back is addressed at that
/// file. A nested archive was read from a staged copy, and browsing it there would
/// put the user in the cache; it belongs at its member path. Splitting address
/// from source is the whole of what makes nesting work — everything else already
/// keys on one or the other.
fn readdress(
    outcome: ArchiveOutcome,
    read_from: &Path,
    address: Option<PathBuf>,
    depth: usize,
) -> ArchiveOutcome {
    let ArchiveOutcome::Mounted {
        mut index,
        capability,
        warnings,
        staging_root,
        staged,
        watch,
        then,
        ..
    } = outcome
    else {
        return outcome;
    };
    if let Some(address) = address {
        index.archive = address;
        index.source = Some(read_from.to_path_buf());
    }
    ArchiveOutcome::Mounted {
        index,
        capability,
        warnings,
        staging_root,
        staged,
        watch,
        then,
        depth,
    }
}

fn carry_then(outcome: ArchiveOutcome, then: Option<Box<super::Effect>>) -> ArchiveOutcome {
    match outcome {
        ArchiveOutcome::Mounted {
            index,
            capability,
            warnings,
            staging_root,
            staged,
            watch,
            depth,
            ..
        } => ArchiveOutcome::Mounted {
            index,
            capability,
            warnings,
            staging_root,
            staged,
            watch,
            then,
            // Carried, not reset: `readdress` ran first and it is what knows how
            // deep this mount is.
            depth,
        },
        ArchiveOutcome::NeedsConfirm { path, question, .. } => ArchiveOutcome::NeedsConfirm {
            path,
            question,
            then,
        },
        other => other,
    }
}

/// An archive read: its index, and what that put in the staging tree.
type Read = (read::Indexed, Extracted);

/// Read the archive at `path`. A compressed tar's members are extracted to
/// `staging_root`.
fn mount(
    path: &Path,
    staging_root: &Path,
    limits: &BudgetLimits,
    builder: IndexBuilder,
    confirmed: bool,
    cancel: &AtomicBool,
) -> Result<Read, Box<ArchiveOutcome>> {
    let Some(format) = detect_at(path) else {
        return Err(Box::new(ArchiveOutcome::NotAnArchive {
            path: path.to_path_buf(),
            then: MaterializeThen::OpenPager(PagerDest::Overlay { scroll: None }),
        }));
    };

    if format.is_seekable() {
        // Nothing has been extracted, so the decision runs on exact sizes read
        // from the container's own directory.
        match read::index_with(path, format, builder) {
            Ok(indexed) => gate(path, &indexed, limits, confirmed, true)
                .map_or(Ok((indexed, Extracted::new())), |stop| Err(Box::new(stop))),
            Err(e) => Err(Box::new(failed(path, &e))),
        }
    } else {
        // A compressed tar can only be measured by decompressing it, so the
        // pre-flight runs on the archive's own size as a floor and the real
        // ceiling is enforced inside the pass.
        let mut extracted = Extracted::new();
        let mut put = |rel: &Path, stat| {
            extracted.insert(rel.to_path_buf(), stat);
        };
        match preflight_streamed(path, staging_root, limits, confirmed) {
            Some(stop) => Err(Box::new(stop)),
            None => match read::stream_mount_telling(
                path,
                format,
                staging_root,
                limits.extract_budget,
                builder,
                cancel,
                &mut put,
            ) {
                Ok(indexed) => gate(path, &indexed, limits, true, false)
                    .map_or(Ok((indexed, extracted)), |stop| Err(Box::new(stop))),
                Err(e) => Err(Box::new(failed(path, &e))),
            },
        }
    }
}

/// What a file spyc didn't extract is recorded as: no file's stat, so that it
/// is a change.
const NOT_SPYCS: StagedStat = StagedStat {
    size: 0,
    mtime: std::time::SystemTime::UNIX_EPOCH,
    is_dir: false,
};

/// The mount an archive read as `indexed` makes: what the read `extracted`
/// recorded as spyc's own, the copies `held` from before a write that the write carried
/// among it.
fn mounted(
    (indexed, mut extracted): Read,
    staging_root: &Path,
    watch: Option<std::sync::mpsc::Sender<super::Message>>,
    held: Option<&super::archive::ReadBack>,
) -> ArchiveOutcome {
    if held.is_some() {
        crate::pause::at("archive.extracted");
    }
    let capability = assess(&indexed.facts, indexed.index.format);
    let warnings = warnings(&indexed.facts, &indexed.index);
    if let Some(held) = held {
        held.put_back_carried(&indexed.index, staging_root, &mut |rel, stat| {
            extracted.insert(rel.to_path_buf(), stat);
            held.put(rel, stat);
        });
    }
    // The watch first: an edit after the look below is then one it names.
    let mut watch = watch
        .and_then(|wake| super::archive::StagingWatch::start(staging_root, wake))
        .map(Box::new);
    let mut staged = super::archive::on_disk_stats(&indexed.index, staging_root);
    // Each file is recorded as spyc left it, not as it is now: one another
    // program has saved since is a change, for the first check to look at.
    let files = indexed.index.entries.iter();
    for entry in files.filter(|e| e.kind == ArchiveEntryKind::File) {
        let own = match extracted.remove(&entry.staging_rel()) {
            Some(own) => own,
            // In a tree the re-read emptied, a file spyc didn't put there.
            None if held.is_some() && staged.contains_key(&entry.inner) => NOT_SPYCS,
            None => continue,
        };
        if staged.insert(entry.inner.clone(), own) != Some(own)
            && let Some(watch) = &mut watch
        {
            watch.touch(&entry.inner);
        }
    }
    ArchiveOutcome::Mounted {
        // `readdress` sets the real depth at the op boundary.
        depth: 0,
        index: Box::new(indexed.index),
        capability,
        warnings,
        staging_root: staging_root.to_path_buf(),
        staged,
        watch,
        // `carry_then` attaches the held-back effect at the op boundary.
        then: None,
    }
}

/// Apply the budget decision to a finished index. `ask` is false once the bytes
/// are already extracted — there is nothing left to decline.
fn gate(
    path: &Path,
    indexed: &read::Indexed,
    limits: &BudgetLimits,
    confirmed: bool,
    ask: bool,
) -> Option<ArchiveOutcome> {
    let facts = MountFacts {
        total_uncompressed: indexed.index.total_uncompressed,
        size_is_exact: true,
        compressed_size: indexed.index.compressed_size,
        entries: indexed.index.entries.len(),
        skipped: indexed.facts.skipped(),
        free_space: None,
        needs_extraction: false,
    };
    match decide_mount(&facts, limits) {
        MountDecision::Refuse(why) => Some(ArchiveOutcome::Failed {
            path: path.to_path_buf(),
            error: why,
        }),
        MountDecision::Confirm(question) if ask && !confirmed => {
            Some(ArchiveOutcome::NeedsConfirm {
                then: None,
                path: path.to_path_buf(),
                question,
            })
        }
        // Either there was nothing to ask, or the user already said yes.
        MountDecision::Proceed | MountDecision::Confirm(_) => None,
    }
}

/// The size check that runs *before* a streamed mount decompresses anything.
fn preflight_streamed(
    path: &Path,
    staging_root: &Path,
    limits: &BudgetLimits,
    confirmed: bool,
) -> Option<ArchiveOutcome> {
    let compressed = std::fs::metadata(path).map_or(0, |m| m.len());
    // Free space on the filesystem that will hold the staging tree. Its own
    // directory may not exist yet, so ask about the nearest ancestor that does.
    let free = staging_root
        .ancestors()
        .find_map(|a| a.exists().then(|| read::available_space(a)).flatten());
    let facts = MountFacts::preflight_streamed(compressed, free);
    match decide_mount(&facts, limits) {
        MountDecision::Refuse(why) => Some(ArchiveOutcome::Failed {
            path: path.to_path_buf(),
            error: why,
        }),
        MountDecision::Confirm(question) if !confirmed => Some(ArchiveOutcome::NeedsConfirm {
            then: None,
            path: path.to_path_buf(),
            question,
        }),
        // Either there was nothing to ask, or the user already said yes.
        MountDecision::Proceed | MountDecision::Confirm(_) => None,
    }
}

fn failed(path: &Path, e: &anyhow::Error) -> ArchiveOutcome {
    ArchiveOutcome::Failed {
        path: path.to_path_buf(),
        // `{e:#}` — the alternate form carries the whole source chain, so a
        // refusal names its cause rather than just the outermost context.
        error: format!("{e:#}"),
    }
}

/// Notes worth flashing when a mount opens: the capability demotion first (it
/// changes what the user can do), then the oddities.
pub fn mount_notes(capability: &Capability, warnings: &[String]) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(why) = capability.reason() {
        notes.push(format!("read-only: {why}"));
    }
    notes.extend(warnings.iter().cloned());
    notes
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::sync::atomic::AtomicBool;

    fn zip_at(path: &Path, members: &[(&str, &[u8])]) {
        let file = std::fs::File::create(path).unwrap();
        let mut w = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
        for (name, data) in members {
            w.start_file(*name, opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
    }

    fn mount_op(
        path: &Path,
        staging: &Path,
        limits: BudgetLimits,
        confirmed: bool,
    ) -> ArchiveOutcome {
        run_archive_op(ArchiveOp::Mount {
            path: path.to_path_buf(),
            staging_root: staging.to_path_buf(),
            limits,
            max_entries: 1000,
            confirmed,
            cancel: Arc::new(AtomicBool::new(false)),
            then: None,
            address: None,
            depth: 0,
            reset_staging: false,
            hold: None,
            given: GivenOut::new(),
            watch: None,
        })
    }

    /// A re-read after a write-back empties the staging tree **on the worker
    /// thread, before reading** — not as a separate `Clean` op, which would race
    /// the extraction refilling the same directory from its own thread.
    #[test]
    fn a_reset_mount_empties_the_staging_tree_before_reading_it() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.tar.gz");
        let staging = tmp.path().join("staging");
        // A streamed archive is the case that matters: its mount writes every
        // member into staging, so a concurrent removal has something to collide
        // with.
        let tar = {
            let mut b = tar::Builder::new(Vec::new());
            for (name, body) in [("a.txt", &b"alpha"[..]), ("d/b.txt", &b"beta"[..])] {
                let mut h = tar::Header::new_gnu();
                h.set_size(body.len() as u64);
                h.set_mode(0o644);
                h.set_mtime(1_000_000);
                h.set_entry_type(tar::EntryType::Regular);
                b.append_data(&mut h, name, body).unwrap();
            }
            b.into_inner().unwrap()
        };
        let gz = {
            use std::io::Write as _;
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            e.write_all(&tar).unwrap();
            e.finish().unwrap()
        };
        std::fs::write(&archive, gz).unwrap();

        // A stale tree, as the mount before a write-back leaves behind.
        std::fs::create_dir_all(staging.join("gone")).unwrap();
        std::fs::write(staging.join("gone/stale.txt"), b"from the old index").unwrap();

        let out = run_archive_op(ArchiveOp::Mount {
            path: archive.clone(),
            staging_root: staging.clone(),
            limits: BudgetLimits::default(),
            max_entries: 1000,
            confirmed: true,
            cancel: Arc::new(AtomicBool::new(false)),
            then: None,
            address: Some(archive),
            depth: 0,
            reset_staging: true,
            hold: None,
            given: GivenOut::new(),
            watch: None,
        });
        assert!(matches!(out, ArchiveOutcome::Mounted { .. }), "got {out:?}");
        assert!(
            !staging.join("gone/stale.txt").exists(),
            "the stale tree is gone"
        );
        assert_eq!(
            std::fs::read(staging.join("a.txt")).unwrap(),
            b"alpha",
            "and the fresh members were extracted after it, not into a half-removed tree"
        );
    }

    #[test]
    fn mounting_a_zip_indexes_it_without_creating_staging() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.zip");
        let staging = tmp.path().join("staging");
        zip_at(&archive, &[("a.txt", b"alpha"), ("d/b.txt", b"beta")]);

        let out = mount_op(&archive, &staging, BudgetLimits::default(), false);
        let ArchiveOutcome::Mounted {
            index, capability, ..
        } = out
        else {
            panic!("expected a mount, got {out:?}");
        };
        assert_eq!(index.entries.len(), 3, "two members plus the implied dir");
        assert!(capability.is_writable());
        assert!(!staging.exists(), "a seekable mount extracts nothing");
    }

    /// The name filter admits anything that *looks* like a container, so the
    /// worker has to hand back a plain file rather than fail.
    #[test]
    fn a_file_that_only_looks_like_an_archive_comes_back_as_a_plain_file() {
        let tmp = tempfile::tempdir().unwrap();
        let fake = tmp.path().join("notes.zip");
        std::fs::write(&fake, b"this is just text\n").unwrap();

        let out = mount_op(&fake, &tmp.path().join("s"), BudgetLimits::default(), false);
        assert!(
            matches!(out, ArchiveOutcome::NotAnArchive { .. }),
            "got {out:?}"
        );
    }

    #[test]
    fn a_corrupt_archive_fails_with_its_cause() {
        let tmp = tempfile::tempdir().unwrap();
        let broken = tmp.path().join("broken.zip");
        // A valid zip magic followed by garbage: detected as a zip, unreadable
        // as one.
        std::fs::write(&broken, b"PK\x03\x04garbage-not-a-real-central-directory").unwrap();

        let out = mount_op(
            &broken,
            &tmp.path().join("s"),
            BudgetLimits::default(),
            false,
        );
        let ArchiveOutcome::Failed { error, .. } = out else {
            panic!("expected a failure, got {out:?}");
        };
        assert!(error.contains("broken.zip"), "names the archive: {error}");
        assert!(
            error.len() > "reading zip".len(),
            "carries a cause: {error}"
        );
    }

    #[test]
    fn an_empty_archive_is_refused_rather_than_mounted_blank() {
        let tmp = tempfile::tempdir().unwrap();
        let empty = tmp.path().join("empty.zip");
        zip_at(&empty, &[]);

        let out = mount_op(
            &empty,
            &tmp.path().join("s"),
            BudgetLimits::default(),
            false,
        );
        let ArchiveOutcome::Failed { error, .. } = out else {
            panic!("expected a refusal, got {out:?}");
        };
        assert!(error.contains("empty"), "{error}");
    }

    #[test]
    fn an_oversized_mount_asks_before_it_extracts_and_proceeds_once_confirmed() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("big.zip");
        let staging = tmp.path().join("staging");
        zip_at(&archive, &[("a.txt", &vec![b'x'; 4096])]);
        // Thresholds low enough that this fixture reads as a bomb: 4 KB of one
        // repeated byte compresses to ~130 bytes, a ratio near 30.
        let limits = BudgetLimits {
            warn_over: 1024,
            extract_budget: 1024 * 1024,
            ratio_limit: 10,
            ..BudgetLimits::default()
        };

        // A seekable archive is only asked about when its expansion looks like a
        // bomb — nothing is extracted by mounting one, so size alone is no reason
        // to interrupt.
        let out = mount_op(&archive, &staging, limits, false);
        let ArchiveOutcome::NeedsConfirm { question, .. } = out else {
            panic!("expected a confirm, got {out:?}");
        };
        assert!(question.contains("mount anyway?"), "{question}");

        // Answering yes re-issues the same op with `confirmed`.
        let out = mount_op(&archive, &staging, limits, true);
        assert!(matches!(out, ArchiveOutcome::Mounted { .. }), "got {out:?}");
    }

    #[test]
    fn materializing_a_member_returns_its_real_path() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.zip");
        let staging = tmp.path().join("staging");
        zip_at(&archive, &[("d/b.txt", b"beta")]);
        let ArchiveOutcome::Mounted { index, .. } =
            mount_op(&archive, &staging, BudgetLimits::default(), false)
        else {
            panic!("mount failed");
        };
        let entry = index.get("d/b.txt").unwrap().clone();

        let out = run_archive_op(ArchiveOp::Materialize {
            from: Origin::of(&index),
            entry: Box::new(entry),
            staging_root: staging,
            then: MaterializeThen::OpenPager(PagerDest::Overlay { scroll: None }),
            placed: Placed::default(),
        });
        let ArchiveOutcome::Materialized { real, .. } = out else {
            panic!("expected bytes, got {out:?}");
        };
        assert_eq!(std::fs::read(&real).unwrap(), b"beta");
    }

    #[test]
    fn a_failed_materialize_names_the_member() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("gone.zip");
        let mut entry = crate::archive::index::IndexEntry {
            inner: "missing.txt".to_string(),
            kind: crate::archive::index::ArchiveEntryKind::File,
            size: 1,
            mtime: None,
            mode: None,
            uid: None,
            gid: None,
            link_target: None,
            locator: crate::archive::Locator::Zip { index: 0 },
            case_rank: 0,
            readable: true,
        };
        entry.readable = true;

        let index = ArchiveIndex::empty(archive, crate::archive::ArchiveFormat::Zip);
        let out = run_archive_op(ArchiveOp::Materialize {
            from: Origin::of(&index),
            entry: Box::new(entry),
            staging_root: tmp.path().join("staging"),
            then: MaterializeThen::OpenPager(PagerDest::Overlay { scroll: None }),
            placed: Placed::default(),
        });
        let ArchiveOutcome::MaterializeFailed { error, .. } = out else {
            panic!("expected a failure, got {out:?}");
        };
        assert!(error.contains("missing.txt"), "{error}");
    }

    #[test]
    fn cleaning_removes_the_staging_trees() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        std::fs::create_dir_all(a.join("deep")).unwrap();
        std::fs::write(a.join("deep/f.txt"), b"x").unwrap();
        std::fs::create_dir_all(&b).unwrap();

        run_archive_op(ArchiveOp::Clean {
            staging_roots: vec![a.clone(), b.clone(), tmp.path().join("never-existed")],
        });
        assert!(!a.exists());
        assert!(!b.exists());
    }

    #[test]
    fn mount_notes_lead_with_the_capability_demotion() {
        let notes = mount_notes(
            &Capability::ReadOnly("2 duplicate member name(s)".to_string()),
            &["1 member(s) differ only by case".to_string()],
        );
        assert_eq!(notes.len(), 2);
        assert!(notes[0].starts_with("read-only:"), "{notes:?}");
    }

    #[test]
    fn an_ordinary_mount_has_nothing_to_say() {
        assert_eq!(mount_notes(&Capability::ReadWrite, &[]), [] as [String; 0]);
    }
}
