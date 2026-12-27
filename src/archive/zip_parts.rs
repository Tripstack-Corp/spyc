//! A zip's members as they are stored: where the bytes of each are, and those
//! bytes in another zip.
//!
//! The `zip` crate merges two members of one name and says nothing, and a raw
//! copy by it writes a new header from what it modelled. So a write goes by this
//! instead: the directory as it is in the file, every record of it, and each
//! member's own bytes, headers and all. What it finds that belongs to no member
//! is a reason to write nothing ([`super::scan::assess`]), as a write would drop
//! it.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead as _, BufReader, BufWriter, Cursor, Read, Seek as _, SeekFrom, Write as _};
use std::ops::Range;
use std::os::unix::fs::FileExt as _;

use anyhow::{Context as _, Result, bail, ensure};

const LOCAL: &[u8] = b"PK\x03\x04";
const RECORD: &[u8] = b"PK\x01\x02";
const END: &[u8] = b"PK\x05\x06";
const END64: &[u8] = b"PK\x06\x06";
const LOCATOR64: &[u8] = b"PK\x06\x07";
const DESCRIPTOR: &[u8] = b"PK\x07\x08";

/// The size of a record, a local header and the end, before what varies.
const RECORD_LEN: usize = 46;
const LOCAL_LEN: usize = 30;
const END_LEN: usize = 22;

/// The extra field with the numbers too large for a header, and the one with
/// another name for the member.
const WIDE_FIELD: u16 = 0x0001;
const NAME_FIELD: u16 = 0x7075;

const HAS_DESCRIPTOR: u16 = 1 << 3;
const IS_UTF8: u16 = 1 << 11;

/// The longest run of zeros between members that is looked at: more is data.
const PADDING: u64 = 64 * 1024;

/// Some programs end a zip with one, and every reader of the zip has passed over
/// it. So it is carried across: that costs nothing, and leaves nothing to say.
const NEWLINE: &[u8] = b"\n";

/// What a write says when the file isn't what it was as the write began.
const CHANGED: &str = "the zip has changed";

const NO_RECORD: &str = "a new member has no record";

const fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

const fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    bytes[at..at + value.len()].copy_from_slice(value);
}

fn put_len(bytes: &mut [u8], at: usize, len: usize) -> Result<()> {
    let len = u16::try_from(len).context("a zip's header would be too long")?;
    put(bytes, at, &len.to_le_bytes());
    Ok(())
}

/// `file` from `at` on, leaving its own position alone.
struct At<'a> {
    file: &'a File,
    at: u64,
}

impl Read for At<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.file.read_at(buf, self.at)?;
        self.at += n as u64;
        Ok(n)
    }
}

/// Up to `len` bytes of `file` at `at`: fewer where it ends.
fn bytes_at(file: &File, at: u64, len: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = At { file, at }.take(len as u64).read_to_end(&mut out);
    out
}

/// The data of the extra field `id` in `extra`.
fn field(extra: &[u8], id: u16) -> Option<Range<usize>> {
    let mut at = 0;
    while at + 4 <= extra.len() {
        let data = at + 4..at + 4 + usize::from(u16_at(extra, at + 2));
        if data.end > extra.len() {
            return None;
        }
        if u16_at(extra, at) == id {
            return Some(data);
        }
        at = data.end;
    }
    None
}

/// One member's record in the directory, as it is there.
struct Record(Vec<u8>);

impl Record {
    /// The next record in `from`; `None` once what is next is no record.
    fn next(from: &mut impl Read) -> Option<Self> {
        let mut bytes = [0; RECORD_LEN].to_vec();
        from.read_exact(&mut bytes).ok()?;
        if !bytes.starts_with(RECORD) {
            return None;
        }
        let more: usize = [28, 30, 32]
            .map(|at| usize::from(u16_at(&bytes, at)))
            .iter()
            .sum();
        bytes.resize(RECORD_LEN + more, 0);
        from.read_exact(&mut bytes[RECORD_LEN..]).ok()?;
        Some(Self(bytes))
    }

    fn flags(&self) -> u16 {
        u16_at(&self.0, 8)
    }

    fn name(&self) -> Range<usize> {
        RECORD_LEN..RECORD_LEN + usize::from(u16_at(&self.0, 28))
    }

    fn extra(&self) -> Range<usize> {
        let from = self.name().end;
        from..from + usize::from(u16_at(&self.0, 30))
    }

    fn comment(&self) -> &[u8] {
        &self.0[self.extra().end..]
    }

    /// The member's size, its size as stored and the place of its local header.
    /// One too large for the record is in the wide field, in this order.
    fn numbers(&self) -> Option<[u64; 3]> {
        let extra = &self.0[self.extra()];
        let mut wide = field(extra, WIDE_FIELD)
            .map_or(&[][..], |data| &extra[data])
            .as_chunks::<8>()
            .0
            .iter()
            .map(|n| u64::from_le_bytes(*n));
        let mut number = |at| match u32_at(&self.0, at) {
            u32::MAX => wide.next(),
            n => Some(u64::from(n)),
        };
        Some([number(24)?, number(20)?, number(42)?])
    }

    /// Say that the member's local header is at `at`.
    fn move_to(&mut self, at: u64) -> Result<()> {
        let is_wide = |at: usize| u32_at(&self.0, at) == u32::MAX;
        let was_wide = is_wide(42);
        if let Ok(at) = u32::try_from(at)
            && at != u32::MAX
            && !was_wide
        {
            put(&mut self.0, 42, &at.to_le_bytes());
            return Ok(());
        }
        let before = 8 * (usize::from(is_wide(24)) + usize::from(is_wide(20)));
        let place = at.to_le_bytes();
        let Range { start, end } = self.extra();
        match field(&self.0[start..end], WIDE_FIELD) {
            Some(data) if was_wide => {
                put(&mut self.0, start + data.start + before, &place);
                return Ok(());
            }
            Some(data) => {
                let to = start + data.start + before.min(data.len());
                put_len(&mut self.0, start + data.start - 2, data.len() + 8)?;
                self.0.splice(to..to, place);
                put_len(&mut self.0, 30, end - start + 8)?;
            }
            None => {
                let mut new = WIDE_FIELD.to_le_bytes().to_vec();
                new.extend(8u16.to_le_bytes());
                new.extend(place);
                put_len(&mut self.0, 30, end - start + new.len())?;
                self.0.splice(start..start, new);
            }
        }
        put(&mut self.0, 42, &u32::MAX.to_le_bytes());
        let needs = u16_at(&self.0, 6).max(45);
        put(&mut self.0, 6, &needs.to_le_bytes());
        Ok(())
    }

    /// Give the member another name, and `comment` if its own can't stay beside
    /// it.
    fn rename(&mut self, name: &str, comment: Option<&str>) -> Result<()> {
        let extra = without_name(&self.0[self.extra()]);
        let comment = comment.map_or_else(|| self.comment().to_vec(), |c| c.as_bytes().to_vec());
        self.0.truncate(RECORD_LEN);
        if !name.is_ascii() {
            let flags = self.flags() | IS_UTF8;
            put(&mut self.0, 8, &flags.to_le_bytes());
        }
        for (at, part) in [(28, name.as_bytes()), (30, &extra), (32, &comment)] {
            put_len(&mut self.0, at, part.len())?;
            self.0.extend(part);
        }
        Ok(())
    }
}

/// The extra fields `extra`, without one that has the member's old name.
fn without_name(extra: &[u8]) -> Vec<u8> {
    let mut out = extra.to_vec();
    while let Some(data) = field(&out, NAME_FIELD) {
        out.drain(data.start - 4..data.end);
    }
    out
}

/// Where one member is in the file.
struct Part {
    record: u64,
    /// Its local header, its data and the descriptor after it.
    stored: Range<u64>,
}

/// Every member of a zip, in the order of its directory, and what is odd about
/// the file that holds them.
#[derive(Default)]
pub struct ZipParts {
    parts: Vec<Part>,
    /// Members with a name that one before them has.
    pub duplicates: usize,
    /// Members whose own bytes aren't where the directory says, and those the
    /// end of the zip doesn't count.
    pub damaged: usize,
    /// There are bytes that belong to no member and to no part of the zip.
    pub unlisted: bool,
    /// What follows the end of the zip, and a write puts there again: nothing, or
    /// [`NEWLINE`].
    after: &'static [u8],
}

impl ZipParts {
    /// The parts of `zip`, which was read from `file`.
    pub fn of<R>(file: &File, zip: &zip::ZipArchive<R>) -> Result<Self>
    where
        R: Read + std::io::Seek,
    {
        let start = zip.central_directory_start();
        let mut out = Self::default();
        let mut names = HashSet::new();
        let mut directory = BufReader::new(At { file, at: start });
        let mut at = start;
        while let Some(record) = Record::next(&mut directory) {
            if !names.insert(record.0[record.name()].to_vec()) {
                out.duplicates += 1;
            }
            match stored(file, &record, zip.offset(), start) {
                Some(stored) => out.parts.push(Part { record: at, stored }),
                None => out.damaged += 1,
            }
            at += record.0.len() as u64;
        }
        out.damaged += names.len().saturating_sub(zip.len());
        let after = after_end(file, at)?;
        out.unlisted = after.is_none() || (out.damaged == 0 && out.has_gap(file, start));
        out.after = after.unwrap_or_default();
        Ok(out)
    }

    /// Whether data is between two members, before the first one or after the
    /// last, up to `end`.
    fn has_gap(&self, file: &File, end: u64) -> bool {
        let mut stored: Vec<_> = self.parts.iter().map(|part| &part.stored).collect();
        stored.sort_unstable_by_key(|range| range.start);
        let mut at = 0;
        for range in stored.into_iter().chain([&(end..end)]) {
            if range.start > at && has_data(file, at..range.start) {
                return true;
            }
            at = at.max(range.end);
        }
        false
    }

    /// An error when a write by these parts would drop something, for an index
    /// that holds `listed` members of the zip.
    pub fn check(&self, listed: usize) -> Result<()> {
        ensure!(
            self.duplicates == 0
                && self.damaged == 0
                && !self.unlisted
                && self.parts.len() == listed,
            "it holds more than spyc lists, which a write would drop"
        );
        Ok(())
    }
}

/// Where the member of `record` is stored, in a zip that is at `offset` and has
/// its directory at `end`.
fn stored(file: &File, record: &Record, offset: u64, end: u64) -> Option<Range<u64>> {
    let numbers = record.numbers()?;
    let start = numbers[2].checked_add(offset)?;
    let local = bytes_at(file, start, LOCAL_LEN);
    if local.len() < LOCAL_LEN || !local.starts_with(LOCAL) {
        return None;
    }
    let mut to = start
        .checked_add(local_len(&local) as u64)?
        .checked_add(numbers[1])?;
    if (record.flags() | u16_at(&local, 6)) & HAS_DESCRIPTOR != 0 {
        to += descriptor_len(file, to, record, numbers) as u64;
    }
    (to <= end).then_some(start..to)
}

/// The size of a whole local header, its name and extra fields too.
fn local_len(local: &[u8]) -> usize {
    LOCAL_LEN + usize::from(u16_at(local, 26)) + usize::from(u16_at(local, 28))
}

/// How long the descriptor at `at` is. Nothing says which of its four forms it
/// has, so the one that tells what the record does.
fn descriptor_len(file: &File, at: u64, record: &Record, [size, packed, _]: [u64; 3]) -> usize {
    let found = bytes_at(file, at, 24);
    let crc = &record.0[16..20];
    let (size, packed) = (size.to_le_bytes(), packed.to_le_bytes());
    for sign in [DESCRIPTOR, b""] {
        for wide in [8, 4] {
            let told = [sign, crc, &packed[..wide], &size[..wide]].concat();
            if found.starts_with(&told) {
                return told.len();
            }
        }
    }
    0
}

fn has_data(file: &File, range: Range<u64>) -> bool {
    let len = range.end - range.start;
    if len > PADDING {
        return true;
    }
    let mut from = BufReader::new(
        At {
            file,
            at: range.start,
        }
        .take(len),
    );
    loop {
        match from.fill_buf() {
            Ok([]) => return false,
            Ok(bytes) if bytes.iter().all(|&b| b == 0) => {
                let n = bytes.len();
                from.consume(n);
            }
            _ => return true,
        }
    }
}

/// What a write is to put after the end of the zip that follows a directory which
/// stops at `at`, comment and all. Filling is nothing: `bsdtar` ends a zip it
/// writes to a pipe with zeros. `None` when that isn't the end of a zip, or
/// something else follows it.
fn after_end(file: &File, mut at: u64) -> std::io::Result<Option<&'static [u8]>> {
    let wide = bytes_at(file, at, 56);
    if wide.starts_with(END64) {
        // More than the fixed fields is data for some program.
        if wide.get(4..12) != Some(&44u64.to_le_bytes()) {
            return Ok(None);
        }
        at += 56;
    }
    if bytes_at(file, at, 4) == LOCATOR64 {
        at += 20;
    }
    let end = bytes_at(file, at, END_LEN);
    if end.len() < END_LEN || !end.starts_with(END) {
        return Ok(None);
    }
    let to = at + END_LEN as u64 + u64::from(u16_at(&end, 20));
    let size = file.metadata()?.len();
    if to > size {
        return Ok(None);
    }
    if bytes_at(file, to, NEWLINE.len() + 1) == NEWLINE {
        return Ok(Some(NEWLINE));
    }
    Ok((!has_data(file, to..size)).then_some(&[]))
}

/// A zip being written, a member after the other.
pub struct NewZip {
    out: BufWriter<File>,
    at: u64,
    directory: Vec<u8>,
    members: u64,
}

impl NewZip {
    /// A zip in `out`, an empty file open for reading too.
    pub fn new(out: File) -> Self {
        Self {
            out: BufWriter::new(out),
            at: 0,
            directory: Vec::new(),
            members: 0,
        }
    }

    /// Carry the member `parts` has at `pos` across from `file`: every byte of
    /// it but its place, and its name if it is `renamed`.
    pub fn carry(
        &mut self,
        file: &File,
        parts: &ZipParts,
        pos: usize,
        renamed: Option<&Renamed>,
    ) -> Result<()> {
        let part = parts.parts.get(pos).context("a member is gone")?;
        let directory = At {
            file,
            at: part.record,
        };
        let mut record = Record::next(&mut BufReader::new(directory)).context(CHANGED)?;
        let mut stored = part.stored.clone();
        let at = self.at;
        if let Some(new) = renamed {
            let recoded = !new.name.is_ascii()
                && record.flags() & IS_UTF8 == 0
                && !record.comment().is_ascii();
            let comment = recoded.then_some(new.comment.as_str());
            record.rename(&new.name, comment)?;
            let (was, header) = renamed_header(file, stored.start, &new.name)?;
            self.out.write_all(&header)?;
            self.at += header.len() as u64;
            stored.start += was;
        }
        let len = stored.end - stored.start;
        let mut from = At {
            file,
            at: stored.start,
        }
        .take(len);
        let copied = std::io::copy(&mut from, &mut self.out)?;
        ensure!(copied == len, CHANGED);
        self.at += len;
        record.move_to(at)?;
        self.directory.extend(record.0);
        self.members += 1;
        Ok(())
    }

    /// [`Self::with_new`], the members made in memory first: for small ones, of
    /// which there may be thousands between members carried across. The file is
    /// only written on, never read back or cut.
    pub fn add_small(
        &mut self,
        add: impl FnOnce(&mut zip::ZipWriter<Cursor<Vec<u8>>>) -> Result<()>,
    ) -> Result<()> {
        let mut new = zip::ZipWriter::new(Cursor::new(Vec::new()));
        add(&mut new)?;
        let new = new.finish_into_readable()?;
        let start = usize::try_from(new.central_directory_start())?;
        let count = new.len();
        let bytes = new.into_inner().into_inner();
        let (stored, mut directory) = bytes.split_at(start);
        for _ in 0..count {
            let mut record = Record::next(&mut directory).context(NO_RECORD)?;
            let [.., at] = record.numbers().context(NO_RECORD)?;
            record.move_to(self.at + at)?;
            self.directory.extend(record.0);
            self.members += 1;
        }
        self.out.write_all(stored)?;
        self.at += stored.len() as u64;
        Ok(())
    }

    /// Put the members `add` writes after those there are.
    pub fn with_new(
        mut self,
        add: impl FnOnce(&mut zip::ZipWriter<File>) -> Result<()>,
    ) -> Result<Self> {
        self.out.flush()?;
        let file = self
            .out
            .into_inner()
            .map_err(std::io::IntoInnerError::into_error)?;
        let mut new = zip::ZipWriter::new(file);
        add(&mut new)?;
        // The crate ends the zip with a directory of its own members alone,
        // whose places are from the file's start. They go after ours.
        let new = new.finish_into_readable()?;
        let start = new.central_directory_start();
        let count = new.len();
        let mut file = new.into_inner();
        let mut from = BufReader::new(At {
            file: &file,
            at: start,
        });
        for _ in 0..count {
            let record = Record::next(&mut from).context(NO_RECORD)?;
            self.directory.extend(record.0);
            self.members += 1;
        }
        drop(from);
        file.set_len(start)?;
        file.seek(SeekFrom::Start(start))?;
        self.at = start;
        self.out = BufWriter::new(file);
        Ok(self)
    }

    /// Write the directory, the zip's `comment` and what followed the end of the
    /// zip with the members `parts`.
    pub fn finish(mut self, comment: &[u8], parts: &ZipParts) -> Result<()> {
        let size = self.directory.len() as u64;
        self.out.write_all(&self.directory)?;
        self.out
            .write_all(&end(self.members, size, self.at, comment)?)?;
        self.out.write_all(parts.after)?;
        self.out.flush()?;
        Ok(())
    }
}

/// The local header at `at` with another name, and the size it had.
fn renamed_header(file: &File, at: u64, name: &str) -> Result<(u64, Vec<u8>)> {
    let mut local = bytes_at(file, at, LOCAL_LEN);
    ensure!(local.len() == LOCAL_LEN, CHANGED);
    let was = local_len(&local);
    let name_len = usize::from(u16_at(&local, 26));
    let rest = bytes_at(file, at + LOCAL_LEN as u64, was - LOCAL_LEN);
    ensure!(rest.len() == was - LOCAL_LEN, CHANGED);
    let extra = without_name(&rest[name_len..]);
    if !name.is_ascii() {
        let flags = u16_at(&local, 6) | IS_UTF8;
        put(&mut local, 6, &flags.to_le_bytes());
    }
    put_len(&mut local, 26, name.len())?;
    put_len(&mut local, 28, extra.len())?;
    local.extend(name.as_bytes());
    local.extend(extra);
    Ok((was as u64, local))
}

/// A member's new name, and its comment as text.
pub struct Renamed {
    pub name: String,
    pub comment: String,
}

/// The end of a zip of `members`, whose directory is `size` bytes at `start`.
fn end(members: u64, size: u64, start: u64, comment: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let count = u16::try_from(members).unwrap_or(u16::MAX);
    let [size32, start32] = [size, start].map(|n| u32::try_from(n).unwrap_or(u32::MAX));
    if count == u16::MAX || size32 == u32::MAX || start32 == u32::MAX {
        out.extend(END64);
        out.extend(44u64.to_le_bytes());
        out.extend([45, 0, 45, 0]);
        out.extend([0; 8]);
        for n in [members, members, size, start] {
            out.extend(n.to_le_bytes());
        }
        out.extend(LOCATOR64);
        out.extend([0; 4]);
        out.extend((start + size).to_le_bytes());
        out.extend(1u32.to_le_bytes());
    }
    let Ok(comment_len) = u16::try_from(comment.len()) else {
        bail!("the zip's comment is too long");
    };
    out.extend(END);
    out.extend([0; 4]);
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(size32.to_le_bytes());
    out.extend(start32.to_le_bytes());
    out.extend(comment_len.to_le_bytes());
    out.extend(comment);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(size: u32, packed: u32, at: u32, extra: &[u8]) -> Record {
        let mut out = vec![0; RECORD_LEN];
        put(&mut out, 0, RECORD);
        put(&mut out, 20, &packed.to_le_bytes());
        put(&mut out, 24, &size.to_le_bytes());
        put(&mut out, 42, &at.to_le_bytes());
        for (at, part) in [(28, &b"name"[..]), (30, extra), (32, b"note")] {
            put_len(&mut out, at, part.len()).unwrap();
            out.extend(part);
        }
        Record(out)
    }

    fn wide(numbers: &[u64]) -> Vec<u8> {
        let mut out = WIDE_FIELD.to_le_bytes().to_vec();
        out.extend(u16::try_from(numbers.len() * 8).unwrap().to_le_bytes());
        out.extend(numbers.iter().flat_map(|n| n.to_le_bytes()));
        out
    }

    /// A place past 4 GiB goes in the wide field, beside what is there.
    #[test]
    fn a_record_says_where_its_member_is_however_far() {
        const MAX: u32 = u32::MAX;
        const FAR: u64 = 5 << 32;
        let other = [0x77, 0x77, 2, 0, 1, 2];
        for (size, packed, at, extra) in [
            (7, 5, 9, vec![]),
            (7, 5, 9, other.to_vec()),
            (7, 5, MAX, wide(&[9])),
            (MAX, MAX, 9, wide(&[7, 5])),
            (MAX, 5, 9, [&other[..], &wide(&[7])].concat()),
            (MAX, MAX, MAX, [wide(&[7, 5, 9]), other.to_vec()].concat()),
        ] {
            for to in [0, 100, u64::from(MAX) - 1, u64::from(MAX), FAR] {
                let mut record = record(size, packed, at, &extra);
                assert_eq!(record.numbers(), Some([7, 5, 9]));
                record.move_to(to).unwrap();
                let what = format!("{size} {packed} {at} to {to}");
                assert_eq!(record.numbers(), Some([7, 5, to]), "{what}");
                let again = Record::next(&mut &*record.0).expect("a whole record");
                assert_eq!(&again.0[again.name()], b"name", "{what}");
                assert_eq!(again.comment(), b"note", "{what}");
                let kept = field(&again.0[again.extra()], 0x7777).is_some();
                assert_eq!(kept, field(&extra, 0x7777).is_some(), "{what}");
            }
        }
    }

    /// The end of a zip too large for its fields is one the crate reads.
    #[test]
    fn a_large_zip_has_a_wide_end() {
        let small = end(3, 10, 20, b"note").unwrap();
        assert!(small.starts_with(END) && small.ends_with(b"note"));
        for (members, size, start) in [(70_000, 10, 20), (3, 10, 5 << 32)] {
            let out = end(members, size, start, b"").unwrap();
            assert!(out.starts_with(END64));
            let locator = &out[56..76];
            assert!(locator.starts_with(LOCATOR64));
            assert_eq!(locator[8..16], (start + size).to_le_bytes());
            assert_eq!(out[24..32], members.to_le_bytes());
            assert_eq!(out.len(), 56 + 20 + END_LEN);
        }
    }
}
