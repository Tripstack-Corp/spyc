//! The session's event log on disk: `<state>/events/<SESSION>.log`, one line
//! an event, appended by one writer thread (`app::events`) so the loop never
//! waits on the disk. Told the session's name, the writer reads that file's
//! lines back for the Model and appends after them; a session renamed, or
//! restored under another name, carries what it wrote to the new name's file.
//! The whole file goes along, and only when the session is alone in it: when
//! the lines there were another session's as this one took the name, or the
//! file isn't as long as this session left it, another session goes by the
//! name too. The file then stays, and the session's own lines, as the Model
//! holds them, are written under the new name (#2158). A session whose name
//! another's jar is found bound at (#1742) carries nothing. A `^d` trying
//! another name writes that name's file from the session's own lines, and
//! takes it back when the try fails ([`Write::Try`], [`Write::Back`]).
//! Past [`CAP`] bytes a file keeps its newer half.
//!
//! `spyc events [NAME] [-n N] [-f]` prints a session's log from a shell
//! ([`print_cli`]), and with `-f` follows it, across a trim's rewrite too.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

/// What the writer is told.
#[derive(Debug)]
pub enum Write {
    /// The session is called this now, and takes what it wrote along.
    Session {
        name: String,
        /// Its own lines, for a file it can't take whole.
        own: Vec<String>,
        /// Whether `:name` gave it the name, or another running spyc went by
        /// it too: lines already in the name's file are then counted as
        /// another session's, not its own from before.
        joined: bool,
    },
    /// The session is called this now, and leaves what it wrote to the file
    /// of the name it went by, which another session goes by as well.
    Switch(String),
    /// A `^d` tries the session's jar under this name (#1742): its file
    /// gets these lines, the session's own, and what is written until
    /// [`Write::Back`]. Nothing is read from a file or carried out of one.
    Try(String, Vec<String>),
    /// The try failed: the session goes by the name before it again, whose
    /// file gets what was written since. The tried name's file goes when the
    /// try made it and nothing else wrote there.
    Back,
    /// Append these lines to the session's file.
    Append(Vec<String>),
    /// Answer once everything told before this is written.
    Flush(std::sync::mpsc::Sender<()>),
}

/// A session's lines from before, read back from its file.
#[derive(Debug, Default)]
pub struct Earlier {
    pub lines: Vec<String>,
    /// Whether another session wrote them.
    pub others: bool,
}

/// The most a session's file holds before it keeps its newer half.
pub const CAP: u64 = 1 << 20;

/// Start the writer for files in `dir`; `earlier` hears each session's lines
/// from before, once it's named. The thread ends once every sender has gone
/// and it has written what they sent; `None` when it couldn't start.
pub fn spawn(
    dir: PathBuf,
    earlier: impl Fn(Earlier) + Send + 'static,
) -> (Sender<Write>, Option<std::thread::JoinHandle<()>>) {
    let (tx, rx) = channel();
    let thread = std::thread::Builder::new()
        .name("event-log".into())
        .spawn(move || run(&dir, &rx, &earlier))
        .ok();
    (tx, thread)
}

/// The file written to.
struct Current {
    path: PathBuf,
    /// Its length while every line in it is this session's: what was there
    /// when the session came to it and what was appended since. A file found
    /// at another length was written, or trimmed, by another session's spyc.
    alone: Option<u64>,
}

impl Current {
    fn append(&mut self, dir: &Path, lines: &[String]) -> std::io::Result<()> {
        let len = append(dir, &self.path, lines)?;
        self.alone = (self.alone == Some(len.before)).then_some(len.after);
        Ok(())
    }
}

/// A `^d`'s try of a name: the file written before it, whether the try
/// made the tried file, the bytes it wrote there, and the lines since.
struct Trying {
    from: Option<Current>,
    made: bool,
    written: u64,
    since: Vec<String>,
}

/// The bytes [`append`] writes for `lines`.
fn appended_len(lines: &[String]) -> u64 {
    if lines.is_empty() {
        return 0;
    }
    (lines.iter().map(String::len).sum::<usize>() + lines.len()) as u64
}

/// [`Write::Back`]: the file before the try is the one written again.
fn back(dir: &Path, current: &mut Option<Current>, trying: Trying) {
    let tried = current.take();
    if let Some(mut from) = trying.from {
        if !trying.since.is_empty() {
            let _ = from.append(dir, &trying.since);
        }
        *current = Some(from);
    }
    if let Some(Current { path: tried, .. }) = tried
        && trying.made
        && std::fs::metadata(&tried).is_ok_and(|m| m.len() == trying.written)
    {
        let _ = std::fs::remove_file(tried);
    }
}

/// Go by `name` from now on, in its file ([`go_on_in`]); `None` when that is
/// the file already, or `name` isn't one a file has.
fn go_by(
    dir: &Path,
    current: &mut Option<Current>,
    name: &str,
    own: Option<&[String]>,
    joined: bool,
) -> Option<Earlier> {
    let Some(to) = file_for(dir, name) else {
        *current = None;
        return None;
    };
    if current.as_ref().is_some_and(|c| c.path == to) {
        return None;
    }
    Some(go_on_in(dir, current, to, own, joined))
}

/// Go on in the file `to`, the session's by another name: what is there is
/// read back, its own from before or, when it `joined` the name, another
/// session's. `own`, unless it leaves them, are its own lines.
fn go_on_in(
    dir: &Path,
    current: &mut Option<Current>,
    to: PathBuf,
    own: Option<&[String]>,
    joined: bool,
) -> Earlier {
    // The length first: a line that lands between the two reads counts as
    // another session's.
    let len = crate::state::private::look(&to).map_or(0, |f| f.len());
    let lines = read_lines(&to);
    let others = joined && !lines.is_empty();
    let mut next = Current {
        path: to,
        alone: (!others).then_some(len),
    };
    if let (Some(from), Some(own)) = (current.take(), own) {
        let _ = carry(dir, &from, &mut next, own);
    }
    *current = Some(next);
    Earlier { lines, others }
}

fn run(dir: &Path, rx: &Receiver<Write>, earlier: &dyn Fn(Earlier)) {
    let mut current: Option<Current> = None;
    let mut trying: Option<Trying> = None;
    for told in rx {
        match told {
            Write::Try(name, lines) => {
                if let Some(was) = trying.take() {
                    back(dir, &mut current, was);
                }
                let Some(to) = file_for(dir, &name) else {
                    continue;
                };
                let made = to.symlink_metadata().is_err();
                let mut tried = Current {
                    path: to,
                    alone: made.then_some(0),
                };
                let written = if lines.is_empty() || tried.append(dir, &lines).is_err() {
                    0
                } else {
                    appended_len(&lines)
                };
                trying = Some(Trying {
                    from: current.replace(tried),
                    made,
                    written,
                    since: Vec::new(),
                });
            }
            Write::Back => {
                if let Some(was) = trying.take() {
                    back(dir, &mut current, was);
                }
            }
            Write::Session { name, own, joined } => {
                trying = None;
                if let Some(read) = go_by(dir, &mut current, &name, Some(&own), joined) {
                    earlier(read);
                }
            }
            Write::Switch(name) => {
                trying = None;
                if let Some(read) = go_by(dir, &mut current, &name, None, false) {
                    earlier(read);
                }
            }
            Write::Append(lines) => {
                if let Some(file) = &mut current
                    && file.append(dir, &lines).is_ok()
                    && let Some(trying) = trying.as_mut()
                {
                    trying.written += appended_len(&lines);
                    trying.since.extend(lines);
                }
            }
            Write::Flush(done) => {
                let _ = done.send(());
            }
        }
    }
}

/// The file for session `name`; `None` for a name that isn't one.
pub fn file_for(dir: &Path, name: &str) -> Option<PathBuf> {
    let ok = !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    ok.then(|| dir.join(format!("{name}.log")))
}

/// The lines of `path`, none when it can't be read, or isn't this user's own
/// file (`state::private::open_read`: no link, nothing another user owns or
/// can write).
pub fn read_lines(path: &Path) -> Vec<String> {
    crate::state::private::read_to_string(path).map_or_else(
        |_| Vec::new(),
        |text| text.lines().map(String::from).collect(),
    )
}

/// How long [`append`] found the file, and how long it left it.
#[derive(Debug)]
pub struct Appended {
    before: u64,
    after: u64,
}

/// Append `lines` to `path`, made owner-only, then keep its newer half
/// once it has grown past [`CAP`]. Both hold the file's lock: at a handover
/// two spycs append to one session's log, and the trim rewrites the file by
/// rename, so a line the other appended while the trim read it would go to
/// the file the rename replaced. A writer that gets the lock on a file a trim
/// has since replaced, or a session alone in it has taken to its next name,
/// opens the new one and locks that.
pub fn append(dir: &Path, path: &Path, lines: &[String]) -> std::io::Result<Appended> {
    crate::state::private::make_dir(dir)?;
    // Bounded: a peer stopped while it holds the lock (a spyc paused mid-
    // trim) can't hold up this writer, which spyc joins as it ends. Past
    // the wait it appends unlocked, as before the lock.
    let until = std::time::Instant::now() + LOCK_WAIT;
    let mut file = loop {
        let file = crate::state::private::open_file(path, rustix::fs::OFlags::APPEND)?;
        if !lock_within(&file, until) {
            break file;
        }
        if still_at(&file, path)? {
            break file;
        }
    };
    let before = file.metadata()?.len();
    let mut text = lines.join("\n");
    text.push('\n');
    file.write_all(text.as_bytes())?;
    let mut after = file.metadata()?.len();
    if after > CAP {
        keep_newer_half(path)?;
        after = crate::state::private::look(path)?.len();
    }
    Ok(Appended { before, after })
}

/// Whether `path` still names `file`: not once it is replaced or removed.
fn still_at(file: &std::fs::File, path: &Path) -> std::io::Result<bool> {
    match crate::state::private::look(path) {
        Ok(now) => now.is_open_in(file),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// How long an append waits for the log's lock: far past the longest a peer
/// holds it, one append and a trim of [`CAP`] bytes, or a [`carry`].
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// How often an append asks for a lock a peer holds.
const LOCK_RETRY: std::time::Duration = std::time::Duration::from_millis(2);

/// Take `file`'s lock, waiting for a peer to let it go until `until`;
/// whether it was taken.
fn lock_within(file: &std::fs::File, until: std::time::Instant) -> bool {
    use rustix::fs::{FlockOperation, flock};
    loop {
        match flock(file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return true,
            Err(rustix::io::Errno::WOULDBLOCK) if std::time::Instant::now() < until => {
                std::thread::sleep(LOCK_RETRY);
            }
            Err(_) => return false,
        }
    }
}

/// Rewrite `path` as its last half, from a line's start.
fn keep_newer_half(path: &Path) -> std::io::Result<()> {
    let text = crate::state::private::read(path)?;
    let half = text.len() - text.len() / 2;
    let start = text[half..]
        .iter()
        .position(|b| *b == b'\n')
        .map_or(text.len(), |n| half + n + 1);
    crate::state::private::write(path, &text[start..])
}

/// Take the session's lines from `from` to the end of `to`: the file whole,
/// which goes, when the session is alone in it, else `own`, leaving it. The
/// file's lock is held from the look at its length until it is gone, so a line
/// another session appends meanwhile lands in a new file of the name.
fn carry(dir: &Path, from: &Current, to: &mut Current, own: &[String]) -> std::io::Result<()> {
    if let (Some(alone), Ok(file)) = (from.alone, crate::state::private::open_read(&from.path)) {
        let until = std::time::Instant::now() + LOCK_WAIT;
        if lock_within(&file, until)
            && still_at(&file, &from.path)?
            && file.metadata()?.len() == alone
        {
            let lines = read_lines(&from.path);
            if !lines.is_empty() {
                to.append(dir, &lines)?;
            }
            return crate::state::private::remove(&from.path);
        }
    }
    if own.is_empty() {
        return Ok(());
    }
    to.append(dir, own)
}

/// How often `spyc events -f` looks for more.
const FOLLOW_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// `spyc events [NAME] [-n N] [-f]`: the session's log, each line as
/// `:events` shows it, the last `last` of them when given; with `follow`,
/// then what comes after, until interrupted.
pub fn print_cli(name: Option<&str>, last: Option<usize>, follow: bool) -> anyhow::Result<()> {
    use anyhow::Context as _;
    let dir = super::state_root()
        .context("no state directory: spyc keeps no event logs")?
        .join("events");
    let name = if let Some(name) = name {
        name.to_string()
    } else {
        let running: Vec<String> = crate::pane::jar::attach::running_here()
            .into_iter()
            .map(|r| r.name)
            .collect();
        choose(
            &dir,
            &running,
            &mut std::io::stdin().lock(),
            &mut std::io::stderr(),
        )?
    };
    let path = file_for(&dir, &name).with_context(|| format!("{name:?} isn't a session's name"))?;
    anyhow::ensure!(inode_of(&path).is_some(), "{name} has no event log");
    let colour = std::io::IsTerminal::is_terminal(&std::io::stdout());
    let mut out = std::io::stdout().lock();
    let (lines, mut offset) = history(&path);
    let skip = last.map_or(0, |n| lines.len().saturating_sub(n));
    for line in &lines[skip..] {
        writeln!(out, "{}", shown(line, colour))?;
    }
    out.flush()?;
    if !follow {
        return Ok(());
    }
    let mut seen = lines.last().cloned();
    let mut inode = inode_of(&path);
    loop {
        std::thread::sleep(FOLLOW_POLL);
        let now = inode_of(&path);
        let fresh = if now == inode {
            appended(&path, &mut offset)
        } else {
            inode = now;
            let (rest, at) = after_trim(&path, seen.as_ref());
            offset = at;
            rest
        };
        for line in &fresh {
            writeln!(out, "{}", shown(line, colour))?;
        }
        if let Some(line) = fresh.last() {
            seen = Some(line.clone());
            out.flush()?;
        }
    }
}

/// The inode of the plain file `path` names now, looked at through the held
/// state root (`state::private::look`); `None` when there is none.
fn inode_of(path: &Path) -> Option<u64> {
    crate::state::private::look(path)
        .ok()
        .filter(crate::state::private::Listed::is_file)
        .map(|f| f.ino())
}

/// The whole lines `path` holds now, and the offset just past them, from one
/// read: following starts at the first byte not shown, so a line written as
/// it starts is neither cut nor skipped (#1464).
fn history(path: &Path) -> (Vec<String>, u64) {
    let mut offset = 0;
    let lines = appended(path, &mut offset);
    (lines, offset)
}

/// What follows `seen`, the last line printed, in a log a trim rewrote, and
/// the offset that following it starts from: from one read, as `history`.
fn after_trim(path: &Path, seen: Option<&String>) -> (Vec<String>, u64) {
    let (all, offset) = history(path);
    let from = seen
        .and_then(|s| all.iter().rposition(|l| l == s))
        .map_or(0, |at| at + 1);
    (all[from..].to_vec(), offset)
}

/// The whole lines appended to `path` past `offset`, which moves past them;
/// none from a file that isn't this user's own (`state::private::open_read`).
fn appended(path: &Path, offset: &mut u64) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = crate::state::private::open_read(path) else {
        return Vec::new();
    };
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(*offset)).is_err() || file.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1);
    *offset += whole as u64;
    String::from_utf8_lossy(&bytes[..whole])
        .lines()
        .map(String::from)
        .collect()
}

/// `text` with each control and format character escaped, seen and never
/// acted on (`\u{1b}` for an escape): the one cleaner's
/// [`spyc_jar::clean::seen`].
pub fn visible(text: &str) -> String {
    spyc_jar::clean::seen(text)
}

/// The columns an event's place is padded to, so what happened lines up.
const PLACE_WIDTH: usize = 20;

/// A line of the file as `:events` shows it: its time from the month on,
/// where it happened, what happened, an error in red when `colour`, and the
/// ids that trace it, dim when `colour`.
pub fn shown(line: &str, colour: bool) -> String {
    let mut parts = line.splitn(3, "  ");
    let (Some(at), Some(kind), Some(rest)) = (parts.next(), parts.next(), parts.next()) else {
        return visible(line);
    };
    let when = at.get(5..).unwrap_or(at);
    let mut fields = rest.splitn(3, '\t');
    // A line a spyc wrote before `note` kept them out still reaches a
    // terminal here.
    let text = visible(fields.next().unwrap_or_default());
    let place = visible(fields.next().unwrap_or_default());
    let ids = visible(fields.next().unwrap_or_default());
    let when = visible(when);
    let mut out = format!("{when}  ");
    if !place.is_empty() {
        let pad = PLACE_WIDTH.saturating_sub(crate::ui::display_width(&place));
        out = format!("{out}{place}{}  ", " ".repeat(pad));
    }
    out = match (kind, colour) {
        ("E", true) => format!("{out}\x1b[31m{text}\x1b[0m"),
        _ => format!("{out}{text}"),
    };
    match (ids.is_empty(), colour) {
        (true, _) => out,
        (false, true) => format!("{out}  \x1b[2m{ids}\x1b[0m"),
        (false, false) => format!("{out}  {ids}"),
    }
}

/// Which session's log, when none was named: the one session `running`,
/// else a choice of every session with a log, newest first.
fn choose(
    dir: &Path,
    running: &[String],
    input: &mut impl std::io::BufRead,
    output: &mut impl std::io::Write,
) -> anyhow::Result<String> {
    if let [one] = running {
        return Ok(one.clone());
    }
    let logs = logs_newest_first(dir);
    match logs.as_slice() {
        [] => anyhow::bail!("no session has an event log yet"),
        [one] => return Ok(one.clone()),
        _ => {}
    }
    for (i, name) in logs.iter().enumerate() {
        let here = if running.contains(name) {
            "  (running)"
        } else {
            ""
        };
        writeln!(output, "{:>3}  {name}{here}", i + 1)?;
    }
    write!(output, "Show which? ")?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    let answer = answer.trim();
    answer
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|i| logs.get(i))
        .or_else(|| logs.iter().find(|n| *n == answer))
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("{answer:?} is none of them"))
}

/// The sessions with a log in `dir`, the one written last first.
fn logs_newest_first(dir: &Path) -> Vec<String> {
    let mut logs: Vec<(std::time::SystemTime, String)> = crate::state::private::list(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let name = entry.name.to_str()?.strip_suffix(".log")?.to_string();
            Some((entry.modified(), name))
        })
        .collect();
    logs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    logs.into_iter().map(|(_, name)| name).collect()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// `spyc events` writes to a terminal: a control character in a line a
    /// spyc wrote before it was kept out of the log never reaches it.
    #[test]
    fn a_line_is_shown_without_its_control_characters() {
        let line = "2026-11-27 10:00:00  E  a\u{1b}]52;c;eA==\u{7}b\tweb\tpane=1";
        for colour in [false, true] {
            let out = shown(line, colour);
            let text = out
                .replace("\u{1b}[31m", "")
                .replace("\u{1b}[2m", "")
                .replace("\u{1b}[0m", "");
            assert!(!text.chars().any(char::is_control), "{out:?}");
        }
    }

    /// #1868: `:events` shows a bidi override or an invisible character
    /// escaped, as every other place spyc shows text it didn't write.
    #[test]
    fn a_line_shows_its_format_characters_escaped() {
        assert_eq!(visible("a\u{202e}b\u{200b}c"), r"a\u{202e}b\u{200b}c");
    }

    /// A state root of this user's, checked and held at the start, then
    /// swapped for a link to `mine`, a folder of the user's that holds an
    /// `events/` folder: (the root's path, the folder the checked root is
    /// at now).
    fn swapped_root(tmp: &Path, mine: &Path) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let root = tmp.join("spyc");
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(root.join("events"))
            .unwrap();
        std::fs::create_dir_all(mine.join("events")).unwrap();
        crate::state::private::settle_root_at(&root).unwrap();
        let moved = tmp.join("moved");
        std::fs::rename(&root, &moved).unwrap();
        std::os::unix::fs::symlink(mine, &root).unwrap();
        (root, moved)
    }

    /// The state root swapped for a link after spyc's start checked and held
    /// it: an append lands in the checked root's log, and its check that the
    /// file it locked is still the log looks there too, not through the link
    /// (refuter round 2, F3).
    #[test]
    fn an_append_lands_in_the_checked_root_not_through_a_link_swapped_in_for_it() {
        let tmp = tempfile::tempdir().unwrap();
        let mine = tmp.path().join("mine");
        let (root, moved) = swapped_root(tmp.path(), &mine);
        let dir = root.join("events");
        crate::state::with_state_root(&root, || {
            append(&dir, &dir.join("S.log"), &["one".to_string()])
                .expect("an append through the held root");
        });
        assert_eq!(
            std::fs::read_to_string(moved.join("events/S.log")).unwrap(),
            "one\n"
        );
        assert!(
            std::fs::read_dir(mine.join("events"))
                .unwrap()
                .next()
                .is_none(),
            "an append went through the link swapped in for the state root"
        );
    }

    /// `spyc events` finds the log, and sees a trim's rewrite of it, in the
    /// checked root: a link swapped in for the root since leads it nowhere.
    #[test]
    fn spyc_events_looks_at_the_checked_roots_log_not_through_a_link() {
        use std::os::unix::fs::MetadataExt;
        let tmp = tempfile::tempdir().unwrap();
        let mine = tmp.path().join("mine");
        let (root, moved) = swapped_root(tmp.path(), &mine);
        std::fs::write(moved.join("events/S.log"), "spyc's\n").unwrap();
        std::fs::write(mine.join("events/S.log"), "the user's\n").unwrap();
        std::fs::write(mine.join("events/T.log"), "the user's\n").unwrap();
        let held = std::fs::metadata(moved.join("events/S.log")).unwrap().ino();
        crate::state::with_state_root(&root, || {
            assert_eq!(inode_of(&root.join("events/S.log")), Some(held));
            assert_eq!(
                inode_of(&root.join("events/T.log")),
                None,
                "a log only the folder the link leads to holds was found"
            );
        });
    }

    /// The session goes by `name`, holding no line of its own to write there.
    fn session(name: &str, joined: bool) -> Write {
        Write::Session {
            name: name.into(),
            own: Vec::new(),
            joined,
        }
    }

    /// #2158: another session writes its first lines under a name as this one,
    /// alone there until then, leaves it: whether its log is taken whole just
    /// before or stays, each of the other's lines is in the name's log, and
    /// none is taken along.
    #[test]
    fn no_line_is_lost_to_a_session_leaving_the_name() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("events");
        let theirs: Vec<String> = (0..8).map(|n| format!("theirs {n}")).collect();
        for round in 0..400 {
            let shared = dir.join(format!("SHARED_{round}.log"));
            let next = dir.join(format!("NEXT_{round}.log"));
            let together = std::sync::Barrier::new(2);
            std::thread::scope(|s| {
                s.spawn(|| {
                    together.wait();
                    for line in &theirs {
                        append(&dir, &shared, std::slice::from_ref(line))
                            .expect("the other's append");
                    }
                });
                together.wait();
                let ours = ["ours".to_string()];
                let mut current = None;
                go_on_in(&dir, &mut current, shared.clone(), None, true);
                let file = current.as_mut().expect("in the shared log");
                file.append(&dir, &ours).expect("this session's append");
                go_on_in(&dir, &mut current, next.clone(), Some(&ours), true);
            });
            let left = read_lines(&shared);
            let kept: Vec<_> = left.iter().filter(|l| l.starts_with("theirs")).collect();
            assert_eq!(kept, theirs.iter().collect::<Vec<_>>(), "round {round}");
            assert_eq!(read_lines(&next), ["ours"], "round {round}");
        }
    }

    /// A session's own trim of its log leaves it alone there: a rename still
    /// takes the file whole.
    #[test]
    fn a_log_the_session_trimmed_itself_is_still_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("events");
        let mut current = None;
        go_on_in(&dir, &mut current, dir.join("S.log"), None, false);
        let file = current.as_mut().expect("in its log");
        let line = "x".repeat(usize::try_from(CAP / 4).unwrap());
        for n in 0..6 {
            file.append(&dir, &[format!("{n}{line}")]).unwrap();
        }
        let trimmed = read_lines(&dir.join("S.log"));
        assert!(trimmed.len() < 6, "premise: the log was trimmed");
        go_on_in(&dir, &mut current, dir.join("T.log"), Some(&[]), true);
        assert_eq!(read_lines(&dir.join("T.log")), trimmed);
        assert!(!dir.join("S.log").exists(), "its old log stayed behind");
    }

    #[test]
    fn a_session_reads_its_lines_back_then_appends_after_them() {
        let dir = tempfile::tempdir().unwrap();
        let events = dir.path().join("events");
        append(&events, &events.join("SAGE.log"), &["old".into()]).unwrap();
        let (heard_tx, heard) = channel();
        let (tx, thread) = spawn(events.clone(), move |lines| {
            let _ = heard_tx.send(lines);
        });
        tx.send(session("SAGE", false)).unwrap();
        assert_eq!(
            heard.recv_timeout(Duration::from_secs(10)).unwrap().lines,
            ["old"]
        );
        tx.send(Write::Append(vec!["new".into()])).unwrap();

        // Renamed: what it wrote goes to the new name's file, after that
        // file's own lines, which it reads back.
        append(&events, &events.join("CLOVE.log"), &["clove's".into()]).unwrap();
        tx.send(session("CLOVE", true)).unwrap();
        assert_eq!(
            heard.recv_timeout(Duration::from_secs(10)).unwrap().lines,
            ["clove's"]
        );
        drop(tx);
        thread.unwrap().join().unwrap();
        assert!(!events.join("SAGE.log").exists());
        assert_eq!(
            read_lines(&events.join("CLOVE.log")),
            ["clove's", "old", "new"]
        );
    }

    /// A flush is answered once what was told before it is on disk, so a
    /// handover's line is in the file before the next spyc writes to it.
    #[test]
    fn a_flush_is_answered_once_what_came_before_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let events = dir.path().join("events");
        let (tx, thread) = spawn(events.clone(), |_| {});
        tx.send(session("SAGE", false)).unwrap();
        tx.send(Write::Append(vec!["detached".into()])).unwrap();
        let (done, written) = channel();
        tx.send(Write::Flush(done)).unwrap();
        written.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(read_lines(&events.join("SAGE.log")), ["detached"]);
        drop(tx);
        thread.unwrap().join().unwrap();
    }

    #[test]
    fn a_line_shows_as_events_shows_it() {
        let error = "2026-11-20 06:30:31  E  jar upgrade stopped";
        assert_eq!(shown(error, false), "11-20 06:30:31  jar upgrade stopped");
        assert_eq!(
            shown(error, true),
            "11-20 06:30:31  \x1b[31mjar upgrade stopped\x1b[0m"
        );
        assert_eq!(
            shown("2026-11-20 06:30:31  I  two  spaces", true),
            "11-20 06:30:31  two  spaces"
        );
        assert_eq!(shown("not a line of ours", true), "not a line of ours");
    }

    /// A tab's event shows where it happened, in a column, and the ids that
    /// trace it after what happened.
    #[test]
    fn a_line_shows_its_place_and_ids() {
        let line =
            "2026-11-25 05:54:18  I  claude needs you: Bash\tweb tab 2\tpane=t-9 project=p-1";
        assert_eq!(
            shown(line, false),
            "11-25 05:54:18  web tab 2             claude needs you: Bash  pane=t-9 project=p-1"
        );
        assert_eq!(
            shown(line, true),
            "11-25 05:54:18  web tab 2             claude needs you: Bash  \x1b[2mpane=t-9 project=p-1\x1b[0m"
        );
        assert_eq!(
            shown("2026-11-25 05:54:18  I  saved\tweb\t", false),
            "11-25 05:54:18  web                   saved"
        );
    }

    /// `-f` follows from the end of exactly the lines it printed: a line
    /// being written as it starts, or written between its read and its look
    /// at the file's length, is neither cut nor skipped (#1464).
    #[test]
    fn following_starts_where_the_lines_printed_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("S.log");
        std::fs::write(&path, "one\ntw").unwrap();
        let (lines, mut offset) = history(&path);
        assert_eq!(lines, ["one"], "a line still being written isn't shown yet");
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        assert_eq!(appended(&path, &mut offset), ["two", "three"]);
    }

    /// After a trim, `-f` goes on from the end of exactly the lines it
    /// printed, as it starts (#1464): a line being written as it reads the
    /// rewritten log is neither cut nor skipped.
    #[test]
    fn following_a_trim_starts_where_the_lines_printed_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("S.log");
        std::fs::write(&path, "one\ntwo\nth").unwrap();
        let (lines, mut offset) = after_trim(&path, Some(&"one".to_string()));
        assert_eq!(lines, ["two"], "a line still being written isn't shown yet");
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        assert_eq!(appended(&path, &mut offset), ["three"]);
    }

    #[test]
    fn following_reads_only_whole_lines_appended() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("S.log");
        std::fs::write(&path, "one\n").unwrap();
        let mut offset = 4;
        std::fs::write(&path, "one\ntwo\nthr").unwrap();
        assert_eq!(appended(&path, &mut offset), ["two"]);
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        assert_eq!(appended(&path, &mut offset), ["three"]);
        assert_eq!(appended(&path, &mut offset), Vec::<String>::new());
    }

    #[test]
    fn a_choice_lists_the_logs_newest_first_and_takes_a_number_or_a_name() {
        let dir = tempfile::tempdir().unwrap();
        for (name, age) in [("OLD", 100), ("NEW", 0)] {
            let path = dir.path().join(format!("{name}.log"));
            std::fs::write(&path, "x\n").unwrap();
            let at = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(at)
                .unwrap();
        }
        assert_eq!(logs_newest_first(dir.path()), ["NEW", "OLD"]);
        let mut shown = Vec::new();
        let picked = choose(dir.path(), &[], &mut &b"2\n"[..], &mut shown).unwrap();
        assert_eq!(picked, "OLD");
        assert!(String::from_utf8(shown).unwrap().contains("  1  NEW"));
        assert_eq!(
            choose(dir.path(), &[], &mut &b"NEW\n"[..], &mut Vec::new()).unwrap(),
            "NEW"
        );
        assert!(choose(dir.path(), &[], &mut &b"9\n"[..], &mut Vec::new()).is_err());
        assert_eq!(
            choose(dir.path(), &["OLD".into()], &mut &b""[..], &mut Vec::new()).unwrap(),
            "OLD",
            "the one session running, without asking"
        );
    }

    #[test]
    fn a_name_that_isnt_one_has_no_file() {
        let dir = Path::new("/state/events");
        assert_eq!(
            file_for(dir, "CORIANDER_CLOVE"),
            Some(dir.join("CORIANDER_CLOVE.log"))
        );
        for bad in ["", "../x", "a/b", ".hidden", "sp ace"] {
            assert_eq!(file_for(dir, bad), None, "{bad:?}");
        }
    }

    /// #1395: two spycs append to one session's log at a handover. A trim
    /// past [`CAP`] that rewrites the file by rename loses a line the other
    /// appends meanwhile, to the file the rename replaced. Read while they
    /// write, the file never holds a writer's later line without each line it
    /// wrote before it, back to the first the file still holds.
    #[test]
    fn a_trim_loses_no_line_another_writer_appends() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("events");
        let path = dir.join("SESSION.log");
        let lines = usize::try_from(6 * CAP / 1024).unwrap();
        let writers: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|who| {
                let (dir, path) = (dir.clone(), path.clone());
                std::thread::spawn(move || {
                    for n in 0..lines {
                        let line = format!("{who} {n:08} {}", "x".repeat(1000));
                        append(&dir, &path, &[line]).unwrap();
                    }
                })
            })
            .collect();
        // A writer's numbers in `text`, its whole lines only.
        let numbers = |text: &str, who: &str| -> Vec<usize> {
            let whole = text.rfind('\n').map_or("", |end| &text[..end]);
            whole
                .lines()
                .filter_map(|l| l.strip_prefix(&format!("{who} ")))
                .filter_map(|l| l.split(' ').next()?.parse().ok())
                .collect()
        };
        let mut gaps = Vec::new();
        let mut reads = 0;
        while gaps.is_empty() && writers.iter().any(|w| !w.is_finished()) {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            reads += 1;
            for who in ["a", "b"] {
                let seen = numbers(&text, who);
                if let (Some(first), Some(last)) = (seen.first(), seen.last())
                    && seen != (*first..=*last).collect::<Vec<_>>()
                {
                    gaps.push(format!("{who}: a line between {first} and {last} lost"));
                }
            }
        }
        for w in writers {
            w.join().unwrap();
        }
        assert!(reads > 0, "the file was never read while they wrote");
        assert!(gaps.is_empty(), "{gaps:?}");
    }

    #[test]
    fn a_file_past_the_cap_keeps_its_newer_half_from_a_line_start() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("S.log");
        let line = "x".repeat(99);
        let lines: Vec<String> = (0..(CAP / 100 + 10))
            .map(|i| format!("{i:09}{line}"))
            .collect();
        append(dir.path(), &path, &lines).unwrap();
        let len = std::fs::metadata(&path).unwrap().len();
        assert!(len <= CAP, "{len}");
        let kept = read_lines(&path);
        assert_eq!(kept.last(), lines.last(), "the newest stay");
        assert!(kept.iter().all(|l| l.len() == 108), "every line whole");
    }

    /// `path` holding `text`, `0600`: a file of this user's that only they
    /// can write.
    fn plant(path: &Path, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    /// A session's log is read only when it is this user's own file: one that
    /// is a link, or another user's, gives the Model and `spyc events` no
    /// line.
    #[test]
    fn a_log_that_is_a_link_or_another_users_is_never_read() {
        let tmp = tempfile::tempdir().unwrap();
        let elsewhere = tmp.path().join("elsewhere.log");
        plant(&elsewhere, "planted\n");
        let linked = tmp.path().join("S.log");
        std::os::unix::fs::symlink(&elsewhere, &linked).unwrap();
        assert_eq!(
            read_lines(&linked),
            [] as [String; 0],
            "a log was read through a link"
        );
        let mut offset = 0;
        assert_eq!(
            appended(&linked, &mut offset),
            [] as [String; 0],
            "`spyc events` read a log through a link"
        );
        let theirs = tmp.path().join("T.log");
        plant(&theirs, "theirs\n");
        assert_eq!(
            read_lines(&theirs),
            ["theirs"],
            "premise: this user's log is read"
        );
        let other = rustix::process::getuid().as_raw() + 1;
        crate::state::private::as_uid(other, || {
            assert_eq!(
                read_lines(&theirs),
                [] as [String; 0],
                "another user's log was read"
            );
            let mut offset = 0;
            assert_eq!(
                appended(&theirs, &mut offset),
                [] as [String; 0],
                "`spyc events` read another user's log"
            );
        });
    }
}
