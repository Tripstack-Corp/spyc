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
    mut each: impl FnMut(&[u8], &mut tar::Entry<'_, Tap<R>>) -> Result<()>,
) -> Result<bool> {
    let kept = Rc::new(RefCell::new(Kept::default()));
    let tap = Tap {
        from,
        kept: Rc::clone(&kept),
    };
    let mut tar = tar::Archive::new(tap);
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
        tar.into_inner().from,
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

/// Write the member `entry` under the name `out`, with `staged` for its data if
/// that is another's: its own header but for the name, and what its pax header
/// has of anything but the name, the link and the size.
pub fn write_renamed<R: Read, W: Write>(
    to: &mut tar::Builder<W>,
    entry: &mut tar::Entry<'_, R>,
    out: &str,
    staged: Option<&[u8]>,
) -> Result<()> {
    let link = entry.link_name_bytes().map(Cow::into_owned);
    let mut header = entry.header().clone();
    // The crate sets a name that fits its field and leaves the old one's
    // folders in front of it.
    if let Some(ustar) = header.as_ustar_mut() {
        ustar.prefix.fill(0);
    }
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
        pax.set_path("PaxHeaders/member")?;
        pax.set_mode(0o644);
        pax.set_size(records.len() as u64);
        pax.set_entry_type(tar::EntryType::XHeader);
        pax.set_cksum();
        to.append(&pax, &*records)?;
    }
    if let Some(link) = link.filter(|_| header.entry_type().is_symlink()) {
        header.set_size(0);
        to.append_link(&mut header, out, OsStr::from_bytes(&link))?;
    } else if let Some(staged) = staged {
        header.set_size(staged.len() as u64);
        to.append_data(&mut header, out, staged)?;
    } else {
        header.set_size(entry.size());
        to.append_data(&mut header, out, entry)?;
    }
    Ok(())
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
