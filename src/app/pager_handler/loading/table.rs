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
    let failed = |e: std::io::Error| format!("read {}: {e}", request.path.display());
    let most = request.limits.table;
    let mut parts = FileParts::open(read, most).map_err(failed)?;
    let size = std::fs::metadata(read).map_or(0, |m| m.len());
    let (mut text, mut ended) = head(&mut parts, part).map_err(failed)?;
    if parts.is_binary() {
        return Ok(false);
    }
    let Some(separator) = separator_of(&request.path, &text, ended) else {
        return Ok(!send(Piece::NotATable));
    };
    let mut splitter = Splitter::new(separator);
    let (mut taken, mut count, mut expected) = (0, 0, 0);
    loop {
        taken += text.len();
        let rows = if ended {
            splitter.feed(&text).into_iter().chain(splitter.finish())
        } else {
            splitter.feed(&text).into_iter().chain(None)
        };
        for rows in rows {
            count += rows.len();
            if expected == 0 {
                let whole = size.min(most) as usize;
                expected = (whole / taken.max(1) + 1).saturating_mul(rows.len());
            }
            let piece = Piece::Rows {
                separator,
                rows,
                expected,
            };
            if !send(piece) {
                return Ok(true);
            }
        }
        if ended {
            break;
        }
        let more = parts.next(part).map_err(failed)?;
        ended = more.is_none();
        text = more.unwrap_or_default();
        if parts.is_binary() {
            let view = hex_view(read, &name_of(&request.path), &request.theme)?;
            send(Piece::Instead(Box::new(view)));
            return Ok(true);
        }
    }
    let rows = count.saturating_sub(1);
    let end = Piece::End {
        not_utf8: parts.not_utf8,
        cut: parts
            .cut
            .then(|| cut_line(rows, "rows", size, &request.theme)),
        changed: parts.changed(),
        file: parts.stamp,
    };
    if send(end) {
        send(Piece::Side(None));
    }
    Ok(true)
}
