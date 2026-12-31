//! One board's file: read what was added, append, trim and clear, under the
//! lock every spyc takes. What is in a line is [`super::lines`]'.

use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{FileExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use rustix::fs::OFlags;
use sha2::{Digest as _, Sha256};

use super::lines::{self, Stands, Without};
use super::{CAP, KEPT_FOR, ROOM};
use crate::agent::board_posts::{Post, Said};
use crate::state::private;

/// The most characters of a project's name in its file's.
const NAME_CHARS: usize = 64;

/// What ends a line that a crash or a full disk cut off, whose writer was never
/// answered: no JSON ends so, even one that lacked only its line's end.
const CUT_OFF: &str = "#\n";

/// What a look at a file found.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Read {
    /// Nothing new.
    Same,
    /// These lines were added.
    More(Vec<Said>),
    /// It is another file now, or was never read: these are all its lines.
    Whole(Vec<Said>),
}

/// How far a file has been read. A file system gives a new file the inode of one
/// that has gone, so a rewrite is known by the last line read, too: it isn't
/// where it was.
#[derive(Clone, Debug)]
struct Seen {
    ino: u64,
    /// The end of the last whole line, and where it starts.
    end: u64,
    last: u64,
    /// How that line begins, [`BEGINS`] bytes at most: a post's number and time.
    begins: Vec<u8>,
}

/// See [`Seen::begins`].
const BEGINS: usize = 256;

impl Seen {
    /// The file `ino` read to the end of `lines`, whole ones that start at
    /// `from`.
    fn after(ino: u64, from: u64, lines: &[u8]) -> Self {
        let before = lines.len().saturating_sub(1);
        let start = lines[..before].iter().rposition(|b| *b == b'\n');
        let start = start.map_or(0, |n| n + 1);
        Self {
            ino,
            end: from + lines.len() as u64,
            last: from + start as u64,
            begins: lines[start..].iter().take(BEGINS).copied().collect(),
        }
    }

    /// Whether `file` is the one that was read, with no more than lines added.
    fn is_in(&self, file: &std::fs::File, now: &std::fs::Metadata) -> bool {
        let mut there = vec![0; self.begins.len()];
        self.ino == now.ino()
            && self.end <= now.len()
            && file.read_exact_at(&mut there, self.last).is_ok()
            && there == self.begins
    }
}

pub(super) struct File {
    dir: PathBuf,
    pub(super) path: PathBuf,
    project: PathBuf,
    seen: Option<Seen>,
    /// The next post's number, above every one this spyc has seen or given:
    /// a file that went doesn't make it start again.
    next: u64,
    /// When the thread silent the longest was last posted in, or before;
    /// `None` until a trim has looked.
    oldest: Option<i64>,
    /// Whether the last read failed: the next says the whole board.
    failed: bool,
    /// Why, until the loop is told.
    pub(super) unread: Option<String>,
}

impl File {
    /// The file of the project at `home` in `dir`, under the path the disk
    /// gives it, so a link to a project leads to the same board. It stays that
    /// path's, though the folder is moved.
    pub(super) fn of(dir: &Path, home: &Path) -> Self {
        let project = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
        Self {
            dir: dir.to_path_buf(),
            path: dir.join(name(&project)),
            project,
            seen: None,
            next: 1,
            oldest: None,
            failed: false,
            unread: None,
        }
    }

    /// Have the next look say the whole board.
    pub(super) fn forget(&mut self) {
        self.seen = None;
    }

    /// The whole board, the threads too old taken off first.
    pub(super) fn open(&mut self, now: i64) -> Result<Read, String> {
        // One that can't be locked, on a disk that can't be written, is read.
        let held = lock(&self.dir).ok().flatten();
        let read = self.read()?;
        let trimmed = held.map_or(Read::Same, |_held| self.trim(now));
        Ok(if trimmed == Read::Same { read } else { trimmed })
    }

    /// What was added since the last look.
    pub(super) fn look(&mut self) -> Result<Read, String> {
        // A peer that keeps the lock too long hides nothing: only whole lines
        // are read.
        let _held = lock(&self.dir);
        self.read()
    }

    /// Write `post` under the next number. Returns what others wrote before it
    /// and, once it is written, what a trim after it left.
    pub(super) fn post(&mut self, post: &mut Post) -> (Read, Result<Read, String>) {
        let held = match lock(&self.dir) {
            Ok(held) => held,
            Err(e) => return (Read::Same, Err(not_locked(&e))),
        };
        let others = match self.read() {
            Ok(others) => others,
            Err(why) => return (Read::Same, Err(why)),
        };
        if self.next > lines::HIGHEST {
            let why = "the board's file has a post of the highest number there is";
            return (others, Err(why.to_owned()));
        }
        if let Some(to) = post.answers {
            // The lock is held, so it can't be taken off before the answer is in.
            match self.text() {
                Ok((_, rest)) => match lines::stands(&rest, to) {
                    Stands::Open => {}
                    Stands::Stopped => return (others, Err(super::stopped(to))),
                    Stands::Gone => return (others, Err(super::not_there(to))),
                },
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return (others, Err(cant("read", &e)));
                }
                Err(_) => return (others, Err(super::not_there(to))),
            }
        }
        post.number = self.next;
        let line = lines::of_post(post);
        let written = self.append(&line, held.is_some()).map(|()| {
            self.next = post.number + 1;
            // With no lock another spyc's post could be lost by it.
            held.map_or(Read::Same, |_held| self.trim(post.at))
        });
        (others, written)
    }

    /// Write that the tab `was` goes on as `tab`, on a board that names it.
    pub(super) fn renamed(&mut self, was: &str, tab: &str, at: i64) -> Result<Read, String> {
        let held = lock(&self.dir).map_err(|e| not_locked(&e))?;
        let read = self.read()?;
        if self.seen.is_some() && self.text().is_ok_and(|(_, rest)| lines::names(&rest, was)) {
            // One that isn't written costs an old post its place on a row.
            let _ = self.append(&lines::of_renamed(was, tab, at), held.is_some());
        }
        Ok(read)
    }

    /// Take every post out of the file. Returns how many there were.
    pub(super) fn clear(&mut self) -> Result<usize, String> {
        let _held = lock(&self.dir).map_err(|e| not_locked(&e))?;
        self.read()?;
        if self.seen.is_none() {
            return Ok(0);
        }
        let done = self.text().and_then(|(head, rest)| {
            self.rewrite(&head, "")?;
            self.drop_leftovers();
            let posts = lines::read(&rest).said;
            Ok(posts.iter().filter(|s| matches!(s, Said::Post(_))).count())
        });
        self.forget();
        self.oldest = None;
        done.map_err(|e| cant("written", &e))
    }

    /// Take the thread of `root` out of the file, unless a post later than
    /// `newest` is in it. Returns what the board says beside what was read before,
    /// and how many posts went.
    pub(super) fn take_off(
        &mut self,
        root: u64,
        newest: u64,
        at: i64,
    ) -> (Read, Result<usize, String>) {
        let _held = match lock(&self.dir) {
            Ok(held) => held,
            Err(e) => return (Read::Same, Err(not_locked(&e))),
        };
        let read = match self.read() {
            Ok(read) => read,
            Err(why) => return (Read::Same, Err(why)),
        };
        if self.seen.is_none() {
            return (read, Ok(0));
        }
        let done = self.text().and_then(|(head, rest)| {
            let without = lines::without(&rest, root, newest, at);
            if let Without::Text(left, _) = &without {
                self.rewrite(&head, left)?;
                self.drop_leftovers();
            }
            Ok(without)
        });
        match done {
            Err(e) => (read, Err(cant("written", &e))),
            Ok(Without::Gone) => (read, Ok(0)),
            Ok(Without::Newer(post)) => (read, Err(super::newer(post))),
            Ok(Without::Text(_, gone)) => {
                self.forget();
                // They are gone, whether or not the rest can be read. Why it
                // can't is said at the next look.
                (self.read().unwrap_or(Read::Same), Ok(gone))
            }
        }
    }

    /// Write that the thread of `root` may take more answers, if it has stopped.
    /// Returns what others wrote before it.
    pub(super) fn go_on(&mut self, root: u64, at: i64) -> (Read, Result<(), String>) {
        let held = match lock(&self.dir) {
            Ok(held) => held,
            Err(e) => return (Read::Same, Err(not_locked(&e))),
        };
        let others = match self.read() {
            Ok(others) => others,
            Err(why) => return (Read::Same, Err(why)),
        };
        let done = match self.text() {
            Ok((_, rest)) if lines::can_go_on(&rest, root) => {
                self.append(&lines::of_go_on(root, at), held.is_some())
            }
            // Another spyc's user was first, or took it off.
            Ok(_) => Err("it has changed: look again".to_owned()),
            Err(e) => Err(cant("read", &e)),
        };
        (others, done)
    }

    /// Remove what a rewrite of this board that was cut off left: it holds posts
    /// too.
    fn drop_leftovers(&self) {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let left = format!(".{name}.");
        for file in private::list(&self.dir).unwrap_or_default() {
            let own = file.name.to_string_lossy();
            if own.starts_with(&left) && own.ends_with(".tmp") {
                let _ = private::remove(&file.path);
            }
        }
    }

    fn read(&mut self) -> Result<Read, String> {
        let failed = std::mem::take(&mut self.failed);
        let read = self.read_on(failed);
        if let Err(why) = &read {
            self.failed = true;
            self.unread = Some(why.clone());
        }
        read
    }

    /// [`Self::read`], after one that `failed`.
    fn read_on(&mut self, failed: bool) -> Result<Read, String> {
        let mut file = match private::open_read(&self.path) {
            Ok(file) => file,
            // One with no number of the system's was there, open to others, and
            // is moved aside: that is said.
            Err(e) if e.kind() == io::ErrorKind::NotFound && e.raw_os_error().is_some() => {
                let gone = self.seen.take().is_some() || failed;
                return Ok(if gone {
                    Read::Whole(Vec::new())
                } else {
                    Read::Same
                });
            }
            Err(e) => return Err(cant("read", &e)),
        };
        let mut added = || -> io::Result<(Seen, bool, String)> {
            let now = file.metadata()?;
            let seen = self.seen.as_ref().filter(|_| !failed);
            let seen = seen.filter(|seen| seen.is_in(&file, &now));
            let from = seen.map_or(0, |seen| seen.end);
            file.seek(SeekFrom::Start(from))?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1);
            let seen = match seen {
                Some(seen) if whole == 0 => seen.clone(),
                _ => Seen::after(now.ino(), from, &bytes[..whole]),
            };
            let text = String::from_utf8_lossy(&bytes[..whole]).into_owned();
            Ok((seen, from == 0, text))
        };
        let (seen, anew, text) = added().map_err(|e| cant("read", &e))?;
        let rest = if anew && let Some((head, after)) = text.split_once('\n') {
            let next = lines::next_in(head, &self.project)
                .map_err(|why| format!("{} {why}", self.path.display()))?;
            self.next = self.next.max(next);
            after
        } else {
            text.as_str()
        };
        let lines = lines::read(rest);
        self.next = self.next.max(lines.highest + 1);
        let before = self.seen.replace(seen);
        if anew {
            self.oldest = None;
            // Its first line was cut off as it was made: it says nothing yet.
            let still_none = before.is_some_and(|was| was.end == 0) && text.is_empty() && !failed;
            return Ok(if still_none {
                Read::Same
            } else {
                Read::Whole(lines.said)
            });
        }
        Ok(if lines.said.is_empty() {
            Read::Same
        } else {
            Read::More(lines.said)
        })
    }

    /// The first line, and the whole lines after it.
    fn text(&self) -> io::Result<(String, String)> {
        let bytes = private::read(&self.path)?;
        let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1);
        let text = String::from_utf8_lossy(&bytes[..whole]);
        let (head, rest) = text.split_once('\n').unwrap_or_default();
        Ok((head.to_owned(), rest.to_owned()))
    }

    /// Add `line`, the file just read: whole or not at all. With no lock
    /// `held`, where the file system has none, another spyc may write at the
    /// same time: a line cut off is left there, and the next look reads on from
    /// the last, this line and the other's.
    fn append(&mut self, line: &str, held: bool) -> Result<(), String> {
        let write = || -> io::Result<Seen> {
            let mut file = private::open_file(&self.path, OFlags::APPEND)?;
            let now = file.metadata()?;
            let (ino, mut len) = (now.ino(), now.len());
            let read = self.seen.as_ref().filter(|seen| seen.ino == ino);
            if read.is_none() && len > 0 {
                return Err(io::Error::other("another program made it just now"));
            }
            let end = read.map_or(0, |seen| seen.end);
            let mut text = String::new();
            if end == 0 {
                // New, or cut off in its first line, before any post was
                // answered.
                file.set_len(0)?;
                len = 0;
                text = lines::head(&self.project, self.next, None) + "\n";
            } else if len > end {
                CUT_OFF.clone_into(&mut text);
            }
            text.push_str(line);
            text.push('\n');
            if let Err(e) = put(&mut file, text.as_bytes()) {
                if held {
                    let _ = cut_back(&file, len);
                }
                return Err(e);
            }
            Ok(Seen::after(ino, len, text.as_bytes()))
        };
        let seen = write().map_err(|e| cant("written", &e))?;
        if held {
            self.seen = Some(seen);
        }
        Ok(())
    }

    /// Take off the threads too old at `now`, and with more than [`CAP`] in the
    /// file those silent the longest. The posts are written: one that fails is
    /// tried again at the next.
    fn trim(&mut self, now: i64) -> Read {
        let since = now.saturating_sub(KEPT_FOR);
        let full = self.seen.as_ref().is_some_and(|seen| seen.end > CAP);
        let young = self.oldest.is_some_and(|oldest| oldest >= since);
        if self.seen.as_ref().is_none_or(|seen| seen.end == 0) || (young && !full) {
            return Read::Same;
        }
        let most = if full { CAP - ROOM } else { u64::MAX };
        let trimmed = self.text().and_then(|(head, rest)| {
            let left = lines::trim(&rest, now, most);
            if left.less {
                self.rewrite(&head, &left.text)?;
            }
            Ok(left)
        });
        let Ok(left) = trimmed else {
            self.oldest = None;
            return Read::Same;
        };
        let read = if left.less {
            self.forget();
            self.read().unwrap_or(Read::Same)
        } else {
            Read::Same
        };
        self.oldest = left.oldest.or(Some(now));
        read
    }

    /// Put a file with the first line `head`, brought up to date, and `rest` in
    /// this one's place.
    fn rewrite(&self, head: &str, rest: &str) -> io::Result<()> {
        let head = lines::head(&self.project, self.next, Some(head));
        replace(&self.path, format!("{head}\n{rest}").as_bytes())
    }
}

/// `NAME.HASH.jsonl` for the project at `path`.
fn name(path: &Path) -> String {
    let own = path.file_name().unwrap_or_default().to_string_lossy();
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    let own: String = own
        .chars()
        .take(NAME_CHARS)
        .map(|c| if plain(c) { c } else { '_' })
        .collect();
    let hash = Sha256::digest(path.as_os_str().as_bytes());
    let hash = hash.iter().take(8).fold(0, |n, b| n << 8 | u64::from(*b));
    format!("{own}.{hash:016x}.jsonl")
}

/// The lock that a file is read and changed under, let go as it drops. One for
/// every board, as a rewrite puts another file in a board's place.
fn lock(dir: &Path) -> io::Result<Option<crate::state::harpoon::Locked>> {
    let file = private::open_file(&dir.join("changing.lock"), OFlags::empty())?;
    crate::state::harpoon::locked(file, |file| {
        #[cfg(test)]
        if super::tests::disk::has_no_lock() {
            return Err(rustix::io::Errno::NOTSUP);
        }
        rustix::fs::flock(file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
    })
}

fn not_locked(e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::WouldBlock {
        return "another spyc keeps the boards locked: try again".to_owned();
    }
    cant("written", e)
}

fn cant(be: &str, e: &io::Error) -> String {
    format!("the board's file can't be {be}: {e}")
}

/// Remove each board's file, and what a rewrite left, that nothing has written
/// for [`KEPT_FOR`] at `now`. One written by a clock set back stays while a post
/// in it does, and so does a later spyc's. With no lock to be had none goes: another
/// spyc may post in it as it is looked at.
pub(super) fn sweep(dir: &Path, now: i64) {
    let Ok(Some(_held)) = lock(dir) else {
        return;
    };
    let since = u64::try_from(now.saturating_sub(KEPT_FOR)).unwrap_or(0);
    let since = UNIX_EPOCH + Duration::from_secs(since);
    for file in private::list(dir).unwrap_or_default() {
        let name = file.name.to_string_lossy();
        let own = name.ends_with(".jsonl") || (name.starts_with('.') && name.ends_with(".tmp"));
        let old = own && file.is_file() && file.modified() < since;
        if old && !(name.ends_with(".jsonl") && is_kept(&file.path, now)) {
            let _ = private::remove(&file.path);
        }
    }
}

/// Whether what the file at `path` says keeps it at `now`, or can't be read.
fn is_kept(path: &Path, now: i64) -> bool {
    let Ok(bytes) = private::read(path) else {
        return true;
    };
    let text = String::from_utf8_lossy(&bytes);
    let (head, rest) = text.split_once('\n').unwrap_or_default();
    lines::is_later(head) || lines::trim(rest, now, u64::MAX).oldest.is_some()
}

/// Write `bytes` at the end of `file`.
fn put(file: &mut std::fs::File, bytes: &[u8]) -> io::Result<()> {
    #[cfg(test)]
    if let Some(failed) = super::tests::disk::put(file, bytes) {
        return failed;
    }
    file.write_all(bytes)
}

/// Take what a failed [`put`] wrote off the end of `file`.
fn cut_back(file: &std::fs::File, len: u64) -> io::Result<()> {
    #[cfg(test)]
    if let Some(failed) = super::tests::disk::cut_back() {
        return failed;
    }
    file.set_len(len)
}

/// Put `bytes` in the place of the file at `path`, on the disk before it
/// returns: a power cut leaves the old file or the new.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    #[cfg(test)]
    if let Some(failed) = super::tests::disk::replace() {
        return failed;
    }
    private::write_synced(path, bytes)
}

#[cfg(test)]
mod lock_tests {
    use super::*;

    /// #2661: a board's lock let go is free at once, though a program being
    /// started has a copy of its file.
    #[test]
    fn a_boards_lock_let_go_is_free_while_a_copy_of_its_file_is_open() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap().join("boards");
        private::make_dir(&dir).unwrap();
        let held = lock(&dir).unwrap().expect("a lock");
        let copy = held.copy();
        drop(held);
        let again = lock(&dir).map(|lock| lock.is_some());
        drop(copy);
        assert!(matches!(again, Ok(true)), "{again:?}");
    }
}
