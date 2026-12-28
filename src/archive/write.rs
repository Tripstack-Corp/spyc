//! Writing an archive back.
//!
//! This is the one place in the feature that can destroy something the user
//! can't recreate, so it is built to fail safe at every step: the new archive is
//! written to a temp file **beside** the original, verified by reading it back,
//! and only then renamed over it. A failure anywhere leaves the original
//! byte-identical, because nothing touches it until the rename.
//!
//! Another program can change the archive too. An index names each untouched
//! member by its place in the file it was read from, so a write goes by the one
//! open file from its start to its end, and only once that file is the one read
//! ([`read::print`]); and it takes the old archive's place only while that file
//! is still there, unchanged since ([`Original`]). Anything else refuses the
//! write, what the other program put there left as it is.
//!
//! Untouched members are carried across as they are stored, headers and all
//! ([`zip_parts`], [`tar_parts`]): nothing of a zip is compressed again, and what
//! spyc can't read or doesn't know of a member survives. An archive that holds
//! more than its index is never written, whatever the caller was told of it.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, fchown};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};

use super::index::{
    ArchiveEntryKind, ArchiveIndex, IndexEntry, Locator, inner_of_staged, normalize,
};
use super::journal::{RepackStep, StepSource};
use super::read::print::{Changed, Origin, Stat};
use super::scan::IndexFacts;
use super::zip_parts::{NewZip, Renamed, ZipParts};
use super::{ArchiveFormat, dates, gzip, read, tar_parts};
use crate::fs::ops::mode_for;
use crate::state::private;

/// Knobs for one write-back.
#[derive(Debug, Clone, Copy)]
pub struct RepackOptions {
    /// Copy the original into the graveyard first, so `:undo` can bring it back.
    /// Off for a large archive, where the copy costs as much again as the repack.
    pub snapshot_original: bool,
    /// Refuse when the filesystem holding the archive has less than this much
    /// room beyond the archive's own size.
    pub free_space_margin: u64,
    /// Byte ceiling for the verification re-read of a compressed tar, which has
    /// to be streamed out to a scratch dir to be read at all. The same
    /// `[archive] extract_budget_mb` that governed the mount: content that fit
    /// under it going in fits coming out, and an *addition* that pushes past it
    /// is refused before the rename rather than after.
    pub verify_budget: u64,
}

/// What a completed write-back did.
#[derive(Debug, Clone)]
pub struct RepackReport {
    pub members: usize,
    /// Size of the archive that was written.
    pub bytes: u64,
    /// Graveyard label the original was snapshotted under, when it was.
    pub snapshot: Option<String>,
    pub sums: Sums,
}

/// What a write refused for an archive another program changed says to do. It comes
/// before the reason, since the message row is clipped.
const CHANGED: &str = "copy your changed files out, `:archive unmount` it, open it again";

/// The same for one that isn't at its path any more.
const MOVED: &str = "copy your changed files out, `:archive unmount` it, open the one you have now";

/// Whether each of the archives `within` is where it was read, and the one read.
///
/// A write of one inside them goes into the outer one's staging tree, and from there
/// into no file the user has when that one has gone or is another.
pub fn each_is_there(within: Vec<Origin>) -> Result<()> {
    for mut outer in within {
        let Err(e) = outer.is_there() else {
            continue;
        };
        let name = outer.name();
        if e.is::<Changed>() {
            bail!("{CHANGED} (another program changed {name}, which it is in, on disk)");
        }
        if is_gone(&e) {
            bail!("{MOVED} ({name}, which it is in, was moved or removed)");
        }
        return Err(e.context(format!("reading {name}, which it is in")));
    }
    Ok(())
}

/// Whether `e` is of a file that isn't there.
fn is_gone(e: &anyhow::Error) -> bool {
    let found = e.root_cause().downcast_ref::<std::io::Error>();
    found.is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// The archive as a write found it: open, so that every byte comes from one
/// file, whatever is at its path by then.
struct Original {
    file: File,
    was: Stat,
}

impl Original {
    fn opened(archive: &Path) -> Result<Self> {
        let opening = || format!("opening {}", archive.display());
        let file = File::open(archive).with_context(opening)?;
        let was = Stat::of(&file).with_context(opening)?;
        Ok(Self { file, was })
    }

    /// The zip `index` was read from, to copy its members out of by their
    /// places in the directory checked here.
    fn zip_read_as(&self, index: &ArchiveIndex) -> Result<zip::ZipArchive<BufReader<&File>>> {
        let mut zip = match zip::ZipArchive::new(BufReader::new(&self.file)) {
            // It was one when it was listed.
            Err(zip::result::ZipError::InvalidArchive(_)) => return Err(changed_since()),
            zip => zip?,
        };
        same_print(&read::print::of_zip(&mut zip), index)?;
        Ok(zip)
    }

    /// Whether the archive is still at its path as it was when the write
    /// opened it: the last look before the rename. A `chmod` since then is no
    /// change to what is in it.
    fn is_still_at(&self, archive: &Path, index: &ArchiveIndex) -> Result<()> {
        let now = || std::fs::metadata(archive).map(|md| Stat::from(&md)).ok();
        let Some(found) = now() else {
            bail!("{CHANGED} (another program moved it while spyc was writing it)");
        };
        if found == self.was {
            return Ok(());
        }
        let chmod = Stat {
            changed: self.was.changed,
            ..found
        } == self.was;
        let again = Self::opened(archive)?;
        #[cfg(test)]
        LOOKED.with(|run| run.take().map(|run| run()));
        if !chmod || again.is_as_read(index).is_err() || now() != Some(again.was) {
            bail!("{CHANGED} (another program changed it on disk while spyc was writing it)");
        }
        Ok(())
    }

    /// Whether this is the archive `index` was read from.
    fn is_as_read(&self, index: &ArchiveIndex) -> Result<()> {
        match index.format {
            ArchiveFormat::Zip => self.zip_read_as(index).map(drop),
            _ => same_print(&read::print::of_tar(&self.file)?, index),
        }
    }
}

fn same_print(now: &[u8], index: &ArchiveIndex) -> Result<()> {
    if index.print.is_empty() || now != index.print {
        return Err(changed_since());
    }
    Ok(())
}

fn changed_since() -> anyhow::Error {
    anyhow!("{CHANGED} (another program changed it on disk since spyc opened it)")
}

/// Write `steps` over the archive's [`ArchiveIndex::source`] file.
///
/// The order of operations is the safety property: precheck, check that the
/// archive is the one read, write a temp, verify the temp, snapshot the
/// original, check that it is still there, rename. The snapshot comes *after*
/// verification so a doomed repack doesn't fill the graveyard, and *before* the
/// rename so there is never a moment where neither copy is intact.
pub fn repack(
    index: &ArchiveIndex,
    steps: &[RepackStep],
    staging_root: &Path,
    opts: &RepackOptions,
) -> Result<RepackReport> {
    // The file the bytes live in — the staged copy for a nested archive, whose
    // address names a member of the archive above it.
    let archive = &match &index.source {
        // A link there leads out of the archive it is a member of: what is
        // written takes its place. One on disk has its own path here, once a
        // write has read it again.
        Some(staged) if *staged != index.archive => staged.clone(),
        _ => followed(&index.archive),
    };
    let parent = archive
        .parent()
        .filter(|p| !p.is_empty())
        .unwrap_or(Path::new("."));

    if let Some(free) = read::available_space(parent)
        && free < index.compressed_size.saturating_add(opts.free_space_margin)
    {
        bail!(
            "{} free where the archive lives — not enough room to write it safely",
            crate::fs::ops::format_size(free)
        );
    }

    let original = Original::opened(archive).map_err(|e| {
        if is_gone(&e) {
            anyhow::anyhow!("{MOVED} (it was moved or removed)")
        } else {
            e
        }
    })?;
    // The temp file lives in the archive's own directory so the final rename
    // stays on one filesystem, where it is atomic.
    let tmp = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("staging a new {}", archive.display()))?;
    let sums = if index.format == ArchiveFormat::Zip {
        let mut src = original.zip_read_as(index)?;
        write_zip(
            index,
            &original.file,
            &mut src,
            steps,
            staging_root,
            tmp.path(),
        )?
    } else {
        original.is_as_read(index)?;
        refill_staging(index, &original.file, steps, staging_root)?;
        write_tar(index, &original.file, steps, staging_root, tmp.path())?
    };

    verify(tmp.path(), index, steps, opts.verify_budget)
        .with_context(|| format!("verifying the new {}", archive.display()))?;

    let snapshot = if opts.snapshot_original {
        crate::state::graveyard::Graveyard::write_entry(archive)
            .map(|entry| entry.filename)
            .map_err(|e| anyhow::anyhow!("snapshotting the original failed: {e}"))
            .map(Some)?
    } else {
        None
    };

    #[cfg(test)]
    PACKED.with(|run| run.take().map(|run| run()));

    let bytes = std::fs::metadata(tmp.path()).map_or(0, |m| m.len());
    as_the_old_one(&original.file, tmp.as_file())
        .with_context(|| format!("giving the new {} the old one's mode", archive.display()))?;
    // `persist` is the rename. Until this line the original is untouched.
    original.is_still_at(archive, index)?;
    tmp.persist(archive)
        .map_err(|e| e.error)
        .with_context(|| format!("replacing {}", archive.display()))?;

    Ok(RepackReport {
        members: steps.len(),
        bytes,
        snapshot,
        sums,
    })
}

/// Give `new`, which only its writer can read, the mode of `old`, and its owner
/// and group where that is allowed.
fn as_the_old_one(old: &File, new: &File) -> Result<()> {
    let was = old.metadata()?;
    let now = new.metadata()?;
    if (now.uid(), now.gid()) != (was.uid(), was.gid())
        && fchown(new, Some(was.uid()), Some(was.gid())).is_err()
    {
        let _ = fchown(new, None, Some(was.gid()));
    }
    let mode = mode_for(was.mode() & 0o777, new.metadata()?.gid() == was.gid());
    if now.mode() & 0o777 != mode {
        new.set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

/// Where the archive at `archive` is: a link to it stays one, and what it leads to
/// is written.
fn followed(archive: &Path) -> PathBuf {
    let linked = std::fs::symlink_metadata(archive).is_ok_and(|md| md.is_symlink());
    let to = linked
        .then(|| std::fs::canonicalize(archive).ok())
        .flatten();
    to.unwrap_or_else(|| archive.to_path_buf())
}

/// The SHA-256 of the bytes a write took for a member from its staged copy, by
/// the member's path in the written archive: a link's target, and nothing for a
/// folder.
pub type Sums = std::collections::HashMap<String, Vec<u8>>;

/// What [`Sums`] has for the staged copy `staged` as it is now; `None` when it
/// can't be read.
pub fn sum_at(staged: &Path) -> Option<Vec<u8>> {
    let found = private::look(staged).ok()?;
    if found.is_dir() {
        return Some(Vec::new());
    }
    if found.is_link() {
        return private::read_link(staged).ok().map(|to| link_sum(&to));
    }
    read::print::Printing::new(private::open_member(staged).ok()?)
        .print()
        .ok()
}

fn link_sum(target: &Path) -> Vec<u8> {
    read::print::of(target.as_os_str().as_encoded_bytes())
}

#[cfg(test)]
thread_local! {
    static PACKED: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
    static LOOKED: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

/// Have this thread's next write run `then` once the new archive is packed,
/// just before it takes the old one's place.
#[cfg(test)]
pub fn once_packed(then: impl FnOnce() + 'static) {
    PACKED.set(Some(Box::new(then)));
}

/// The same once that write has opened the archive for its last look, before
/// it says what is in it.
#[cfg(test)]
pub fn once_looked(then: impl FnOnce() + 'static) {
    LOOKED.set(Some(Box::new(then)));
}

/// Put back the staged copies `steps` carry across that are gone.
///
/// A streamed archive's untouched members are carried across *from staging*,
/// which is a cache: something outside spyc can remove a file from it, and then
/// the archive could never be written again. The container still holds those
/// bytes, so refill what's gone before writing — never overwriting a staged copy
/// that's there, since an edited one is the change being written, and never one
/// of a member the write leaves out: a file there would be a save of it.
fn refill_staging(
    index: &ArchiveIndex,
    original: &File,
    steps: &[RepackStep],
    staging_root: &Path,
) -> Result<()> {
    let missing = steps.iter().filter_map(|step| match &step.source {
        StepSource::Archived { inner } => index.get(inner).filter(|entry| {
            matches!(entry.locator, Locator::Staged)
                && !staging_root.join(entry.staging_rel()).exists()
        }),
        StepSource::Staging { .. } => None,
    });
    let missing: std::collections::HashSet<&str> = missing.map(|e| e.inner.as_str()).collect();
    if !missing.is_empty() {
        read::restage_missing(
            index.source(),
            original,
            index,
            staging_root,
            |inner| missing.contains(inner),
            members_of(index).saturating_add(1024),
        )
        .context("refilling the staging tree from the archive")?;
    }
    Ok(())
}

/// The most bytes of a changed member that a zip's write makes in memory.
const SMALL: u64 = 1 << 20;

fn write_zip(
    index: &ArchiveIndex,
    original: &File,
    src: &mut zip::ZipArchive<impl Read + Seek>,
    steps: &[RepackStep],
    staging_root: &Path,
    dest: &Path,
) -> Result<Sums> {
    let parts = ZipParts::of(original, src)?;
    parts.check(members_of(index))?;
    let (placed, new) = by_place(index, steps)?;
    let mut members: Vec<(usize, Option<(&IndexEntry, &RepackStep)>)> =
        index.carried.iter().map(|&pos| (pos, None)).collect();
    for (entry, step) in placed.into_values() {
        let Locator::Zip { index: pos } = entry.locator else {
            bail!("{} is not a zip member", entry.inner);
        };
        members.push((pos, Some((entry, step))));
    }
    // In the zip's own order, which some formats go by: an `.epub` starts with
    // its `mimetype`, a `.jar` with its manifest.
    members.sort_unstable_by_key(|(pos, _)| *pos);

    let out_file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(dest)
        .with_context(|| format!("writing {}", dest.display()))?;
    let mut zip = NewZip::new(out_file);
    let mut sums = Sums::new();
    for (pos, member) in members {
        let Some((entry, step)) = member else {
            zip.carry(original, &parts, pos, None)?;
            continue;
        };
        if let StepSource::Staging { rel, mode } = &step.source {
            let name = tar_parts::named_like(src.by_index_raw(pos)?.name_raw(), &step.out);
            let staged = staging_root.join(rel);
            let mut sum = Vec::new();
            if private::look(&staged).is_ok_and(|md| md.len() <= SMALL) {
                zip.add_small(|zip| {
                    sum = write_from_staging_zip(zip, &staged, &name, *mode)?;
                    Ok(())
                })?;
            } else {
                zip = zip.with_new(|zip| {
                    sum = write_from_staging_zip(zip, &staged, &name, *mode)?;
                    Ok(())
                })?;
            }
            sums.insert(step.out.clone(), sum);
            continue;
        }
        let renamed = if step.out == entry.inner {
            None
        } else {
            let old = src.by_index_raw(pos)?;
            let mut name = tar_parts::named_like(old.name_raw(), &step.out);
            if entry.kind == ArchiveEntryKind::Dir {
                name.push('/');
            }
            let comment = old.comment().to_string();
            Some(Renamed { name, comment })
        };
        zip.carry(original, &parts, pos, renamed.as_ref())?;
    }
    if !new.is_empty() {
        zip = zip.with_new(|zip| {
            for (step, rel, mode) in new {
                let name = new_name(index, &step.out);
                let sum = write_from_staging_zip(zip, &staging_root.join(rel), &name, mode)?;
                sums.insert(step.out.clone(), sum);
            }
            Ok(())
        })?;
    }
    zip.finish(src.comment(), &parts)?;
    Ok(sums)
}

/// How many members of the archive a write by `index` knows of, spyc's own
/// directories left out.
fn members_of(index: &ArchiveIndex) -> usize {
    let entries = index.entries.iter();
    entries.filter(|e| e.locator != Locator::Implied).count() + index.carried.len()
}

/// The steps that write a member of the archive, by its name there, and the
/// others, each with its staged copy and its mode.
type ByPlace<'a> = (
    HashMap<&'a str, (&'a IndexEntry, &'a RepackStep)>,
    Vec<(&'a RepackStep, &'a Path, Option<u32>)>,
);

/// Tell the `steps` that write a member of the archive, which stays in its place,
/// from those that add one after the others. The staged copy of a file brought in
/// can be where that of a renamed member would be.
fn by_place<'a>(index: &'a ArchiveIndex, steps: &'a [RepackStep]) -> Result<ByPlace<'a>> {
    let mut placed = HashMap::new();
    let mut new = Vec::new();
    for step in steps {
        let (inner, staged) = match &step.source {
            StepSource::Archived { inner } => (Some(inner.as_str()), None),
            StepSource::Staging { rel, mode } => {
                (inner_of_staged(rel).to_str(), Some((rel.as_path(), *mode)))
            }
        };
        let entry = inner.and_then(|inner| index.get(inner)).filter(|entry| {
            entry.locator != Locator::Implied
                && staged.is_none_or(|(rel, _)| entry.staging_rel() == rel)
                && !placed.contains_key(entry.inner.as_str())
        });
        match (entry, staged) {
            (Some(entry), _) => {
                placed.insert(entry.inner.as_str(), (entry, step));
            }
            (None, Some((rel, mode))) => new.push((step, rel, mode)),
            (None, None) => bail!("{} vanished from the index", step.out),
        }
    }
    Ok((placed, new))
}

/// The name in the archive of the new member `out`: the way the others are named.
fn new_name(index: &ArchiveIndex, out: &str) -> String {
    format!("{}{out}", if index.dotted { "./" } else { "" })
}

/// Write the staged copy `staged` as `name`, and return what [`Sums`] has for it.
fn write_from_staging_zip<W: Write + Seek>(
    out: &mut zip::ZipWriter<W>,
    staged: &Path,
    name: &str,
    archived_mode: Option<u32>,
) -> Result<Vec<u8>> {
    // Each staged copy is looked at and read through the held state root,
    // never by its path.
    let md = private::look(staged).with_context(|| format!("reading {}", staged.display()))?;
    let opts = zip::write::SimpleFileOptions::default()
        .unix_permissions(archived_mode.unwrap_or_else(|| md.mode() & 0o777));
    if md.is_dir() {
        out.add_directory(name, opts)?;
        return Ok(Vec::new());
    }
    if md.is_link() {
        let target = private::read_link(staged)?;
        out.add_symlink(name, target.to_string_lossy().as_ref(), opts)?;
        return Ok(link_sum(&target));
    }
    out.start_file(name, opts)?;
    let f =
        private::open_member(staged).with_context(|| format!("reading {}", staged.display()))?;
    let mut f = read::print::Printing::new(f);
    std::io::copy(&mut f, out).with_context(|| format!("copying {}", staged.display()))?;
    Ok(f.print()?)
}

fn write_tar(
    index: &ArchiveIndex,
    original: &File,
    steps: &[RepackStep],
    staging_root: &Path,
    dest: &Path,
) -> Result<Sums> {
    let mut sums = Sums::new();
    let out_file = File::create(dest).with_context(|| format!("writing {}", dest.display()))?;
    let sink: Box<dyn Write> = match index.format {
        ArchiveFormat::Tar => Box::new(BufWriter::new(out_file)),
        ArchiveFormat::TarGz => Box::new(gzip::like(original, BufWriter::new(out_file))?),
        ArchiveFormat::TarZst => {
            Box::new(zstd::stream::write::Encoder::new(BufWriter::new(out_file), 0)?.auto_finish())
        }
        ArchiveFormat::Zip => bail!("a zip is not written as a tar"),
    };
    // It ends the tar; every member is written past it.
    let mut builder = tar::Builder::new(sink);
    let to = builder.get_mut();
    let (placed, new) = by_place(index, steps)?;
    write_tar_members(index, original, placed, staging_root, to, &mut sums)?;
    for (step, rel, mode) in new {
        let name = new_name(index, &step.out);
        let sum = write_from_staging_tar(to, &staging_root.join(rel), &name, mode)?;
        sums.insert(step.out.clone(), sum);
    }
    builder.into_inner()?.flush()?;
    Ok(sums)
}

/// Write the members the steps `placed` are of, in the order the tar `original`
/// has them. One carried across has the blocks of its headers, and its data. A
/// streamed mount extracted everything, and there the data is the staged copy's.
fn write_tar_members(
    index: &ArchiveIndex,
    mut original: &File,
    mut placed: HashMap<&str, (&IndexEntry, &RepackStep)>,
    staging_root: &Path,
    to: &mut impl Write,
    sums: &mut Sums,
) -> Result<()> {
    original.seek(SeekFrom::Start(0))?;
    let from = BufReader::new(original);
    let from: Box<dyn Read> = if index.format.is_seekable() {
        Box::new(from)
    } else {
        read::decompressed(from, index.format)?
    };
    let mut members = 0;
    let whole = tar_parts::each_member(from, |headers, member| {
        let at = members;
        members += 1;
        let size = member.size();
        if index.carried.binary_search(&at).is_ok() {
            return tar_parts::write_as_stored(to, headers, member, size);
        }
        let facts = &mut IndexFacts::default();
        let (name, _) = read::tar_draft(member, Locator::Staged, facts);
        let inner = normalize(&name).ok().map(|name| name.inner);
        let entry = (inner.and_then(|inner| index.get(&inner))).context(UNLISTED)?;
        let Some((_, step)) = placed.remove(entry.inner.as_str()) else {
            return Ok(());
        };
        let out = &step.out;
        let name = tar_parts::named_like(&member.path_bytes(), out);
        if let StepSource::Staging { rel, mode } = &step.source {
            let sum = write_from_staging_tar(to, &staging_root.join(rel), &name, *mode)?;
            sums.insert(out.clone(), sum);
            return Ok(());
        }
        let staged = (entry.kind == ArchiveEntryKind::File && entry.locator == Locator::Staged)
            .then(|| staged_bytes(&staging_root.join(entry.staging_rel()), &entry.inner))
            .transpose()?;
        if let Some(bytes) = &staged {
            sums.insert(out.clone(), read::print::of(bytes));
        }
        match staged {
            Some(bytes) if *out == entry.inner && bytes.len() as u64 == size => {
                tar_parts::write_as_stored(to, headers, &mut &*bytes, size)
            }
            None if *out == entry.inner => tar_parts::write_as_stored(to, headers, member, size),
            staged => {
                // A folder of the v7 format is one by the `/` after its name.
                let slash = if member.path_bytes().ends_with(b"/") {
                    "/"
                } else {
                    ""
                };
                tar_parts::write_renamed(to, member, &format!("{name}{slash}"), staged.as_deref())
            }
        }
    })?;
    if !whole || !placed.is_empty() || members != members_of(index) {
        bail!(UNLISTED);
    }
    Ok(())
}

/// What a write says that would drop something no index told of.
const UNLISTED: &str = "it holds more than spyc lists, which a write would drop";

fn staged_bytes(staged: &Path, inner: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    private::open_member(staged)
        .and_then(|mut f| f.read_to_end(&mut bytes))
        .with_context(|| format!("reading staged {inner}"))?;
    Ok(bytes)
}

/// Write the staged copy `staged` as `name`, and return what [`Sums`] has for it.
fn write_from_staging_tar(
    to: &mut impl Write,
    staged: &Path,
    name: &str,
    archived_mode: Option<u32>,
) -> Result<Vec<u8>> {
    let md = private::look(staged).with_context(|| format!("reading {}", staged.display()))?;
    let mode = archived_mode.unwrap_or_else(|| md.mode()) & 0o777;
    let name = name.as_bytes();
    let mut header = tar::Header::new_gnu();
    header.set_mode(mode);
    if md.is_link() {
        let target = private::read_link(staged)?;
        header.set_entry_type(tar::EntryType::Symlink);
        let link = Some(target.as_os_str().as_encoded_bytes());
        tar_parts::write_named(to, header, name, link, &mut std::io::empty(), 0)?;
        return Ok(link_sum(&target));
    }
    if md.is_dir() {
        header.set_entry_type(tar::EntryType::Directory);
        tar_parts::write_named(to, header, name, None, &mut std::io::empty(), 0)?;
        return Ok(Vec::new());
    }
    let f =
        private::open_member(staged).with_context(|| format!("reading {}", staged.display()))?;
    let md = f.metadata()?;
    header.set_metadata(&md);
    dates::set_in_tar(&mut header, md.mtime());
    // The one field that must not come off the staged copy, which is spyc's
    // cache.
    header.set_mode(mode);
    let mut f = read::print::Printing::new(f);
    tar_parts::write_named(to, header, name, None, &mut f, md.len())
        .with_context(|| format!("copying {}", staged.display()))?;
    Ok(f.print()?)
}

/// Read the archive we just wrote and check it holds exactly what was planned.
///
/// This is what makes the write trustworthy rather than hopeful: a truncated
/// stream, a member that failed to compress, or a name the writer mangled all
/// show up here — while the original is still in place and the temp file is still
/// just a temp file.
fn verify(written: &Path, was: &ArchiveIndex, steps: &[RepackStep], budget: u64) -> Result<()> {
    let format = was.format;
    let cap = (steps.len() + was.carried.len()).saturating_add(1024);
    let indexed = if format.is_seekable() {
        read::index_seekable(written, format, cap)?
    } else {
        // A compressed tar can only be read by streaming it, and verification has
        // to read it anyway; extract to a throwaway directory that is dropped with
        // the guard. Bounded by the configured budget rather than `u64::MAX` —
        // this is a second full copy of the expanded tree, and the knob the user
        // set to bound exactly that should not be ignored on the way out.
        let scratch = crate::state::private::temp_dir("spyc-verify-")?;
        read::stream_mount(
            written,
            format,
            scratch.path(),
            budget,
            cap,
            &std::sync::atomic::AtomicBool::new(false),
        )?
    };

    if indexed.index.carried.len() != was.carried.len() {
        bail!("the written archive doesn't have what spyc doesn't list of the old one");
    }
    let mut expected: Vec<&str> = steps.iter().map(|s| s.out.as_str()).collect();
    expected.sort_unstable();
    let mut actual: Vec<&str> = indexed
        .index
        .entries
        .iter()
        .filter(|e| e.locator != Locator::Implied)
        .map(|e| e.inner.as_str())
        .collect();
    actual.sort_unstable();

    if expected != actual {
        let missing: Vec<&&str> = expected.iter().filter(|n| !actual.contains(n)).collect();
        let extra: Vec<&&str> = actual.iter().filter(|n| !expected.contains(n)).collect();
        bail!(
            "the written archive doesn't match the plan — {} missing {missing:?}, {} unexpected {extra:?}",
            missing.len(),
            extra.len(),
        );
    }
    Ok(())
}

/// Absolute staging path for one plan step, for the callers that need to check a
/// step's source before running a repack.
pub fn staged_path(staging_root: &Path, step: &RepackStep) -> Option<PathBuf> {
    match &step.source {
        StepSource::Staging { rel, .. } => Some(staging_root.join(rel)),
        StepSource::Archived { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::journal::{Journal, StagedStats, plan_repack};
    use crate::archive::read::print::Origin;

    fn opts() -> RepackOptions {
        RepackOptions {
            snapshot_original: false,
            free_space_margin: 0,
            verify_budget: u64::MAX,
        }
    }

    /// The members of a group the archive wasn't open to read and change nothing
    /// that not everyone may.
    #[test]
    fn a_file_of_another_group_is_open_to_it_only_as_to_anyone() {
        for (was, other) in [
            (0o644, 0o644),
            (0o664, 0o644),
            (0o640, 0o600),
            (0o660, 0o600),
            (0o600, 0o600),
            (0o755, 0o755),
            (0o606, 0o606),
        ] {
            assert_eq!(mode_for(was, true), was, "{was:o}, the same group");
            assert_eq!(mode_for(was, false), other, "{was:o}, another group");
        }
    }

    fn zip_at(path: &Path, members: &[(&str, &[u8], u32)]) {
        let file = File::create(path).unwrap();
        let mut w = zip::ZipWriter::new(file);
        for (name, data, mode) in members {
            let o = zip::write::SimpleFileOptions::default().unix_permissions(*mode);
            if name.ends_with('/') {
                w.add_directory(*name, o).unwrap();
            } else {
                w.start_file(*name, o).unwrap();
                w.write_all(data).unwrap();
            }
        }
        w.finish().unwrap();
    }

    fn tar_at(path: &Path, members: &[(&str, &[u8], u32)], format: ArchiveFormat) {
        let file = File::create(path).unwrap();
        let sink: Box<dyn Write> = match format {
            ArchiveFormat::Tar => Box::new(file),
            ArchiveFormat::TarGz => Box::new(flate2::write::GzEncoder::new(
                file,
                flate2::Compression::default(),
            )),
            ArchiveFormat::TarZst => Box::new(
                zstd::stream::write::Encoder::new(file, 0)
                    .unwrap()
                    .auto_finish(),
            ),
            ArchiveFormat::Zip => unreachable!(),
        };
        let mut b = tar::Builder::new(sink);
        for (name, data, mode) in members {
            let mut h = tar::Header::new_gnu();
            // A trailing `/` makes it an explicit directory entry, which is what
            // `tar czf` on a tree writes — and what nothing here used to cover.
            let dir = name.ends_with('/');
            h.set_size(if dir { 0 } else { data.len() as u64 });
            h.set_mode(*mode);
            h.set_mtime(1_700_000_000);
            h.set_entry_type(if dir {
                tar::EntryType::Directory
            } else {
                tar::EntryType::Regular
            });
            b.append_data(&mut h, name, *data).unwrap();
        }
        b.into_inner().unwrap();
    }

    /// Read an archive back as `(name, bytes)` pairs, whatever its format.
    fn contents(archive: &Path) -> Vec<(String, Vec<u8>)> {
        let format = crate::archive::detect_at(archive).expect("still an archive");
        let scratch = tempfile::tempdir().unwrap();
        let indexed = if format.is_seekable() {
            read::index_seekable(archive, format, 1000).unwrap()
        } else {
            read::stream_mount(
                archive,
                format,
                scratch.path(),
                u64::MAX,
                1000,
                &std::sync::atomic::AtomicBool::new(false),
            )
            .unwrap()
        };
        let mut out = Vec::new();
        for entry in &indexed.index.entries {
            if entry.locator == Locator::Implied || entry.kind == ArchiveEntryKind::Dir {
                continue;
            }
            let bytes = read::materialize(&mut Origin::of(&indexed.index), entry, scratch.path())
                .ok()
                .and_then(|p| std::fs::read(p).ok())
                .unwrap_or_default();
            out.push((entry.inner.clone(), bytes));
        }
        out.sort();
        out
    }

    // --- zip ---

    /// The base case that everything else rests on: a repack with no changes
    /// produces an archive holding exactly what the original did.
    #[test]
    fn repacking_an_unchanged_zip_preserves_every_member() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.zip");
        zip_at(
            &archive,
            &[
                ("a.txt", b"alpha", 0o644),
                ("d/b.txt", b"beta", 0o644),
                ("run.sh", b"#!/bin/sh\n", 0o755),
            ],
        );
        let before = contents(&archive);
        let indexed = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();
        let steps = plan_repack(
            &indexed.index,
            &Journal::default(),
            &StagedStats::new(),
            &StagedStats::new(),
        );

        let report = repack(&indexed.index, &steps, &tmp.path().join("staging"), &opts()).unwrap();

        assert_eq!(report.members, steps.len());
        assert_eq!(contents(&archive), before);
    }

    #[cfg(unix)]
    #[test]
    fn a_repack_preserves_the_executable_bit() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.zip");
        zip_at(&archive, &[("run.sh", b"#!/bin/sh\n", 0o755)]);
        let indexed = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();
        let steps = plan_repack(
            &indexed.index,
            &Journal::default(),
            &StagedStats::new(),
            &StagedStats::new(),
        );
        repack(&indexed.index, &steps, &tmp.path().join("staging"), &opts()).unwrap();

        let staging = tmp.path().join("check");
        let after = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();
        let entry = after.index.get("run.sh").unwrap();
        let real = read::materialize(&mut Origin::of(&after.index), entry, &staging).unwrap();
        let mode = std::fs::metadata(real).unwrap().permissions().mode();
        assert!(mode & 0o111 != 0, "mode {mode:o} lost the executable bit");
    }

    #[test]
    fn deleting_a_member_removes_it_and_leaves_the_rest() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.zip");
        zip_at(
            &archive,
            &[("keep.txt", b"keep", 0o644), ("drop.txt", b"drop", 0o644)],
        );
        let indexed = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();
        let mut journal = Journal::default();
        journal.delete("drop.txt");
        let steps = plan_repack(
            &indexed.index,
            &journal,
            &StagedStats::new(),
            &StagedStats::new(),
        );

        repack(&indexed.index, &steps, &tmp.path().join("staging"), &opts()).unwrap();

        assert_eq!(
            contents(&archive),
            [("keep.txt".to_string(), b"keep".to_vec())]
        );
    }

    #[test]
    fn a_renamed_member_keeps_its_bytes_under_the_new_name() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.zip");
        zip_at(&archive, &[("src/main.rs", b"fn main() {}", 0o644)]);
        let indexed = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();
        let mut journal = Journal::default();
        journal.rename("src", "source");
        let steps = plan_repack(
            &indexed.index,
            &journal,
            &StagedStats::new(),
            &StagedStats::new(),
        );

        repack(&indexed.index, &steps, &tmp.path().join("staging"), &opts()).unwrap();

        assert_eq!(
            contents(&archive),
            [("source/main.rs".to_string(), b"fn main() {}".to_vec())]
        );
    }

    #[test]
    fn an_edited_member_is_written_back_from_staging() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.zip");
        let staging = tmp.path().join("staging");
        zip_at(&archive, &[("a.txt", b"original", 0o644)]);
        let indexed = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();

        // Extract, then edit the staged copy the way an editor would.
        let entry = indexed.index.get("a.txt").unwrap();
        let real = read::materialize(&mut Origin::of(&indexed.index), entry, &staging).unwrap();
        std::fs::write(&real, b"edited by the user").unwrap();

        let mut journal = Journal::default();
        journal.replace("a.txt");
        let steps = plan_repack(
            &indexed.index,
            &journal,
            &StagedStats::new(),
            &StagedStats::new(),
        );
        repack(&indexed.index, &steps, &staging, &opts()).unwrap();

        assert_eq!(
            contents(&archive),
            [("a.txt".to_string(), b"edited by the user".to_vec())]
        );
    }

    /// Editing a member changes its bytes, not its permissions — `:chmod` inside
    /// a mount is refused precisely because the archive owns them.
    ///
    /// The staged copy's mode is spyc's (owner-rw, so a repack can overwrite it),
    /// so reading it back at write time publishes spyc's cache policy into the
    /// user's archive: a `0o444` member came out `0o644`, and the only way to
    /// trigger it was to edit the member — i.e. exactly when the user was least
    /// looking at its permissions.
    #[test]
    fn editing_a_read_only_member_does_not_widen_its_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.zip");
        let staging = tmp.path().join("staging");
        zip_at(&archive, &[("locked.txt", b"original", 0o444)]);
        let indexed = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();

        let entry = indexed.index.get("locked.txt").unwrap();
        let real = read::materialize(&mut Origin::of(&indexed.index), entry, &staging).unwrap();
        std::fs::write(&real, b"edited by the user").unwrap();

        let mut journal = Journal::default();
        journal.replace("locked.txt");
        let steps = plan_repack(
            &indexed.index,
            &journal,
            &StagedStats::new(),
            &StagedStats::new(),
        );
        repack(&indexed.index, &steps, &staging, &opts()).unwrap();

        let reread = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();
        let mode = reread
            .index
            .get("locked.txt")
            .expect("still a member")
            .mode
            .expect("zip carries a unix mode");
        assert_eq!(mode & 0o777, 0o444, "rewritten as {:o}", mode & 0o777);
    }

    #[test]
    fn an_added_file_lands_in_the_archive() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.zip");
        let staging = tmp.path().join("staging");
        zip_at(&archive, &[("a.txt", b"alpha", 0o644)]);
        std::fs::create_dir_all(staging.join("docs")).unwrap();
        std::fs::write(staging.join("docs/notes.md"), b"# notes").unwrap();

        let indexed = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();
        let mut journal = Journal::default();
        journal.add("docs/notes.md");
        let steps = plan_repack(
            &indexed.index,
            &journal,
            &StagedStats::new(),
            &StagedStats::new(),
        );

        repack(&indexed.index, &steps, &staging, &opts()).unwrap();

        assert_eq!(
            contents(&archive),
            [
                ("a.txt".to_string(), b"alpha".to_vec()),
                ("docs/notes.md".to_string(), b"# notes".to_vec()),
            ]
        );
    }

    // --- tar ---

    #[test]
    fn a_tar_round_trips_through_a_repack() {
        for format in [
            ArchiveFormat::Tar,
            ArchiveFormat::TarGz,
            ArchiveFormat::TarZst,
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let name = match format {
                ArchiveFormat::Tar => "pkg.tar",
                ArchiveFormat::TarGz => "pkg.tar.gz",
                _ => "pkg.tar.zst",
            };
            let archive = tmp.path().join(name);
            let staging = tmp.path().join("staging");
            tar_at(
                &archive,
                &[("a.txt", b"alpha", 0o644), ("d/b.txt", b"beta", 0o600)],
                format,
            );

            // A compressed tar mounts by extracting, which is also what gives its
            // members their `Staged` locators.
            let indexed = if format.is_seekable() {
                read::index_seekable(&archive, format, 1000).unwrap()
            } else {
                read::stream_mount(
                    &archive,
                    format,
                    &staging,
                    u64::MAX,
                    1000,
                    &std::sync::atomic::AtomicBool::new(false),
                )
                .unwrap()
            };
            let mut journal = Journal::default();
            journal.delete("a.txt");
            let steps = plan_repack(
                &indexed.index,
                &journal,
                &StagedStats::new(),
                &StagedStats::new(),
            );

            repack(&indexed.index, &steps, &staging, &opts()).unwrap();

            assert_eq!(
                contents(&archive),
                [("d/b.txt".to_string(), b"beta".to_vec())],
                "{name}"
            );
        }
    }

    /// A streamed mount gives *every* member a `Staged` locator — directory
    /// entries included — and an untouched member was read as bytes to carry it
    /// across. On a directory that is `Is a directory (os error 21)`, so a
    /// `.tar.gz` of a real tree (which always has explicit directory entries)
    /// could never be written back at all.
    #[test]
    fn a_streamed_tar_with_directory_entries_writes_back() {
        for format in [ArchiveFormat::TarGz, ArchiveFormat::TarZst] {
            let tmp = tempfile::tempdir().unwrap();
            // Named for its format: `detect_at` cross-checks magic against the
            // name, so a zstd body called `.tar.gz` reads as neither.
            let archive = tmp.path().join(match format {
                ArchiveFormat::TarZst => "pkg.tar.zst",
                _ => "pkg.tar.gz",
            });
            let staging = tmp.path().join("staging");
            tar_at(
                &archive,
                &[
                    ("pkg/", b"", 0o755),
                    ("pkg/a.txt", b"alpha", 0o644),
                    ("pkg/sub/", b"", 0o755),
                    ("pkg/sub/b.txt", b"beta", 0o644),
                ],
                format,
            );
            let indexed = read::stream_mount(
                &archive,
                format,
                &staging,
                u64::MAX,
                1000,
                &std::sync::atomic::AtomicBool::new(false),
            )
            .unwrap();
            let mut journal = Journal::default();
            journal.delete("pkg/a.txt");
            let steps = plan_repack(
                &indexed.index,
                &journal,
                &StagedStats::new(),
                &StagedStats::new(),
            );

            repack(&indexed.index, &steps, &staging, &opts()).expect("{format:?} must write");

            // The surviving file is intact and the directories came across as
            // directories rather than failing the write.
            let after = contents(&archive);
            assert!(
                after.contains(&("pkg/sub/b.txt".to_string(), b"beta".to_vec())),
                "{format:?}: {after:?}"
            );
            assert!(
                !after.iter().any(|(n, _)| n == "pkg/a.txt"),
                "{format:?}: the delete applied"
            );
            // Streamed, not `index_seekable`: pointed at a compressed tar that
            // reader finds no headers and hands back an *empty* index rather than
            // an error, which would make this assertion vacuous.
            let reindexed = read::stream_mount(
                &archive,
                format,
                &tmp.path().join("check"),
                u64::MAX,
                1000,
                &std::sync::atomic::AtomicBool::new(false),
            )
            .unwrap();
            let dir = reindexed
                .index
                .get("pkg/sub")
                .expect("the directory is in the rewritten archive");
            assert_eq!(
                dir.kind,
                crate::archive::index::ArchiveEntryKind::Dir,
                "{format:?}: and still a directory"
            );
        }
    }

    /// Staging is a cache: something outside spyc can remove a member spyc
    /// extracted. Observed on a real archive — a daemon reaped ~100 macOS
    /// AppleDouble (`._*`) files out of `~/.local/state`, and the write then
    /// refused with `No such file or directory`, permanently.
    #[test]
    fn a_repack_refills_staging_that_lost_a_member() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.tar.gz");
        let staging = tmp.path().join("staging");
        tar_at(
            &archive,
            &[
                ("keep.txt", b"kept", 0o644),
                ("gone.txt", b"recovered", 0o644),
                ("drop.txt", b"dropped", 0o644),
            ],
            ArchiveFormat::TarGz,
        );
        let indexed = read::stream_mount(
            &archive,
            ArchiveFormat::TarGz,
            &staging,
            u64::MAX,
            1000,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();

        // Something else removes a staged member spyc isn't changing.
        std::fs::remove_file(staging.join("gone.txt")).unwrap();

        let mut journal = Journal::default();
        journal.delete("drop.txt");
        let steps = plan_repack(
            &indexed.index,
            &journal,
            &StagedStats::new(),
            &StagedStats::new(),
        );
        repack(&indexed.index, &steps, &staging, &opts()).expect("writes rather than refusing");

        let after = contents(&archive);
        assert!(
            after.contains(&("gone.txt".to_string(), b"recovered".to_vec())),
            "the lost member came back out of the archive: {after:?}"
        );
        assert!(
            after.contains(&("keep.txt".to_string(), b"kept".to_vec())),
            "{after:?}"
        );
        assert!(
            !after.iter().any(|(n, _)| n == "drop.txt"),
            "and the delete still applied"
        );
    }

    /// A member spyc refused to create on disk still has to come back.
    ///
    /// `assess` lets an archive containing an escaping symlink stay `ReadWrite`,
    /// and that is only defensible because the repack rebuilds the link from the
    /// **index** — which never lost it — rather than from the staging tree, where
    /// it was deliberately never created. Nothing tested that, so the exemption
    /// rested entirely on a reading of the code: a later change routing the
    /// symlink branch through `symlink_metadata` (as the mode already is, for
    /// staged members) would drop the link silently and turn the `ReadWrite`
    /// verdict into data loss.
    #[cfg(unix)]
    #[test]
    fn an_escaping_link_survives_a_repack_it_was_never_extracted_for() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("links.tar.gz");
        let staging = tmp.path().join("staging");
        {
            let enc = flate2::write::GzEncoder::new(
                File::create(&archive).unwrap(),
                flate2::Compression::default(),
            );
            let mut b = tar::Builder::new(enc);
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            h.set_mode(0o777);
            b.append_link(&mut h, "escape", "../../../etc/passwd")
                .unwrap();
            let mut h2 = tar::Header::new_gnu();
            h2.set_size(4);
            h2.set_mode(0o644);
            b.append_data(&mut h2, "drop.txt", &b"gone"[..]).unwrap();
            b.into_inner().unwrap().finish().unwrap();
        }
        let indexed = read::stream_mount(
            &archive,
            ArchiveFormat::TarGz,
            &staging,
            u64::MAX,
            1000,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();

        // The premises, so this can't pass for the wrong reason.
        assert_eq!(indexed.facts.escaping_links, 1, "the link was refused");
        assert!(
            !staging.join("escape").exists(),
            "and really is absent from staging"
        );
        assert_eq!(
            crate::archive::scan::assess(&indexed.facts, ArchiveFormat::TarGz),
            crate::archive::scan::Capability::ReadWrite,
            "an escaping link does not demote the mount — this test is why"
        );

        // Write something else, so the link is a member carried across untouched.
        let mut journal = Journal::default();
        journal.delete("drop.txt");
        let steps = plan_repack(
            &indexed.index,
            &journal,
            &StagedStats::new(),
            &StagedStats::new(),
        );
        repack(&indexed.index, &steps, &staging, &opts()).unwrap();

        let after = read::stream_mount(
            &archive,
            ArchiveFormat::TarGz,
            &tmp.path().join("staging2"),
            u64::MAX,
            1000,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
        let link = after
            .index
            .get("escape")
            .expect("the link is still a member");
        assert_eq!(link.kind, ArchiveEntryKind::Symlink);
        assert_eq!(
            link.link_target.as_deref(),
            Some("../../../etc/passwd"),
            "and points where it always did"
        );
    }

    /// The refill must not undo the change being written: an edited staged copy is
    /// the pending change, so a member that IS there is left alone.
    #[test]
    fn refilling_staging_never_overwrites_an_edited_member() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.tar.gz");
        let staging = tmp.path().join("staging");
        tar_at(
            &archive,
            &[
                ("edited.txt", b"from the archive", 0o644),
                ("gone.txt", b"recovered", 0o644),
            ],
            ArchiveFormat::TarGz,
        );
        let indexed = read::stream_mount(
            &archive,
            ArchiveFormat::TarGz,
            &staging,
            u64::MAX,
            1000,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();

        // One member edited in staging, another lost from it — so the refill runs
        // in the same repack that carries the edit.
        std::fs::write(staging.join("edited.txt"), b"edited by hand").unwrap();
        std::fs::remove_file(staging.join("gone.txt")).unwrap();

        let mut journal = Journal::default();
        journal.replace("edited.txt");
        let steps = plan_repack(
            &indexed.index,
            &journal,
            &StagedStats::new(),
            &StagedStats::new(),
        );
        repack(&indexed.index, &steps, &staging, &opts()).unwrap();

        let after = contents(&archive);
        assert!(
            after.contains(&("edited.txt".to_string(), b"edited by hand".to_vec())),
            "the edit survived the refill: {after:?}"
        );
        assert!(
            after.contains(&("gone.txt".to_string(), b"recovered".to_vec())),
            "and the lost member still came back: {after:?}"
        );
    }

    #[test]
    fn a_tar_repack_keeps_modes_and_mtimes() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.tar");
        tar_at(
            &archive,
            &[("run.sh", b"#!/bin/sh\n", 0o755)],
            ArchiveFormat::Tar,
        );
        let indexed = read::index_seekable(&archive, ArchiveFormat::Tar, 1000).unwrap();
        let steps = plan_repack(
            &indexed.index,
            &Journal::default(),
            &StagedStats::new(),
            &StagedStats::new(),
        );

        repack(&indexed.index, &steps, &tmp.path().join("staging"), &opts()).unwrap();

        let after = read::index_seekable(&archive, ArchiveFormat::Tar, 1000).unwrap();
        let entry = after.index.get("run.sh").unwrap();
        assert_eq!(entry.mode, Some(0o755), "mode carried across");
        assert_eq!(
            entry.mtime,
            Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)),
            "mtime carried across rather than reset to now"
        );
    }

    // --- failing safe ---

    /// The property the whole design exists for: if anything goes wrong, the
    /// original is exactly as it was. Here a plan references a staged file that
    /// isn't there, so the write fails partway.
    #[test]
    fn a_failed_repack_leaves_the_original_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.zip");
        zip_at(&archive, &[("a.txt", b"alpha", 0o644)]);
        let before = std::fs::read(&archive).unwrap();

        let indexed = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();
        let mut journal = Journal::default();
        journal.add("ghost.md"); // never staged
        let steps = plan_repack(
            &indexed.index,
            &journal,
            &StagedStats::new(),
            &StagedStats::new(),
        );

        let err = repack(&indexed.index, &steps, &tmp.path().join("staging"), &opts()).unwrap_err();
        assert!(format!("{err:#}").contains("ghost.md"), "{err:#}");
        assert_eq!(
            std::fs::read(&archive).unwrap(),
            before,
            "the original is byte-identical after a failed write"
        );
    }

    /// The write-time free-space precheck, which nothing exercised.
    ///
    /// Every other write test runs `free_space_margin: 0` against a roomy
    /// tempdir, so the condition was never once true — `&& false` in it would
    /// have failed nothing. The mount-time equivalent *is* well covered
    /// (`budget::decide_mount` takes free space as data), which is exactly what
    /// made this one look covered too.
    ///
    /// A margin larger than any disk is how the branch is reached without
    /// faking a filesystem: `available_space` reports the truth and the margin
    /// makes the truth insufficient. It also pins the saturating add — a plain
    /// `+` would wrap here and turn the refusal into a pass.
    #[test]
    fn a_write_is_refused_when_the_disk_cannot_hold_the_archive() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.zip");
        zip_at(&archive, &[("a.txt", b"alpha", 0o644)]);
        let before = std::fs::read(&archive).unwrap();

        let indexed = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();
        let mut journal = Journal::default();
        journal.delete("a.txt");
        let steps = plan_repack(
            &indexed.index,
            &journal,
            &StagedStats::new(),
            &StagedStats::new(),
        );

        let err = repack(
            &indexed.index,
            &steps,
            &tmp.path().join("staging"),
            &RepackOptions {
                snapshot_original: false,
                free_space_margin: u64::MAX,
                verify_budget: u64::MAX,
            },
        )
        .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("free"), "must name the reason: {msg}");
        assert_eq!(
            std::fs::read(&archive).unwrap(),
            before,
            "and refuse before touching the original"
        );
        assert!(
            std::fs::read_dir(tmp.path())
                .unwrap()
                .flatten()
                .all(|e| e.file_name() == "pkg.zip"),
            "leaving no temp file behind either"
        );
    }

    /// The verification re-read of a compressed tar honours the extract budget.
    ///
    /// `verify` has to stream the whole archive back out to read it at all — a
    /// second full copy of the expanded tree. It passed `u64::MAX`, so the one
    /// knob the user set to bound exactly that (`[archive] extract_budget_mb`)
    /// applied on the way in and was ignored on the way out.
    ///
    /// Refusing here is safe by construction: the refusal happens before the
    /// rename, so the original is untouched — and content that fit under the
    /// budget at mount time fits at write time, which leaves *additions* as the
    /// only way to trip it.
    #[test]
    fn the_verify_re_read_is_bounded_by_the_extract_budget() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.tar.gz");
        let staging = tmp.path().join("staging");
        tar_at(
            &archive,
            &[("big.txt", &[b'x'; 4096], 0o644), ("keep.txt", b"k", 0o644)],
            ArchiveFormat::TarGz,
        );
        let before = std::fs::read(&archive).unwrap();
        let indexed = read::stream_mount(
            &archive,
            ArchiveFormat::TarGz,
            &staging,
            u64::MAX,
            1000,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();

        let mut journal = Journal::default();
        journal.delete("keep.txt");
        let steps = plan_repack(
            &indexed.index,
            &journal,
            &StagedStats::new(),
            &StagedStats::new(),
        );
        let err = repack(
            &indexed.index,
            &steps,
            &staging,
            &RepackOptions {
                snapshot_original: false,
                free_space_margin: 0,
                verify_budget: 1024, // below the 4 KiB member
            },
        )
        .unwrap_err();

        let msg = format!("{err:#}");
        assert!(msg.contains("verifying"), "must name the stage: {msg}");
        assert_eq!(
            std::fs::read(&archive).unwrap(),
            before,
            "and a refused verification leaves the original byte-identical"
        );
    }

    /// A plan naming a member the index doesn't have fails before anything is
    /// replaced. Caught by `write_zip`'s index lookup, not by `verify` — which is
    /// what `a_write_only_verify_can_catch_leaves_the_original_alone` covers.
    #[test]
    fn a_plan_referencing_an_unknown_member_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.zip");
        zip_at(&archive, &[("a.txt", b"alpha", 0o644)]);
        let before = std::fs::read(&archive).unwrap();
        let indexed = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();

        let steps = vec![RepackStep {
            out: "a.txt".to_string(),
            source: StepSource::Archived {
                inner: "not-in-the-index.txt".to_string(),
            },
        }];
        assert!(repack(&indexed.index, &steps, tmp.path(), &opts()).is_err());
        assert_eq!(std::fs::read(&archive).unwrap(), before);
    }

    /// **The verify step earns its keep.** A plan whose stored name the archive
    /// reads back differently — here `./a.txt`, which the zip stores verbatim and
    /// [`crate::archive::index::normalize`] resolves to `a.txt` — is written
    /// without complaint by every layer *except* verify. So this is the one shape
    /// only verify can refuse, and it must: the alternative is an archive whose
    /// member the user can no longer address.
    ///
    /// Asserts the refusal came from verify by name, because the neighbouring
    /// unknown-member test is caught earlier and reads as if it covered this.
    #[test]
    fn a_write_only_verify_can_catch_leaves_the_original_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.zip");
        zip_at(&archive, &[("a.txt", b"alpha", 0o644)]);
        let before = std::fs::read(&archive).unwrap();
        let indexed = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();

        let steps = vec![RepackStep {
            out: "./a.txt".to_string(),
            source: StepSource::Archived {
                inner: "a.txt".to_string(),
            },
        }];
        let err = repack(&indexed.index, &steps, tmp.path(), &opts()).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("doesn't match the plan"),
            "the refusal must come from verify, not an earlier guard: {msg}"
        );
        assert_eq!(
            std::fs::read(&archive).unwrap(),
            before,
            "a repack that fails verification never touches the original"
        );
    }

    /// **Verify runs before the rename, and before the snapshot.** Both of those
    /// orderings are the safety property `repack`'s docstring names, and neither
    /// is visible in a passing write: only a write that verify *rejects* can tell
    /// the difference. A doomed repack must leave the original in place AND leave
    /// the graveyard empty — filling it with snapshots of writes that never
    /// happened is how the undo affordance stops being one.
    #[test]
    fn a_rejected_write_neither_replaces_the_original_nor_snapshots_it() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let archive = tmp.path().join("pkg.zip");
            zip_at(&archive, &[("a.txt", b"alpha", 0o644)]);
            let before = std::fs::read(&archive).unwrap();
            let indexed = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();

            let steps = vec![RepackStep {
                out: "./a.txt".to_string(),
                source: StepSource::Archived {
                    inner: "a.txt".to_string(),
                },
            }];
            assert!(
                repack(
                    &indexed.index,
                    &steps,
                    tmp.path(),
                    &RepackOptions {
                        snapshot_original: true,
                        free_space_margin: 0,
                        verify_budget: u64::MAX,
                    },
                )
                .is_err()
            );
            assert_eq!(
                std::fs::read(&archive).unwrap(),
                before,
                "verify has to run while the original is still the original"
            );
            assert!(
                crate::state::graveyard::Graveyard::load()
                    .entries
                    .iter()
                    .all(|e| e.filename != "pkg.zip"),
                "a write that never happened must not be snapshotted"
            );
        });
    }

    /// No temp files left behind, whether the write succeeded or failed — the
    /// archive's own directory is what the user is looking at.
    #[test]
    fn a_repack_leaves_no_temp_files_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg.zip");
        zip_at(&archive, &[("a.txt", b"alpha", 0o644)]);
        let indexed = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();
        let steps = plan_repack(
            &indexed.index,
            &Journal::default(),
            &StagedStats::new(),
            &StagedStats::new(),
        );
        repack(&indexed.index, &steps, &tmp.path().join("staging"), &opts()).unwrap();

        let leftovers: Vec<String> = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != "pkg.zip")
            .collect();
        assert!(leftovers.is_empty(), "left behind: {leftovers:?}");
    }

    /// The snapshot is the undo affordance: the original goes to the graveyard
    /// before it is replaced, so a regretted write is recoverable.
    #[test]
    fn a_snapshot_puts_the_original_in_the_graveyard() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let archive = tmp.path().join("pkg.zip");
            zip_at(&archive, &[("a.txt", b"alpha", 0o644)]);
            let indexed = read::index_seekable(&archive, ArchiveFormat::Zip, 1000).unwrap();
            let mut journal = Journal::default();
            journal.delete("a.txt");
            let steps = plan_repack(
                &indexed.index,
                &journal,
                &StagedStats::new(),
                &StagedStats::new(),
            );

            let report = repack(
                &indexed.index,
                &steps,
                &tmp.path().join("staging"),
                &RepackOptions {
                    snapshot_original: true,
                    free_space_margin: 0,
                    verify_budget: u64::MAX,
                },
            )
            .unwrap();

            assert_eq!(report.snapshot.as_deref(), Some("pkg.zip"));
            let graveyard = crate::state::graveyard::Graveyard::load();
            assert!(
                graveyard.entries.iter().any(|e| e.filename == "pkg.zip"),
                "the original is recoverable"
            );
        });
    }

    /// The state root swapped for a link after spyc's start checked and held
    /// it, the folder it leads to holding another file at each staged place:
    /// `:archive write` packs the checked root's staged copies, an edited
    /// member and an untouched one, never theirs.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_repack_after_a_root_swap_packs_the_checked_roots_copies() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("spyc");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let archive = tmp.path().join("pkg.tar.gz");
        tar_at(
            &archive,
            &[
                ("edited.txt", b"from the archive", 0o644),
                ("kept.txt", b"kept", 0o644),
            ],
            ArchiveFormat::TarGz,
        );
        // A pid no process has: above any pid_max.
        let staging = root.join("archives/2000000000-abc");
        crate::state::private::settle_root_at(&root).unwrap();
        let indexed = crate::state::with_state_root(&root, || {
            read::stream_mount(
                &archive,
                ArchiveFormat::TarGz,
                &staging,
                u64::MAX,
                1000,
                &std::sync::atomic::AtomicBool::new(false),
            )
        })
        .unwrap();
        std::fs::write(staging.join("edited.txt"), b"edited by the user").unwrap();
        let mine = tmp.path().join("mine/archives/2000000000-abc");
        std::fs::create_dir_all(&mine).unwrap();
        for name in ["edited.txt", "kept.txt"] {
            std::fs::write(mine.join(name), b"FORGED").unwrap();
        }
        std::fs::rename(&root, tmp.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("mine"), &root).unwrap();
        let mut journal = Journal::default();
        journal.replace("edited.txt");
        let steps = plan_repack(
            &indexed.index,
            &journal,
            &StagedStats::new(),
            &StagedStats::new(),
        );
        crate::state::with_state_root(&root, || repack(&indexed.index, &steps, &staging, &opts()))
            .unwrap();
        let after = contents(&archive);
        assert!(
            after.contains(&("edited.txt".to_string(), b"edited by the user".to_vec()))
                && after.contains(&("kept.txt".to_string(), b"kept".to_vec())),
            "the repack read through the link swapped in for the state root: {after:?}"
        );
    }
}
