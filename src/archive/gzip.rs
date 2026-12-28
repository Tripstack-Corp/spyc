//! A gzip as `gzip` reads one: its parts one after the other, then nothing but
//! zeros, if anything. A tape is filled with them, and so is a disk image.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek as _, SeekFrom, Write};

use flate2::bufread::GzDecoder;
use flate2::write::GzEncoder;
use flate2::{Compression, GzBuilder};

/// What is in every part of the gzip `R`.
pub struct Parts<R> {
    /// `None` once the last one is read.
    part: Option<GzDecoder<R>>,
}

impl<R: BufRead> Parts<R> {
    pub fn new(from: R) -> Self {
        Self {
            part: Some(GzDecoder::new(from)),
        }
    }
}

impl<R: BufRead> Read for Parts<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while let Some(part) = &mut self.part {
            let n = part.read(buf)?;
            if n > 0 || buf.is_empty() {
                return Ok(n);
            }
            let Some(mut rest) = self.part.take().map(GzDecoder::into_inner) else {
                break;
            };
            match rest.fill_buf()?.first().copied() {
                None => {}
                Some(0) => {
                    if !super::tar_parts::only_zeros_follow(rest, &false.into()) {
                        let why = "data after the zeros that fill the gzip";
                        return Err(io::Error::new(io::ErrorKind::InvalidData, why));
                    }
                }
                Some(_) => self.part = Some(GzDecoder::new(rest)),
            }
        }
        Ok(0)
    }
}

/// A gzip in `out` that says of itself what `old` does: the name and the time of
/// what is in it, and a comment. Not its extra field: what programs put there is
/// about how the old one was stored, as the length `bgzip` gives each part.
pub fn like<W: Write>(mut old: &File, out: W) -> io::Result<GzEncoder<W>> {
    old.seek(SeekFrom::Start(0))?;
    let old = GzDecoder::new(BufReader::new(old));
    let mut new = GzBuilder::new();
    if let Some(old) = old.header() {
        new = new
            .mtime(old.mtime())
            .operating_system(old.operating_system());
        if let Some(name) = old.filename() {
            new = new.filename(name);
        }
        if let Some(comment) = old.comment() {
            new = new.comment(comment);
        }
    }
    Ok(new.write(out, Compression::default()))
}
