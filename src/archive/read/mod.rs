//! The only half of `archive` that touches the filesystem: building an index,
//! streaming a compressed tar into staging, and materializing one member.
//!
//! Everything here runs on a worker thread — indexing a large tar means
//! decompressing it, which must never happen on the event loop. Every write
//! into a staging tree, and every look at one, goes through
//! `crate::state::private`, under the state root walked down from the handle
//! of the root spyc's start checked.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use anyhow::{Context, Result, anyhow, bail};

use super::ArchiveFormat;
use super::dates;
use super::index::{
    ArchiveEntryKind, ArchiveIndex, Draft, IndexBuilder, IndexEntry, Locator, Pushed, normalize,
};
use super::journal::StagedStat;
use super::scan::IndexFacts;
use super::tar_parts::{self, only_zeros_follow};
use super::zip_parts::ZipParts;
use crate::state::private;
use print::Origin;

pub mod print;
pub mod take_out;

/// An indexed archive, plus what was odd about it.
#[derive(Debug)]
pub struct Indexed {
    pub index: ArchiveIndex,
    pub facts: IndexFacts,
}

/// Free bytes on the filesystem holding `path`, when the OS will say.
pub fn available_space(path: &Path) -> Option<u64> {
    let stat = rustix::fs::statvfs(path).ok()?;
    stat.f_bavail.checked_mul(stat.f_frsize)
}

/// Index a seekable container — a zip's central directory, or a tar's headers —
/// without extracting anything.
pub fn index_seekable(archive: &Path, format: ArchiveFormat, cap: usize) -> Result<Indexed> {
    index_with(archive, format, IndexBuilder::new(cap))
}

/// [`index_seekable`], the index made by `builder`.
pub fn index_with(archive: &Path, format: ArchiveFormat, builder: IndexBuilder) -> Result<Indexed> {
    match format {
        ArchiveFormat::Zip => index_zip(archive, builder),
        ArchiveFormat::Tar => index_tar(archive, builder),
        // A compressed tar has no index to read without decompressing it, which
        // is `stream_mount`'s job.
        _ => bail!("{} is not seekable", format.label()),
    }
}

fn index_zip(archive: &Path, mut builder: IndexBuilder) -> Result<Indexed> {
    let (file, seen) = print::opened(archive)?;
    let compressed_size = seen.size;
    let mut zip = match zip::ZipArchive::new(BufReader::new(&file)) {
        Err(zip::result::ZipError::InvalidArchive(why)) => {
            let what = if why.to_lowercase().contains("multi-disk") {
                "one part of a split zip"
            } else {
                "damaged or cut short"
            };
            bail!("reading zip {}: it is {what}", archive.display())
        }
        zip => zip.with_context(|| format!("reading zip {}", archive.display()))?,
    };
    // The crate has one member for each name, so what it left out is told by
    // the directory itself.
    let parts =
        ZipParts::of(&file, &zip).with_context(|| format!("reading zip {}", archive.display()))?;
    builder.facts.duplicates += parts.duplicates;
    builder.facts.unlisted = parts.unlisted;
    let mut unread = 0;
    let mut print = print::ZipPrint::default();
    for i in 0..zip.len() {
        builder.at = i;
        // `by_index_raw` reads the member's central-directory record and does
        // not decompress — the reason indexing a multi-gigabyte zip is instant.
        let Ok(member) = zip.by_index_raw(i) else {
            unread += 1;
            if let Some(Ok(name)) = zip.name_for_index(i) {
                builder.leave_out(&name, "its record can't be read");
            }
            print.add_unreadable();
            continue;
        };
        print.add_member(&member);
        // Taken first so a dropped member counts as one oddity, not two. zip
        // reads a non-UTF-8 name as CP437, which maps every byte, so a name it
        // refuses is one nothing could decode.
        let Ok(name) = member.name().map(String::from) else {
            let name = String::from_utf8_lossy(member.name_raw()).into_owned();
            builder.leave_out(&name, "its name can't be read");
            builder.facts.empty_names += 1;
            continue;
        };
        let kind = if member.is_dir() {
            ArchiveEntryKind::Dir
        } else if member.is_symlink() {
            ArchiveEntryKind::Symlink
        } else {
            ArchiveEntryKind::File
        };
        let readable = matches!(
            member.compression(),
            zip::CompressionMethod::Stored
                | zip::CompressionMethod::Deflated
                | zip::CompressionMethod::Zstd
        );
        if member.encrypted() {
            builder.facts.encrypted += 1;
        } else if !readable {
            builder.facts.unsupported_method += 1;
        }
        let draft = Draft {
            kind,
            size: member.size(),
            mtime: member.last_modified().and_then(dates::of_zip),
            mode: member.unix_mode(),
            uid: None,
            gid: None,
            // A zip stores a symlink's target as the member's *content*, so it
            // costs a decompress to learn — deferred to materialize time.
            link_target: None,
            locator: Locator::Zip { index: i },
            readable: readable && !member.encrypted(),
        };
        drop(member);
        if builder.push(&name, draft) == Pushed::Full {
            break;
        }
    }
    builder.facts.damaged = parts.damaged.max(unread);
    let (mut index, facts) =
        builder.finish(archive.to_path_buf(), ArchiveFormat::Zip, compressed_size);
    index.print = print.print_with(zip.comment());
    index.seen = Some(seen);
    Ok(Indexed { index, facts })
}

fn index_tar(archive: &Path, mut builder: IndexBuilder) -> Result<Indexed> {
    let (file, seen) = print::opened(archive)?;
    let compressed_size = seen.size;
    let mut printing = print::Printing::new(file);
    let mut tar = tar_parts::open(BufReader::new(&mut printing));
    let entries = tar
        .entries()
        .with_context(|| format!("reading tar {}", archive.display()))?;
    let mut to_the_end = true;
    for (at, entry) in entries.enumerate() {
        builder.at = at;
        let Ok(mut entry) = entry else {
            builder.facts.damaged += 1;
            to_the_end = false;
            break;
        };
        if tar_parts::is_label(&mut entry) {
            if builder.carry_unlisted() == Pushed::Full {
                to_the_end = false;
                break;
            }
            continue;
        }
        let offset = entry.raw_file_position();
        let locator = Locator::TarData { offset };
        let (name, draft) = tar_draft(&mut entry, locator, &mut builder.facts);
        let Some(draft) = draft else {
            builder.leave_out(&name, unmodelled(&entry));
            continue;
        };
        if builder.push(&name, draft) == Pushed::Full {
            to_the_end = false;
            break;
        }
    }
    let rest = tar.into_inner();
    if to_the_end {
        builder.facts.unlisted = !only_zeros_follow(rest, &AtomicBool::new(false));
    }
    let (mut index, facts) =
        builder.finish(archive.to_path_buf(), ArchiveFormat::Tar, compressed_size);
    index.print = print_of(&index, printing)?;
    index.seen = Some(seen);
    Ok(Indexed { index, facts })
}

/// Index **and** extract a compressed tar in one pass.
///
/// A gzip or zstd stream can't be seeked, so reaching the last header means
/// decompressing everything before it — at which point the bytes are in hand and
/// throwing them away would mean paying for them again on the first read. The
/// budget is therefore enforced *during* the walk rather than up front, and the
/// caller's `cancel` flag is honoured between members so a runaway archive can be
/// abandoned from the UI.
pub fn stream_mount(
    archive: &Path,
    format: ArchiveFormat,
    staging_root: &Path,
    budget: u64,
    cap: usize,
    cancel: &AtomicBool,
) -> Result<Indexed> {
    let put = &mut |_: &Path, _| {};
    let builder = IndexBuilder::new(cap);
    stream_mount_telling(archive, format, staging_root, budget, builder, cancel, put)
}

/// [`stream_mount`], the index made by `builder`, telling `put` of each file as
/// it is extracted: its path under `staging_root`, and its size and time as spyc
/// leaves it.
pub fn stream_mount_telling(
    archive: &Path,
    format: ArchiveFormat,
    staging_root: &Path,
    budget: u64,
    mut builder: IndexBuilder,
    cancel: &AtomicBool,
    put: &mut dyn FnMut(&Path, StagedStat),
) -> Result<Indexed> {
    let (file, seen) = print::opened(archive)?;
    let compressed_size = seen.size;
    let mut printing = print::Printing::new(file);
    let reader = decompressed(BufReader::new(&mut printing), format)?;
    private::make_dir(staging_root)
        .with_context(|| format!("creating staging dir {}", staging_root.display()))?;

    let mut written: u64 = 0;
    let mut tar = tar_parts::open(reader);
    let entries = tar
        .entries()
        .with_context(|| format!("reading {}", archive.display()))?;
    let mut to_the_end = true;
    for (at, entry) in entries.enumerate() {
        builder.at = at;
        if cancel.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        let mut entry = entry.with_context(|| format!("reading {}", archive.display()))?;
        // Index BEFORE extracting, and take the destination from the index. A
        // member's staging path depends on its case rank, which is the builder's
        // to assign — deriving it here instead is how the streamed writer came
        // to put bytes where no reader looks.
        let (pushed, draft) = if tar_parts::is_label(&mut entry) {
            (builder.carry_unlisted(), None)
        } else {
            let (name, draft) = tar_draft(&mut entry, Locator::Staged, &mut builder.facts);
            let Some(draft) = draft else {
                builder.leave_out(&name, unmodelled(&entry));
                continue;
            };
            (builder.push(&name, draft.clone()), Some(draft))
        };
        let (staged, draft) = match (pushed, draft) {
            (Pushed::Staged(rel), Some(draft)) => (rel, draft),
            (Pushed::Full, _) => {
                to_the_end = false;
                break;
            }
            // One without an entry, so nothing would ever read what we wrote
            // for it.
            _ => continue,
        };
        // Budgeted on bytes that actually arrive, not on what the header
        // claims. A tar header's size field is attacker input: declaring 0
        // and then streaming gigabytes used to walk straight past this gate,
        // because the gate added up the declarations. `write_member` reports
        // what it really wrote and stops at the remaining allowance, so a
        // member can overshoot by at most one byte before this fires.
        let allowance = budget.saturating_sub(written);
        let wrote = write_member(
            &mut entry,
            &draft,
            &staged,
            staging_root,
            allowance,
            &mut builder.facts,
            put,
        )
        .map_err(|e| plainly(e, &staged.to_string_lossy()))?;
        written = written.saturating_add(wrote);
        if written > budget {
            bail!(
                "over the {} extract budget — raise [archive] extract_budget_mb to mount it",
                crate::fs::ops::format_size(budget)
            );
        }
    }
    let rest = tar.into_inner();
    if to_the_end {
        builder.facts.unlisted = !only_zeros_follow(rest, cancel);
    } else {
        drop(rest);
    }
    if cancel.load(Ordering::Relaxed) {
        bail!("cancelled");
    }
    let (mut index, facts) = builder.finish(archive.to_path_buf(), format, compressed_size);
    index.print = print_of(&index, printing)?;
    index.seen = Some(seen);
    Ok(Indexed { index, facts })
}

/// The print of the tar `index` was read from, through `printing`. One capped
/// is never written, so what is left of it isn't read for a print.
fn print_of(index: &ArchiveIndex, printing: print::Printing) -> Result<Vec<u8>> {
    if index.truncated {
        return Ok(Vec::new());
    }
    printing
        .print()
        .with_context(|| format!("reading {}", index.archive.display()))
}

/// The tar in the compressed stream `from`, every part of one in several.
pub(super) fn decompressed<'a>(
    from: impl std::io::BufRead + 'a,
    format: ArchiveFormat,
) -> Result<Box<dyn Read + 'a>> {
    Ok(match format {
        ArchiveFormat::TarGz => Box::new(super::gzip::Parts::new(from)),
        ArchiveFormat::TarZst => Box::new(zstd::stream::read::Decoder::with_buffer(from)?),
        _ => bail!("{} is not a streamed format", format.label()),
    })
}

/// Re-extract those of the members `wanted` whose staged copies have gone missing.
///
/// Staging is a cache in a user-writable directory, and things outside spyc remove
/// files from it — a backup or indexing daemon reaping macOS AppleDouble (`._*`)
/// entries is one observed case. For a streamed archive those staged bytes are the
/// only copy *outside* the container, so losing one used to make the archive
/// unwritable for good. The container still has them, so refill instead.
///
/// An existing file is never overwritten: a staged copy the user has *edited* is
/// the whole point of the pending change, and refilling must not undo it. Returns
/// how many members were restored.
///
/// `file` is the archive, open: the one a write checked, whatever is at its
/// path by now.
pub fn restage_missing(
    archive: &Path,
    mut file: &File,
    index: &super::ArchiveIndex,
    staging_root: &Path,
    wanted: impl Fn(&str) -> bool,
    cap: usize,
) -> Result<usize> {
    file.seek(SeekFrom::Start(0))?;
    let reader = decompressed(BufReader::new(file), index.format)?;
    let mut facts = super::scan::IndexFacts::default();
    let mut restored = 0;
    let mut seen = 0;
    let mut tar = tar_parts::open(reader);
    for entry in tar
        .entries()
        .with_context(|| format!("reading {}", archive.display()))?
    {
        let mut entry = entry.with_context(|| format!("reading {}", archive.display()))?;
        seen += 1;
        if seen > cap {
            break;
        }
        let (name, draft) = tar_draft(&mut entry, Locator::Staged, &mut facts);
        let Some(draft) = draft else { continue };
        let Ok(clean) = normalize(&name) else {
            continue;
        };
        // Asked of the index rather than derived from the name: `staging_rel` is
        // what a reader looks under, and only the entry knows its case rank. A
        // member the index doesn't hold has no reader to satisfy.
        let entry_in_index = index.get(&clean.inner);
        let Some(entry_in_index) = entry_in_index.filter(|entry| wanted(&entry.inner)) else {
            continue;
        };
        let staged = entry_in_index.staging_rel();
        if private::look(&staging_root.join(&staged)).is_ok() {
            continue;
        }
        // Refilling a member that was already admitted at mount time — the
        // budget was spent then, so there is no allowance left to re-charge it
        // against.
        write_member(
            &mut entry,
            &draft,
            &staged,
            staging_root,
            u64::MAX,
            &mut facts,
            &mut |_, _| {},
        )?;
        restored += 1;
    }
    Ok(restored)
}

/// Put one streamed member on disk under `staging_root`.
///
/// A member whose destination can't be reached without traversing a symlink is
/// counted and skipped rather than written — see [`contained_dest`]. Skipping is
/// not an error: one hostile member must not abandon the mount, and the count is
/// what makes the refusal visible in the mount's warnings.
/// Returns how many bytes actually reached disk, which is what the caller's
/// extract budget is measured in — a header's declared size is a claim, not a
/// measurement. Reads at most `allowance + 1` bytes so the caller can tell "fit"
/// from "overshot" without the overshoot itself being unbounded.
fn write_member<R: Read>(
    entry: &mut tar::Entry<'_, R>,
    draft: &Draft,
    staging_rel: &Path,
    staging_root: &Path,
    allowance: u64,
    facts: &mut IndexFacts,
    put: &mut dyn FnMut(&Path, StagedStat),
) -> Result<u64> {
    let Ok(dest) = contained_dest(staging_root, staging_rel) else {
        facts.link_traversals += 1;
        return Ok(0);
    };
    match draft.kind {
        ArchiveEntryKind::Dir => {
            private::make_dir(&dest).with_context(|| format!("creating {}", dest.display()))?;
        }
        ArchiveEntryKind::Symlink => {
            let target = draft.link_target.as_deref().unwrap_or_default();
            create_parent(&dest)?;
            if link_target_contained(staging_root, &dest, target) {
                let _ = private::remove(&dest);
                link_member(target, &dest)?;
            } else {
                // A link out of the mount is the tar-slip shape: list it, but
                // don't create something that points at the real filesystem.
                facts.escaping_links += 1;
            }
        }
        ArchiveEntryKind::File => {
            create_parent(&dest)?;
            let mut out = private::open_file(&dest, rustix::fs::OFlags::TRUNC)
                .with_context(|| format!("writing {}", dest.display()))?;
            // One byte past the allowance: enough for the caller to see the
            // budget was exceeded, without copying the rest of a bomb to find out.
            let wrote = std::io::copy(&mut entry.take(allowance.saturating_add(1)), &mut out)
                .with_context(|| format!("writing {}", dest.display()))?;
            out.flush()?;
            apply_mode(&out, draft.mode);
            // Of the file it has open: one saved over it since is another's.
            if let Ok(md) = out.metadata() {
                put(staging_rel, stat_of(&md));
            }
            return Ok(wrote);
        }
    }
    Ok(0)
}

/// `e`, met as the member `inner` was extracted, in plain words if its name is
/// why.
fn plainly(e: anyhow::Error, inner: &str) -> anyhow::Error {
    let too_long = e.chain().any(|e| {
        e.downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::InvalidFilename)
    });
    if too_long {
        return anyhow!("{inner}: its name is too long for this disk, so spyc can't extract it");
    }
    e
}

fn stat_of(md: &std::fs::Metadata) -> StagedStat {
    StagedStat {
        size: md.len(),
        mtime: md.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        is_dir: md.is_dir(),
    }
}

#[cfg(test)]
thread_local! {
    static UNPACKED: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

/// Have this thread's next [`materialize`] run `then` once it has the member's
/// bytes, just before it puts them in the staging tree.
#[cfg(test)]
pub fn once_unpacked(then: impl FnOnce() + 'static) {
    UNPACKED.set(Some(Box::new(then)));
}

/// Extract one member's bytes from the archive `from` into the staging tree and
/// return where they landed. Idempotent: an already-materialized member is left
/// alone, whatever became of the archive since.
pub fn materialize(from: &mut Origin, entry: &IndexEntry, staging_root: &Path) -> Result<PathBuf> {
    materialize_telling(from, entry, staging_root, &mut |_, _| {})
}

/// [`materialize`], telling `put` of the file just before it is there: its path
/// and its stat. A file another program puts there first stays, and is what
/// the member is.
pub fn materialize_telling(
    from: &mut Origin,
    entry: &IndexEntry,
    staging_root: &Path,
    put: &mut dyn FnMut(&Path, StagedStat),
) -> Result<PathBuf> {
    extract(from, entry, staging_root, put).map_err(|e| plainly(e, &entry.inner))
}

fn extract(
    from: &mut Origin,
    entry: &IndexEntry,
    staging_root: &Path,
    put: &mut dyn FnMut(&Path, StagedStat),
) -> Result<PathBuf> {
    // Same containment rule as the streamed path: a destination reachable only
    // through a symlink is refused. Here it *is* an error rather than a silent
    // skip — materialize is called for one member the user asked for, so the
    // refusal has somewhere to be reported.
    let dest = contained_dest(staging_root, entry.staging_rel())?;
    if private::look(&dest).is_ok() {
        return Ok(dest);
    }
    if entry.kind == ArchiveEntryKind::Dir {
        private::make_dir(&dest).with_context(|| format!("creating {}", dest.display()))?;
        return Ok(dest);
    }
    if !entry.readable {
        bail!("{}: encrypted or unsupported compression", entry.inner);
    }
    create_parent(&dest)?;
    let bytes = match entry.locator {
        // Materialize wants the whole member — the mount budget is what bounds
        // this path, not a per-read ceiling.
        Locator::Zip { index: pos } => from.read(|file| read_zip_member(file, pos, u64::MAX))?,
        Locator::TarData { offset } => {
            from.read(|file| read_tar_member(file, offset, entry.size))?
        }
        // The mount's read extracted it, and its copy went since, as a
        // discarded change's does.
        Locator::Staged => read_streamed_member(from, entry, u64::MAX)?,
        Locator::Implied => bail!("{}: staged bytes are missing", entry.inner),
    };
    if entry.kind == ArchiveEntryKind::Symlink {
        let target = entry
            .link_target
            .clone()
            .unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned());
        if !link_target_contained(staging_root, &dest, &target) {
            bail!("{}: symlink points outside the archive", entry.inner);
        }
        link_member(&target, &dest)?;
        return Ok(dest);
    }
    #[cfg(test)]
    UNPACKED.with(|run| run.take().map(|run| run()));
    // Put in place whole, through a temp file in the destination directory:
    // a failed or interrupted extraction must not leave a short file that
    // later reads as materialized.
    let new = private::write_new_telling(&dest, &bytes, &mut |file| {
        apply_mode(file, entry.mode);
        put(&dest, stat_of(&file.metadata()?));
        Ok(())
    });
    new.with_context(|| format!("staging {}", dest.display()))?;
    Ok(dest)
}

/// A member's bytes, in memory, without staging them.
///
/// [`materialize`] is the path for anything that hands a member to another
/// process — it needs a real file. A reader that only wants the content takes
/// this instead: writing into the staging tree is how the *mount* records what it
/// extracted, so a read from outside the event loop that staged its own copy
/// would make the archive read as changed.
pub fn member_bytes(from: &mut Origin, entry: &IndexEntry) -> Result<Vec<u8>> {
    member_bytes_within(from, entry, u64::MAX)
}

/// A member's bytes, refusing anything past `cap`.
///
/// The **declared** size cannot enforce a ceiling. For a zip the crate
/// decompresses the real stream, so a central directory claiming `size: 1` for a
/// 300 KB member hands back all 300 KB — measured, and it is how the MCP read cap
/// was bypassed (HIGH-2's PoC). A caller with a byte limit has to count what
/// ARRIVES, and stop there rather than after.
///
/// (A tar is safe in that direction on its own: the stored bytes end where the
/// next header begins, so `take(size)` under-reads on a lie rather than
/// over-reading. The cap applies to both anyway — one rule beats two.)
pub fn member_bytes_within(from: &mut Origin, entry: &IndexEntry, cap: u64) -> Result<Vec<u8>> {
    if !entry.readable {
        bail!("{}: encrypted or unsupported compression", entry.inner);
    }
    // One byte past the cap, so "exactly at the limit" is allowed and "over" is
    // detectable without reading the rest of it.
    let probe = cap.saturating_add(1);
    let bytes = match entry.locator {
        Locator::Zip { index: pos } => from.read(|file| read_zip_member(file, pos, probe)),
        Locator::TarData { offset } => {
            from.read(|file| read_tar_member(file, offset, entry.size.min(probe)))
        }
        Locator::Staged => read_streamed_member(from, entry, probe),
        Locator::Implied => bail!("{}: staged bytes are missing", entry.inner),
    }?;
    if bytes.len() as u64 > cap {
        bail!(
            "{}: larger than the {} KB read limit",
            entry.inner,
            cap / 1024
        );
    }
    Ok(bytes)
}

/// How much of a declared size we are willing to reserve before seeing a byte.
///
/// A container's size field is attacker input. Handing it to `with_capacity` is
/// how a 2 KB tar asks for 64 GB — and an allocation that large *aborts* the
/// process rather than unwinding, so the panic hook never runs and the terminal
/// is left in raw mode. Reserve a modest amount and let `read_to_end` grow on
/// bytes that actually arrived: the declared size may bound a read, never an
/// allocation.
pub(super) const RESERVE_CAP: u64 = 1 << 20;

pub(super) fn reserve_for(declared: u64) -> usize {
    usize::try_from(declared.min(RESERVE_CAP)).unwrap_or(0)
}

fn read_zip_member(file: &File, pos: usize, limit: u64) -> Result<Vec<u8>> {
    let mut zip = zip::ZipArchive::new(BufReader::new(file))?;
    let member = zip.by_index(pos)?;
    let mut bytes = Vec::with_capacity(reserve_for(member.size().min(limit)));
    // Bounded on the way in, not checked on the way out: the caller's ceiling is
    // there to keep an oversized member out of memory, so reading it all and
    // then complaining would have already paid the cost.
    member.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn read_tar_member(mut file: &File, offset: u64, size: u64) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::with_capacity(reserve_for(size));
    // `take(size)` still bounds the read by the declaration, which is safe in the
    // other direction: a header claiming more than the file holds simply stops at
    // EOF, and one claiming less can't over-read.
    file.take(size).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// At most `limit` bytes of the member `entry` of a compressed tar, which has to
/// be read from its start. All of it is read: of several members with one name
/// the last is the one the index has.
fn read_streamed_member(from: &mut Origin, entry: &IndexEntry, limit: u64) -> Result<Vec<u8>> {
    let format = from.format();
    let found = from.read(|mut file| {
        file.seek(SeekFrom::Start(0))?;
        let mut tar = tar_parts::open(decompressed(BufReader::new(file), format)?);
        let mut found = None;
        for member in tar.entries()? {
            let mut member = member?;
            let (name, draft) = tar_draft(&mut member, Locator::Staged, &mut IndexFacts::default());
            if draft.is_none() || normalize(&name).map_or(true, |name| name.inner != entry.inner) {
                continue;
            }
            let mut bytes = Vec::new();
            member.take(limit).read_to_end(&mut bytes)?;
            found = Some(bytes);
        }
        Ok(found)
    })?;
    found.with_context(|| format!("{}: not in the archive", entry.inner))
}

/// Read one tar header into a [`Draft`]. `None` for members whose shape spyc
/// doesn't model (hardlinks, devices, fifos, sparse files) — they're counted
/// and skipped.
pub(super) fn tar_draft<R: Read>(
    entry: &mut tar::Entry<'_, R>,
    locator: Locator,
    facts: &mut IndexFacts,
) -> (String, Option<Draft>) {
    let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
    let (mut is_sparse, mut time) = (false, None);
    for record in entry.pax_extensions().ok().flatten().into_iter().flatten() {
        let Ok(record) = record else { continue };
        let key = record.key_bytes();
        // Its data is a map of the file and the parts that aren't zeros.
        is_sparse |= key.starts_with(b"GNU.sparse.");
        if key == b"mtime" {
            time = Some(record.value_bytes().to_vec());
        }
    }
    let header = entry.header();
    let entry_type = header.entry_type();
    // The first tars had no kind for a folder, only the `/` after its name.
    let is_old_dir = entry_type.is_file() && entry.size() == 0 && name.ends_with('/');
    let kind = if entry_type.is_dir() || is_old_dir {
        ArchiveEntryKind::Dir
    } else if entry_type.is_symlink() {
        ArchiveEntryKind::Symlink
    } else if entry_type.is_file() && !is_sparse {
        ArchiveEntryKind::File
    } else {
        if entry_type.is_hard_link() {
            facts.hardlinks += 1;
        } else {
            facts.specials += 1;
        }
        return (name, None);
    };
    let draft = Draft {
        kind,
        // Not the header's: a pax header has it for a file too large for one.
        size: entry.size(),
        mtime: dates::of_tar(header, time.as_deref()),
        mode: header.mode().ok(),
        uid: header.uid().ok(),
        gid: header.gid().ok(),
        link_target: entry
            .link_name_bytes()
            .map(|b| String::from_utf8_lossy(&b).into_owned()),
        locator,
        readable: true,
    };
    (name, Some(draft))
}

/// What a member [`tar_draft`] has no draft of is.
fn unmodelled<R: Read>(entry: &tar::Entry<'_, R>) -> &'static str {
    let entry_type = entry.header().entry_type();
    if entry_type.is_hard_link() {
        "a hard link"
    } else if entry_type.is_file() || entry_type.is_gnu_sparse() {
        "a sparse file"
    } else {
        "neither a file nor a folder"
    }
}

/// Where member `inner` may be written under `staging_root`, or an error naming
/// why it may not be.
///
/// Containment is decided against the **filesystem**, one component at a time,
/// not by counting `..` in the name. Counting cannot work: it reasons about where
/// a member's name *says* it goes, while an earlier symlink member decides where
/// the write *lands*. Two links that each look contained on their own —
/// `d/link1 -> ..`, then `d/link1/link2 -> ..` — compose into one that points
/// above the root, and a later file member written through it leaves the mount
/// entirely. That composition is invisible to any per-name check, which is why
/// this walks instead.
///
/// The rule is therefore: **extraction never traverses a symlink.** Any existing
/// component of the destination that is a link makes the member unreachable and
/// it is refused. That is stronger than "the resolved path is inside the root",
/// and deliberately so — it is a property of each step rather than of the final
/// answer, so there is no ordering of members that can arrange an escape. It also
/// costs nothing real: an archive that needs to write *through* a symlinked
/// directory is pathological, and its members are still listed and readable from
/// the container.
///
/// Each step is looked at, and each write later made, through
/// `crate::state::private`: under the state root, a folder at a time from the
/// handle of the root spyc's start checked, never through a link, so a link
/// swapped in for the root, or a folder above it, since then sends nothing
/// elsewhere. The canonical check names the tree by that handle too
/// ([`private::held_path`]).
fn contained_dest(staging_root: &Path, inner: impl AsRef<Path>) -> Result<PathBuf> {
    let inner = inner.as_ref();
    let shown = inner.display();
    // The root has to exist before it can be canonicalized, and for a seekable
    // container nothing has created it yet — the old code brought it into being
    // as a side effect of `create_parent`. Creating it here keeps that, and it is
    // the one directory in the walk we know is ours rather than the archive's.
    private::make_dir(staging_root)
        .with_context(|| format!("creating staging dir {}", staging_root.display()))?;
    let root = std::fs::canonicalize(private::held_path(staging_root))
        .with_context(|| format!("resolving staging root {}", staging_root.display()))?;

    // Only plain names may participate. `normalize` already rejects `..` and a
    // leading `/` on the way in; re-checking here keeps this function correct on
    // its own terms rather than on a caller's.
    let mut names = Vec::new();
    for part in inner.components() {
        match part {
            std::path::Component::Normal(n) => names.push(n),
            std::path::Component::CurDir => {}
            _ => bail!("{shown}: unsafe path component"),
        }
    }

    // Walked in the CALLER's spelling of the root, not the canonical one, because
    // the returned path is a key: the app layer looks a staged member up by the
    // path it built from its own `staging_root`. Handing back a canonicalized
    // path silently stops matching wherever a path component is a symlink —
    // `/var` on macOS is one — so containment is decided canonically below while
    // the path itself stays in the caller's namespace.
    let mut cur = staging_root.to_path_buf();
    let mut parts = names.into_iter().peekable();
    while let Some(part) = parts.next() {
        let next = cur.join(part);
        match private::look(&next) {
            Ok(at) if at.is_link() => {
                bail!("{shown}: path traverses a symlink at {}", next.display());
            }
            Ok(at) if at.is_dir() => cur = next,
            Ok(_) => {
                // A file where a directory is needed. Legal only as the last
                // component — that's the member itself being replaced.
                if parts.peek().is_some() {
                    bail!("{shown}: {} is not a directory", next.display());
                }
                cur = next;
            }
            Err(_) => {
                // Nothing exists from here down, so no remaining component can
                // be a link. Join the rest and stop walking.
                cur = next;
                cur.extend(parts);
                break;
            }
        }
    }

    // Belt and braces against the walk above ever being loosened: resolve the
    // deepest part of the result that exists and confirm it is still inside.
    // Every component was proven not to be a symlink, so this must agree — it is
    // here to fail loudly if that stops being true.
    let mut probe = cur.as_path();
    loop {
        match crate::paths::canonical_contains(&root, &private::held_path(probe)) {
            Some(true) => break,
            Some(false) => bail!("{shown}: resolves outside the staging root"),
            None => match probe.parent() {
                Some(p) => probe = p,
                None => bail!("{shown}: cannot resolve a containing directory"),
            },
        }
    }
    Ok(cur)
}

/// Whether the symlink about to be created at `dest` points somewhere inside the
/// mount.
///
/// Walked component by component from `dest`'s **canonical** parent, resolving
/// each one against the filesystem, so the answer is about where the link points
/// on disk rather than about how its target is spelled.
///
/// **`..` is never cancelled on paper.** Folding it against the preceding
/// component is wrong the moment that component is itself a link: `d/link1/../x`
/// reads as `d/x` lexically, but `open()` follows `link1` first and the `..` then
/// climbs from wherever *that* landed. With `d/link1 -> ..` — contained, since it
/// lands on the staging root — the pair composes into a link pointing out of the
/// mount. So a link component is followed here, and `..` is applied to the real
/// directory it reached.
///
/// **A component that does not exist yet is fatal to any `..` behind it.** The
/// target need not exist (a dangling link is legal in an archive), but the
/// missing component can be created by a *later* member, and if that member is a
/// link then every remaining `..` climbs from somewhere unknowable now — the same
/// escape, just reordered. A remainder that only descends is safe to judge
/// against the deepest resolved directory; a remainder containing `..` is
/// refused. That is what makes this answer ordering-independent, which is the
/// property the whole containment design rests on.
///
/// `dest`'s parent exists by the time this is called ([`create_parent`] runs
/// first), so failing to canonicalize it means refusing rather than guessing.
fn link_target_contained(staging_root: &Path, dest: &Path, target: &str) -> bool {
    use std::path::Component;

    if target.is_empty() || Path::new(target).is_absolute() {
        return false;
    }
    let Some(parent) = dest.parent() else {
        return false;
    };
    let Ok(mut at) = std::fs::canonicalize(private::held_path(parent)) else {
        return false;
    };

    let parts: Vec<Component<'_>> = Path::new(target).components().collect();
    for (i, part) in parts.iter().enumerate() {
        match part {
            Component::CurDir => {}
            // `at` is always a real, fully-resolved directory, so `..` is simply
            // its parent — no link can be hiding in it.
            Component::ParentDir => {
                if !at.pop() {
                    return false;
                }
            }
            Component::Normal(name) => {
                at.push(name);
                match std::fs::symlink_metadata(&at) {
                    // Follow it: where it LANDS is what a later `..` climbs from.
                    Ok(md) if md.file_type().is_symlink() => {
                        let Ok(real) = std::fs::canonicalize(&at) else {
                            return false;
                        };
                        at = real;
                    }
                    Ok(_) => {}
                    Err(_) => {
                        if parts[i + 1..]
                            .iter()
                            .any(|p| matches!(p, Component::ParentDir))
                        {
                            return false;
                        }
                        // Only descent left, so the deepest resolved directory
                        // decides it.
                        at.pop();
                        return crate::paths::canonical_contains(
                            &private::held_path(staging_root),
                            &at,
                        ) == Some(true);
                    }
                }
            }
            // Root/prefix are absolute, rejected above.
            _ => return false,
        }
    }
    crate::paths::canonical_contains(&private::held_path(staging_root), &at) == Some(true)
}

fn create_parent(dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        private::make_dir(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    Ok(())
}

#[cfg(unix)]
fn link_member(target: &str, dest: &Path) -> Result<()> {
    private::make_link(Path::new(target), dest)
        .with_context(|| format!("linking {}", dest.display()))?;
    Ok(())
}

#[cfg(not(unix))]
fn link_member(_target: &str, _dest: &Path) -> Result<()> {
    bail!("symlinks are not supported on this platform")
}

/// Give a staged member the permissions **spyc** needs, not the archive's.
///
/// Staging is spyc's private cache; the archive's own mode is kept in the index,
/// which is what a repack writes back. Conflating the two made the mode serve
/// two masters and got both wrong: a `0o000` member staged unreadable, so the
/// pager and `y` failed EACCES on a member the container holds fine, and a
/// `0o777` one staged world-writable, which `c` copy-out then carried into the
/// user's tree verbatim (`std::fs::copy` takes the source's bits) — an archive
/// deciding the permissions of a file outside it.
///
/// So: owner-only, always readable and writable (the repack has to be able to
/// overwrite a staged copy), with execute the one bit carried across — a staged
/// script that lost it would be a visible loss on copy-out. Ignoring failure is
/// deliberate; a mode is not worth failing a mount over.
#[cfg(unix)]
fn apply_mode(file: &File, mode: Option<u32>) {
    use std::os::unix::fs::PermissionsExt;
    let Some(mode) = mode else { return };
    let perms = std::fs::Permissions::from_mode((mode & 0o700) | 0o600);
    let _ = file.set_permissions(perms);
}

#[cfg(not(unix))]
fn apply_mode(_file: &File, _mode: Option<u32>) {}

#[cfg(test)]
mod tests;
