//! What tells the archive spyc read from any other found at its path: a digest
//! taken as it is read ([`ArchiveIndex::print`](super::ArchiveIndex)) and again
//! as a write starts.
//!
//! An index names each member's place in the file, and a write carries the
//! untouched members across by those places, so it must be of the very file on
//! disk. A size and a time don't say that: a rebuilt archive can have the old
//! one's, and a `touch` or a `chmod` changes the archive's own without
//! changing the archive. The contents do. A zip's directory has a checksum of
//! each member, so its print is of the directory as parsed, and costs no
//! more than the index did. A tar has none, so its print is of every byte: the
//! read that indexes it goes through them all anyway.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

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
