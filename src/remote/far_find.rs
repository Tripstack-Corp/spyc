//! The names below a folder on another host, for `F` in a list there (#2853).
//!
//! They are found as [`far_list`] lists a folder: by this build's own `spyc`
//! there, run as `spyc --far-find <path in hex>`, so no shell reads a name. It
//! reads folders and no file, not a `.gitignore` either. What is near the folder
//! comes first, and the folders builds and package managers fill come last
//! ([`LAST`]), so that a look cut short has left out the names least looked for.
//!
//! It prints fields that each end with a NUL, which no name holds: [`FORM`], a
//! name a field and last how it ended. They are taken as they come, and without
//! that last field the look is said to have broken off. What was found until
//! then stays.
//!
//! **Nothing goes on there once nobody waits.** With its `ssh` ended the pipe it
//! prints to is closed, and it prints at least every [`SAY_AGAIN`], an empty
//! field if it found nothing, so it ends by the failed write. It looks no longer
//! than [`Most::time`] in any case.
//!
//! The host is taken for hostile: an answer that breaks the form ends the look,
//! and so does a name that would lead out of the folder.

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, ErrorKind, Write};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::FileExt as _;
use std::path::{Component, Path, PathBuf};
use std::sync::Weak;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};

use super::behind::entry_of_spyc;
use super::files::{self, Until};
use super::ssh::last_line;
use super::{Link, Ready, far_list};
use crate::fs::not_here::{LOOKS, is_away};

/// How far a look goes.
struct Most {
    names: usize,
    /// The bytes of the names, which come over a link.
    bytes: usize,
    time: Duration,
}

const MOST: Most = Most {
    names: 50_000,
    bytes: 8 * 1024 * 1024,
    time: Duration::from_secs(25),
};

/// The most an answer may hold: the names, a tag and a NUL for each, and the
/// empty fields.
const MOST_SENT: u64 = (MOST.bytes + 2 * MOST.names + 16 * 1024) as u64;

/// How long nothing may come before the host is given up.
const WAIT: Duration = files::READ_WAIT;

/// The first field of an answer.
const FORM: &[u8] = b"spyc-finds";

/// How long the look there goes on without printing.
const SAY_AGAIN: Duration = Duration::from_millis(200);

/// How much is held before it is printed.
const HELD: usize = 32 * 1024;

/// The folders looked through after all others.
const LAST: [&str; 9] = [
    "node_modules",
    "target",
    "build",
    "dist",
    "_build",
    "__pycache__",
    "venv",
    "vendor",
    "Library",
];

/// What cut a look short.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// It had found as many names as are sent.
    Names,
    /// It had taken as long as it may.
    Time,
}

/// How a look ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct End {
    pub names: usize,
    pub cut: Option<Cut>,
    /// The folders that weren't looked in: the user there may not read them, or
    /// they are in the cloud.
    pub shut: usize,
}

impl End {
    /// What to say of a look that didn't see all there is.
    pub fn words(self) -> Option<String> {
        let cut = self.cut.map(|cut| match cut {
            Cut::Names => format!("only the first {} names", self.names),
            Cut::Time => format!("stopped after {} s, not all names", MOST.time.as_secs()),
        });
        let shut = match self.shut {
            0 => None,
            1 => Some("1 folder couldn't be read".to_string()),
            n => Some(format!("{n} folders couldn't be read")),
        };
        let said: Vec<String> = cut.into_iter().chain(shut).collect();
        (!said.is_empty()).then(|| said.join(" — "))
    }

    fn written(self) -> String {
        let cut = match self.cut {
            None => "all",
            Some(Cut::Names) => "names",
            Some(Cut::Time) => "time",
        };
        format!("e{cut} {} {}", self.names, self.shut)
    }

    /// What [`Self::written`] wrote, without its tag.
    fn read(told: &[u8]) -> Option<Self> {
        let mut words = std::str::from_utf8(told).ok()?.split(' ');
        let cut = match words.next()? {
            "all" => None,
            "names" => Some(Cut::Names),
            "time" => Some(Cut::Time),
            _ => return None,
        };
        let (names, shut) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
        words.next().is_none().then_some(Self { names, cut, shut })
    }
}

/// `spyc --far-find`: print the names below the folder that `hex` spells.
pub fn print(hex: &str) -> Result<()> {
    let folder = far_list::from_hex(hex).ok_or_else(|| anyhow!("not a path in hex"))?;
    match look_through(&folder, &MOST, &mut io::stdout().lock()) {
        // Nobody waits for it any more.
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(()),
        done => Ok(done?),
    }
}

/// Prints fields, some together, and an empty one if there was none for a while.
struct Teller<'a, W: Write> {
    out: &'a mut W,
    held: Vec<u8>,
    last: Instant,
    /// How long it may go on without printing.
    quiet: Duration,
}

impl<'a, W: Write> Teller<'a, W> {
    fn new(out: &'a mut W, quiet: Duration) -> Self {
        Self {
            out,
            held: Vec::new(),
            last: Instant::now(),
            quiet,
        }
    }

    fn field(&mut self, tag: &[u8], text: &[u8]) -> io::Result<()> {
        self.held.extend_from_slice(tag);
        self.held.extend_from_slice(text);
        self.held.push(0);
        if self.held.len() >= HELD {
            return self.send();
        }
        self.go_on()
    }

    /// Print what is held, or an empty field, if it is time to. An error means
    /// that nobody waits.
    fn go_on(&mut self) -> io::Result<()> {
        if self.last.elapsed() < self.quiet {
            return Ok(());
        }
        if self.held.is_empty() {
            self.held.push(0);
        }
        self.send()
    }

    fn send(&mut self) -> io::Result<()> {
        self.out.write_all(&self.held)?;
        self.out.flush()?;
        self.held.clear();
        self.last = Instant::now();
        Ok(())
    }
}

/// Tell `out` the names below `folder`, hidden ones left out, as `F` does here. A
/// link is a name, and isn't followed. The error is of `out`.
fn look_through(folder: &Path, most: &Most, out: &mut impl Write) -> io::Result<()> {
    let began = Instant::now();
    let mut tell = Teller::new(out, SAY_AGAIN);
    tell.field(FORM, b"")?;
    let (mut end, mut bytes) = (End::default(), 0);
    let (mut next, mut last) = (VecDeque::from([PathBuf::new()]), VecDeque::new());
    'look: loop {
        let is_last = next.is_empty();
        let Some(dir) = next.pop_front().or_else(|| last.pop_front()) else {
            break;
        };
        tell.go_on()?;
        if began.elapsed() >= most.time {
            end.cut = Some(Cut::Time);
            break;
        }
        let entries = match std::fs::read_dir(folder.join(&dir)) {
            Ok(entries) => entries,
            Err(e) if dir.as_os_str().is_empty() => {
                tell.field(b"w", e.to_string().replace('\0', "").as_bytes())?;
                return tell.send();
            }
            // Gone since it was found.
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(_) => {
                end.shut += 1;
                continue;
            }
        };
        for entry in entries {
            tell.go_on()?;
            if began.elapsed() >= most.time {
                end.cut = Some(Cut::Time);
                break 'look;
            }
            let Ok(entry) = entry else {
                end.shut += 1;
                break;
            };
            let name = entry.file_name();
            if name.as_bytes().starts_with(b".") {
                continue;
            }
            let path = dir.join(&name);
            bytes += path.as_os_str().len();
            if end.names == most.names || bytes > most.bytes {
                end.cut = Some(Cut::Names);
                break 'look;
            }
            end.names += 1;
            let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
            tell.field(
                if is_dir { b"d" } else { b"n" },
                path.as_os_str().as_bytes(),
            )?;
            if !is_dir {
                continue;
            }
            // To list one would bring its names down there.
            let away = |md: std::fs::Metadata| is_away(&entry.path(), &md);
            if LOOKS && entry.metadata().is_ok_and(away) {
                end.shut += 1;
            } else if is_last || LAST.iter().any(|last| name == *last) {
                last.push_back(path);
            } else {
                next.push_back(path);
            }
        }
    }
    tell.field(end.written().as_bytes(), b"")?;
    tell.send()
}

/// What has come of an answer.
struct Coming<'a> {
    /// How much of the output was read.
    read: u64,
    /// What was read and isn't a whole field.
    held: Vec<u8>,
    /// What a login may print is behind.
    begun: bool,
    formed: bool,
    names: usize,
    end: Option<End>,
    /// Why the host didn't look, in its words.
    failed: Option<String>,
    take: &'a mut dyn FnMut(Vec<PathBuf>),
}

/// The answer breaks the form.
struct Unusable;

impl<'a> Coming<'a> {
    fn new(take: &'a mut dyn FnMut(Vec<PathBuf>)) -> Self {
        Self {
            read: 0,
            held: Vec::new(),
            begun: false,
            formed: false,
            names: 0,
            end: None,
            failed: None,
            take,
        }
    }

    /// Read what `out` holds now. Whether there was more. Read in its place: the
    /// child writes where the file stands.
    fn hear(&mut self, out: &File) -> Result<bool, Unusable> {
        let before = self.read;
        let mut some = [0; 8 * 1024];
        while let Ok(n @ 1..) = out.read_at(&mut some, self.read) {
            self.read += n as u64;
            self.held.extend_from_slice(&some[..n]);
            if self.read > MOST_SENT + files::NOISE {
                return Err(Unusable);
            }
        }
        if self.read > before {
            self.take_in()?;
        }
        Ok(self.read > before)
    }

    /// Take the whole fields that are held.
    fn take_in(&mut self) -> Result<(), Unusable> {
        if !self.begun {
            let Some(rest) = files::after_the_mark(&self.held) else {
                return Ok(());
            };
            self.held = rest.to_vec();
            self.begun = true;
        }
        let Some(whole) = self.held.iter().rposition(|&b| b == 0) else {
            return Ok(());
        };
        let rest = self.held.split_off(whole + 1);
        let fields = std::mem::replace(&mut self.held, rest);
        let mut found = Vec::new();
        for field in fields[..whole].split(|&b| b == 0) {
            found.extend(self.field(field)?);
        }
        if !found.is_empty() {
            (self.take)(found);
        }
        Ok(())
    }

    fn field(&mut self, field: &[u8]) -> Result<Option<PathBuf>, Unusable> {
        if !self.formed {
            self.formed = field == FORM;
            return if self.formed { Ok(None) } else { Err(Unusable) };
        }
        let Some((tag, text)) = field.split_first() else {
            return Ok(None);
        };
        if self.end.is_some() || self.failed.is_some() {
            return Err(Unusable);
        }
        match tag {
            b'd' | b'n' if self.names < MOST.names => {
                self.names += 1;
                below(text, *tag == b'd').map(Some).ok_or(Unusable)
            }
            b'e' => {
                let end = End::read(text).filter(|end| end.names == self.names);
                self.end = Some(end.ok_or(Unusable)?);
                Ok(None)
            }
            b'w' => {
                self.failed = Some(String::from_utf8_lossy(text).into_owned());
                Ok(None)
            }
            _ => Err(Unusable),
        }
    }
}

/// The path that `text` is below the folder looked through; `None` if it would
/// lead out of it. A folder's ends in a `/`.
fn below(text: &[u8], is_dir: bool) -> Option<PathBuf> {
    let path = Path::new(OsStr::from_bytes(text));
    let mut parts = path.components().peekable();
    parts.peek()?;
    if !parts.all(|part| matches!(part, Component::Normal(_))) {
        return None;
    }
    let mut bytes = text.to_vec();
    if is_dir {
        bytes.push(b'/');
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

/// Look for the names below `folder` on `host`, readied as `at` and reached by
/// `link`, and give them to `take` as they come. It ends once nobody holds
/// `wanted`. Blocks.
pub fn look(
    link: &Link,
    at: &Ready,
    host: &str,
    folder: &Path,
    wanted: &Weak<()>,
    take: &mut dyn FnMut(Vec<PathBuf>),
) -> Result<End> {
    let entry = entry_of_spyc(link, at, || wanted.strong_count() > 0)
        .map_err(|e| anyhow!("{host}: {e}"))?;
    let hex = far_list::to_hex(folder);
    let script = format!("{entry} \"./$j\" --far-find {hex}");
    let mut coming = Coming::new(take);
    let mut unusable = false;
    let mut by = WAIT;
    let mut hear = |out: &File, now| {
        match coming.hear(out) {
            Ok(true) => by = now + WAIT,
            Ok(false) => {}
            Err(Unusable) => unusable = true,
        }
        Until {
            most: if unusable {
                0
            } else {
                MOST_SENT + files::NOISE
            },
            by: Some(by),
        }
    };
    let ran = files::run_until(link, &script, b"", wanted, &mut hear);
    if unusable {
        bail!("{host} gave an answer that spyc can't use");
    }
    ran.map_err(|ended| files::unanswered(ended, host, WAIT))?;
    let shown = |why: &str| spyc_jar::clean::shown(why, spyc_jar::client::SHOWN_AT_MOST);
    if let Some(why) = &coming.failed {
        bail!("{host} can't look in that folder: {}", shown(why));
    }
    if let Some(why) = coming
        .held
        .strip_prefix(b"failed ")
        .filter(|_| !coming.formed)
    {
        let why = last_line(&String::from_utf8_lossy(why));
        bail!("{host} can't run spyc's program for it: {}", shown(&why));
    }
    let end = coming.end;
    end.ok_or_else(|| anyhow!("{host} stopped before it had said all the names"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with `names` below it, each that ends in `/` a folder.
    fn tree(names: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for name in names {
            let path = dir.path().join(name);
            if name.ends_with('/') {
                std::fs::create_dir_all(path).unwrap();
            } else {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, "x").unwrap();
            }
        }
        dir
    }

    fn printed(folder: &Path, most: &Most) -> Vec<u8> {
        let mut out = format!("hello\n{}\n", super::super::ssh::ANSWER).into_bytes();
        look_through(folder, most, &mut out).unwrap();
        out
    }

    /// What is made of `answer`, which comes in parts of `step` bytes.
    fn heard(answer: &[u8], step: usize) -> Result<(Vec<PathBuf>, Option<End>), Unusable> {
        let file = tempfile::tempfile().unwrap();
        let mut found = Vec::new();
        let mut take = |names: Vec<PathBuf>| found.extend(names);
        let mut coming = Coming::new(&mut take);
        for (at, part) in answer.chunks(step).enumerate() {
            file.write_all_at(part, (at * step) as u64).unwrap();
            coming.hear(&file)?;
        }
        let end = coming.end;
        Ok((found, end))
    }

    fn found(folder: &Path, most: &Most) -> (Vec<String>, End) {
        let Ok((names, Some(end))) = heard(&printed(folder, most), 4096) else {
            panic!("no whole answer");
        };
        let text = |name: PathBuf| name.to_string_lossy().into_owned();
        (names.into_iter().map(text).collect(), end)
    }

    #[test]
    fn it_finds_what_is_below_and_leaves_hidden_names_out() {
        let dir = tree(&["a", "sub/b", "sub/deep/c", ".git/d", ".e", "empty/"]);
        std::os::unix::fs::symlink("..", dir.path().join("sub/round")).unwrap();
        // It would hide `a` and `sub`, if a file were read.
        std::fs::write(dir.path().join(".gitignore"), "a\nsub\n").unwrap();
        let (mut names, end) = found(dir.path(), &MOST);
        names.sort();
        let all = [
            "a",
            "empty/",
            "sub/",
            "sub/b",
            "sub/deep/",
            "sub/deep/c",
            "sub/round",
        ];
        assert_eq!(names, all);
        assert_eq!((end.cut, end.shut, end.words()), (None, 0, None));
    }

    /// What is near comes before what is deep, and a build's folders last.
    #[test]
    fn what_a_limit_leaves_out_is_deep_or_of_a_build() {
        let dir = tree(&["target/x/y", "one/two/three", "one/z"]);
        let (names, _) = found(dir.path(), &MOST);
        let at = |name: &str| names.iter().position(|n| n == name).unwrap();
        assert!(at("one/z") < at("one/two/three"), "{names:?}");
        assert!(at("one/two/three") < at("target/x/"), "{names:?}");
        assert_eq!(at("target/x/y"), names.len() - 1);

        let (some, end) = found(dir.path(), &Most { names: 3, ..MOST });
        assert_eq!((some.len(), end.names, end.cut), (3, 3, Some(Cut::Names)));
        assert_eq!(end.words().as_deref(), Some("only the first 3 names"));
        let (_, end) = found(dir.path(), &Most { bytes: 8, ..MOST });
        assert_eq!(end.cut, Some(Cut::Names));
        let time = Duration::ZERO;
        let (_, end) = found(dir.path(), &Most { time, ..MOST });
        assert_eq!(end.cut, Some(Cut::Time));
        assert!(end.words().unwrap().contains("not all names"));
        // As many as there are isn't too many.
        let all = names.len();
        assert_eq!(found(dir.path(), &Most { names: all, ..MOST }).1.cut, None);
    }

    #[test]
    fn a_folder_that_cant_be_read_is_counted_and_a_gone_one_says_why() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tree(&["shut/a", "b"]);
        let shut = dir.path().join("shut");
        let mode = |m| std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0);
        let root = std::fs::read_dir(&shut).is_ok();
        let (names, end) = found(dir.path(), &MOST);
        mode(0o700);
        if !root {
            assert_eq!((names.len(), end.shut), (2, 1));
            assert_eq!(end.words().as_deref(), Some("1 folder couldn't be read"));
        }
        let gone = printed(&dir.path().join("gone"), &MOST);
        let mut names = 0;
        let mut take = |found: Vec<PathBuf>| names += found.len();
        let mut coming = Coming::new(&mut take);
        coming.held = gone;
        assert!(coming.take_in().is_ok());
        assert!(
            coming
                .failed
                .is_some_and(|why| why.contains("No such file"))
        );
        assert_eq!(names, 0);
    }

    /// However an answer comes in parts, its names are the same, as their bytes.
    /// Cut anywhere, it has no end.
    #[test]
    fn an_answer_in_parts_is_the_same_and_a_cut_one_has_no_end() {
        let dir = tree(&["two\nlines", "$(x)", "-n/ a ", "e all 1 0"]);
        let whole = printed(dir.path(), &MOST);
        let (names, end) = heard(&whole, whole.len()).ok().unwrap();
        assert_eq!((names.len(), end.unwrap().names), (5, 5));
        assert!(names.contains(&"-n/ a ".into()) && names.contains(&"two\nlines".into()));
        for step in [1, 2, 7] {
            assert_eq!(heard(&whole, step).ok(), Some((names.clone(), end)));
        }
        for cut in 0..whole.len() {
            let part = heard(&whole[..cut], 4096).ok();
            assert!(part.is_some_and(|(_, end)| end.is_none()), "cut at {cut}");
        }
    }

    #[test]
    fn an_answer_that_lies_ends_the_look() {
        let hear = |fields: &[&str]| {
            let answer = format!("{}\n{}\0", super::super::ssh::ANSWER, fields.join("\0"));
            heard(answer.as_bytes(), 4096)
        };
        assert!(hear(&["spyc-finds", "na", "", "db", "eall 2 0"]).is_ok());
        for lie in [
            &["spyc-lists", "na"][..],
            &["spyc-finds", "n/etc/passwd"],
            &["spyc-finds", "n../a"],
            &["spyc-finds", "da/../../b"],
            &["spyc-finds", "n"],
            &["spyc-finds", "xa"],
            &["spyc-finds", "na", "eall 2 0"],
            &["spyc-finds", "eall 0 0", "na"],
            &["spyc-finds", "eall 0"],
            &["spyc-finds", "eall 0 0 0"],
            &["spyc-finds", "esome 0 0"],
        ] {
            assert!(hear(lie).is_err(), "{lie:?}");
        }
        let mut flood = vec!["spyc-finds"];
        flood.resize(MOST.names + 2, "na");
        assert!(hear(&flood).is_err());
    }

    /// With nobody to read it, the look ends at its next word, though it finds
    /// nothing to say.
    #[test]
    fn a_look_nobody_waits_for_ends() {
        struct Gone;
        impl Write for Gone {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let early = Teller::new(&mut Gone, Duration::MAX).go_on();
        assert!(early.is_ok(), "it isn't time yet");
        let late = Teller::new(&mut Gone, Duration::ZERO).go_on();
        assert!(late.is_err(), "it goes on");
        let dir = tree(&["a"]);
        let ended = look_through(dir.path(), &MOST, &mut Gone).unwrap_err();
        assert_eq!(ended.kind(), ErrorKind::BrokenPipe);
    }

    /// The most names of the most bytes fit in what is read of an answer.
    #[test]
    fn the_largest_whole_answer_fits() {
        let beats = MOST.time.as_millis() / SAY_AGAIN.as_millis();
        let around = FORM.len() + 64 + usize::try_from(beats).unwrap();
        let most = MOST.bytes + 2 * MOST.names + around;
        assert!(most as u64 <= MOST_SENT, "{most}");
    }
}
