//! A tar's members as they are stored: each one with the very blocks of its
//! headers.
//!
//! A header made again from what the index has of a member would lose the rest:
//! its owner's name, its extended attributes, the parts of a second in its
//! times. So a write goes through the tar again and carries the blocks across,
//! those of the pax and GNU headers before a member too.

use std::borrow::Cow;
use std::cell::RefCell;
use std::ffi::OsStr;
use std::io::{self, BufRead as _, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt as _;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, ensure};

const BLOCK: u64 = 512;

/// The place of a header's size, of its kind and what kind a volume label is.
const SIZE: std::ops::Range<usize> = 124..136;
const KIND: usize = 156;
const LABEL: u8 = b'V';

/// The tar in `from`, for the crate to read.
pub fn open<R: Read>(from: R) -> tar::Archive<Labelled<R>> {
    tar::Archive::new(Labelled {
        from,
        first: Vec::new(),
        at: 0,
    })
}

/// A tar whose first header says a size. GNU tar leaves it blank in a volume
/// label, which the crate takes for damage.
pub struct Labelled<R> {
    from: R,
    first: Vec<u8>,
    /// How much of the first block is read.
    at: usize,
}

impl<R: Read> Read for Labelled<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        const WHOLE: usize = BLOCK as usize;
        if self.at == WHOLE {
            return self.from.read(buf);
        }
        if self.at == 0 {
            let missing = BLOCK - self.first.len() as u64;
            let from = &mut self.from;
            from.take(missing).read_to_end(&mut self.first)?;
            if let Some(header) = sized_label(&self.first) {
                self.first = header.as_bytes().to_vec();
            }
        }
        let n = (&self.first[self.at..]).read(buf)?;
        self.at += n;
        Ok(n)
    }
}

/// The header `block` with a size of nothing, if it is a whole label's with none.
fn sized_label(block: &[u8]) -> Option<tar::Header> {
    let is_blank = |b: &u8| matches!(b, 0 | b' ');
    if *block.get(KIND)? != LABEL || !block.get(SIZE)?.iter().all(is_blank) {
        return None;
    }
    let mut header = tar::Header::new_old();
    if block.len() != header.as_bytes().len() {
        return None;
    }
    header.as_mut_bytes().copy_from_slice(block);
    let told = header.cksum().ok()?;
    header.set_cksum();
    if header.cksum().ok()? != told {
        return None;
    }
    header.set_size(0);
    header.set_cksum();
    Some(header)
}

/// Whether `entry` is a volume label: GNU tar's own, or the pax header for all
/// members that says nothing else. Reads the data of the latter.
pub fn is_label<R: Read>(entry: &mut tar::Entry<'_, R>) -> bool {
    let kind = entry.header().entry_type();
    if !kind.is_pax_global_extensions() {
        return kind.as_byte() == LABEL;
    }
    let Ok(Some(records)) = entry.pax_extensions() else {
        return false;
    };
    let mut keys = records.map(|record| record.is_ok_and(|r| r.key_bytes() == b"GNU.volume.label"));
    keys.next() == Some(true) && keys.all(|is_it| is_it)
}

/// What went by in a [`Tap`] from `from` on.
#[derive(Default)]
struct Kept {
    at: u64,
    from: u64,
    bytes: Vec<u8>,
}

/// A reader that keeps the headers it is read for, and not the data.
pub struct Tap<R> {
    from: R,
    kept: Rc<RefCell<Kept>>,
}

impl<R: Read> Read for Tap<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.from.read(buf)?;
        let mut kept = self.kept.borrow_mut();
        let skip = kept.from.saturating_sub(kept.at).min(n as u64);
        let skip = usize::try_from(skip).unwrap_or(n);
        kept.bytes.extend_from_slice(&buf[skip..n]);
        kept.at += n as u64;
        Ok(n)
    }
}

/// Call `each` with every member of the tar `from`: the blocks of its headers,
/// and the member, its data still to read. Returns whether nothing but zeros
/// follows the last.
pub fn each_member<R: Read>(
    from: R,
    mut each: impl FnMut(&[u8], &mut tar::Entry<'_, Labelled<Tap<R>>>) -> Result<()>,
) -> Result<bool> {
    let kept = Rc::new(RefCell::new(Kept::default()));
    let tap = Tap {
        from,
        kept: Rc::clone(&kept),
    };
    let mut tar = open(tap);
    for entry in tar.entries()? {
        let mut entry = entry?;
        let headers = {
            let mut kept = kept.borrow_mut();
            kept.from = entry.raw_file_position() + entry.size().next_multiple_of(BLOCK);
            std::mem::take(&mut kept.bytes)
        };
        each(&headers, &mut entry)?;
    }
    Ok(only_zeros_follow(
        tar.into_inner().from.from,
        &AtomicBool::new(false),
    ))
}

/// Whether what is left of `from`, after the end of a tar, is only its filling.
///
/// A reader takes the end for the end, so anything else, members of
/// a second tar too, is never listed. So is what can't be read.
pub fn only_zeros_follow(from: impl Read, cancel: &AtomicBool) -> bool {
    let mut from = BufReader::new(from);
    loop {
        match from.fill_buf() {
            Ok([]) => return true,
            Ok(bytes) if bytes.iter().all(|&b| b == 0) && !cancel.load(Ordering::Relaxed) => {
                let n = bytes.len();
                from.consume(n);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            _ => return false,
        }
    }
}

/// Write `headers` as they were, and the member's `data` after them, `size`
/// bytes of it.
pub fn write_as_stored(
    out: &mut impl Write,
    headers: &[u8],
    data: &mut impl Read,
    size: u64,
) -> Result<()> {
    out.write_all(headers)?;
    let copied = io::copy(&mut data.take(size), out)?;
    ensure!(copied == size, "the tar has changed");
    let filling = usize::try_from(size.next_multiple_of(BLOCK) - size)?;
    out.write_all(&[0; BLOCK as usize][..filling])?;
    Ok(())
}

/// One record of a pax header: its own length first, in decimal, counted too.
fn pax_record(key: &[u8], value: &[u8]) -> Vec<u8> {
    let rest = [b" ", key, b"=", value, b"\n"].concat();
    let mut len = rest.len();
    while len != rest.len() + len.to_string().len() {
        len = rest.len() + len.to_string().len();
    }
    [len.to_string().into_bytes(), rest].concat()
}

/// The name `out` in the way of the member's name `old`: after a `./`.
pub fn named_like(old: &[u8], out: &str) -> String {
    let before = if old.starts_with(b"./") { "./" } else { "" };
    format!("{before}{out}")
}

/// A value too long for its field in a header, in one of GNU's of its own.
fn long_value(kind: u8, value: &[u8]) -> Result<Vec<u8>> {
    const NAME: &[u8] = b"././@LongLink";
    let value = [value, b"\0"].concat();
    let mut header = tar::Header::new_gnu();
    header.as_old_mut().name[..NAME.len()].copy_from_slice(NAME);
    header.set_mode(0o644);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    header.set_size(value.len() as u64);
    header.set_entry_type(tar::EntryType::new(kind));
    header.set_cksum();
    let mut out = Vec::new();
    write_as_stored(
        &mut out,
        header.as_bytes(),
        &mut &*value,
        value.len() as u64,
    )?;
    Ok(out)
}

/// Write a member of `size` bytes of `data`: `header`, under the name `name`, a
/// link to `link`.
pub fn write_named(
    to: &mut impl Write,
    mut header: tar::Header,
    name: &[u8],
    link: Option<&[u8]>,
    data: &mut impl Read,
    size: u64,
) -> Result<()> {
    let mut headers = Vec::new();
    let mut fit = |field: &mut [u8], value: &[u8], kind| -> Result<()> {
        if value.len() > field.len() {
            headers.extend(long_value(kind, value)?);
        }
        let fits = value.len().min(field.len());
        field.fill(0);
        field[..fits].copy_from_slice(&value[..fits]);
        Ok(())
    };
    if let Some(link) = link {
        fit(&mut header.as_old_mut().linkname, link, b'K')?;
    }
    // The crate sets a name that fits its field and leaves the old one's
    // folders in front of it.
    if let Some(ustar) = header.as_ustar_mut() {
        ustar.prefix.fill(0);
    }
    let unnamed = header.clone();
    // The crate puts folders in front where the header has room for them, and
    // leaves out a `./`.
    if name.starts_with(b"./") || header.set_path(OsStr::from_bytes(name)).is_err() {
        header = unnamed;
        let field = &mut header.as_old_mut().name;
        let is_cut = name.len() > field.len();
        fit(field, name, b'L')?;
        // Nothing else says that this is one, once the `/` is cut off.
        if is_cut && name.ends_with(b"/") {
            header.set_entry_type(tar::EntryType::Directory);
        }
    }
    header.set_size(size);
    header.set_cksum();
    headers.extend(header.as_bytes());
    write_as_stored(to, &headers, data, size)
}

/// Write the member `entry` under the name `name`, with `staged` for its data if
/// that is another's: its own header but for the name, and what its pax header
/// has of anything but the name, the link and the size.
pub fn write_renamed<R: Read>(
    to: &mut impl Write,
    entry: &mut tar::Entry<'_, R>,
    name: &str,
    staged: Option<&[u8]>,
) -> Result<()> {
    let link = entry.link_name_bytes().map(Cow::into_owned);
    let header = entry.header().clone();
    let mut records = Vec::new();
    for record in entry.pax_extensions()?.into_iter().flatten() {
        let record = record.context("reading a pax header")?;
        let key = record.key_bytes();
        if ![&b"path"[..], b"linkpath", b"size"].contains(&key) {
            records.extend(pax_record(key, record.value_bytes()));
        }
    }
    if !records.is_empty() {
        // With a name, which the crate's own has none of: some readers take a
        // header without one for the end of the tar.
        let mut pax = tar::Header::new_ustar();
        pax.set_mode(0o644);
        pax.set_entry_type(tar::EntryType::XHeader);
        let size = records.len() as u64;
        write_named(to, pax, b"PaxHeaders/member", None, &mut &*records, size)?;
    }
    let link = link.filter(|_| header.entry_type().is_symlink());
    let (name, link) = (name.as_bytes(), link.as_deref());
    match (link, staged) {
        (Some(_), _) => write_named(to, header, name, link, &mut io::empty(), 0),
        (None, Some(mut staged)) => {
            let size = staged.len() as u64;
            write_named(to, header, name, None, &mut staged, size)
        }
        (None, None) => {
            let size = entry.size();
            write_named(to, header, name, None, entry, size)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pax_record_counts_its_own_length() {
        for len in 0..1100 {
            let record = pax_record(b"key", &vec![b'v'; len][..]);
            let told = record.split(|&b| b == b' ').next().unwrap();
            let told: usize = std::str::from_utf8(told).unwrap().parse().unwrap();
            assert_eq!(told, record.len());
        }
    }
}
