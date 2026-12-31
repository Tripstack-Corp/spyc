//! What tells the archive spyc read from any other found at its path: a digest
//! taken as it is read ([`ArchiveIndex::print`](super::ArchiveIndex)) and again
//! as a write starts, or as a member is read ([`Origin`]).
//!
//! An index names each member's place in the file, and a write carries the
//! untouched members across by those places, as a read of one goes to its own,
//! so it must be of the very file on disk. A size and a time don't say that: a
//! rebuilt archive can have the old one's, and a `touch` or a `chmod` changes
//! the archive's own without changing the archive. The contents do. A zip's
//! directory has a checksum of each member, so its print is of the directory
//! as parsed, and costs no more than the index did. A tar has none, so its
//! print is of every byte: the read that indexes it goes through them all
//! anyway.
//!
//! A write takes the print again whatever the file's [`Stat`]. A read of a
//! member does only when the stat isn't the one the index was read under, so
//! that a member of a large tar costs no read of the whole.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use sha2::{Digest as _, Sha256};
use zip::read::ZipFile;

/// An archive file whose bytes are digested as they are read.
pub struct Printing {
    file: File,
    sum: Sha256,
}

impl Printing {
    pub fn new(file: File) -> Self {
        Self {
            file,
            sum: Sha256::new(),
        }
    }

    /// The print, once what is left of the file is read too.
    pub fn print(mut self) -> std::io::Result<Vec<u8>> {
        std::io::copy(&mut self, &mut std::io::sink())?;
        Ok(self.sum.finalize().to_vec())
    }
}

impl Read for Printing {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.file.read(buf)?;
        digest_more(&mut self.sum, &buf[..n]);
        Ok(n)
    }
}

/// The digest of `bytes`, as [`Printing`] takes a file's.
pub fn of(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

/// The print of the tar `file`, compressed or not.
pub fn of_tar(file: &File) -> std::io::Result<Vec<u8>> {
    let mut file = file.try_clone()?;
    file.seek(SeekFrom::Start(0))?;
    Printing::new(file).print()
}

/// A zip's print, a member at a time, in the order of its directory.
#[derive(Default)]
pub struct ZipPrint(Sha256);

impl ZipPrint {
    pub fn add_member<R: Read>(&mut self, member: &ZipFile<'_, R>) {
        self.field(member.name_raw());
        self.field(member.comment_raw());
        for n in [
            u64::from(member.crc32()),
            member.size(),
            member.compressed_size(),
            member.header_start(),
            u64::from(member.unix_mode().unwrap_or(u32::MAX)),
            u64::from(member.encrypted()),
        ] {
            self.field(&n.to_le_bytes());
        }
        self.field(format!("{:?} {:?}", member.compression(), member.last_modified()).as_bytes());
    }

    /// A member whose record can't be read.
    pub fn add_unreadable(&mut self) {
        self.field(&[0xff]);
    }

    pub fn print_with(mut self, comment: &[u8]) -> Vec<u8> {
        self.field(comment);
        self.0.finalize().to_vec()
    }

    fn field(&mut self, bytes: &[u8]) {
        digest_more(&mut self.0, &(bytes.len() as u64).to_le_bytes());
        digest_more(&mut self.0, bytes);
    }
}

fn digest_more(sum: &mut Sha256, bytes: &[u8]) {
    sum.update(bytes);
}

/// The print of the open `zip`: of the directory it was parsed with, by which
/// its members are then read.
pub fn of_zip<R: Read + Seek>(zip: &mut zip::ZipArchive<R>) -> Vec<u8> {
    let mut print = ZipPrint::default();
    for i in 0..zip.len() {
        match zip.by_index_raw(i) {
            Ok(member) => print.add_member(&member),
            Err(_) => print.add_unreadable(),
        }
    }
    print.print_with(zip.comment())
}

/// What a change to a file changes: another file put in its place has another
/// inode, and every write to it, or to its times, moves its change time, which
/// no program can set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stat {
    pub file: (u64, u64),
    pub size: u64,
    pub modified: (i64, i64),
    pub changed: (i64, i64),
}

impl Stat {
    pub fn of(file: &File) -> std::io::Result<Self> {
        file.metadata().map(|md| Self::from(&md))
    }
}

impl From<&std::fs::Metadata> for Stat {
    fn from(md: &std::fs::Metadata) -> Self {
        Self {
            file: (md.dev(), md.ino()),
            size: md.len(),
            modified: (md.mtime(), md.mtime_nsec()),
            changed: (md.ctime(), md.ctime_nsec()),
        }
    }
}

/// The archive at `path`, open, and its stat.
pub(super) fn opened(path: &Path) -> Result<(File, Stat)> {
    let opening = || format!("opening {}", path.display());
    let file = File::open(path).with_context(opening)?;
    let stat = Stat::of(&file).with_context(opening)?;
    Ok((file, stat))
}

/// The archive at its path isn't the one spyc listed any more: another program changed
/// it, or it was moved or removed under a read, by spyc too.
#[derive(Debug)]
pub struct Changed {
    archive: String,
    is_gone: bool,
}

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = if self.is_gone {
            "was moved or removed: put it back, then try again"
        } else {
            "was changed on disk: `:archive unmount` it, then open it again"
        };
        write!(f, "{} {what}", self.archive)
    }
}

impl std::error::Error for Changed {}

/// The file an index names members' places in: where it is, and what tells it
/// from any other found there. A member is read through this alone.
#[derive(Debug, Clone)]
pub struct Origin {
    path: PathBuf,
    format: super::ArchiveFormat,
    print: Vec<u8>,
    /// Its stat when it was last known to be the file read.
    seen: Option<Stat>,
}

impl Origin {
    pub fn of(index: &super::ArchiveIndex) -> Self {
        Self {
            path: index.source().to_path_buf(),
            format: index.format,
            print: index.print.clone(),
            seen: index.seen.clone(),
        }
    }

    pub(super) const fn format(&self) -> super::ArchiveFormat {
        self.format
    }

    /// What `read` makes of the archive, open; [`Changed`] when it isn't the
    /// file the index was read from, or is written to meanwhile. One that was
    /// only touched, or is another with the same contents, is that file.
    pub(super) fn read<T>(&mut self, read: impl FnOnce(&File) -> Result<T>) -> Result<T> {
        let (file, found) = opened(&self.path)?;
        if self.seen.as_ref() != Some(&found) && !self.is_print_of(&file) {
            return Err(self.changed());
        }
        let got = read(&file);
        // Looked at again before what `read` says: a file rewritten under it
        // fails it in any way.
        if Stat::of(&file).ok().as_ref() != Some(&found) {
            return Err(self.changed());
        }
        self.seen = Some(found);
        got
    }

    /// Whether the archive is still at its path, and the one read there.
    pub fn is_there(&mut self) -> Result<()> {
        self.read(|_| Ok(()))
    }

    /// The archive's file name.
    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or(self.path.as_os_str());
        name.to_string_lossy().into_owned()
    }

    fn is_print_of(&self, file: &File) -> bool {
        #[cfg(test)]
        PRINTS.update(|n| n + 1);
        let now = match self.format {
            super::ArchiveFormat::Zip => zip::ZipArchive::new(BufReader::new(file))
                .ok()
                .map(|mut zip| of_zip(&mut zip)),
            _ => of_tar(file).ok(),
        };
        !self.print.is_empty() && now.as_ref() == Some(&self.print)
    }

    fn changed(&self) -> anyhow::Error {
        let found = std::fs::symlink_metadata(&self.path);
        anyhow::Error::new(Changed {
            archive: self.name(),
            is_gone: found.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
        })
    }
}

#[cfg(test)]
thread_local! {
    static PRINTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many prints reads of members took on this thread since it last asked.
#[cfg(test)]
pub fn prints_taken() -> usize {
    PRINTS.with(|n| n.replace(0))
}

#[cfg(test)]
mod tests {
    use super::super::{ArchiveFormat, Indexed, index_seekable, member_bytes};
    use super::*;

    const TEXT: &[u8] = b"the text of a\n";

    fn listed(format: ArchiveFormat, check: impl FnOnce(&Path, &Indexed)) {
        let tmp = tempfile::tempdir().unwrap();
        let archive = tmp.path().join("pkg");
        let mut tar = tar::Builder::new(Vec::new());
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for name in ["a.txt", "b.txt"] {
            let mut h = tar::Header::new_gnu();
            h.set_size(TEXT.len() as u64);
            tar.append_data(&mut h, name, TEXT).unwrap();
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            std::io::Write::write_all(&mut zip, TEXT).unwrap();
        }
        let bytes = if format == ArchiveFormat::Zip {
            zip.finish().unwrap().into_inner()
        } else {
            tar.into_inner().unwrap()
        };
        std::fs::write(&archive, bytes).unwrap();
        check(&archive, &index_seekable(&archive, format, 1000).unwrap());
    }

    const SEEKABLE: [ArchiveFormat; 2] = [ArchiveFormat::Zip, ArchiveFormat::Tar];

    /// A read of a member takes no print of an archive nobody touched, and one
    /// for all the members it reads of an archive somebody did.
    #[test]
    fn a_print_is_taken_only_of_a_touched_archive() {
        for format in SEEKABLE {
            listed(format, |archive, indexed| {
                let read_both = || {
                    let mut from = Origin::of(&indexed.index);
                    for name in ["a.txt", "b.txt"] {
                        let entry = indexed.index.get(name).unwrap();
                        assert_eq!(member_bytes(&mut from, entry).unwrap(), TEXT);
                    }
                };
                prints_taken();
                read_both();
                assert_eq!(prints_taken(), 0, "{format:?}: untouched");
                let file = File::options().write(true).open(archive).unwrap();
                file.set_modified(std::time::UNIX_EPOCH).unwrap();
                read_both();
                assert_eq!(prints_taken(), 1, "{format:?}: touched");
            });
        }
    }

    /// An archive rewritten once it was found to be the one listed, before its
    /// member is read, fails the read whatever the read made of it.
    #[test]
    fn an_archive_rewritten_under_a_read_fails_it() {
        for format in SEEKABLE {
            for fails in [false, true] {
                listed(format, |archive, indexed| {
                    let got = Origin::of(&indexed.index).read(|_| {
                        std::fs::write(archive, b"theirs").unwrap();
                        if fails {
                            anyhow::bail!("not a zip");
                        }
                        Ok(())
                    });
                    let e = got.expect_err("a read of a rewritten archive");
                    assert!(e.is::<Changed>(), "{format:?}: {e:#}");
                });
            }
        }
    }

    /// #2777: the archive renamed or removed under a read has its mount closed, or is
    /// nowhere to open again: what is said is what happened, whole at 80 columns.
    #[test]
    fn an_archive_gone_under_a_read_is_said_to_be_gone() {
        for format in SEEKABLE {
            for remove in [false, true] {
                listed(format, |archive, indexed| {
                    let got = Origin::of(&indexed.index).read(|_| {
                        if remove {
                            std::fs::remove_file(archive)?;
                        } else {
                            std::fs::rename(archive, archive.with_file_name("new"))?;
                        }
                        Ok(())
                    });
                    let e = got.expect_err("a read of an archive that went");
                    assert!(e.is::<Changed>(), "no later member comes out: {e:#}");
                    let said = format!("{e:#}");
                    assert!(said.contains("moved or removed"), "{format:?}: {said}");
                    assert!(!said.contains("unmount"), "{format:?}: {said}");
                    assert!(said.chars().count() <= 80, "{format:?}: {said}");
                });
            }
        }
    }

    /// One moved over the archive under a read isn't what is read.
    #[test]
    fn an_archive_replaced_under_a_read_is_not_read() {
        for format in SEEKABLE {
            listed(format, |archive, indexed| {
                let was = std::fs::read(archive).unwrap();
                let got = Origin::of(&indexed.index).read(|mut file| {
                    let new = archive.with_file_name("new");
                    std::fs::write(&new, b"theirs").unwrap();
                    std::fs::rename(new, archive).unwrap();
                    let mut bytes = Vec::new();
                    file.seek(SeekFrom::Start(0))?;
                    file.read_to_end(&mut bytes)?;
                    Ok(bytes)
                });
                match got {
                    Ok(bytes) => assert!(bytes == was, "{format:?}: read theirs"),
                    Err(e) => assert!(e.is::<Changed>(), "{format:?}: {e:#}"),
                }
            });
        }
    }
}
