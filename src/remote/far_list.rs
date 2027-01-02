//! A folder on another host, listed by this build's own `spyc` there (#2182).
//!
//! The connection has put `spyc` in the store entry of this build. It is run as
//! `spyc --far-list <path in hex>`, so no shell there reads a name, and prints
//! fields that each end with a NUL, which no name holds: [`FORM`], a word for
//! how it went and, for a folder, its real path, an entry a field and a last
//! field with their number. An answer cut short lacks that one and is no
//! answer: a folder is never shown as empty or short for a lost link. An entry
//! that the host has in name only ([`crate::fs::not_here`]) has [`AWAY`] after
//! its letter, by the look the listing there takes at each anyway.
//!
//! The host is taken for hostile. An answer that breaks the form in any part is
//! refused whole, and so is one with a name that would lead out of the folder.

use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Write as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::Weak;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow, bail};

use super::behind::entry_of_spyc;
use super::files::{self, Limits};
use super::ssh::last_line;
use super::{Link, Ready, far_path};
use crate::fs::listing::MAX_ENTRIES;
use crate::fs::{Entry, EntryKind, Listing};

/// How long a host has to list a folder.
const WAIT: Duration = Duration::from_secs(30);

/// The most an answer may hold: [`MAX_ENTRIES`] of the longest entries.
const MOST: u64 = MAX_ENTRIES as u64 * 320 + 16 * 1024;

/// The first field of an answer.
const FORM: &[u8] = b"spyc-lists";

/// The start of the last field of a folder's, before its count.
const END: &str = "end ";

/// [`END`] for a folder that holds more than were listed.
const END_OF_SOME: &str = "end of some ";

/// After the letter of an entry the host has in name only.
const AWAY: &str = ",away";

/// What a host says of a path it was to list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    Folder(FarFolder),
    /// It is there, and isn't a folder.
    NotAFolder,
    Gone,
    /// The user there may not read it.
    Refused,
    /// A link on the way leads back to itself.
    Circle,
    /// Another failure, in the host's words.
    Failed(String),
}

/// A folder as its host listed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FarFolder {
    /// Its real path there.
    pub path: PathBuf,
    pub entries: Vec<FarEntry>,
    /// It holds more than these.
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FarEntry {
    pub name: OsString,
    pub kind: EntryKind,
    pub size: u64,
    /// Seconds since the epoch.
    pub modified: u64,
    /// The host has it in name only ([`crate::fs::not_here`]).
    pub away: bool,
}

const fn letter(kind: EntryKind) -> char {
    match kind {
        EntryKind::Dir => 'd',
        EntryKind::Executable => 'x',
        EntryKind::File => 'f',
        EntryKind::Symlink => 'l',
        EntryKind::Other => 'o',
    }
}

fn kind_of(letter: &str) -> Option<EntryKind> {
    Some(match letter {
        "d" => EntryKind::Dir,
        "x" => EntryKind::Executable,
        "f" => EntryKind::File,
        "l" => EntryKind::Symlink,
        "o" => EntryKind::Other,
        _ => return None,
    })
}

/// `spyc --far-list`: print what is at the path `hex` spells.
pub fn print(hex: &str) -> Result<()> {
    let path = from_hex(hex).ok_or_else(|| anyhow!("not a path in hex"))?;
    let mut out = std::io::stdout().lock();
    out.write_all(&written(&look_at(&path, MAX_ENTRIES)))?;
    Ok(out.flush()?)
}

/// What is at `path` here, `most` of its entries at most. Blocks for as long as
/// the disk takes.
fn look_at(path: &Path, most: usize) -> Said {
    let failed = |e: &std::io::Error| match e.kind() {
        ErrorKind::NotFound => Said::Gone,
        ErrorKind::PermissionDenied => Said::Refused,
        ErrorKind::NotADirectory => Said::NotAFolder,
        _ if e.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error()) => Said::Circle,
        _ => Said::Failed(e.to_string()),
    };
    // Opened first: `Listing`'s error keeps no kind on every system.
    let real = std::fs::canonicalize(path).and_then(|p| std::fs::read_dir(&p).map(|_| p));
    let path = match real {
        Ok(path) => path,
        Err(e) => return failed(&e),
    };
    let (listing, left_out) = match Listing::read_noting(&path, most) {
        Ok(read) => read,
        Err(e) => return Said::Failed(format!("{e:#}")),
    };
    // Cut short, or with nothing but names to be had, it is no whole folder.
    let nothing = listing.entries.is_empty();
    if let Some(e) = left_out.rest.or(left_out.entry.filter(|_| nothing)) {
        return failed(&e);
    }
    let entry = |e: Entry| FarEntry {
        name: e.path.file_name().unwrap_or_default().to_owned(),
        kind: e.kind,
        size: e.size,
        modified: e
            .mtime
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        away: e.away,
    };
    Said::Folder(FarFolder {
        path,
        entries: listing.entries.into_iter().map(entry).collect(),
        more: listing.truncated,
    })
}

/// `said` as it is printed.
fn written(said: &Said) -> Vec<u8> {
    let mut out = Vec::new();
    let mut field = |bytes: &[u8]| {
        out.extend_from_slice(bytes);
        out.push(0);
    };
    field(FORM);
    match said {
        Said::Folder(folder) => {
            field(b"folder");
            field(folder.path.as_os_str().as_bytes());
            for entry in &folder.entries {
                let (kind, size) = (letter(entry.kind), entry.size);
                let away = if entry.away { AWAY } else { "" };
                let mut told = format!("{kind}{away} {size} {} ", entry.modified).into_bytes();
                told.extend_from_slice(entry.name.as_bytes());
                field(&told);
            }
            let end = if folder.more { END_OF_SOME } else { END };
            field(format!("{end}{}", folder.entries.len()).as_bytes());
        }
        Said::NotAFolder => field(b"not a folder"),
        Said::Gone => field(b"gone"),
        Said::Refused => field(b"refused"),
        Said::Circle => field(b"circle"),
        Said::Failed(why) => {
            field(b"failed");
            field(why.replace('\0', "").as_bytes());
        }
    }
    out
}

/// What [`written`] printed; `None` for anything else, in any part.
fn read(answer: &[u8]) -> Option<Said> {
    let mut rest = answer;
    let mut field = || {
        let end = rest.iter().position(|&b| b == 0)?;
        let (field, after) = (&rest[..end], &rest[end + 1..]);
        rest = after;
        Some(field)
    };
    if field()? != FORM {
        return None;
    }
    match field()? {
        b"folder" => {}
        b"not a folder" => return Some(Said::NotAFolder),
        b"gone" => return Some(Said::Gone),
        b"refused" => return Some(Said::Refused),
        b"circle" => return Some(Said::Circle),
        b"failed" => {
            let why = String::from_utf8_lossy(field()?).into_owned();
            return Some(Said::Failed(why));
        }
        _ => return None,
    }
    let path = PathBuf::from(OsStr::from_bytes(field()?));
    if !is_real(&path) {
        return None;
    }
    let mut entries = Vec::new();
    loop {
        let told = field()?;
        let end = std::str::from_utf8(told).ok().and_then(|told| {
            let some = told.strip_prefix(END_OF_SOME).map(|n| (n, true));
            some.or_else(|| Some((told.strip_prefix(END)?, false)))
        });
        if let Some((count, more)) = end {
            return (count.parse() == Ok(entries.len())).then_some(Said::Folder(FarFolder {
                path,
                entries,
                more,
            }));
        }
        if entries.len() == MAX_ENTRIES {
            return None;
        }
        entries.push(entry(told)?);
    }
}

/// Whether `path` is one a host's folder can have: whole, with every link and
/// `..` followed.
fn is_real(path: &Path) -> bool {
    let mut parts = path.components();
    let named = |part| matches!(part, Component::Normal(_));
    // A `.` in the middle is dropped by `components`, and harmless.
    parts.next() == Some(Component::RootDir) && parts.all(named)
}

fn entry(told: &[u8]) -> Option<FarEntry> {
    let mut parts = told.splitn(4, |&b| b == b' ');
    let mut word = || std::str::from_utf8(parts.next()?).ok();
    let kind = word()?;
    let (letter, away) = match kind.strip_suffix(AWAY) {
        Some(letter) => (letter, true),
        None => (kind, false),
    };
    let kind = kind_of(letter)?;
    let (size, modified) = (word()?.parse().ok()?, word()?.parse().ok()?);
    let name = parts.next()?;
    let leads_out = matches!(name, b"" | b"." | b"..") || name.contains(&b'/');
    (!leads_out).then(|| FarEntry {
        name: OsString::from_vec(name.to_vec()),
        kind,
        size,
        modified,
        away,
    })
}

pub(super) fn to_hex(path: &Path) -> String {
    use std::fmt::Write as _;
    let bytes = path.as_os_str().as_bytes();
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

pub(super) fn from_hex(hex: &str) -> Option<PathBuf> {
    let digits = hex.as_bytes();
    if !digits.len().is_multiple_of(2) || !digits.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok();
    let bytes = digits.chunks(2).map(byte).collect::<Option<Vec<u8>>>()?;
    Some(PathBuf::from(OsString::from_vec(bytes)))
}

/// What `host`, readied as `at` and reached by `link`, has at `path`. The wait
/// ends at [`WAIT`], and once `wanted` has nobody holding it. Blocks.
pub fn ask(link: &Link, at: &Ready, host: &str, path: &Path, wanted: &Weak<()>) -> Result<Said> {
    let limits = Limits {
        wait: Some(WAIT),
        most: MOST + files::NOISE,
    };
    ask_within(link, at, host, path, limits, wanted)
}

fn ask_within(
    link: &Link,
    at: &Ready,
    host: &str,
    path: &Path,
    limits: Limits,
    wanted: &Weak<()>,
) -> Result<Said> {
    let entry = entry_of_spyc(link, at, || wanted.strong_count() > 0)
        .map_err(|e| anyhow!("{host}: {e}"))?;
    let script = format!("{entry} \"./$j\" --far-list {}", to_hex(path));
    let ran = files::run(link, &script, b"", limits, wanted)
        .map_err(|ended| files::unanswered(ended, host, limits.wait.unwrap_or_default()))?;
    let said = files::after_the_mark(&ran.out).unwrap_or_default();
    if let Some(why) = said.strip_prefix(b"failed ") {
        let why = last_line(&String::from_utf8_lossy(why));
        bail!(
            "{host} can't run spyc's program for it: {}",
            spyc_jar::clean::shown(&why, spyc_jar::client::SHOWN_AT_MOST)
        );
    }
    read(said).ok_or_else(|| anyhow!("can't show the folder: bad answer from {host}"))
}

/// `folder` of `host` as a column's listing; `None` for a host with no name a
/// path can hold.
pub fn listing(host: &str, folder: FarFolder) -> Option<Listing> {
    let dir = far_path::held(host, &folder.path)?;
    let entry = |e: FarEntry| Entry {
        path: dir.join(&e.name),
        name: spyc_jar::clean::seen(&e.name.to_string_lossy()),
        kind: e.kind,
        size: e.size,
        mtime: UNIX_EPOCH
            .checked_add(Duration::from_secs(e.modified))
            .unwrap_or(SystemTime::UNIX_EPOCH),
        id: None,
        disk: None,
        away: e.away,
    };
    let entries = folder.entries.into_iter().map(entry).collect();
    Some(Listing {
        entries,
        truncated: folder.more,
        unseen: false,
        as_of: None,
        dir,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn folder(names: &[&[u8]]) -> FarFolder {
        let entry = |name: &&[u8]| FarEntry {
            name: OsString::from_vec(name.to_vec()),
            kind: EntryKind::File,
            size: 3,
            modified: 7,
            away: name.starts_with(b"a"),
        };
        FarFolder {
            path: "/srv/app".into(),
            entries: names.iter().map(entry).collect(),
            more: false,
        }
    }

    /// Every outcome reads back as it was said, a name's bytes as they are.
    #[test]
    fn an_answer_reads_back_as_it_was_written() {
        let odd: [&[u8]; 6] = [
            b"a b",
            b"two\nlines",
            b"\x1b[2J",
            b"\xff\xfe",
            b"end 1",
            b"-n",
        ];
        let mut some = folder(&odd);
        some.more = true;
        for said in [
            Said::Folder(folder(&odd)),
            Said::Folder(some),
            Said::Folder(folder(&[])),
            Said::NotAFolder,
            Said::Gone,
            Said::Refused,
            Said::Circle,
            Said::Failed("no such luck".into()),
        ] {
            assert_eq!(read(&written(&said)), Some(said));
        }
    }

    /// A list that says nothing of what isn't there is one still, and what a
    /// host has whole is told as such a list tells it.
    #[test]
    fn a_list_without_the_word_is_read() {
        let old = b"spyc-lists\0folder\0/srv/app\0f 3 7 it,away\0end 1\0";
        let mut whole = folder(&[b"it,away"]);
        assert_eq!(read(old), Some(Said::Folder(whole.clone())));
        assert_eq!(written(&Said::Folder(whole.clone())), old);
        whole.entries[0].away = true;
        let said = written(&Said::Folder(whole));
        assert!(said.windows(9).any(|at| at == b"f,away 3 "), "{said:?}");
    }

    /// The mark is the host's word beside the letter: no name makes it or hides it.
    #[test]
    fn no_name_passes_for_the_mark() {
        let names: [&[u8]; 6] = [b",away", b"f,away 3 7 x", b"a,away", b"b\tc", b"d\ne", b" "];
        for away in [false, true] {
            let mut told = folder(&names);
            for entry in &mut told.entries {
                entry.away = away;
            }
            let said = Said::Folder(told);
            assert_eq!(read(&written(&said)), Some(said));
        }
    }

    /// Wherever an answer is cut, it is none: never a shorter folder.
    #[test]
    fn an_answer_cut_anywhere_is_no_answer() {
        let whole = written(&Said::Folder(folder(&[b"a", b"b"])));
        for end in 0..whole.len() {
            assert_eq!(read(&whole[..end]), None, "cut at {end}");
        }
    }

    #[test]
    fn an_answer_that_lies_is_refused_whole() {
        let lists = |fields: &[&str]| {
            let mut out = b"spyc-lists\0folder\0".to_vec();
            for field in fields {
                out.extend_from_slice(field.as_bytes());
                out.push(0);
            }
            read(&out)
        };
        assert!(lists(&["/srv", "f 1 2 a", "end 1"]).is_some(), "premise");
        for lie in [
            &["srv", "end 0"][..],
            &["/srv/../etc", "end 0"],
            &["", "end 0"],
            &["/srv", "f 1 2 a", "end 2"],
            &["/srv", "f 1 2 a", "end"],
            &["/srv", "f 1 2 ", "end 1"],
            &["/srv", "f 1 2 .", "end 1"],
            &["/srv", "f 1 2 ..", "end 1"],
            &["/srv", "f 1 2 ../a", "end 1"],
            &["/srv", "f 1 2 /etc/passwd", "end 1"],
            &["/srv", "q 1 2 a", "end 1"],
            &["/srv", ",away 1 2 a", "end 1"],
            &["/srv", "f,gone 1 2 a", "end 1"],
            &["/srv", "f,away,away 1 2 a", "end 1"],
            &["/srv", "f -1 2 a", "end 1"],
            &["/srv", "f 1 x a", "end 1"],
            &["/srv", "f 1 2", "end 1"],
        ] {
            assert_eq!(lists(lie), None, "{lie:?}");
        }
        assert_eq!(read(b"bash: spyc: command not found\n"), None);
        assert_eq!(read(b""), None);
        let mut flood = folder(&[]);
        let one = folder(&[b"a"]).entries.remove(0);
        flood.entries = vec![one; MAX_ENTRIES + 1];
        assert_eq!(read(&written(&Said::Folder(flood))), None);
    }

    /// The most entries of the longest names fit in what is read of an answer.
    #[test]
    fn the_largest_whole_answer_fits() {
        let longest = b"x".repeat(255);
        let mut entry = folder(&[&longest]).entries.remove(0);
        (entry.size, entry.modified, entry.away) = (u64::MAX, u64::MAX, true);
        let each = written(&Said::Folder(FarFolder {
            entries: vec![entry],
            ..folder(&[])
        }));
        let each = each.len() - written(&Said::Folder(folder(&[]))).len();
        assert!((each * MAX_ENTRIES) as u64 + 16 * 1024 <= MOST, "{each}");
    }

    #[test]
    fn a_path_goes_as_hex_and_comes_back() {
        let path = PathBuf::from(OsString::from_vec(b"/a b/$(x)\n\xff".to_vec()));
        let hex = to_hex(&path);
        assert!(hex.bytes().all(|b| b.is_ascii_hexdigit()), "{hex}");
        assert_eq!(from_hex(&hex), Some(path));
        for bad in ["2", "2g", "+1", "é"] {
            assert_eq!(from_hex(bad), None, "{bad}");
        }
    }

    /// What is there is said for what it is, and a large folder in part.
    #[test]
    fn a_look_tells_a_folder_from_what_isnt_one() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        std::fs::create_dir(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a"), "abc").unwrap();
        std::os::unix::fs::symlink("sub", dir.join("link")).unwrap();
        std::os::unix::fs::symlink("round", dir.join("round")).unwrap();
        let look = |name: &str| look_at(&dir.join(name), 3);
        assert_eq!(look("a"), Said::NotAFolder);
        assert_eq!(look("a/b"), Said::NotAFolder);
        assert_eq!(look("gone"), Said::Gone);
        assert_eq!(look("round"), Said::Circle);
        let Said::Folder(linked) = look("link") else {
            panic!("a link to a folder is one");
        };
        assert_eq!((linked.path, linked.more), (dir.join("sub"), false));
        let Said::Folder(cut) = look("") else {
            panic!("a folder is one");
        };
        assert_eq!((cut.entries.len(), cut.more), (3, true));
    }

    /// What is there in name only is marked in the list, as one here is, until
    /// it has come and the folder is read again. Looking at it reads none of it.
    #[test]
    fn what_a_host_has_in_name_only_is_marked_in_the_list() {
        use crate::fs::not_here::{
            stand_in::NotHere,
            unread::{Unread, was_read},
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        std::fs::create_dir(dir.join("0dir")).unwrap();
        for name in ["a away", "here"] {
            std::fs::write(dir.join(name), "abc").unwrap();
        }
        let file = Unread::of(&dir.join("a away"));
        let marked = || {
            let Some(Said::Folder(folder)) = read(&written(&look_at(&dir, 9))) else {
                panic!("a folder is one");
            };
            let entries = listing("box", folder).unwrap().entries;
            let away = entries.into_iter().filter(|entry| entry.away);
            away.map(|entry| entry.name).collect::<Vec<_>>()
        };
        let away = ["0dir", "a away"].map(|name| NotHere::of(&dir.join(name)));
        assert_eq!(marked(), ["0dir", "a away"]);
        assert!(!was_read(&file), "looking at it would fetch it");
        drop(away);
        assert_eq!(marked(), [""; 0]);
    }

    /// A folder whose names can be read and nothing more, `r--`, is one that
    /// can't be read, and no empty one.
    #[test]
    fn a_folder_that_shows_only_its_names_isnt_empty() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("names");
        std::fs::create_dir(&dir).unwrap();
        let mode = |m| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o400);
        let empty = look_at(&dir, 3);
        mode(0o700);
        std::fs::write(dir.join("a"), "").unwrap();
        mode(0o400);
        let said = look_at(&dir, 3);
        let root = dir.join("a").symlink_metadata().is_ok();
        mode(0o700);
        assert!(matches!(empty, Said::Folder(_)), "{empty:?}");
        if !root {
            assert_eq!(said, Said::Refused);
        }
    }

    /// A host's name for an entry shows harmlessly and is kept as its bytes.
    #[test]
    fn a_listing_shows_a_name_clean_and_keeps_its_bytes() {
        let listing = listing("box", folder(&[b"a\x1b[2J\nb\xff"])).unwrap();
        assert_eq!(
            listing.dir,
            far_path::held("box", Path::new("/srv/app")).unwrap()
        );
        let entry = &listing.entries[0];
        assert!(!entry.name.contains(['\u{1b}', '\n']), "{:?}", entry.name);
        let name = entry.path.file_name().unwrap().as_bytes();
        assert_eq!(name, b"a\x1b[2J\nb\xff");
        assert_eq!(entry.path.parent(), Some(listing.dir.as_path()));
    }

    /// A host that never answers, or never stops, is given up with a sentence
    /// that says so, and never as a folder.
    #[test]
    fn a_host_that_never_ends_its_answer_is_given_up() {
        let dir = tempfile::tempdir().unwrap();
        let ask_for = |wanted: &Weak<()>, body: &str, wait| {
            let program = dir.path().join("ssh");
            crate::fork_lock::write_program(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
            let link = Link {
                program,
                args: Vec::new(),
                env: Vec::new(),
                control: None,
                alias: "x".into(),
            };
            let at = Ready {
                target: crate::remote::Target::own().expect("premise: a target spyc ships for"),
                runtime: String::new(),
                state: String::new(),
                entry: "/store/entry".into(),
                jar: String::new(),
                jar_sha256: String::new(),
                spyc_sha256: "ab".into(),
                sockets: String::new(),
                home: "/home/me".into(),
                here: String::new(),
                pushed: false,
            };
            let limits = Limits {
                wait: Some(wait),
                most: 4096,
            };
            let said = ask_within(&link, &at, "box", Path::new("/srv"), limits, wanted);
            said.unwrap_err().to_string()
        };
        let column = Arc::new(());
        let ask = |body: &str, wait| ask_for(&Arc::downgrade(&column), body, wait);
        let long = Duration::from_secs(600);
        let said = ask("exec sleep 600", Duration::from_secs(1));
        assert!(said.contains("no answer from box after 1 s"), "{said}");
        let said = ask("head -c 100000 /dev/zero; exec sleep 600", long);
        assert!(said.contains("sent too much"), "{said}");
        let said = ask("echo spyc-answers; echo failed it is not there", long);
        assert!(said.contains("it is not there"), "{said}");
        let said = ask("echo spyc-answers; printf spyc-lists", long);
        assert!(said.contains("bad answer from"), "{said}");
        // Its column gone, before its time is up.
        let said = ask_for(&Weak::new(), "exec sleep 600", Duration::from_secs(5));
        assert_eq!(said, "cancelled");
    }
}
