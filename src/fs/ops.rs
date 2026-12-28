//! File-system operations, pure Rust: both the *mutating* ops
//! (`copy_tree`/`move_tree`/`remove_tree`/`*_selection_to`/`chmod_add_bits`)
//! and the read-side *viewer* helpers the file-display path needs
//! (`read_text`, `format_size`, `file_type_label`, `read_hex_window`).
//! The *styling* of the hex window into pager lines lives in the UI layer
//! ([`crate::ui::hex`]) — `fs` reads bytes, `ui` paints them.
//!
//! The mutating ops replace the old `sh -c "cp -r …"` shell-outs: portable (no
//! host `cp`/`mv`/`rm`), faster for small ops, and errors come back as typed
//! `io::Error`s. They mirror the common shape (recursive, symlink-preserving)
//! rather than every BSD flag; `std::fs::copy` carries Unix permissions but not
//! xattrs / ACLs / reflinks.

mod again;
mod apart;
mod arrive;
mod in_the_way;
mod kept;
mod moved;
mod named;
mod one_name;
mod own_source;
mod special;

pub use apart::{Apart, Left, end_running, end_with_the_last, take_away_now, untimed};
pub use arrive::{new_file, unpack_new};
pub use in_the_way::{InTheWay, as_listed};
pub use one_name::{Skipped, Why};
pub use own_source::Copies;

use super::atomic;
use apart::There;
use named::Named as _;
use std::fs;
use std::io;
use std::io::BufRead as _;
use std::io::Read as _;
use std::io::Seek as _;
use std::path::Path;
use std::path::PathBuf;

/// Soft cap above which the in-app pager loads only the first
/// `MAX_PAGER_LINES` lines of a file instead of the whole content.
/// Files past this cap will also skip syntect highlighting (it's
/// the dominant memory amplifier — every token allocates a styled
/// span). The user can press `p` in the pager to hand the file
/// off to `$PAGER` (less, by default) which mmap's huge files
/// efficiently.
pub const MAX_PAGER_BYTES: u64 = 5 * 1024 * 1024;

/// Hard cap on the line count we load when a file is past
/// `MAX_PAGER_BYTES`. 5000 is enough to glance at a header / spot-
/// check / find a pattern; full traversal of huge files belongs
/// in `$PAGER`.
pub const MAX_PAGER_LINES: usize = 5000;

/// A text file as the pager shows it.
pub struct FileText {
    /// What was read, with U+FFFD in place of bytes that aren't UTF-8.
    pub text: String,
    /// The file goes on past what was read.
    pub truncated: bool,
    /// Some bytes weren't UTF-8, so `text` isn't what the file holds.
    pub not_utf8: bool,
}

/// Read `path`, a file of `size` bytes that `shell::looks_like_text`, as text:
/// all of it up to `MAX_PAGER_BYTES`, else what [`read_truncated`] takes.
/// `None` when it is binary after all: not UTF-8, and with a NUL past the part
/// `looks_like_text` read, or UTF-16 by its byte-order mark, which has no NUL
/// when none of its text is ASCII.
///
/// U+FFFD goes where `:grep` and the git views put it, and never takes a
/// newline, so a line has one number in all of them.
pub fn read_text(path: &Path, size: u64) -> io::Result<Option<FileText>> {
    let (mut bytes, truncated) = if size > MAX_PAGER_BYTES {
        let (bytes, _, truncated) = read_truncated(path, MAX_PAGER_LINES)?;
        (bytes, truncated)
    } else {
        (fs::read(path)?, false)
    };
    if truncated {
        drop_cut_character(path, &mut bytes)?;
    }
    let (text, not_utf8) = match String::from_utf8(bytes) {
        Ok(text) => (text, false),
        Err(e) if e.as_bytes().contains(&0) || is_utf16(e.as_bytes()) => return Ok(None),
        Err(e) => (String::from_utf8_lossy_owned(e.into_bytes()), true),
    };
    Ok(Some(FileText {
        text,
        truncated,
        not_utf8,
    }))
}

/// Whether `bytes` start with UTF-16's byte-order mark, in either order.
fn is_utf16(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\xff\xfe") || bytes.starts_with(b"\xfe\xff")
}

/// Drop the UTF-8 character that `bytes`, the start of the file `path`, end
/// partway through, as a read cut at a byte count can. An odd byte that only
/// looks like the start of one stays: what follows it in the file tells.
fn drop_cut_character(path: &Path, bytes: &mut Vec<u8>) -> io::Result<()> {
    // The longest character is four bytes, so a cut one is at most three.
    let cut = (1..=bytes.len().min(3)).find(|n| {
        std::str::from_utf8(&bytes[bytes.len() - n..])
            .is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none())
    });
    let Some(n) = cut else { return Ok(()) };
    let start = bytes.len() - n;
    let mut character = bytes[start..].to_vec();
    let mut file = fs::File::open(path)?;
    file.seek(io::SeekFrom::Start(bytes.len() as u64))?;
    file.take(3).read_to_end(&mut character)?;
    if std::str::from_utf8(&character).map_or_else(|e| e.valid_up_to() > 0, |_| true) {
        bytes.truncate(start);
    }
    Ok(())
}

/// Read at most the first `max_lines` lines **or** `MAX_PAGER_BYTES` bytes of
/// `path`, whichever comes first. Returns `(content, total_lines_read,
/// truncated)`; `truncated` is true if either cap was hit before EOF (callers
/// use it to decide whether to skip syntect and emit a banner row).
///
/// The byte cap matters because this is the >`MAX_PAGER_BYTES` huge-file
/// fallback: `read_until` reads to the next `\n` regardless of size, so a
/// newline-less or very-long-line file would otherwise be slurped whole into
/// memory on the UI thread.
pub fn read_truncated(path: &Path, max_lines: usize) -> io::Result<(Vec<u8>, usize, bool)> {
    let f = fs::File::open(path)?;
    let mut reader = io::BufReader::new(f);
    let mut buf = Vec::new();
    let mut lines_read = 0usize;
    while lines_read < max_lines {
        // Spent the byte budget before the line cap → truncated.
        if buf.len() as u64 >= MAX_PAGER_BYTES {
            return Ok((buf, lines_read, true));
        }
        // Bound this read by the remaining byte budget so one giant line can't
        // be read whole; `read_until` on a `Take` stops at the limit.
        let budget = MAX_PAGER_BYTES - buf.len() as u64;
        let n = (&mut reader).take(budget).read_until(b'\n', &mut buf)?;
        if n == 0 {
            return Ok((buf, lines_read, false));
        }
        lines_read += 1;
    }
    // We hit the cap. Try to read one more byte to know whether
    // there's actually more content (truncated == true) or the
    // file ended exactly at the cap.
    let mut probe = [0u8; 1];
    let truncated = matches!(reader.read(&mut probe), Ok(n) if n > 0);
    Ok((buf, lines_read, truncated))
}

/// Remove a path, whether it is a regular file, a symlink, or a directory
/// tree. Symlinks are never followed — we remove the link, not its target.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    let md = fs::symlink_metadata(path)?;
    if md.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Recursively copy `src` to `dst`. Symlinks are re-created as symlinks
/// pointing at the same target; they are **not** followed.
///
/// Refuses, like `cp(1)`, when `dst` is the same file as `src` (else
/// `fs::copy` would open it with `O_TRUNC` and silently zero it) or when
/// `dst` lies inside the `src` tree (else the recursion re-discovers the
/// directories it just created and descends until `ENAMETOOLONG`), and when a
/// link in `dst` leads back into `src` ([`own_source`]).
///
/// Each file arrives whole or not at all ([`copy_file`], [`clone_new`]). A folder isn't
/// one step: what arrived before a failure stays. A socket or a device in it is left out,
/// which is an error once all else has arrived ([`special`]). So is the second of two that
/// have one name at `dst`, and one that another there has the place of, each skipped with
/// all it holds ([`one_name`]).
pub fn copy_tree(src: &Path, dst: &Path) -> io::Result<()> {
    let mut copies = Copies::of(&[src], Apart::default(), "copy");
    copy_tree_by(src, dst, &mut copies)?;
    copies.whole()
}

/// [`copy_tree`], one of an operation's `copies`, which say what was left out.
pub fn copy_tree_by(src: &Path, dst: &Path, copies: &mut Copies) -> io::Result<()> {
    // First: what is there may be a link that was just brought, and lead back.
    if copies.is_taken(src, dst)? {
        return Ok(());
    }
    reject_self_or_nested(src, dst, "copy")?;
    copies.sources.look_through(src, dst)?;
    copies.brings(src, dst, |copies| {
        copy_tree_recursive(src, dst, false, copies)
    })
}

/// With `in_new`, `dst` is in a folder that this copy has made.
fn copy_tree_recursive(
    src: &Path,
    dst: &Path,
    in_new: bool,
    copies: &mut Copies,
) -> io::Result<()> {
    let md = fs::symlink_metadata(src).at(src)?;
    // Most often nothing is, and then there is nothing more to ask of it.
    let there = fs::symlink_metadata(dst);
    let free = (there.as_ref()).is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
    if let Ok(there) = there
        && copies.is_taken_within((src, &md), dst, there)?
    {
        return Ok(());
    }
    if !md.is_dir() {
        copies.sources.copies_next(src, &md);
    }
    let moves = copies.sources.moves();
    if md.file_type().is_symlink() {
        #[cfg(unix)]
        {
            let target = fs::read_link(src).at(src)?;
            copies.brings(src, dst, |copies| {
                // An earlier copy brought it.
                if !free && fs::read_link(dst).is_ok_and(|there| there == target) {
                    return Ok(());
                }
                let verb = copies.sources.verb();
                std::os::unix::fs::symlink(target, dst)
                    .map_err(|e| in_the_way::or_what_is(e, src, dst, verb))
                    .at(copies.apart.named(src, dst))
            })?;
        }
        #[cfg(not(unix))]
        {
            // Non-Unix: copy the link target as a file. We only support
            // Linux and macOS, so this branch should be unreachable.
            fs::copy(src, dst)?;
        }
        if moves {
            moved::times(&md, dst);
        }
        return Ok(());
    }
    if md.is_dir() {
        return copies.brings_within((src, &md), dst, |copies| copy_folder(src, dst, &md, copies));
    }
    // A new file is made at `dst` itself, in a folder that was looked at.
    if !free {
        copies.sources.not_at(src, dst)?;
    }
    if let Some(what) = special::what(md.file_type()) {
        return special::bring(src, dst, (what, &md), copies);
    }
    apart::reached("copy.looked");
    if in_new && free && !moves {
        match clone_new(src, dst, &mut copies.apart)? {
            Cloned::Whole => return copies.brings_within((src, &md), dst, |_| Ok(())),
            // By another program since: it is asked of as one that was there.
            Cloned::Taken => return copy_tree_recursive(src, dst, false, copies),
            Cloned::Not => {}
        }
    }
    let was = moves.then_some(&md);
    copies.brings_within((src, &md), dst, |copies| {
        copy_file(src, dst, (free, was), &mut copies.apart)
    })
}

/// Copy the folder `src`, which is as `md` says, to `dst`. One that is there stays as it
/// is, and takes what `src` holds.
fn copy_folder(src: &Path, dst: &Path, md: &fs::Metadata, copies: &mut Copies) -> io::Result<()> {
    copies.sources.not_a_folder(dst)?;
    let made_as_it_was = copies.sources.moves() && !dst.exists();
    let new = if made_as_it_was {
        moved::make_folder(md, dst)
            .map_err(|e| in_the_way::or_what_is(e, src, dst, "move"))
            .at(dst)?;
        true
    } else {
        fs::create_dir(dst).is_ok()
    };
    if !new {
        let verb = copies.sources.verb();
        fs::create_dir_all(dst)
            .map_err(|e| in_the_way::or_what_is(e, src, dst, verb))
            .at(dst)?;
    }
    let brought = copy_entries(src, dst, new, copies);
    if made_as_it_was {
        // What spyc made the files in goes first, as that changes the folder's time.
        copies.apart.folder_goes();
        // After a failure too: the next move finds the folder there, and leaves it.
        moved::folder(src, md, dst, copies);
    }
    brought
}

/// Copy what the folder `src` holds into the folder `dst`, which this copy has made if it
/// is `new`.
fn copy_entries(src: &Path, dst: &Path, new: bool, copies: &mut Copies) -> io::Result<()> {
    for entry in fs::read_dir(src).at(src)? {
        let entry = entry.at(src)?;
        copy_tree_recursive(&entry.path(), &dst.join(entry.file_name()), new, copies)?;
    }
    Ok(())
}

/// What came of [`clone_new`].
enum Cloned {
    Whole,
    /// Something is at its place.
    Taken,
    /// Nothing was made.
    Not,
}

/// Make the file `src` at `dst` in one step, a clone, where the disk can. The system makes
/// it whole or not at all, and only where nothing is, so it needs neither a folder of
/// spyc's own nor a rename. It has its flags and what its folder's ACL gives at once.
///
/// For a folder this copy has made: in another, [`Apart`] is to look for what a killed
/// spyc left there.
fn clone_new(src: &Path, dst: &Path, apart: &mut Apart) -> io::Result<Cloned> {
    use rustix::io::Errno;
    if apart.unlocked || apart.no_clones {
        return Ok(Cloned::Not);
    }
    apart::unless_ending()?;
    Ok(match kept::clone(src, dst) {
        Ok(()) => Cloned::Whole,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Cloned::Taken,
        // Why it can't be is for the copy that is made then to say.
        Err(e) => {
            let never = [Errno::NOTSUP, Errno::XDEV];
            apart.no_clones = Errno::from_io_error(&e).is_some_and(|e| never.contains(&e));
            Cloned::Not
        }
    })
}

/// Copy the file `src` to `dst`, following a link there. The copy takes the place
/// of a file at `dst` only once it is whole, so one that fails leaves that file as
/// it was, and no part of its own.
///
/// What was refused when files were written in place still is: a file this user
/// can't write, and one of another user's, whose owner a new file can't be given.
/// So is one in a folder that takes no new file, though it could be written in
/// place: a failure there would destroy it.
///
/// But for its time, its number and who holds it open, the copy is then as one written
/// into the old file, or made in the folder it goes to. On macOS it has its flags and
/// its ACL only once it is in place: some refuse the rename. One of a file that is moved,
/// which `was` so, has that one's time and attributes too. With `dst` free, nothing is
/// asked of what is there.
fn copy_file(
    src: &Path,
    dst: &Path,
    (free, was): (bool, Option<&fs::Metadata>),
    apart: &mut Apart,
) -> io::Result<()> {
    let at = if free {
        dst.to_path_buf()
    } else {
        led_to(dst).at(dst)?
    };
    let place = apart.named(src, &at).to_path_buf();
    let old = match (!free).then(|| fs::metadata(&at)).transpose() {
        Ok(old) => old,
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).at(&place),
    };
    if let Some(old) = &old {
        if !old.is_file() && !old.is_dir() {
            // A device or a FIFO is written into.
            let copied = copy_bytes(src, &at, &There::Nothing);
            return copied.map_err(|e| named::copying(e, src, &at));
        }
        let opened = fs::OpenOptions::new().write(true).open(&at);
        if opened.is_err() && again::is_brought(src, was, &at, old) {
            return Ok(());
        }
        opened.map_err(|e| {
            let verb = if was.is_some() { "move" } else { "copy" };
            let e = in_the_way::or_what_is(e, src, dst, verb);
            if InTheWay::in_error(&e).is_some() {
                return e;
            }
            let why = format!("'{}' can't be replaced: {e}", brief(&at));
            io::Error::new(e.kind(), why)
        })?;
    }
    let (made, there) = apart.file_for(&at, Some(src)).at(&place)?;
    let copied = copy_bytes(src, &made, &there).map_err(|e| named::copying(e, src, &place));
    if copied.is_ok() {
        crate::pause::at_once_made("copy.made");
    }
    let mut kept = kept::let_go(&made, apart.had());
    if copied.is_ok() && (old.is_some() || matches!(there, There::Empty(_))) {
        let old = old.as_ref().map(|_| at.as_path());
        kept = kept::as_if_written_into(old, src, &made, kept);
    }
    let replaces = old.is_some();
    let copied = copied
        .and_then(|()| old.map_or(Ok(()), |old| as_the_old_one(&made, &old, &at)))
        .inspect(|()| {
            if let Some(was) = was {
                moved::file(src, was, &made, replaces);
            }
        })
        .and_then(|()| take_its_place(&made, &at))
        .at(&place);
    apart.done(&made, copied.is_ok());
    copied?;
    atomic::did(atomic::Step::Renamed);
    if let Some(kept) = kept.filter(|_| !apart.unlocked) {
        kept.give_back();
    }
    Ok(())
}

/// Rename `made` to `at`. A file there that could be written into is replaced though its
/// ACL, or its folder's, denies its removal.
fn take_its_place(made: &Path, at: &Path) -> io::Result<()> {
    let refused = match fs::rename(made, at) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => e,
        done => return done,
    };
    let Some(had) = kept::let_be_removed(at) else {
        return Err(refused);
    };
    fs::rename(made, at).inspect_err(|_| had.put_back())
}

/// Give `made`, whole and about to replace `old` at `at`, that one's owner and group,
/// and have its bytes on the disk: one that fills up may say so only then.
fn as_the_old_one(made: &Path, old: &fs::Metadata, at: &Path) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, chown};
    let new = fs::metadata(made)?;
    if new.uid() != old.uid() {
        chown(made, Some(old.uid()), None).map_err(|e| {
            let why = format!("'{}' is another user's, and is kept: {e}", brief(at));
            io::Error::new(e.kind(), why)
        })?;
    }
    if new.gid() != old.gid() {
        let given = chown(made, None, Some(old.gid())).is_ok();
        let mode = mode_for(new.mode() & 0o777, given);
        fs::set_permissions(made, fs::Permissions::from_mode(mode))?;
    }
    // One its owner can't read can't be opened to ask.
    fs::File::open(made).map_or(Ok(()), |file| atomic::flush_file(&file))
}

/// The mode for a file that replaces one and was to have `mode`: that one, or, when
/// it isn't of the old one's group, no more for its group than for anyone.
pub const fn mode_for(mode: u32, same_group: bool) -> u32 {
    if same_group {
        return mode;
    }
    mode & (0o707 | (mode & 0o007) << 3)
}

/// Where a file written to `path` goes: `path`, or what the links there lead to,
/// whether anything is there or not.
fn led_to(path: &Path) -> io::Result<PathBuf> {
    let mut at = path.to_path_buf();
    // As many as Linux follows.
    for _ in 0..40 {
        let Ok(to) = fs::read_link(&at) else {
            return Ok(at);
        };
        at = at.parent().unwrap_or(Path::new("")).join(to);
    }
    Err(rustix::io::Errno::LOOP.into())
}

/// `std::fs::copy`, or what is left of it to do with what is `there` at `dst`, a
/// test's [`halfway`] in it.
fn copy_bytes(src: &Path, dst: &Path, there: &There) -> io::Result<()> {
    #[cfg(test)]
    if let Some(meanwhile) = HALFWAY.take() {
        if !matches!(there, There::Copy) {
            let all = fs::read(src)?;
            fs::write(dst, &all[..all.len() / 2])?;
        }
        meanwhile()?;
    }
    match there {
        There::Nothing => fs::copy(src, dst).map(drop),
        There::Empty(there) => kept::copy_into(&fs::File::open(src)?, there),
        There::Copy => Ok(()),
    }
}

#[cfg(test)]
type Meanwhile = Box<dyn FnOnce() -> io::Result<()>>;

#[cfg(test)]
thread_local! {
    static HALFWAY: std::cell::RefCell<Option<Meanwhile>> = const { std::cell::RefCell::new(None) };
}

/// Test-only: with half the bytes of this thread's next file copied, run
/// `meanwhile`. The copy fails if that does.
#[cfg(test)]
pub fn halfway(meanwhile: impl FnOnce() -> io::Result<()> + 'static) {
    HALFWAY.set(Some(Box::new(meanwhile)));
}

/// Move `src` to `dst`. Tries a cheap `rename` first and falls back to
/// `copy_tree` + `remove_tree` only when the rename fails with EXDEV
/// (cross-filesystem), and then removes `src` only once all of it is at `dst`. All
/// other rename errors propagate — we never mask a permissions or
/// destination-exists error with a sneaky copy.
#[cfg(test)]
pub fn move_tree(src: &Path, dst: &Path) -> io::Result<()> {
    let mut copies = Copies::of(&[src], Apart::default(), "move");
    move_tree_by(src, dst, &mut copies)?;
    copies.whole()
}

fn move_tree_by(src: &Path, dst: &Path, copies: &mut Copies) -> io::Result<()> {
    if copies.is_taken(src, dst)? {
        return Ok(());
    }
    // Refuse same-file / dir-into-itself up front, matching `mv(1)`.
    // (A bare `rename(src, src)` is a silent no-op and an EXDEV move into
    // the source's own subtree would fall through to `copy_tree`.)
    reject_self_or_nested(src, dst, "move")?;
    copies.brings(src, dst, |copies| match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => move_by_copying(src, dst, copies),
        Err(e) => Err(named::moving(e, src, dst)),
    })
}

/// Move `src` to `dst` on another disk. What can't be copied, or was skipped, keeps all of
/// it: the second is no error.
fn move_by_copying(src: &Path, dst: &Path, copies: &mut Copies) -> io::Result<()> {
    copies.closes.clear();
    let skipped = copies.skipped.len();
    copy_tree_by(src, dst, copies)?;
    copies.none_left_out().map_err(|e| {
        let name = in_brief(src.file_name().unwrap_or_default());
        io::Error::new(e.kind(), format!("'{name}' is kept, {e}"))
    })?;
    if copies.skipped.len() > skipped {
        copies.kept.push(src.to_path_buf());
        return Ok(());
    }
    (copies.sources).remove_moved(src, dst, &mut copies.skipped)?;
    // One that stays is copied again by the next move, into the same folders.
    if copies.skipped.len() == skipped {
        copies.close();
    }
    Ok(())
}

/// Refuse a copy/move whose destination is the same file as the source,
/// or lies inside the source directory tree — the two cases `cp(1)` itself
/// rejects ("X and Y are the same file" / "cannot copy a directory into
/// itself"). Both are silent data-loss in `std::fs`: `fs::copy(src, src)`
/// opens the destination with `O_TRUNC` before reading and zeroes the file,
/// and a dir-into-its-own-subtree copy keeps re-discovering the directories
/// it just created until the path exceeds `PATH_MAX`.
fn reject_self_or_nested(src: &Path, dst: &Path, verb: &str) -> io::Result<()> {
    if same_file(src, dst) && !two_links_alike(src, dst) {
        return Err(are_one_file(src, dst, verb));
    }
    if let (Ok(csrc), Some(cdst)) = (fs::canonicalize(src), canonical_target(dst))
        && cdst != csrc
        && cdst.starts_with(&csrc)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "cannot {verb}: '{}' is inside '{}'",
                dst.display(),
                src.display()
            ),
        ));
    }
    Ok(())
}

fn are_one_file(src: &Path, dst: &Path, verb: &str) -> io::Error {
    let (src, dst) = (src.display(), dst.display());
    let why = format!("cannot {verb}: '{src}' and '{dst}' are the same file");
    io::Error::new(io::ErrorKind::InvalidInput, why)
}

/// Whether `a` and `b` are links of their own with one text, as a link and its copy
/// are: they lead to one file, and neither is it.
fn two_links_alike(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let id = |at: &Path| fs::symlink_metadata(at).map(|there| (there.dev(), there.ino()));
    let text = |at: &Path| fs::read_link(at).ok();
    text(a).is_some_and(|text_a| Some(text_a) == text(b))
        && id(a).is_ok_and(|id_a| id(b).is_ok_and(|id_b| id_a != id_b))
}

/// True when `a` and `b` resolve to the same on-disk file. Uses a `dev`+`ino`
/// comparison on Unix (robust across `.`, trailing slashes, hard links, and
/// symlinks); both paths must exist, so a not-yet-created destination is never
/// "the same file".
#[cfg(unix)]
pub fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
pub fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

/// Best-effort absolute, symlink-resolved form of a path that may not exist
/// yet: canonicalize the deepest existing ancestor and re-append the trailing
/// components that don't exist. Returns `None` only when no ancestor resolves.
fn canonical_target(path: &Path) -> Option<PathBuf> {
    if let Ok(c) = fs::canonicalize(path) {
        return Some(c);
    }
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path;
    loop {
        let parent = cur.parent()?;
        tail.push(cur.file_name()?.to_owned());
        if let Ok(mut out) = fs::canonicalize(parent) {
            for comp in tail.iter().rev() {
                out.push(comp);
            }
            return Some(out);
        }
        cur = parent;
    }
}

/// Copy every entry in `sources` into `dest`, mirroring `cp` semantics:
///
/// - If `dest` is an existing directory, each source is copied to
///   `dest/<source-name>`.
/// - If `dest` does not exist and exactly one source is given, it is
///   copied directly to `dest` (i.e. `cp A B` when `B` does not exist
///   makes `B` a copy of `A`).
/// - Otherwise — multi-source into a non-existing or non-directory dest —
///   returns `InvalidInput`.
#[cfg(test)]
pub fn copy_selection_to(sources: &[&Path], dest: &Path) -> io::Result<()> {
    let mut copies = Copies::begin(&each_to(sources, dest), &[], "copy")?;
    copy_selection_by(sources, dest, &mut copies)?;
    copies.whole()
}

#[cfg(test)]
fn each_to<'a>(sources: &[&'a Path], dest: &'a Path) -> Vec<(&'a Path, &'a Path)> {
    sources.iter().map(|src| (*src, dest)).collect()
}

/// [`copy_selection_to`], some of an operation's `copies`.
pub fn copy_selection_by(sources: &[&Path], dest: &Path, copies: &mut Copies) -> io::Result<()> {
    dispatch_selection(sources, dest, copies, copy_tree_by, "copy")
}

/// Move semantics, same dispatch as `copy_selection_to` but using
/// `move_tree` underneath.
#[cfg(test)]
pub fn move_selection_to(sources: &[&Path], dest: &Path) -> io::Result<()> {
    let mut copies = Copies::begin(&each_to(sources, dest), &[], "move")?;
    move_selection_by(sources, dest, &mut copies)?;
    copies.whole()
}

/// [`move_selection_to`], some of an operation's moves. One to a new form of its own name
/// is renamed, though something is at `dest`: that one itself.
pub fn move_selection_by(sources: &[&Path], dest: &Path, copies: &mut Copies) -> io::Result<()> {
    if let [src] = sources
        && one_name::is_new_form(src, dest)
    {
        return copies.brings(src, dest, |_| take_new_form(src, dest));
    }
    dispatch_selection(sources, dest, copies, move_tree_by, "move")
}

/// Give `src` the new form `dst` of its name in one step, as it has no other name. An
/// error when the disk kept the old form: Linux does nothing where the two are one file,
/// and says that it went well.
fn take_new_form(src: &Path, dst: &Path) -> io::Result<()> {
    fs::rename(src, dst).map_err(|e| named::moving(e, src, dst))?;
    if one_name::is_new_form(src, dst) {
        return Err(are_one_file(src, dst, "move"));
    }
    Ok(())
}

fn dispatch_selection(
    sources: &[&Path],
    dest: &Path,
    copies: &mut Copies,
    one: fn(&Path, &Path, &mut Copies) -> io::Result<()>,
    verb: &'static str,
) -> io::Result<()> {
    if sources.is_empty() {
        return Ok(());
    }
    let dest_exists = dest.exists();
    if dest_exists && dest.is_dir() {
        for src in sources {
            let Some(name) = src.file_name() else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("cannot {verb}: source has no file name"),
                ));
            };
            one(src, &dest.join(name), copies)?;
        }
        return Ok(());
    }
    let it = match sources {
        [only] if !dest_exists => return one(only, dest, copies),
        [only] => {
            reject_self_or_nested(only, dest, verb)?;
            InTheWay::of(only, dest, verb)
        }
        several if dest_exists => Some(InTheWay::of_several(several, dest, verb)),
        several => {
            let why = in_the_way::several_to(several.len(), dest, verb);
            return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
        }
    };
    let gone = || io::Error::from(io::ErrorKind::NotFound);
    let refused = |it| io::Error::new(io::ErrorKind::InvalidInput, it);
    Err(it.map_or_else(gone, refused)).at(dest)
}

/// `name` for a message, which is one line of the screen: at most 36 columns, its end
/// kept.
fn in_brief(name: impl AsRef<Path>) -> String {
    spyc_jar::clean::shown_path(&name.as_ref().to_string_lossy(), 36)
}

/// `path` for a message with no other whole path in it: at most 80 columns, its end kept.
fn brief(path: &Path) -> String {
    spyc_jar::clean::shown_path(&path.to_string_lossy(), 80)
}

/// OR the given bits into every path's permission mode. Pure-Rust
/// equivalent of `chmod +w` / `chmod +x`.
#[cfg(unix)]
pub fn chmod_add_bits(paths: &[&Path], bits: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for path in paths {
        let md = fs::metadata(path)?;
        let current = md.permissions().mode();
        let mut perms = md.permissions();
        perms.set_mode(current | bits);
        fs::set_permissions(path, perms)?;
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn chmod_add_bits(_paths: &[&Path], _bits: u32) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "chmod is only supported on unix",
    ))
}

/// Human-readable size — re-exported from `ui`, where the pure display
/// helpers live (the render purity guard forbids `crate::fs::` in a draw pass,
/// and this has no filesystem dependency to justify living here).
pub use crate::ui::format_size;

// ---- File type detection (`f`) -------------------------------------------

/// Return a short human label describing the file's kind: directory, symlink
/// (to where), ELF/Mach-O executable, common media / archive magic, or the
/// text/binary fallback. Pure-Rust replacement for the `file(1)` one-liner.
pub fn file_type_label(path: &Path) -> String {
    let md = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => return format!("error: {e}"),
    };
    let ft = md.file_type();
    if ft.is_dir() {
        return "directory".to_string();
    }
    if ft.is_symlink() {
        let tgt = fs::read_link(path).map_or_default(|p| p.display().to_string());
        return if tgt.is_empty() {
            "symbolic link".to_string()
        } else {
            format!("symbolic link -> {tgt}")
        };
    }
    if !ft.is_file() {
        return "special file".to_string();
    }

    // Peek at up to 512 bytes of the head for magic-byte sniffing.
    let head = read_head(path, 512).unwrap_or_default();
    // Binary signatures via the `infer` crate's maintained matcher set
    // (replaces a handrolled magic-byte table). Reports the detected MIME
    // type, e.g. `image/png` / `application/zip`.
    if let Some(kind) = infer::get(&head) {
        return format!("{}, {}", kind.mime_type(), format_size(md.len()));
    }
    // Text formats whose "magic" is just their opening bytes — infer
    // doesn't claim these (notably JSON), so keep a tiny heuristic.
    if let Some(label) = text_format_label(&head) {
        return format!("{label}, {}", format_size(md.len()));
    }
    // Fall back: binary (contains NUL) vs text (ASCII/UTF-8-friendly).
    let is_text = !head.contains(&0);
    let kind = if is_text { "text file" } else { "binary data" };
    format!("{kind}, {}", format_size(md.len()))
}

/// Whether `path` is an image spyc's decoders can actually render.
///
/// Sniffs magic bytes rather than trusting the extension — a screenshot saved
/// with no suffix is still an image, and a `.png` full of text is not. Narrowed
/// to the formats the `image` crate is built with: `infer` recognizes plenty
/// more (TIFF, HEIF, AVIF …), and claiming one spyc can't decode would trade a
/// working hex dump for a failure flash.
pub fn is_decodable_image(path: &Path) -> bool {
    if !fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let head = read_head(path, 512).unwrap_or_default();
    infer::get(&head).is_some_and(|k| {
        matches!(
            k.mime_type(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        )
    })
}

fn read_head(path: &Path, cap: usize) -> io::Result<Vec<u8>> {
    use std::io::Read as _;
    let mut f = fs::File::open(path)?;
    let mut buf = vec![0u8; cap];
    let n = f.read(&mut buf)?;
    buf.truncate(n);
    Ok(buf)
}

/// JSON heuristic — the one common format `infer` doesn't claim (JSON has
/// no registered byte signature). `infer` already handles shebang scripts
/// (`text/x-shellscript`), XML, and HTML, so those aren't repeated here.
/// Deliberately tiny — `infer` owns everything with a real signature.
fn text_format_label(head: &[u8]) -> Option<&'static str> {
    let cases: &[(&[u8], &str)] = &[(b"{\n", "JSON document"), (b"[\n", "JSON array")];
    for (sig, label) in cases {
        if head.starts_with(sig) {
            return Some(label);
        }
    }
    None
}

// ---- Hex dump (`d` / Enter on binary files) --------------------------------

/// Max bytes we'll read for the hex view. 64 KiB is plenty to inspect
/// headers, magic bytes, and initial structure without loading a giant
/// binary into memory.
pub const HEX_CAP: usize = 64 * 1024;

/// Read up to `cap` bytes from `path` for the hex view. The second tuple
/// element is whether the file has *more* content beyond `cap` (so the caller
/// can flag the dump as truncated). Uses `read_to_end` over a `take(cap)` so a
/// short `read()` doesn't under-fill the buffer, then probes one extra byte: a
/// file that ends exactly at `cap` is complete, not truncated.
///
/// The byte read lives here in the `fs` layer; styling the bytes into pager
/// lines is [`crate::ui::hex::hex_dump_lines`].
pub fn read_hex_window(path: &Path, cap: usize) -> io::Result<(Vec<u8>, bool)> {
    use std::io::Read as _;
    let mut f = fs::File::open(path)?;
    let mut buf = Vec::new();
    (&mut f).take(cap as u64).read_to_end(&mut buf)?;
    let mut probe = [0u8; 1];
    let truncated = matches!(f.read(&mut probe), Ok(n) if n > 0);
    Ok((buf, truncated))
}

#[cfg(target_os = "linux")]
#[cfg(test)]
mod any_tree_tests;
#[cfg(test)]
mod apart_tests;
#[cfg(test)]
mod disk_tests;
#[cfg(test)]
mod ending_tests;
#[cfg(test)]
mod given_tests;
#[cfg(target_os = "linux")]
#[cfg(test)]
mod moving_tests;
#[cfg(target_os = "macos")]
#[cfg(test)]
mod new_folder_tests;
#[cfg(target_os = "macos")]
#[cfg(test)]
mod new_form_tests;
#[cfg(test)]
mod one_name_tests;
#[cfg(test)]
mod other_name_tests;
#[cfg(test)]
mod small_faults_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use tempfile::tempdir;

    #[test]
    fn read_hex_window_not_truncated_when_file_ends_exactly_at_cap() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("exact.bin");
        File::create(&path)
            .unwrap()
            .write_all(&[0xABu8; 8])
            .unwrap();
        let (buf, truncated) = read_hex_window(&path, 8).unwrap();
        assert_eq!(buf.len(), 8);
        assert!(!truncated, "a file ending exactly at cap is complete");
    }

    #[test]
    fn read_hex_window_truncated_when_file_exceeds_cap() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("over.bin");
        File::create(&path)
            .unwrap()
            .write_all(&[0xABu8; 9])
            .unwrap();
        let (buf, truncated) = read_hex_window(&path, 8).unwrap();
        assert_eq!(buf.len(), 8);
        assert!(truncated);
    }

    #[test]
    fn read_truncated_returns_full_content_when_under_cap() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("small.txt");
        File::create(&path)
            .unwrap()
            .write_all(b"line1\nline2\nline3\n")
            .unwrap();
        let (content, lines, truncated) = read_truncated(&path, 100).unwrap();
        assert_eq!(content, b"line1\nline2\nline3\n");
        assert_eq!(lines, 3);
        assert!(!truncated);
    }

    #[test]
    fn read_truncated_caps_at_max_lines_and_flags_remainder() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("big.txt");
        let mut f = File::create(&path).unwrap();
        for i in 0..50 {
            writeln!(f, "line {i}").unwrap();
        }
        let (content, lines, truncated) = read_truncated(&path, 10).unwrap();
        assert_eq!(lines, 10);
        assert!(
            truncated,
            "expected truncated flag for 50-line file capped at 10"
        );
        assert_eq!(content.as_slice().lines().count(), 10);
        assert!(content.starts_with(b"line 0\n"));
        assert!(content.ends_with(b"line 9\n"));
    }

    #[test]
    fn read_truncated_handles_exactly_max_lines() {
        // File ends exactly at the cap — should NOT be flagged truncated.
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("exact.txt");
        let mut f = File::create(&path).unwrap();
        for i in 0..5 {
            writeln!(f, "{i}").unwrap();
        }
        let (_, lines, truncated) = read_truncated(&path, 5).unwrap();
        assert_eq!(lines, 5);
        assert!(!truncated, "file ending at the cap should not be flagged");
    }

    #[test]
    fn read_truncated_caps_total_bytes_on_a_newline_less_file() {
        // A huge single line (no '\n') must not be slurped whole: read_truncated
        // is the >MAX_PAGER_BYTES fallback, so the byte ceiling — not the line
        // cap — has to bound memory. Write just past the cap and assert it stops.
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("oneline.txt");
        let huge = vec![b'a'; MAX_PAGER_BYTES as usize + 4096];
        File::create(&path).unwrap().write_all(&huge).unwrap();
        let (content, lines, truncated) = read_truncated(&path, MAX_PAGER_LINES).unwrap();
        assert!(
            content.len() as u64 <= MAX_PAGER_BYTES,
            "byte ceiling must bound memory (read {} bytes)",
            content.len()
        );
        assert!(truncated, "a file past the byte cap is truncated");
        assert!(
            lines <= 1,
            "a newline-less file is at most one (partial) line, got {lines}"
        );
    }

    fn label_for(bytes: &[u8]) -> String {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("probe.bin");
        File::create(&path).unwrap().write_all(bytes).unwrap();
        file_type_label(&path)
    }

    #[test]
    fn file_type_label_detects_binary_via_infer_and_text_heuristics() {
        // Binary magics now come from `infer` (MIME type in the label).
        // infer's ELF matcher wants a full-ish header, so pad past it.
        let mut elf = b"\x7fELF\x02\x01\x01\x00".to_vec();
        elf.resize(64, 0);
        assert!(
            label_for(&elf).starts_with("application/"),
            "ELF: {}",
            label_for(&elf)
        );
        assert!(
            label_for(b"\x89PNG\r\n\x1a\n").starts_with("image/png"),
            "PNG: {}",
            label_for(b"\x89PNG\r\n\x1a\n")
        );
        assert!(
            label_for(b"PK\x03\x04").starts_with("application/zip"),
            "ZIP: {}",
            label_for(b"PK\x03\x04")
        );
        // A shebang script is classified (by infer) — not left as the
        // generic fallback. We don't pin infer's exact MIME string.
        let shebang = label_for(b"#!/bin/sh\nexit 0\n");
        assert!(
            !shebang.starts_with("text file") && !shebang.starts_with("binary data"),
            "shebang should be recognized, got: {shebang}"
        );
        // JSON has no magic signature; our heuristic labels it.
        assert!(
            label_for(b"{\n  \"k\": 1\n}").starts_with("JSON document"),
            "json: {}",
            label_for(b"{\n  \"k\": 1\n}")
        );
        // Plain text and empty fall through to the text/binary classifier.
        assert!(
            label_for(b"hello world\n").starts_with("text file"),
            "text: {}",
            label_for(b"hello world\n")
        );
    }

    #[test]
    fn copy_tree_file() {
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("a.txt");
        let dst = tmp.path().join("b.txt");
        File::create(&src).unwrap().write_all(b"hello").unwrap();
        copy_tree(&src, &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"hello");
        assert!(src.exists(), "source should remain after copy");
    }

    #[test]
    fn copy_tree_directory() {
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("src");
        fs::create_dir(&src).unwrap();
        File::create(src.join("x.txt"))
            .unwrap()
            .write_all(b"X")
            .unwrap();
        fs::create_dir(src.join("inner")).unwrap();
        File::create(src.join("inner/y.txt"))
            .unwrap()
            .write_all(b"Y")
            .unwrap();

        let dst = tmp.path().join("dst");
        copy_tree(&src, &dst).unwrap();
        assert_eq!(fs::read(dst.join("x.txt")).unwrap(), b"X");
        assert_eq!(fs::read(dst.join("inner/y.txt")).unwrap(), b"Y");
    }

    #[cfg(unix)]
    #[test]
    fn copy_tree_preserves_symlinks() {
        let tmp = tempdir().unwrap();
        let target = tmp.path().join("target.txt");
        File::create(&target).unwrap().write_all(b"t").unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let dst_link = tmp.path().join("link_copy");
        copy_tree(&link, &dst_link).unwrap();
        let md = fs::symlink_metadata(&dst_link).unwrap();
        assert!(md.file_type().is_symlink());
    }

    #[test]
    fn move_tree_renames_on_same_fs() {
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("src.txt");
        let dst = tmp.path().join("dst.txt");
        File::create(&src).unwrap().write_all(b"m").unwrap();
        move_tree(&src, &dst).unwrap();
        assert!(!src.exists());
        assert!(dst.exists());
    }

    #[test]
    fn remove_tree_file() {
        let tmp = tempdir().unwrap();
        let p = tmp.path().join("doomed.txt");
        File::create(&p).unwrap();
        remove_tree(&p).unwrap();
        assert!(!p.exists());
    }

    #[test]
    fn remove_tree_directory() {
        let tmp = tempdir().unwrap();
        let d = tmp.path().join("doomed");
        fs::create_dir(&d).unwrap();
        File::create(d.join("x")).unwrap();
        remove_tree(&d).unwrap();
        assert!(!d.exists());
    }

    /// As `a` and `A` are on a disk that ignores case: the second was all that was left.
    #[test]
    fn of_two_with_one_name_the_first_stays() {
        for moves in [true, false] {
            let tmp = tempdir().unwrap();
            let [one, two, dest] = ["one", "two", "dest"].map(|at| tmp.path().join(at));
            for folder in [&one, &two, &dest] {
                fs::create_dir(folder).unwrap();
                fs::write(folder.join("a"), folder.to_str().unwrap()).unwrap();
            }
            let picked = [one.join("a"), two.join("a")];
            let picked = [picked[0].as_path(), &picked[1]];
            let did = if moves {
                move_selection_to(&picked, &dest)
            } else {
                copy_selection_to(&picked, &dest)
            };
            let why = did.expect_err("the second has no place").to_string();
            assert!(why.contains("one/a is in its place"), "{why}");
            let held = |at: &Path| fs::read_to_string(at.join("a")).unwrap();
            assert_eq!(held(&dest), one.to_str().unwrap(), "moves {moves}");
            assert_eq!(held(&two), two.to_str().unwrap(), "moves {moves}");
        }
    }

    /// As a folder with `Case` and `case` is on a disk that ignores case.
    #[test]
    fn of_two_in_a_folder_that_are_one_there_neither_replaces_the_other() {
        let tmp = tempdir().unwrap();
        let [from, to] = ["from", "to"].map(|at| tmp.path().join(at));
        for folder in [&from, &to] {
            fs::create_dir(folder).unwrap();
        }
        fs::write(from.join("a"), "a").unwrap();
        fs::write(from.join("b"), "b").unwrap();
        std::os::unix::fs::symlink("a", to.join("b")).unwrap();
        let why = copy_tree(&from, &to).expect_err("one has no place");
        assert!(why.to_string().contains("is in its place"), "{why}");
    }

    #[test]
    fn a_link_that_was_brought_doesnt_hold_the_place_of_what_it_leads_to() {
        for (moves, whole) in [(false, false), (true, false), (false, true)] {
            let tmp = tempdir().unwrap();
            let [from, to] = ["from", "to"].map(|at| tmp.path().join(at));
            for folder in [&from, &to] {
                fs::create_dir(folder).unwrap();
                fs::write(folder.join("x"), folder.to_str().unwrap()).unwrap();
            }
            std::os::unix::fs::symlink("x", from.join("l")).unwrap();
            let picked = [from.join("l"), from.join("x")];
            let picked = [picked[0].as_path(), &picked[1]];
            match (moves, whole) {
                (_, true) => copy_tree(&from, &to),
                (true, _) => move_selection_to(&picked, &to),
                _ => copy_selection_to(&picked, &to),
            }
            .unwrap();
            let held = fs::read_to_string(to.join("l")).unwrap();
            assert_eq!(held, from.to_str().unwrap());
        }
    }

    #[test]
    fn copy_selection_multi_into_dir() {
        let tmp = tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        File::create(&a).unwrap().write_all(b"a").unwrap();
        File::create(&b).unwrap().write_all(b"b").unwrap();
        let dest = tmp.path().join("dest");
        fs::create_dir(&dest).unwrap();
        copy_selection_to(&[&a, &b], &dest).unwrap();
        assert_eq!(fs::read(dest.join("a")).unwrap(), b"a");
        assert_eq!(fs::read(dest.join("b")).unwrap(), b"b");
    }

    #[test]
    fn copy_selection_multi_requires_existing_dir() {
        let tmp = tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        File::create(&a).unwrap();
        File::create(&b).unwrap();
        let dest = tmp.path().join("notyet"); // does not exist
        let err = copy_selection_to(&[&a, &b], &dest).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    pub(super) fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    pub(super) const OLD: &str = "the old one\n";
    pub(super) const NEW: &str = "the new one\n";

    /// A file `a.txt` to copy, holding [`NEW`], and a folder that has another,
    /// holding [`OLD`].
    pub(super) fn over_another(tmp: &Path) -> (PathBuf, PathBuf) {
        let (from, dest) = (tmp.join("from"), tmp.join("dest"));
        fs::create_dir(&from).unwrap();
        fs::create_dir(&dest).unwrap();
        fs::write(from.join("a.txt"), NEW).unwrap();
        fs::write(dest.join("a.txt"), OLD).unwrap();
        (from.join("a.txt"), dest)
    }

    /// This thread's next file is copied by half, as on a disk that fills up.
    fn fills_up() {
        halfway(|| Err(io::ErrorKind::StorageFull.into()));
    }

    #[test]
    fn a_copy_that_fails_keeps_the_file_it_was_to_replace() {
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        fills_up();
        let err = copy_selection_to(&[&from], &dest).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::StorageFull);
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), OLD);
        assert_eq!(names(&dest), ["a.txt"], "beside it");
        copy_selection_to(&[&from], &dest).unwrap();
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), NEW);
        assert_eq!(names(&dest), ["a.txt"], "beside it");
    }

    /// In a folder others can write to, none of them reaches what isn't whole yet.
    #[test]
    fn a_file_is_made_where_nobody_else_reaches_it() {
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        halfway({
            let dest = dest.clone();
            move || {
                let beside = names(&dest);
                let [apart, _old] = &beside[..] else {
                    panic!("{beside:?}");
                };
                assert_eq!(mode(&dest.join(apart)), 0o700, "{apart}");
                Ok(())
            }
        });
        copy_selection_to(&[&from], &dest).unwrap();
        assert_eq!(names(&dest), ["a.txt"]);
    }

    #[test]
    fn a_copy_that_fails_leaves_no_part_under_a_new_name() {
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        fills_up();
        assert!(copy_selection_to(&[&from], &dest.join("b.txt")).is_err());
        assert_eq!(names(&dest), ["a.txt"]);
    }

    /// A folder copied over one of its name: what it has besides stays, each file
    /// that arrived is whole, and the one that failed is as it was.
    #[test]
    fn a_folder_copied_over_another_that_fails_keeps_the_old_file() {
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        let (from, over) = (from.parent().unwrap(), dest.join("from"));
        fs::create_dir(&over).unwrap();
        fs::write(over.join("a.txt"), OLD).unwrap();
        fs::write(over.join("own.txt"), "its own\n").unwrap();
        fills_up();
        assert!(copy_selection_to(&[from], &dest).is_err());
        assert_eq!(fs::read_to_string(over.join("a.txt")).unwrap(), OLD);
        assert_eq!(names(&over), ["a.txt", "own.txt"]);
        copy_selection_to(&[from], &dest).unwrap();
        assert_eq!(fs::read_to_string(over.join("a.txt")).unwrap(), NEW);
        assert_eq!(names(&over), ["a.txt", "own.txt"]);
    }

    /// A link where the copy goes stays one, and what it leads to is replaced, or
    /// made when nothing is there.
    #[test]
    fn a_copy_over_a_link_goes_where_it_leads() {
        for there in [true, false] {
            let tmp = tempdir().unwrap();
            let (from, dest) = over_another(tmp.path());
            let (link, far) = (dest.join("a.txt"), tmp.path().join("far"));
            fs::create_dir(&far).unwrap();
            fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink("../far/b.txt", &link).unwrap();
            let had: &[&str] = if there { &["b.txt"] } else { &[] };
            if there {
                fs::write(far.join("b.txt"), OLD).unwrap();
            }
            fills_up();
            assert!(copy_selection_to(&[&from], &dest).is_err());
            assert_eq!(names(&far), had);
            if there {
                assert_eq!(fs::read_to_string(far.join("b.txt")).unwrap(), OLD);
            }
            copy_selection_to(&[&from], &dest).unwrap();
            assert!(link.is_symlink(), "there {there}");
            assert_eq!(fs::read_to_string(far.join("b.txt")).unwrap(), NEW);
            assert_eq!((names(&far).len(), names(&dest).len()), (1, 1));
        }
    }

    /// Links that lead round to themselves lead to no file.
    #[test]
    fn a_copy_over_links_in_a_circle_is_refused() {
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        fs::remove_file(dest.join("a.txt")).unwrap();
        std::os::unix::fs::symlink("b.txt", dest.join("a.txt")).unwrap();
        std::os::unix::fs::symlink("a.txt", dest.join("b.txt")).unwrap();
        assert!(copy_selection_to(&[&from], &dest).is_err());
        assert_eq!(names(&dest), ["a.txt", "b.txt"]);
    }

    #[test]
    fn a_copy_over_a_read_only_file_is_refused() {
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        set_mode(&dest.join("a.txt"), 0o444);
        let err = copy_selection_to(&[&from], &dest).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), OLD);
        assert_eq!(names(&dest), ["a.txt"]);
    }

    /// No file can be made beside the old one, so it is kept, and which folder it
    /// is is said.
    #[test]
    fn a_copy_over_a_file_in_a_read_only_folder_is_refused() {
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        set_mode(&dest, 0o555);
        let copied = copy_selection_to(&[&from], &dest);
        set_mode(&dest, 0o755);
        let err = copied.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        let folder = dest.display().to_string();
        assert!(err.to_string().contains(&folder), "{err}");
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), OLD);
    }

    #[test]
    fn a_copy_over_a_folder_is_refused() {
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        fs::remove_file(dest.join("a.txt")).unwrap();
        fs::create_dir(dest.join("a.txt")).unwrap();
        assert!(copy_selection_to(&[&from], &dest).is_err());
        assert_eq!(names(&dest), ["a.txt"]);
        assert_eq!(names(&dest.join("a.txt")), [] as [String; 0]);
    }

    /// The new file has the mode of the one copied and the group of the one it
    /// replaces.
    #[test]
    fn a_copy_over_a_file_has_its_own_mode_and_the_old_ones_group() {
        use std::os::unix::fs::MetadataExt as _;
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        let at = dest.join("a.txt");
        set_mode(&from, 0o640);
        set_mode(&at, 0o600);
        // One this user may give a file, if there is one but the folder's.
        let made = fs::metadata(&at).unwrap().gid();
        let group = (rustix::process::getgroups().unwrap().into_iter())
            .map(rustix::process::Gid::as_raw)
            .find(|gid| *gid != made && std::os::unix::fs::chown(&at, None, Some(*gid)).is_ok());
        copy_selection_to(&[&from], &dest).unwrap();
        assert_eq!(mode(&at), 0o640);
        assert_eq!(fs::metadata(&at).unwrap().gid(), group.unwrap_or(made));
    }

    /// The first is halfway when the second goes to the same name and ends: what
    /// is there is whole all the while.
    #[test]
    fn two_copies_to_one_name_each_put_a_whole_file_there() {
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        let other = tmp.path().join("a.txt");
        fs::write(&other, "another\n").unwrap();
        let at = dest.join("a.txt");
        halfway({
            let (at, dest) = (at.clone(), dest.clone());
            move || {
                assert_eq!(fs::read_to_string(&at)?, OLD);
                copy_selection_to(&[&other], &dest)?;
                assert_eq!(fs::read_to_string(&at)?, "another\n");
                Ok(())
            }
        });
        copy_selection_to(&[&from], &dest).unwrap();
        assert_eq!(fs::read_to_string(&at).unwrap(), NEW);
        assert_eq!(names(&dest), ["a.txt"]);
    }

    /// A FIFO or a device is written into, never replaced by a file.
    #[test]
    fn a_copy_over_a_fifo_leaves_it_one() {
        use crate::fork_lock::Fork as _;
        use std::os::unix::fs::FileTypeExt as _;
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        let at = dest.join("a.txt");
        fs::remove_file(&at).unwrap();
        let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
            .arg(&at)
            .fork_status();
        assert!(made.unwrap().success(), "mkfifo");
        // Open for both, it lets the copy open it at once.
        let _open = File::options().read(true).write(true).open(&at).unwrap();
        let _ = copy_selection_to(&[&from], &dest);
        assert!(fs::metadata(&at).unwrap().file_type().is_fifo());
        assert_eq!(names(&dest), ["a.txt"]);
    }

    #[test]
    fn copy_tree_refuses_same_file_without_truncating() {
        // `fs::copy(src, src)` would open the file with O_TRUNC and zero it.
        let tmp = tempdir().unwrap();
        let p = tmp.path().join("data.txt");
        File::create(&p).unwrap().write_all(b"important").unwrap();
        let err = copy_tree(&p, &p).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(
            fs::read(&p).unwrap(),
            b"important",
            "source must be untouched after a refused same-file copy"
        );
    }

    #[test]
    fn copy_selection_into_own_dir_refuses_and_preserves_content() {
        // Pick a file and give its own directory as the destination: the
        // computed target (dir/<name>) is the same inode as the source.
        let tmp = tempdir().unwrap();
        let f = tmp.path().join("note.txt");
        File::create(&f).unwrap().write_all(b"keep me").unwrap();
        let err = copy_selection_to(&[&f], tmp.path()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read(&f).unwrap(), b"keep me");
    }

    #[test]
    fn copy_tree_refuses_dest_inside_source() {
        // Copying a dir into its own subtree would recurse until ENAMETOOLONG.
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("proj");
        fs::create_dir(&src).unwrap();
        File::create(src.join("file"))
            .unwrap()
            .write_all(b"x")
            .unwrap();
        let backup = src.join("backup");
        fs::create_dir(&backup).unwrap();
        let dst = backup.join("proj"); // proj/backup/proj — inside src
        let err = copy_tree(&src, &dst).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(
            !dst.exists(),
            "no nested copy should have been created before the refusal"
        );
    }

    #[test]
    fn move_tree_refuses_same_file() {
        // `mv a a` is an error in cp/mv land; a bare rename(src, src) is a
        // silent no-op, so guard it for a clear message.
        let tmp = tempdir().unwrap();
        let p = tmp.path().join("m.txt");
        File::create(&p).unwrap().write_all(b"m").unwrap();
        let err = move_tree(&p, &p).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(p.exists(), "source must survive a refused same-file move");
    }

    #[test]
    fn copy_tree_into_sibling_dir_still_works() {
        // Regression guard: the self/nested check must not reject a legitimate
        // copy whose destination merely shares a parent with the source.
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("src");
        fs::create_dir(&src).unwrap();
        File::create(src.join("a"))
            .unwrap()
            .write_all(b"A")
            .unwrap();
        let dst = tmp.path().join("dst");
        copy_tree(&src, &dst).unwrap();
        assert_eq!(fs::read(dst.join("a")).unwrap(), b"A");
        assert!(src.join("a").exists());
    }

    #[test]
    fn file_type_label_detects_png_magic() {
        let tmp = tempdir().unwrap();
        let p = tmp.path().join("x.png");
        File::create(&p)
            .unwrap()
            .write_all(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 0, 0])
            .unwrap();
        let label = file_type_label(&p);
        assert!(label.starts_with("image/png"), "got: {label}");
    }

    #[test]
    fn file_type_label_text_fallback() {
        let tmp = tempdir().unwrap();
        let p = tmp.path().join("notes.txt");
        File::create(&p)
            .unwrap()
            .write_all(b"just a short note without any NUL bytes")
            .unwrap();
        let label = file_type_label(&p);
        assert!(label.starts_with("text file"), "got: {label}");
    }

    #[test]
    fn file_type_label_binary_fallback() {
        let tmp = tempdir().unwrap();
        let p = tmp.path().join("blob.bin");
        File::create(&p)
            .unwrap()
            .write_all(&[1, 2, 3, 0, 4, 5])
            .unwrap();
        let label = file_type_label(&p);
        assert!(label.starts_with("binary data"), "got: {label}");
    }

    #[cfg(unix)]
    #[test]
    fn chmod_add_execute_bit() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempdir().unwrap();
        let p = tmp.path().join("script");
        File::create(&p).unwrap();
        let before = fs::metadata(&p).unwrap().permissions().mode();
        chmod_add_bits(&[&p], 0o111).unwrap();
        let after = fs::metadata(&p).unwrap().permissions().mode();
        assert_eq!(after & 0o111, 0o111);
        assert_eq!(after & !0o111, before & !0o111);
    }
}
