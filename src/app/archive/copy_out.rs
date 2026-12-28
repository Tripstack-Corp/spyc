//! A copy out of a mounted archive, a folder with everything the mount lists in it.
//! Its worker makes the files in a folder of their own beside the staging tree,
//! then copies them as any others are copied, and removes them. So the user's
//! files are touched only once all that can be read has been, and by the one way
//! spyc copies.
//!
//! A copy that leaves something out says what, and is one that failed: no count
//! has a folder that isn't whole.
//!
//! It reads the archive at its path all the while, so spyc doesn't move or remove one
//! that a copy still runs out of ([`CopiesOut`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use super::sibling_of;
use crate::app::file_ops::copying::run_copy;
use crate::app::file_ops::{FileOp, FileOutcome, Skips, run_file_op};
use crate::app::{App, Effect};
use crate::archive::index::ArchiveEntryKind;
use crate::archive::read::print::Origin;
use crate::archive::read::take_out::take_out;
use crate::archive::taking::{Taking, What, is_in, taking};
use crate::fs::ops::{Look, May, Stopped, lands_at};
use crate::state::private;

#[derive(Debug)]
pub struct CopyOut {
    /// The copy as the user asked for it, by the paths in the archive.
    op: FileOp,
    from: Vec<FromMount>,
}

/// What of it is in one archive.
#[derive(Debug)]
struct FromMount {
    /// Held until the copy ends, by which [`CopiesOut`] knows that it runs.
    archive: Arc<Path>,
    origin: Origin,
    staging: PathBuf,
    out: Out,
    rows: Vec<Row>,
}

/// One of the sources.
#[derive(Debug)]
struct Row {
    source: PathBuf,
    shown: String,
    /// How many files and links it has.
    files: usize,
    taking: Taking,
}

impl Row {
    /// Look at what its files replace, copied to `dst`. A link is made only where nothing is.
    fn look_over(&self, dst: &Path, look: &mut Look) -> Result<(), Stopped> {
        for piece in &self.taking.pieces {
            let is_file = match &piece.what {
                What::Folder => false,
                What::Stored { entry, .. } => entry.kind == ArchiveEntryKind::File,
                What::BroughtIn(_) => true,
            };
            let within = piece.at.strip_prefix(&self.shown);
            let within = within.unwrap_or(&piece.at).trim_start_matches('/');
            if is_file {
                look.file_in(dst, within)?;
            }
        }
        Ok(())
    }
}

/// The folder the files are made in, gone when this drops.
#[derive(Debug)]
struct Out(PathBuf);

impl Drop for Out {
    fn drop(&mut self) {
        let _ = private::remove_tree(&self.0);
    }
}

/// The archives that copies out are of. One whose copy ended, or never ran, is dead.
#[derive(Debug, Default)]
pub struct CopiesOut(Vec<Weak<Path>>);

impl CopiesOut {
    fn add(&mut self, archive: &Arc<Path>) {
        self.0.retain(|of| of.strong_count() > 0);
        self.0.push(Arc::downgrade(archive));
    }

    /// An archive that `is_meant` and that a copy still runs out of.
    pub(super) fn running(&self, is_meant: impl Fn(&Path) -> bool) -> Option<Arc<Path>> {
        let mut running = self.0.iter().filter_map(Weak::upgrade);
        running.find(|archive| is_meant(archive))
    }
}

impl App {
    /// The copy `effect`, with what it takes out of each archive.
    pub(super) fn copy_out(&mut self, effect: Effect) -> Effect {
        let Effect::FileOp(op) = effect else {
            return effect;
        };
        let mut from: Vec<FromMount> = Vec::new();
        for source in op.reads().unwrap_or_default() {
            let Some((mount, shown)) = self.state.mounts.lister_of(source) else {
                continue;
            };
            let taking = taking(mount, &shown);
            let row = Row {
                source: source.to_path_buf(),
                shown,
                files: taking.files(),
                taking,
            };
            let staging = &mount.staging_root;
            if let Some(same) = from.iter_mut().find(|other| other.staging == *staging) {
                same.rows.push(row);
                continue;
            }
            from.push(FromMount {
                archive: Arc::from(mount.archive()),
                origin: Origin::of(&mount.index),
                staging: staging.clone(),
                out: Out(sibling_of(staging, "out").expect("a staging tree has a name")),
                rows: vec![row],
            });
        }
        for from in &from {
            // A spyc that quits in the middle of it removes them.
            self.state.mounts.defer_cleanup(from.out.0.clone());
            self.runtime.archive_shared.copied_out.add(&from.archive);
        }
        Effect::FileOp(FileOp::CopyOut(Box::new(CopyOut { op, from })))
    }
}

impl CopyOut {
    /// The copy as the user asked for it.
    pub const fn op(&self) -> &FileOp {
        &self.op
    }

    /// Look at what it would replace, with nothing made yet.
    pub fn look_over(&self, look: &mut Look) -> Result<(), Stopped> {
        if !has_a_place(&self.op) {
            return Ok(());
        }
        let each: Vec<(&PathBuf, &PathBuf)> = match &self.op {
            FileOp::Copy { paths, dest } => paths.iter().map(|path| (path, dest)).collect(),
            FileOp::RenameEach { pairs, .. } => pairs.iter().map(|(path, at)| (path, at)).collect(),
            _ => Vec::new(),
        };
        let rows = self.from.iter().flat_map(|from| &from.rows);
        for (source, dest) in each {
            let Some(row) = rows.clone().find(|row| row.source == *source) else {
                look.at(source, dest, false)?;
                continue;
            };
            let Some(dst) = lands_at(source, dest) else {
                continue;
            };
            look.within(&dst, |look| row.look_over(&dst, look))?;
        }
        Ok(())
    }

    /// Run it (BLOCKING), on the file-op worker. It replaces no file but those of `may`.
    pub fn copy_it_out(self, may: May) -> FileOutcome {
        let Self { op, mut from } = self;
        if !has_a_place(&op) {
            // Which says why, as for files on disk.
            return run_file_op(op);
        }
        let mut made = HashMap::new();
        for from in &mut from {
            if let Err(e) = from.make_files(&mut made) {
                return not_done(op, format!("{e:#}"));
            }
        }
        let rows: Vec<&Row> = from.iter().flat_map(|from| &from.rows).collect();
        // They come from the archives too, which a link there may lead to.
        let archives: Vec<&Path> = from.iter().map(|from| &*from.archive).collect();
        let mut outcome = run_copy(of_what_was_made(op, &made, &rows), &archives, may);
        if let FileOutcome::Copied {
            result,
            arrived,
            skips,
            ..
        }
        | FileOutcome::RenamedEach {
            result,
            arrived,
            skips,
            ..
        } = &mut outcome
        {
            *arrived = as_they_were_named(std::mem::take(arrived), &made, &rows);
            let failed = std::mem::replace(result, Ok(())).err().map(|e| {
                // It names the files made: they are the archive's.
                from.iter().fold(e, |e, from| {
                    let made = from.out.0.display().to_string();
                    e.replace(&made, &from.archive.display().to_string())
                })
            });
            let unsure = rows.iter().find_map(|row| row.taking.unsure);
            let unsure = unsure.map(|why| format!("some of it may be missing: {why}"));
            *result = match (failed, unsure) {
                (Some(e), Some(unsure)) => Err(format!("{e}; {unsure}")),
                (failed, unsure) => failed.or(unsure).map_or(Ok(()), Err),
            };
            *skips = std::mem::take(skips).named(|path| {
                let its = |from: &FromMount| {
                    let at = path.strip_prefix(&from.out.0).ok()?;
                    Some(from.archive.join(at))
                };
                let its = from.iter().find_map(its);
                its.unwrap_or_else(|| path.to_path_buf())
            });
            skips.of = rows.iter().map(|row| row.files).sum();
            skips.left = (rows.iter().flat_map(|row| &row.taking.left).cloned()).collect();
        }
        outcome.with_skips_said()
    }
}

/// Whether the copy can go where it is to: one that can't is refused before anything
/// is read, and before a member that can't be read leaves one source of several.
fn has_a_place(op: &FileOp) -> bool {
    match op {
        FileOp::Copy { paths, dest } => dest.is_dir() || (paths.len() == 1 && !dest.exists()),
        _ => true,
    }
}

/// `op` of the files made, without the sources that couldn't be.
fn of_what_was_made(op: FileOp, made: &HashMap<PathBuf, PathBuf>, rows: &[&Row]) -> FileOp {
    let at = |source: PathBuf| match made.get(&source) {
        Some(made) => Some(made.clone()),
        None if rows.iter().any(|row| row.source == source) => None,
        // It is on disk.
        None => Some(source),
    };
    match op {
        FileOp::Copy { paths, dest } => FileOp::Copy {
            paths: paths.into_iter().filter_map(at).collect(),
            dest,
        },
        FileOp::RenameEach { pairs, is_move } => FileOp::RenameEach {
            pairs: (pairs.into_iter())
                .filter_map(|(source, dest)| Some((at(source)?, dest)))
                .collect(),
            is_move,
        },
        other => other,
    }
}

/// `arrived`, by the paths the user copied, without a folder that isn't whole.
fn as_they_were_named(
    arrived: Vec<PathBuf>,
    made: &HashMap<PathBuf, PathBuf>,
    rows: &[&Row],
) -> Vec<PathBuf> {
    let is_whole = |row: &Row| row.taking.left.is_empty() && row.taking.unsure.is_none();
    let of_row = |at: &PathBuf| rows.iter().find(|row| made.get(&row.source) == Some(at));
    (arrived.into_iter())
        .filter_map(|at| match of_row(&at) {
            Some(row) => is_whole(row).then(|| row.source.clone()),
            None => Some(at),
        })
        .collect()
}

/// `op`, of which nothing was copied.
fn not_done(op: FileOp, why: String) -> FileOutcome {
    match op {
        FileOp::Copy { paths, dest } => FileOutcome::Copied {
            count: paths.len(),
            dest,
            arrived: Vec::new(),
            skips: Skips::default(),
            result: Err(why),
        },
        FileOp::RenameEach { pairs, is_move } => FileOutcome::RenamedEach {
            count: pairs.len(),
            is_move,
            arrived: Vec::new(),
            moved: Vec::new(),
            skips: Skips::default(),
            result: Err(why),
        },
        _ => FileOutcome::Stopped(why),
    }
}

impl FromMount {
    /// Make the files of every row, and add where each row is to `made`.
    fn make_files(&mut self, made: &mut HashMap<PathBuf, PathBuf>) -> anyhow::Result<()> {
        let pieces = (self.rows.iter_mut())
            .flat_map(|row| std::mem::take(&mut row.taking.pieces))
            .collect();
        let mut left = Vec::new();
        let folders = take_out(
            &mut self.origin,
            &self.staging,
            &self.out.0,
            pieces,
            &mut left,
        )?;
        let taken = &folders.taken;
        for row in &mut self.rows {
            // What is at the place of one that isn't there may be another's.
            let gone = left.iter().any(|left| left.at == row.shown)
                || taken.iter().any(|folder| is_in(&row.shown, folder));
            let at = self.out.0.join(&row.shown);
            if !gone && private::look(&at).is_ok() {
                made.insert(row.source.clone(), at);
            }
        }
        for row in &mut self.rows {
            let its = left.iter().filter(|left| is_in(&left.at, &row.shown));
            row.taking.left.extend(its.cloned());
            // An empty one is named itself, so it counts.
            let named = |folder: &&String| left.iter().any(|left| left.at == **folder);
            let its = taken.iter().filter(|folder| is_in(folder, &row.shown));
            row.files += its.filter(named).count();
        }
        // Last: a look at one closes it again.
        folders.open();
        Ok(())
    }
}
