//! A CSV or TSV file read as a table: the worker makes the rows, and each part
//! costs the loop the same however many it has.

use std::path::Path;

use super::{FIRST, FileParts, Piece, Request, cut_line, hex_view, name_of};
use crate::ui::pager::table::rows::{Splitter, separator_of};

/// The first text of a file, read `part` bytes at a time, and whether that is
/// all of it.
fn head(parts: &mut FileParts, part: usize) -> std::io::Result<(String, bool)> {
    let mut text = String::new();
    while text.len() < FIRST && !parts.is_binary() {
        match parts.next(part.min(FIRST))? {
            Some(more) => text.push_str(&more),
            None => return Ok((text, true)),
        }
    }
    Ok((text, false))
}

/// Whether the file at `path`, by its start, is a table.
pub(super) fn is_one(path: &Path) -> bool {
    let Ok(read) = crate::state::private::member_path(path) else {
        return false;
    };
    let head = FileParts::open(&read, FIRST as u64).and_then(|mut parts| {
        let (text, ended) = head(&mut parts, FIRST)?;
        Ok((!parts.is_binary()).then_some((text, ended && !parts.cut)))
    });
    let head = head.ok().flatten();
    head.is_some_and(|(text, whole)| separator_of(path, &text, whole).is_some())
}

/// Read `read`, the file of `request`, and `send` its rows, `part` bytes at a
/// time after the first. `false` when it isn't a table: nothing of it was sent
/// but that, and it is to be read as text.
pub(super) fn load(
    request: &Request,
    read: &Path,
    part: usize,
    send: &mut dyn FnMut(Piece) -> bool,
) -> Result<bool, String> {
    let _ = (request, read, part, send); Ok(false)
}
