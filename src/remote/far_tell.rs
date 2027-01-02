//! What `L` and the file type show of files on another host, told by this
//! build's own `spyc` there (#2182), as [`super::far_list`] has a folder listed.
//!
//! It is run as `spyc --far-tell <what> <mark>`. The question comes on its
//! standard input after the mark, as those of [`super::files`] do: the folder and
//! each name in hex, a line each, then their number. A whole folder of names is
//! too long for a command line, and no shell there reads one.
//!
//! The answer is fields that each end with a NUL: [`FORM`], how far it is every
//! [`BEAT`], a word for what it is, the thing itself, and last its count. The
//! beats show here how much was counted, and there they end the program: once
//! the `ssh` is ended here one can't be written any more. So the work is a
//! thread's, and a disk that doesn't answer holds up neither the beats nor the
//! end.
//!
//! The host is taken for hostile. An answer that breaks the form in any part is
//! refused whole, its rows go by the names asked about and not by any of its own,
//! and what it says is escaped and cut to a width before it is laid out.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Read as _, Write};
use std::num::ParseIntError;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use unicode_width::UnicodeWidthStr as _;

use super::behind::entry_of_spyc;
use super::far_list::{from_hex, to_hex};
use super::files::{self, Limits, SPARE, UNASKED, new_mark};
use super::ssh::last_line;
use super::{Link, Ready};
use crate::fs::disk_tree::{self, DiskTree, Part, PartKind, Usage};
use crate::fs::long_listing::{Facts, Names, table};
use crate::fs::not_here::Lacks;
use crate::fs::ops::file_type_told;

/// The first field of an answer.
const FORM: &str = "spyc-tells";

/// The start of a beat, before how much was counted.
const SO_FAR: &str = "so far ";

/// How often the host says how far it is.
const BEAT: Duration = Duration::from_millis(250);

/// How long a host has to tell of files.
const WAIT: Duration = Duration::from_secs(30);

/// How long it counts what is in a folder. It then tells what it has.
const COUNT_FOR: Duration = Duration::from_secs(60);

/// The most entries of a folder it counts.
const MOST_COUNTED: u64 = 2_000_000;

/// The most directories and files of a tree that it lists, but for the children
/// of one directory.
const MOST_PARTS: usize = 20_000;

/// The most one part takes: a name of 255 bytes that aren't text, and numbers.
const PART: u64 = 1000;

/// What the answer to each name may take on average.
const ROW: u64 = 640;

/// What an answer may take beside that: one link may lead far.
const SPACE: u64 = 64 * 1024;

/// The widest owner or group shown.
const OWNER: usize = 64;

/// The widest name, target or type shown.
const WIDEST: usize = 1000;

/// What is asked about the names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// The row of each in the long listing.
    Rows,
    Types,
    /// The tree of sizes in the folder that the one name is.
    Sizes,
}

impl What {
    const ALL: [(Self, &'static str); 3] = [
        (Self::Rows, "rows"),
        (Self::Types, "types"),
        (Self::Sizes, "sizes"),
    ];

    fn word(self) -> &'static str {
        let mut all = Self::ALL.iter();
        all.find(|(what, _)| *what == self)
            .map_or("", |(_, word)| word)
    }

    fn of(word: &str) -> Option<Self> {
        let mut all = Self::ALL.iter();
        all.find(|(_, is)| *is == word).map(|(what, _)| *what)
    }
}

/// Names in one folder on a host, and what to tell of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub what: What,
    /// Whole.
    pub folder: PathBuf,
    pub names: Vec<OsString>,
}

/// What a path's row holds, or the host's word on why there is none.
pub type Row = Result<Facts, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// One for each name.
    Rows(Vec<Row>),
    /// One for each name.
    Types(Vec<String>),
    Sizes(Box<Sizes>),
}

/// The sizes in a folder, as far as its host counted them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sizes {
    /// Of the folder itself.
    pub row: Row,
    pub cut: Cut,
    /// Entries that couldn't be read.
    pub unreadable: u64,
    /// No folder of the tree was left out of the list.
    pub whole: bool,
    pub parts: Vec<Part>,
}

/// Why a count ended before the folder did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    No,
    Entries,
    Time,
}

impl Cut {
    const ALL: [(Self, &'static str); 3] = [
        (Self::No, "all"),
        (Self::Entries, "entries"),
        (Self::Time, "time"),
    ];
}

impl Sizes {
    /// What the user is to know of how it was cut, a line each.
    pub fn notes(&self) -> Vec<String> {
        let cut = match self.cut {
            Cut::No => None,
            Cut::Entries => Some(format!(
                "after {} million entries",
                MOST_COUNTED / 1_000_000
            )),
            Cut::Time => Some(format!("after {} s", COUNT_FOR.as_secs())),
        };
        let cut = cut.map(|when| format!("Cut short {when}: these are the sizes counted by then."));
        let left_out = "Too much to list whole: some folders show only what they add up to.";
        let left_out = (!self.whole).then(|| left_out.to_string());
        cut.into_iter().chain(left_out).collect()
    }
}

/// `spyc --far-tell`: answer the question on standard input, `words` being what is
/// asked and the mark it begins after.
pub fn print(words: &[String]) -> Result<()> {
    let [what, mark] = words else {
        bail!("not what is asked, and a mark");
    };
    let what = What::of(what).ok_or_else(|| anyhow!("no such question"))?;
    let mut asked = String::new();
    std::io::stdin().lock().read_to_string(&mut asked)?;
    let mut out = std::io::stdout().lock();
    field(&mut out, FORM.as_bytes())?;
    let mut lines = asked.lines();
    if !lines.any(|line| line == mark) {
        field(&mut out, UNASKED.as_bytes())?;
        return Ok(out.flush()?);
    }
    let question = asked_in(what, lines).ok_or_else(|| anyhow!("not a question"))?;
    let bounds = Bounds {
        beat: BEAT,
        wait: match what {
            What::Rows | What::Types => WAIT,
            What::Sizes => COUNT_FOR,
        },
        entries: MOST_COUNTED,
        parts: MOST_PARTS,
    };
    let said = look(question, bounds, &mut out)?;
    out.write_all(&written(&said))?;
    Ok(out.flush()?)
}

/// The question in the `lines` after the mark; `None` for one cut short.
fn asked_in<'a>(what: What, mut lines: impl Iterator<Item = &'a str>) -> Option<Question> {
    let folder = from_hex(lines.next()?)?;
    let mut names = Vec::new();
    for line in lines {
        if let Some(count) = line.strip_prefix("end ") {
            let whole = count.parse() == Ok(names.len());
            return whole.then_some(Question {
                what,
                folder,
                names,
            });
        }
        names.push(from_hex(line)?.into_os_string());
    }
    None
}

/// The program's input: `question` after `mark`.
fn input(question: &Question, mark: &str) -> String {
    let mut input = "\n".repeat(SPARE);
    let names = question.names.iter().map(|name| to_hex(Path::new(name)));
    let end = format!("end {}", question.names.len());
    for line in [mark.to_string(), to_hex(&question.folder)]
        .into_iter()
        .chain(names)
        .chain([end])
    {
        input.push_str(&line);
        input.push('\n');
    }
    input
}

/// How far a look at the disk goes.
#[derive(Debug, Clone, Copy)]
struct Bounds {
    beat: Duration,
    wait: Duration,
    entries: u64,
    parts: usize,
}

/// Look at what `question` asks about, on a thread, and say to `out` how far it is
/// meanwhile. The error is that `out` takes no more, or that the disk took too long.
fn look(question: Question, bounds: Bounds, out: &mut dyn Write) -> Result<Said> {
    if question.what == What::Sizes {
        return sizes(&question, bounds, out);
    }
    let so_far = Arc::new(AtomicU64::new(0));
    let (tx, rx) = channel();
    let counted = Arc::clone(&so_far);
    std::thread::Builder::new().spawn(move || {
        let paths = question.names.iter().map(|name| {
            counted.fetch_add(1, Ordering::Relaxed);
            question.folder.join(name)
        });
        let mut names = Names::default();
        let said = if question.what == What::Rows {
            let row = |path: PathBuf| Facts::read(&path, &mut names).map_err(|e| e.to_string());
            Said::Rows(paths.map(row).collect())
        } else {
            Said::Types(paths.map(|p| file_type_told(&p, Lacks::ThatMac)).collect())
        };
        let _ = tx.send(said);
    })?;
    let so_far = || so_far.load(Ordering::Relaxed);
    beats(&rx, bounds, &so_far, out)?.ok_or_else(|| anyhow!("the disk took too long"))
}

/// [`look`], for the sizes in a folder. One that takes too long is told as far as it
/// was counted.
fn sizes(question: &Question, bounds: Bounds, out: &mut dyn Write) -> Result<Said> {
    let [name] = &question.names[..] else {
        bail!("the sizes in one folder at a time");
    };
    let root = question.folder.join(name);
    let tree = Arc::new(Mutex::new(DiskTree::new(root.clone(), String::new())));
    let row: Arc<Mutex<Option<Row>>> = Arc::default();
    let (tx, rx) = channel();
    let (walked, read) = (Arc::clone(&tree), Arc::clone(&row));
    std::thread::Builder::new().spawn(move || {
        let facts = Facts::read(&root, &mut Names::default()).map_err(|e| e.to_string());
        *read.lock().unwrap_or_else(PoisonError::into_inner) = Some(facts);
        let _ = tx.send(disk_tree::scan_up_to(
            bounds.entries,
            &root,
            &walked,
            || true,
        ));
    })?;
    let tree = || tree.lock().unwrap_or_else(PoisonError::into_inner);
    let cut = match beats(&rx, bounds, &|| tree().total().files, out)? {
        Some(false) => Cut::No,
        Some(true) => Cut::Entries,
        None => Cut::Time,
    };
    let row = row.lock().unwrap_or_else(PoisonError::into_inner).take();
    let tree = tree();
    let (parts, whole) = tree.parts(bounds.parts);
    Ok(Said::Sizes(Box::new(Sizes {
        row: row.unwrap_or_else(|| Err("the disk took too long".into())),
        cut,
        unreadable: tree.unreadable,
        whole,
        parts,
    })))
}

/// Wait for what `rx` brings, saying to `out` every beat how much there is `so_far`.
/// `None` once the time is up. The error is that nobody reads `out` any more, which
/// is how this end hears that it isn't wanted.
fn beats<T>(
    rx: &Receiver<T>,
    bounds: Bounds,
    so_far: &dyn Fn() -> u64,
    out: &mut dyn Write,
) -> Result<Option<T>> {
    let began = Instant::now();
    loop {
        match rx.recv_timeout(bounds.beat) {
            Ok(said) => return Ok(Some(said)),
            Err(RecvTimeoutError::Disconnected) => bail!("the look at the disk failed"),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if began.elapsed() >= bounds.wait {
            return Ok(None);
        }
        field(out, format!("{SO_FAR}{}", so_far()).as_bytes())?;
        out.flush()?;
    }
}

fn field(out: &mut dyn Write, bytes: &[u8]) -> std::io::Result<()> {
    out.write_all(bytes)?;
    out.write_all(&[0])
}

/// `said` as it is printed, after [`FORM`] and the beats.
fn written(said: &Said) -> Vec<u8> {
    let mut out = Vec::new();
    let mut put = |text: &str| {
        // No text of the disk's holds one; an error's might.
        out.extend(text.bytes().filter(|&b| b != 0));
        out.push(0);
    };
    let count = match said {
        Said::Rows(rows) => {
            put("rows");
            for row in rows {
                put_row(row, &mut put);
            }
            rows.len()
        }
        Said::Types(types) => {
            put("types");
            for label in types {
                put(label);
            }
            types.len()
        }
        Said::Sizes(sizes) => {
            put("sizes");
            put_row(&sizes.row, &mut put);
            let mut cuts = Cut::ALL.iter();
            let cut = cuts.find(|(cut, _)| *cut == sizes.cut);
            let cut = cut.map_or("", |(_, word)| word);
            let whole = if sizes.whole { "whole" } else { "part" };
            put(&format!("{cut} {whole} {}", sizes.unreadable));
            for part in &sizes.parts {
                let Part {
                    parent,
                    name,
                    total: t,
                    kind,
                } = part;
                let total = format!("{parent} {} {} {}", t.apparent, t.disk, t.files);
                put(&match kind {
                    PartKind::File => format!("f {total} {name}"),
                    PartKind::Dir { own, more } => {
                        format!("d {total} {} {} {more} {name}", own.apparent, own.disk)
                    }
                });
            }
            sizes.parts.len()
        }
    };
    put(&format!("end {count}"));
    out
}

fn put_row(row: &Row, put: &mut dyn FnMut(&str)) {
    let facts = match row {
        Ok(facts) => facts,
        Err(why) => return put(&format!("e {why}")),
    };
    let time = |at: Option<i64>| at.map_or_else(|| "-".to_string(), |at| at.to_string());
    let Facts {
        mode,
        inode,
        links,
        bytes,
        blocks,
        modified,
        changed,
        ..
    } = facts;
    let (accessed, born) = (time(facts.accessed), time(facts.born));
    let away = if facts.away { "away" } else { "here" };
    put(&format!(
        "r {mode} {inode} {links} {bytes} {blocks} {modified} {accessed} {changed} {born} {away}"
    ));
    put(&facts.owner);
    put(&facts.group);
    let target = facts.target.as_ref();
    put(&target.map_or_else(String::new, |target| format!("> {target}")));
}

/// An answer's fields.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    /// The next as text; `None` at the end, or where it is none.
    fn next(&mut self) -> Option<&'a str> {
        let end = self.0.iter().position(|&b| b == 0)?;
        let (field, after) = (&self.0[..end], &self.0[end + 1..]);
        self.0 = after;
        std::str::from_utf8(field).ok()
    }

    /// The next as `count` words of a number each and what follows them.
    fn row(&mut self) -> Option<Row> {
        let said = self.next()?;
        if let Some(why) = said.strip_prefix("e ") {
            return Some(Err(kept(why, WIDEST)));
        }
        let mut words = said.strip_prefix("r ")?.split(' ');
        let facts = Facts {
            mode: number(&mut words)?,
            inode: number(&mut words)?,
            links: number(&mut words)?,
            bytes: number(&mut words)?,
            blocks: number(&mut words)?,
            modified: number(&mut words)?,
            accessed: time(words.next()?).ok()?,
            changed: number(&mut words)?,
            born: time(words.next()?).ok()?,
            away: match words.next()? {
                "away" => true,
                "here" => false,
                _ => return None,
            },
            owner: kept(self.next()?, OWNER),
            group: kept(self.next()?, OWNER),
            target: match self.next()? {
                "" => None,
                target => Some(kept(target.strip_prefix("> ")?, WIDEST)),
            },
        };
        words.next().is_none().then_some(Ok(facts))
    }

    fn part(&mut self) -> Option<Part> {
        let (kind, rest) = self.next()?.split_once(' ')?;
        let numbers = match kind {
            "f" => 4,
            "d" => 7,
            _ => return None,
        };
        let mut words = rest.splitn(numbers + 1, ' ');
        let parent = number(&mut words)?;
        let mut usage = |files: bool| {
            Some(Usage {
                apparent: number(&mut words)?,
                disk: number(&mut words)?,
                files: if files { number(&mut words)? } else { 0 },
            })
        };
        let total = usage(true)?;
        let kind = if kind == "d" {
            let own = usage(false)?;
            let more = number(&mut words)?;
            PartKind::Dir { own, more }
        } else {
            PartKind::File
        };
        Some(Part {
            parent,
            name: kept(words.next()?, WIDEST),
            total,
            kind,
        })
    }

    fn sizes(&mut self) -> Option<Sizes> {
        let row = self.row()?;
        let mut words = self.next()?.split(' ');
        let (cut, whole) = (words.next()?, words.next()?);
        let (cut, _) = *Cut::ALL.iter().find(|(_, word)| *word == cut)?;
        let whole = match whole {
            "whole" => true,
            "part" => false,
            _ => return None,
        };
        let unreadable = number(&mut words)?;
        let mut parts = Vec::new();
        while !self.0.starts_with(b"end ") {
            if parts.len() > MOST_PARTS + disk_tree::SHOWN {
                return None;
            }
            parts.push(self.part()?);
        }
        Some(Sizes {
            row,
            cut,
            unreadable,
            whole,
            parts,
        })
    }
}

fn number<'a, N: FromStr>(words: &mut impl Iterator<Item = &'a str>) -> Option<N> {
    words.next()?.parse().ok()
}

fn time(word: &str) -> Result<Option<i64>, ParseIntError> {
    match word {
        "-" => Ok(None),
        at => at.parse().map(Some),
    }
}

/// `text` of a host's with nothing in it that does more than show, at most `most`
/// columns wide and as many characters long: marks that combine take no column.
fn kept(text: &str, most: usize) -> String {
    let mut seen = spyc_jar::clean::seen(text);
    if let Some((end, _)) = seen.char_indices().nth(most) {
        seen.truncate(end);
        seen.pop();
        seen.push('…');
    }
    if seen.width() <= most {
        return seen;
    }
    spyc_jar::clean::shown(&seen, most)
}

/// Why an answer is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoAnswer {
    /// The program there never got its question.
    Unasked,
    Unusable,
}

/// What [`written`] printed of `count` names; an error for anything else, in any
/// part.
fn read(answer: &[u8], what: What, count: usize) -> Result<Said, NoAnswer> {
    let mut fields = Fields(answer);
    if fields.next() != Some(FORM) {
        return Err(NoAnswer::Unusable);
    }
    let word = loop {
        match fields.next() {
            Some(beat) if beat.starts_with(SO_FAR) => {}
            Some(UNASKED) => return Err(NoAnswer::Unasked),
            word => break word,
        }
    };
    told(word, &mut fields, what, count).ok_or(NoAnswer::Unusable)
}

fn told(word: Option<&str>, fields: &mut Fields, what: What, count: usize) -> Option<Said> {
    if word != Some(what.word()) {
        return None;
    }
    let (said, count) = match what {
        What::Rows => {
            let rows = (0..count).map(|_| fields.row());
            (Said::Rows(rows.collect::<Option<_>>()?), count)
        }
        What::Types => {
            let types = (0..count).map(|_| Some(kept(fields.next()?, WIDEST)));
            (Said::Types(types.collect::<Option<_>>()?), count)
        }
        What::Sizes => {
            let sizes = fields.sizes()?;
            let count = sizes.parts.len();
            (Said::Sizes(Box::new(sizes)), count)
        }
    };
    let end = fields.next()?.strip_prefix("end ")?.parse() == Ok(count);
    (end && fields.0.is_empty()).then_some(said)
}

/// How much the last beat in `out` says was counted, if it ends with one. Read in
/// its place: the child writes where the file stands.
fn last_beat(out: &File, len: u64) -> Option<u64> {
    let mut tail = [0; 64];
    let read = out.read_at(&mut tail, len.saturating_sub(64)).ok()?;
    let (last, rest) = tail[..read].split_last()?;
    let said = rest.rsplit(|&b| b == 0).next().filter(|_| *last == 0)?;
    let said = std::str::from_utf8(said).ok()?;
    said.strip_prefix(SO_FAR)?.parse().ok()
}

/// What `host`, readied as `at` and reached by `link`, says to `question`.
///
/// `hear` is told how much was counted so far. The wait ends at its time limit, and once
/// `wanted` has nobody holding it, and the program there with it. Blocks.
pub fn ask(
    link: &Link,
    at: &Ready,
    host: &str,
    question: &Question,
    wanted: &Weak<()>,
    hear: &mut dyn FnMut(u64),
) -> Result<Said> {
    let entry = entry_of_spyc(link, at, || wanted.strong_count() > 0)
        .map_err(|e| anyhow!("{host}: {e}"))?;
    let mark = new_mark();
    let script = format!(
        "{entry} \"./$j\" --far-tell {} {mark}",
        question.what.word()
    );
    ask_by(link, &script, &mark, host, question, wanted, hear)
}

/// [`ask`], of the program that `script` runs there.
pub fn ask_by(
    link: &Link,
    script: &str,
    mark: &str,
    host: &str,
    question: &Question,
    wanted: &Weak<()>,
    hear: &mut dyn FnMut(u64),
) -> Result<Said> {
    let (what, count) = (question.what, question.names.len());
    let (wait, most) = match what {
        What::Rows | What::Types => (WAIT, count as u64 * ROW),
        What::Sizes => (COUNT_FOR + WAIT, MOST_PARTS as u64 * PART),
    };
    let limits = Limits {
        wait: Some(wait),
        most: most + SPACE + files::NOISE,
    };
    let mut heard = 0;
    let mut look = |out: &File| {
        let len = out.metadata().map_or(heard, |m| m.len());
        if len > heard {
            heard = len;
            if let Some(so_far) = last_beat(out, len) {
                hear(so_far);
            }
        }
    };
    let asked = input(question, mark);
    let ran = files::run_heard(link, script, asked.as_bytes(), limits, wanted, &mut look)
        .map_err(|ended| files::unanswered(ended, host, wait))?;
    let said = files::after_the_mark(&ran.out).unwrap_or_default();
    if let Some(why) = said.strip_prefix(b"failed ") {
        let why = last_line(&String::from_utf8_lossy(why));
        bail!(
            "{host} can't run spyc's program for it: {}",
            spyc_jar::clean::shown(&why, spyc_jar::client::SHOWN_AT_MOST)
        );
    }
    read(said, what, count).map_err(|none| match none {
        NoAnswer::Unasked => {
            anyhow!("can't read files on {host}: a startup file there, such as `.zshenv` or `.bashrc`, reads spyc's input")
        }
        NoAnswer::Unusable => {
            anyhow!("nothing to show: bad answer from {host}")
        }
    })
}

/// The lines of the long listing that `rows` are of the names asked about on `host`.
pub fn lines(host: &str, question: &Question, rows: Vec<Row>) -> Vec<String> {
    let told = question
        .names
        .iter()
        .zip(rows)
        .map(|(name, row)| match row {
            Ok(facts) => Ok((name_shown(name), facts)),
            Err(why) => {
                let path = question.folder.join(name);
                let named = format!("{host}:{}", path.to_string_lossy());
                Err(format!("{}: {why}", kept(&named, WIDEST)))
            }
        });
    table(told, Lacks::ThatMac)
}

/// A name asked about, as it is shown.
pub fn name_shown(name: &OsStr) -> String {
    kept(&name.to_string_lossy(), WIDEST)
}

#[cfg(test)]
#[path = "far_tell_tests.rs"]
mod tests;
