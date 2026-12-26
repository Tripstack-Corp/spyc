//! A text file read a part at a time, from its start, as the pager shows it:
//! the parts put together are the whole file's text, whatever their size.
//! U+FFFD goes where `:grep` and the git views put it, and never takes a
//! newline, so a line has one number in all of them.

use std::fs::File;
use std::io::{self, Read as _};
use std::path::Path;

/// The first bytes of a file, where a NUL says that it is binary, as `grep`
/// and git have it.
const SNIFFED: usize = 8192;

/// A file being read. What it held when each part was read is what is shown:
/// one that is written to meanwhile is read to the end it then has.
pub struct FileParts {
    file: File,
    /// The start of a character whose other bytes the next part has.
    carry: Vec<u8>,
    /// The bytes read, and the most that are.
    read: u64,
    limit: u64,
    nul: bool,
    /// Binary by its first bytes.
    binary: bool,
    ended: bool,
    /// Some bytes weren't UTF-8 and were given as U+FFFD.
    pub not_utf8: bool,
    /// The file goes on past the limit.
    pub cut: bool,
}

impl FileParts {
    /// Read `path`, no more than its first `limit` bytes.
    pub fn open(path: &Path, limit: u64) -> io::Result<Self> {
        Ok(Self {
            file: File::open(path)?,
            carry: Vec::new(),
            read: 0,
            limit,
            nul: false,
            binary: false,
            ended: false,
            not_utf8: false,
            cut: false,
        })
    }

    /// The text of the next `size` bytes or so, with U+FFFD in place of bytes
    /// that aren't UTF-8; `None` at the end.
    pub fn next(&mut self, size: usize) -> io::Result<Option<String>> {
        while !self.ended {
            let text = self.part(size)?;
            if !text.is_empty() {
                return Ok(Some(text));
            }
        }
        Ok(None)
    }

    fn part(&mut self, size: usize) -> io::Result<String> {
        let first = self.read == 0;
        let mut bytes = std::mem::take(&mut self.carry);
        let kept = bytes.len();
        let room = self.limit - self.read;
        let got = (&mut self.file)
            .take(room.min(size as u64))
            .read_to_end(&mut bytes)?;
        self.read += got as u64;
        self.nul |= bytes[kept..].contains(&0);
        if first {
            let utf16 = bytes.starts_with(b"\xff\xfe") || bytes.starts_with(b"\xfe\xff");
            self.binary = utf16 || bytes[..bytes.len().min(SNIFFED)].contains(&0);
        }
        let tail = cut_character(&bytes);
        if got < size {
            self.ended = true;
            // The longest character is four bytes, so three more tell whether
            // one goes on past the limit.
            let mut after = bytes[bytes.len() - tail..].to_vec();
            self.cut =
                self.read == self.limit && (&mut self.file).take(3).read_to_end(&mut after)? > 0;
            let goes_on =
                std::str::from_utf8(&after).map_or_else(|e| e.valid_up_to() > 0, |_| true);
            if self.cut && tail > 0 && goes_on {
                bytes.truncate(bytes.len() - tail);
            }
        } else {
            self.carry = bytes.split_off(bytes.len() - tail);
        }
        Ok(String::from_utf8(bytes).unwrap_or_else(|e| {
            self.not_utf8 = true;
            String::from_utf8_lossy_owned(e.into_bytes())
        }))
    }

    /// Whether what was read so far says the file is binary: by its first
    /// bytes, or by a NUL further on when it isn't UTF-8 either.
    pub const fn is_binary(&self) -> bool {
        self.binary || (self.nul && self.not_utf8)
    }
}

/// How many bytes at the end of `bytes` are the start of a character.
fn cut_character(bytes: &[u8]) -> usize {
    let cut = (1..=bytes.len().min(3)).find(|n| {
        std::str::from_utf8(&bytes[bytes.len() - n..])
            .is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none())
    });
    cut.unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `bytes` read `size` at a time: the text, and what it says of the file.
    fn parts(bytes: &[u8], size: usize, limit: u64) -> (String, FileParts) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("f");
        std::fs::write(&path, bytes).unwrap();
        let mut parts = FileParts::open(&path, limit).unwrap();
        let mut text = String::new();
        while let Some(part) = parts.next(size).unwrap() {
            text.push_str(&part);
        }
        (text, parts)
    }

    /// Wherever the parts are cut, they add up to the whole file's text.
    #[test]
    fn parts_of_any_size_add_up_to_the_file() {
        for bytes in [
            "déjà 漢字 😀\nend".as_bytes(),
            b"caf\xe9\nna\xefve \xf0\x9f\x98 x\xe2\x82",
            b"\xe9",
            b"\xf0\x9f",
            b"",
        ] {
            let whole = String::from_utf8_lossy(bytes);
            for size in 1..=bytes.len() + 1 {
                let (text, read) = parts(bytes, size, u64::MAX);
                assert_eq!(text, whole, "{bytes:?} in parts of {size}");
                assert_eq!(read.not_utf8, std::str::from_utf8(bytes).is_err());
                assert!(!read.cut && !read.is_binary());
            }
        }
    }

    /// The limit can fall inside a character, after any of its bytes. That
    /// character is left out, and the file isn't called something it isn't.
    #[test]
    fn a_character_the_limit_cuts_in_two_is_no_bad_byte() {
        for character in ["é", "€", "😀"] {
            let bytes = format!("xx{}", character.repeat(20));
            for limit in 2..bytes.len() {
                for size in [1, 7, 1000] {
                    let (text, read) = parts(bytes.as_bytes(), size, limit as u64);
                    let whole = limit - (limit - 2) % character.len();
                    assert_eq!(text, bytes[..whole], "{limit} in parts of {size}");
                    assert!(read.cut && !read.not_utf8);
                }
            }
        }
    }

    /// The byte before the limit can look like the start of a character and be
    /// an odd byte: what follows it in the file tells. So does the file's end.
    #[test]
    fn an_odd_byte_just_before_the_limit_or_the_end_is_given_as_a_mark() {
        for odd in [0xe9, 0xc3, 0xf0] {
            for (after, cut) in [(&b"xxxx"[..], true), (b"", false)] {
                let bytes = [&b"abc"[..], &[odd], after].concat();
                for size in [1, 4, 100] {
                    let (text, read) = parts(&bytes, size, 4);
                    assert_eq!(text, "abc\u{fffd}");
                    assert_eq!((read.not_utf8, read.cut), (true, cut));
                }
            }
        }
    }

    /// A NUL among the first bytes, UTF-16's mark, or a NUL further on in a
    /// file that isn't UTF-8 either.
    #[test]
    fn what_is_binary_in_parts_is_what_is_binary_whole() {
        let long = [b'a'; 9000];
        for (bytes, binary) in [
            (b"\xe9\0".to_vec(), true),
            (b"\xff\xfe\x22\x6f".to_vec(), true),
            ([&long[..], b"\xe9\0\n"].concat(), true),
            ([&long[..], b"\0\n"].concat(), false),
            ([&long[..], b"\xe9\n"].concat(), false),
        ] {
            assert_eq!(parts(&bytes, 8500, u64::MAX).1.is_binary(), binary);
        }
    }
}
