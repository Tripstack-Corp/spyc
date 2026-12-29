//! The files of a copy out of an archive, made as the mount lists them.
//!
//! They go in a folder of their own beside the staging tree, for the copy to take
//! from. A member's extracted copy is used where it has one, as it may be changed;
//! the others are read out of the archive, opened once for them all.
//!
//! A member that can't be read is left out and named. An archive that changed since
//! it was listed, or a disk that is full, ends the whole of it. Of two members that have
//! one name on the disk, as `A` and `a` do where it ignores case, the second is left out:
//! a folder with all that is in it, as its files would be among the first's.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use rustix::fs::OFlags;

use super::print::Origin;
use super::{
    apply_mode, contained_dest, create_parent, decompressed, link_member, link_target_contained,
    normalize, tar_draft,
};
use crate::archive::index::{ArchiveEntryKind, Locator};
use crate::archive::scan::IndexFacts;
use crate::archive::taking::{Left, Piece, What, is_in};
use crate::archive::tar_parts;
use crate::state::private;

/// A file still to be read out of the archive, and where it goes.
struct ToRead {
    at: String,
    mode: Option<u32>,
    size: u64,
}

/// Every piece of a copy out, sorted by where its bytes are.
#[derive(Default)]
struct Reads {
    zip: Vec<(usize, ToRead)>,
    /// Links whose targets the zip has as their bytes.
    zip_links: Vec<(usize, String)>,
    tar: Vec<(u64, ToRead)>,
    /// By the member's own name.
    streamed: HashMap<String, ToRead>,
    /// Made last, so that no file is written through one.
    links: Vec<(String, String)>,
}

/// The folders of a copy out.
#[derive(Debug, Default)]
pub struct Folders {
    /// Those whose name another one has: what is there isn't theirs.
    pub taken: Vec<String>,
    /// Where each other one was made, and the mode the archive has for it.
    made: HashMap<PathBuf, Option<u32>>,
}

impl Folders {
    /// Give those that were made the mode a copy of them is to have, less the umask. They
    /// are closed until then: every use of [`private`] on one closes it again.
    pub fn open(&self) {
        for (at, mode) in &self.made {
            let mode = mode.map_or(0o777, |mode| mode & 0o777 | 0o700);
            let _ = std::fs::set_permissions(at, std::fs::Permissions::from_mode(mode));
        }
    }
}

/// Make each of `pieces` under the folder `out`, from the staging tree `staging` or
/// the archive `from`. What can't be is added to `left`.
pub fn take_out(
    from: &mut Origin,
    staging: &Path,
    out: &Path,
    pieces: Vec<Piece>,
    left: &mut Vec<Left>,
) -> Result<Folders> {
    private::make_dir(out).with_context(|| format!("creating {}", out.display()))?;
    let (folders, files): (Vec<_>, Vec<_>) = pieces.into_iter().partition(Piece::is_folder);
    let folders = make_folders(out, folders, left)?;
    let taken = &folders.taken;
    for folder in taken {
        if !files.iter().any(|file| is_in(&file.at, folder)) {
            left.push(Left::new(folder, TAKEN));
        }
    }
    let mut reads = Reads::default();
    for file in files {
        if taken.iter().any(|folder| is_in(&file.at, folder)) {
            left.push(Left::new(file.at, TAKEN));
            continue;
        }
        sort_out(file, staging, out, &mut reads, left)?;
    }
    if !(reads.zip.is_empty() && reads.zip_links.is_empty()) {
        let (zip, links) = (&reads.zip, &reads.zip_links);
        let found = from.read(|file| read_zip(file, out, zip, links, left))?;
        reads.links.extend(found);
    }
    if !reads.tar.is_empty() {
        from.read(|file| read_tar(file, out, &reads.tar, left))?;
    }
    if !reads.streamed.is_empty() {
        read_streamed(from, out, reads.streamed, left)?;
    }
    for (at, target) in reads.links {
        if let Err(e) = make_link(out, &at, &target) {
            left.push(Left::new(at, format!("{e:#}")));
        }
    }
    Ok(folders)
}

const TAKEN: &str = "another folder has its name";

/// Make `folders` under `out`, but for those whose name another one has there.
fn make_folders(out: &Path, mut folders: Vec<Piece>, left: &mut Vec<Left>) -> Result<Folders> {
    // Each before those in it: one that is there by then is another's.
    folders.sort_by(|a, b| a.at.cmp(&b.at));
    let mut made = HashSet::new();
    let Folders {
        mut taken,
        made: mut places,
    } = Folders::default();
    for folder in folders {
        let mode = match &folder.what {
            What::Stored { entry, .. } => entry.mode,
            What::Folder | What::BroughtIn(_) => None,
        };
        let at = folder.at;
        // Two of the rows that are copied may each have it.
        if made.contains(&at) || taken.iter().any(|folder| is_in(&at, folder)) {
            continue;
        }
        let dest = match contained_dest(out, &at) {
            Ok(dest) => dest,
            Err(e) => {
                left.push(Left::new(at, format!("{e:#}")));
                continue;
            }
        };
        if private::look(&dest).is_ok() {
            taken.push(at);
        } else if let Err(e) = private::make_dir(&dest) {
            no_file(e, &at, left)?;
        } else {
            made.insert(at);
            places.insert(dest, mode);
        }
    }
    Ok(Folders {
        taken,
        made: places,
    })
}

/// Copy the piece `file` from the staging tree, or have it read.
fn sort_out(
    file: Piece,
    staging: &Path,
    out: &Path,
    reads: &mut Reads,
    left: &mut Vec<Left>,
) -> Result<()> {
    let at = file.at;
    let (entry, changed) = match file.what {
        What::Folder => return Ok(()),
        What::BroughtIn(rel) => {
            if !put_staged(&staging.join(rel), out, &at, left)? {
                left.push(Left::new(at, "spyc's copy of it is gone"));
            }
            return Ok(());
        }
        What::Stored { entry, changed } => (entry, changed),
    };
    if entry.kind == ArchiveEntryKind::Symlink {
        match (entry.link_target, entry.locator) {
            (Some(target), _) => reads.links.push((at, target)),
            (None, Locator::Zip { index }) if entry.readable => reads.zip_links.push((index, at)),
            _ => left.push(Left::new(at, UNREADABLE)),
        }
        return Ok(());
    }
    if put_staged(&staging.join(entry.staging_rel()), out, &at, left)? {
        return Ok(());
    }
    if changed {
        left.push(Left::new(at, "spyc's changed copy of it is gone"));
        return Ok(());
    }
    if !entry.readable {
        left.push(Left::new(at, UNREADABLE));
        return Ok(());
    }
    let (mode, size) = (entry.mode, entry.size);
    let read = ToRead { at, mode, size };
    match entry.locator {
        Locator::Zip { index } => reads.zip.push((index, read)),
        Locator::TarData { offset } => reads.tar.push((offset, read)),
        Locator::Staged => {
            reads.streamed.insert(entry.inner, read);
        }
        Locator::Implied => left.push(Left::new(read.at, "the archive has no text for it")),
    }
    Ok(())
}

const UNREADABLE: &str = "encrypted or unsupported compression";

/// Put the extracted copy `staged` at `at`. Whether there is one.
fn put_staged(staged: &Path, out: &Path, at: &str, left: &mut Vec<Left>) -> Result<bool> {
    let copy = match private::open_member(staged) {
        Ok(copy) => copy,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(false);
        }
        Err(e) => {
            left.push(Left::new(at, e.to_string()));
            return Ok(true);
        }
    };
    #[cfg(unix)]
    let mode = copy
        .metadata()
        .ok()
        .map(|md| std::os::unix::fs::MetadataExt::mode(&md));
    #[cfg(not(unix))]
    let mode = None;
    put(out, at, copy, mode, None, left)?;
    Ok(true)
}

/// Write `from` to a new file at `at` under `out`: the whole of it, `size` bytes
/// where that is known, or nothing.
fn put(
    out: &Path,
    at: &str,
    from: impl Read,
    mode: Option<u32>,
    size: Option<u64>,
    left: &mut Vec<Left>,
) -> Result<()> {
    let dest = match contained_dest(out, at) {
        Ok(dest) => dest,
        Err(e) => {
            left.push(Left::new(at, format!("{e:#}")));
            return Ok(());
        }
    };
    if let Some(Err(e)) = dest.parent().map(private::make_dir) {
        return no_file(e, at, left);
    }
    let mut file = match private::open_file(&dest, OFlags::EXCL) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            left.push(Left::new(at, "another member has its name"));
            return Ok(());
        }
        Err(e) => return no_file(e, at, left),
    };
    let why = match pour(from, &mut file) {
        Ok(wrote) if size.is_none_or(|size| size == wrote) => {
            apply_mode(&file, mode);
            return Ok(());
        }
        Ok(_) => "the archive ends before it does".to_string(),
        Err(Poured::Unread(e)) => format!("can't be read: {e}"),
        Err(Poured::Unwritten(e)) => return no_file(e, at, left),
    };
    private::remove(&dest).with_context(|| format!("removing {}", dest.display()))?;
    left.push(Left::new(at, why));
    Ok(())
}

/// The file for `at` can't be written. A full disk takes none of the others either.
fn no_file(e: io::Error, at: &str, left: &mut Vec<Left>) -> Result<()> {
    use io::ErrorKind::{QuotaExceeded, ReadOnlyFilesystem, StorageFull};
    if matches!(e.kind(), QuotaExceeded | ReadOnlyFilesystem | StorageFull) {
        return Err(e).with_context(|| format!("extracting {at}"));
    }
    left.push(Left::new(at, e.to_string()));
    Ok(())
}

enum Poured {
    Unread(io::Error),
    Unwritten(io::Error),
}

/// `io::copy`, telling which end failed.
fn pour(mut from: impl Read, to: &mut File) -> Result<u64, Poured> {
    let mut buf = [0; 16 * 1024];
    let mut all = 0;
    loop {
        match from.read(&mut buf) {
            Ok(0) => return Ok(all),
            Ok(n) => {
                to.write_all(&buf[..n]).map_err(Poured::Unwritten)?;
                all += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(Poured::Unread(e)),
        }
    }
}

/// Make the files `wanted` of the zip `file`, and read where `links` lead.
fn read_zip(
    file: &File,
    out: &Path,
    wanted: &[(usize, ToRead)],
    links: &[(usize, String)],
    left: &mut Vec<Left>,
) -> Result<Vec<(String, String)>> {
    let mut zip = zip::ZipArchive::new(BufReader::new(file))?;
    for (index, read) in wanted {
        match zip.by_index(*index) {
            Ok(member) => put(out, &read.at, member, read.mode, None, left)?,
            Err(e) => left.push(Left::new(&read.at, format!("can't be read: {e}"))),
        }
    }
    let mut targets = Vec::new();
    for (index, at) in links {
        let mut target = Vec::new();
        let read = zip
            .by_index(*index)
            .map_err(io::Error::from)
            .and_then(|member| member.take(LONGEST_TARGET).read_to_end(&mut target));
        match read {
            Ok(_) => {
                let target = String::from_utf8_lossy(&target).into_owned();
                targets.push((at.clone(), target));
            }
            Err(e) => left.push(Left::new(at, format!("can't be read: {e}"))),
        }
    }
    Ok(targets)
}

/// More than any link can lead by.
const LONGEST_TARGET: u64 = 64 * 1024;

fn read_tar(
    mut file: &File,
    out: &Path,
    wanted: &[(u64, ToRead)],
    left: &mut Vec<Left>,
) -> Result<()> {
    for (offset, read) in wanted {
        file.seek(SeekFrom::Start(*offset))?;
        let bytes = file.take(read.size);
        put(out, &read.at, bytes, read.mode, Some(read.size), left)?;
    }
    Ok(())
}

/// Make the files `wanted` of a compressed tar, in one read from its start. Of
/// several members with one name the last is the one listed.
fn read_streamed(
    from: &mut Origin,
    out: &Path,
    wanted: HashMap<String, ToRead>,
    left: &mut Vec<Left>,
) -> Result<()> {
    let format = from.format();
    let mut found: HashMap<String, Vec<Left>> = HashMap::new();
    from.read(|mut file| {
        file.seek(SeekFrom::Start(0))?;
        let mut tar = tar_parts::open(decompressed(BufReader::new(file), format)?);
        for member in tar.entries()? {
            let mut member = member?;
            let (name, draft) = tar_draft(&mut member, Locator::Staged, &mut IndexFacts::default());
            let is_file = draft.is_some_and(|draft| draft.kind == ArchiveEntryKind::File);
            let Some((name, read)) = normalize(&name)
                .ok()
                .filter(|_| is_file)
                .and_then(|name| wanted.get_key_value(&name.inner))
            else {
                continue;
            };
            let mut why = Vec::new();
            if found.get(name).is_some_and(Vec::is_empty) {
                private::remove(&out.join(&read.at))?;
            }
            put(out, &read.at, member, read.mode, Some(read.size), &mut why)?;
            found.insert(name.clone(), why);
        }
        Ok(())
    })?;
    for (name, read) in wanted {
        match found.remove(&name) {
            Some(why) => left.extend(why),
            None => left.push(Left::new(read.at, "not in the archive")),
        }
    }
    Ok(())
}

fn make_link(out: &Path, at: &str, target: &str) -> Result<()> {
    let dest = contained_dest(out, at)?;
    create_parent(&dest)?;
    anyhow::ensure!(
        link_target_contained(out, &dest, target),
        "a link that leads outside the archive"
    );
    link_member(target, &dest)
}
