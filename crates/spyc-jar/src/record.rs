//! A jar's record of how it failed: `<socket>.log`, beside its socket.
//!
//! It is private to its user, so a tab that says its jar was lost, or a bug
//! report, has something to read (review finding B2). spyc starts a tab's
//! jar with its standard error on `/dev/null` (a session's on a file only its
//! start reads), and a jar outlives the spyc that started it, so the jar
//! writes it itself.
//!
//! It holds why a jar ended other than well, a panic in any of its threads,
//! which ends the jar (code 101) rather than leave it half-alive, and how its
//! program ended, its exit code or the signal that ended it (#1792): never
//! the program's output. It is bounded: a line's text holds at most
//! [`LINE_AT_MOST`] bytes, and once the record holds [`CAP`] bytes, its
//! older half goes, whole lines at a time. A line a writer cut short is
//! ended before the next is added. Only the jar that holds its socket's lock
//! writes it: a jar that didn't start beside a live one writes nothing
//! there, nor does one that found another jar answering at its socket. A
//! jar that ends well, its program's exit collected or its linger run out,
//! removes it, unless it wrote a failure there: one that couldn't reap its
//! program ends with the record kept (#1933). Each line is marked with its [`Kind`], and a reader decides by the marker alone: a
//! line it doesn't know is shown and decides nothing ([`read`]), as does a
//! note, which says something happened and the jar ran on. What a whole
//! record says is [`said`]: the jar failed if any line is a failure,
//! else its program ended as the last program-end line says, else nothing.

use std::io::Write;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// The most a log holds; past it, its older half goes.
const CAP: u64 = 64 << 10;

/// The most text a line holds, in bytes; past it, the text is cut and the
/// cut marked. Far under half of [`CAP`], so a trim, which keeps the newer
/// half from its first whole line, always keeps the newest line.
const LINE_AT_MOST: usize = 4 << 10;

const _: () = assert!(4 * LINE_AT_MOST as u64 <= CAP);

/// `line` within [`LINE_AT_MOST`] bytes, cut at a character's edge.
fn bounded(line: &str) -> std::borrow::Cow<'_, str> {
    if line.len() <= LINE_AT_MOST {
        return line.into();
    }
    let mut end = LINE_AT_MOST - '…'.len_utf8();
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &line[..end]).into()
}

/// The log of the jar at `socket`: its path with `.log` added.
pub fn path(socket: &Path) -> PathBuf {
    let mut p = socket.as_os_str().to_owned();
    p.push(".log");
    p.into()
}

/// Keep the newer half of the log at `at`, from the first whole line on:
/// written under a name of its own, then moved into place, so the log is
/// never seen half-written.
fn keep_newer_half(at: &Path) {
    let Ok(text) = std::fs::read(at) else {
        return;
    };
    let half = text.len() / 2;
    let from = text[half..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(text.len(), |i| half + i + 1);
    let mut fresh = at.as_os_str().to_owned();
    fresh.push(".new");
    let fresh = PathBuf::from(fresh);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&fresh)
        .and_then(|mut f| f.write_all(&text[from..]));
    if written.is_ok() {
        let _ = std::fs::rename(&fresh, at);
    } else {
        let _ = std::fs::remove_file(&fresh);
    }
}

/// What a line of a record is, marked after its header (#1792).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Why the jar failed: it ended other than well, or one of its threads
    /// panicked.
    Failure,
    /// How the jar's program ended.
    ProgramEnd,
    /// Something happened and the jar ran on, such as an upgrade it
    /// refused: a reader may show it, and decides nothing from it.
    Note,
}

impl Kind {
    /// Every kind a line can be marked with.
    pub const ALL: [Self; 3] = [Self::Failure, Self::ProgramEnd, Self::Note];

    /// The marker a line of this kind carries.
    pub const fn marker(self) -> &'static str {
        match self {
            Self::Failure => "failure",
            Self::ProgramEnd => "program-end",
            Self::Note => "note",
        }
    }
}

/// Add `line` to the log of the jar at `socket`, marked `kind`, with when
/// and which process: each of its lines, so a panic's message that runs on
/// is marked too. A log that can't be written is left: it records a
/// failure, and failing to record it fails nothing more.
pub(crate) fn note(socket: &Path, kind: Kind, line: &str) {
    // A line with no text is still one line of its kind.
    let line = if line.is_empty() { "\n" } else { line };
    let at = path(socket);
    if std::fs::metadata(&at).is_ok_and(|m| m.len() >= CAP) {
        keep_newer_half(&at);
    }
    let Ok(mut log) = std::fs::OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .mode(0o600)
        .open(&at)
    else {
        return;
    };
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let head = format!(
        "{secs} spyc-jar {} pid {} {}",
        crate::PACKAGE_VERSION,
        std::process::id(),
        kind.marker()
    );
    let mut text = String::new();
    // A line a writer cut short ends here, so this one starts a line of its
    // own rather than being read as the torn one's.
    let len = log.metadata().map_or(0, |m| m.len());
    let mut tail = [0u8];
    if len > 0 && log.read_at(&mut tail, len - 1).is_ok_and(|n| n == 1) && tail[0] != b'\n' {
        text.push('\n');
    }
    for l in line.lines() {
        use std::fmt::Write as _;
        let _ = writeln!(text, "{head}: {}", bounded(l));
    }
    // One write, so a line is never split by another thread's.
    let _ = log.write_all(text.as_bytes());
}

/// How a program ended, the same whether its status was read by reaping it
/// or before (`waitid` with `NOWAIT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    /// It exited with this code, 0 to 255.
    Code(i32),
    /// This signal ended it.
    Signal { number: i32, core: bool },
    /// Neither: the status, or `waitid`'s reason, as the system gave it.
    Other(i32),
}

impl From<rustix::process::WaitStatus> for Ended {
    fn from(status: rustix::process::WaitStatus) -> Self {
        match (status.exit_status(), status.terminating_signal()) {
            (Some(code), _) => Self::Code(code),
            (None, Some(number)) => Self::Signal {
                number,
                // `WCOREDUMP`'s bit, the same on Linux and macOS.
                core: status.as_raw() & 0x80 != 0,
            },
            _ => Self::Other(status.as_raw()),
        }
    }
}

impl From<&rustix::process::WaitIdStatus> for Ended {
    fn from(status: &rustix::process::WaitIdStatus) -> Self {
        match (status.exit_status(), status.terminating_signal()) {
            // macOS gives `waitid` more of what the program passed to
            // `exit` than `waitpid` keeps: -1 is 255 by every other reading.
            (Some(code), _) => Self::Code(code & 0xff),
            (None, Some(number)) => Self::Signal {
                number,
                core: status.dumped(),
            },
            _ => Self::Other(status.raw_code()),
        }
    }
}

/// The record's line for program `pid`'s end.
pub(crate) fn program_ended(pid: i32, how: Ended) -> String {
    format!("its program, pid {pid}, {}", ended(how))
}

/// How a process ended, in the record's words: its code, or the signal that
/// ended it and whether it dumped core.
pub(crate) fn ended(how: Ended) -> String {
    match how {
        Ended::Code(code) => format!("exited with code {code}"),
        Ended::Signal { number, core } => {
            let core = if core { ", dumping core" } else { "" };
            format!("was ended by signal {number}{core}")
        }
        Ended::Other(status) => format!("ended with status {status:#x}"),
    }
}

/// A record's `line` read: its kind, by its marker, and its text.
///
/// `None` for a line spyc doesn't know, a later jar's marker, an unmarked
/// line, one with no header such as a panic message's next, or one whose
/// header isn't whole (its time and pid in digits, `spyc-jar` and a
/// version): shown, it decides nothing.
pub fn read(line: &str) -> Option<(Kind, &str)> {
    let (head, text) = line.split_once(": ")?;
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match head.split(' ').collect::<Vec<_>>()[..] {
        [secs, "spyc-jar", version, "pid", pid, marker]
            if number(secs)
                && number(pid)
                && !version.is_empty()
                && version.bytes().all(|b| b.is_ascii_graphic()) =>
        {
            Kind::ALL
                .into_iter()
                .find(|k| k.marker() == marker)
                .map(|k| (k, text))
        }
        _ => None,
    }
}

/// The text of the last line of `kind` in `text`, a record, that has
/// something in it, else of the last line of `kind`, blank.
pub fn last(text: &str, kind: Kind) -> Option<&str> {
    let mut of_kind = text
        .lines()
        .rev()
        .filter_map(|l| read(l).filter(|(k, _)| *k == kind).map(|(_, t)| t));
    let newest = of_kind.next()?;
    if !newest.trim().is_empty() {
        return Some(newest);
    }
    Some(of_kind.find(|t| !t.trim().is_empty()).unwrap_or(newest))
}

/// What a record says, read by its lines' markers (#1792): that the jar
/// failed, else how its program ended, else nothing a reader decides on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said<'a> {
    /// A line is a failure: the last one's text.
    Failed(&'a str),
    /// No line is a failure, and one says how the program ended: the last
    /// one's text.
    ProgramEnded(&'a str),
    /// Neither: the last line with something in it, if there is one, which
    /// is shown and decides nothing.
    Unknown(Option<&'a str>),
}

/// What `text`, a record, says ([`Said`]).
pub fn said(text: &str) -> Said<'_> {
    if let Some(failure) = last(text, Kind::Failure) {
        return Said::Failed(failure);
    }
    if let Some(end) = last(text, Kind::ProgramEnd) {
        return Said::ProgramEnded(end);
    }
    Said::Unknown(text.lines().rev().find(|l| !l.trim().is_empty()))
}

/// Whether this jar wrote a failure in the log at `socket`: a line of another
/// process's, one that ran at the same path before, isn't its own.
pub(crate) fn failed(socket: &Path) -> bool {
    let me = std::process::id().to_string();
    std::fs::read(path(socket)).is_ok_and(|text| {
        String::from_utf8_lossy(&text).lines().any(|l| {
            l.split(' ').nth(4) == Some(me.as_str())
                && read(l).is_some_and(|(kind, _)| kind == Kind::Failure)
        })
    })
}

/// Remove the log of a jar that ended well.
pub(crate) fn forget(socket: &Path) {
    let _ = std::fs::remove_file(path(socket));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of its own for one test's records, removed after.
    fn records_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spyc-jar-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        dir
    }

    /// Issue #2083: a jar reads how its program ended before it reaps it,
    /// and what it reads is what reaping says: the code as a parent sees it
    /// (a program's `exit(-1)` is 255), or the signal, a core dump with it.
    #[test]
    #[expect(clippy::zombie_processes, reason = "`waitpid` reaps it, by its pid")]
    fn an_end_read_before_the_reap_is_the_one_the_reap_gives() {
        use rustix::process::{Pid, WaitId, WaitIdOptions, WaitOptions, waitid, waitpid};
        const AS: &str = "SPYC_JAR_TEST_END_AS";
        if let Ok(how) = std::env::var(AS) {
            match how.as_str() {
                "abort" => std::process::abort(),
                code => std::process::exit(code.parse().expect("a code")),
            }
        }
        for (how, want) in [
            ("0", Some(Ended::Code(0))),
            ("3", Some(Ended::Code(3))),
            ("-1", Some(Ended::Code(255))),
            // Whether it dumps core is the machine's to say.
            ("abort", None),
        ] {
            let name = std::thread::current().name().unwrap_or_default().to_owned();
            let child = std::process::Command::new(std::env::current_exe().expect("this test"))
                .args(["--exact", &name])
                .env(AS, how)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("run this test as the program");
            let pid = Pid::from_child(&child);
            let seen = waitid(
                WaitId::Pid(pid),
                WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
            )
            .expect("waitid")
            .expect("its status");
            let (_, reaped) = waitpid(Some(pid), WaitOptions::empty())
                .expect("waitpid")
                .expect("its status");
            let seen = Ended::from(&seen);
            assert_eq!(seen, Ended::from(reaped), "{how}: read, and reaped");
            match want {
                Some(want) => assert_eq!(seen, want, "{how}"),
                None => assert!(matches!(seen, Ended::Signal { number: 6, .. }), "{seen:?}"),
            }
        }
    }

    /// #1792, the refuter's round on c86eef869: a failure noted with no
    /// text is still a line of its own, marked a failure, so the record says
    /// the jar failed.
    #[test]
    fn a_failure_with_no_text_is_one_marked_line() {
        let dir = records_dir("record-empty");
        let socket = dir.join("j.sock");
        note(&socket, Kind::Failure, "");
        let text = std::fs::read_to_string(path(&socket)).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(text.lines().count(), 1, "{text:?}");
        assert_eq!(said(&text), Said::Failed(""), "{text:?}");
    }

    /// #1933: a jar failed when it wrote a failure itself. A note of its own,
    /// or a failure of a jar that ran at the same path before it, says
    /// nothing of how it ended.
    #[test]
    fn only_a_jars_own_failure_says_it_failed() {
        let dir = records_dir("record-own");
        let socket = dir.join("j.sock");
        assert!(!failed(&socket), "no record");
        let before = std::process::id() + 1;
        std::fs::write(
            path(&socket),
            format!("1 spyc-jar 3.0.0 pid {before} failure: ended with code 1: x\n"),
        )
        .expect("an earlier jar's record");
        note(&socket, Kind::Note, "failure: refused an upgrade");
        let others = failed(&socket);
        note(&socket, Kind::Failure, "couldn't be reaped");
        let own = failed(&socket);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((others, own), (false, true));
    }

    /// #1792, the refuter's round 2: a header's version is printing ASCII
    /// only. A line whose version holds a control character, a delete or a
    /// character past ASCII isn't a jar's line, and decides nothing.
    #[test]
    fn a_line_whose_version_isnt_printing_ascii_decides_nothing() {
        for version in [
            "3.0.0\u{7}",
            "3.0\t0",
            "3.0.0\u{7f}",
            "3.0.\u{e9}",
            "\u{1b}[2J",
        ] {
            let line = format!("1 spyc-jar {version} pid 7 failure: x");
            assert_eq!(read(&line), None, "{line:?}");
        }
        assert_eq!(
            read("1 spyc-jar 3.0.0 pid 7 failure: x"),
            Some((Kind::Failure, "x"))
        );
    }

    /// #1792, the refuter's probe: a line a writer cut short (a jar killed
    /// mid-write, a full disk) doesn't swallow the next one: a failure noted
    /// after it reads as one.
    #[test]
    fn a_line_after_a_torn_one_reads_as_its_own() {
        let dir = records_dir("record-torn");
        let socket = dir.join("j.sock");
        std::fs::write(
            path(&socket),
            "1 spyc-jar 3.0.0 pid 7 program-end: its program, pid 8, exi",
        )
        .expect("a torn record");
        note(&socket, Kind::Failure, "thread jar-input panicked");
        let text = std::fs::read_to_string(path(&socket)).expect("the log");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            said(&text),
            Said::Failed("thread jar-input panicked"),
            "{text:?}"
        );
    }

    /// #1792, the refuter's probe: one line longer than half the cap doesn't
    /// take the record with it when the record is next trimmed: the newest
    /// failure, however long, is kept, and the record stays within its cap.
    #[test]
    fn one_long_failure_survives_a_trim() {
        let dir = records_dir("record-long");
        let socket = dir.join("j.sock");
        let long = format!("thread jar-input panicked: {}", "y".repeat(70 << 10));
        note(&socket, Kind::Failure, &long);
        note(
            &socket,
            Kind::ProgramEnd,
            "its program, pid 8, exited with code 0",
        );
        let text = std::fs::read_to_string(path(&socket)).expect("the log");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.len() as u64 <= CAP, "{} bytes", text.len());
        assert!(
            matches!(said(&text), Said::Failed(t) if t.starts_with("thread jar-input panicked: y")),
            "the trim took the failure: {:?}",
            text.get(..300).unwrap_or(&text)
        );
    }

    /// A log fed far past its cap stays within it, its newest lines kept
    /// and its oldest gone, every line whole.
    #[test]
    fn a_full_log_keeps_its_newer_half() {
        let dir = std::env::temp_dir().join(format!("spyc-jar-record-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let socket = dir.join("j.sock");
        for n in 0..4000 {
            note(
                &socket,
                Kind::Failure,
                &format!("line {n:05} {}", "x".repeat(40)),
            );
        }
        let text = std::fs::read_to_string(path(&socket)).expect("the log");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.len() as u64 <= CAP, "{} bytes", text.len());
        assert!(text.contains("line 03999 "), "the newest line was kept");
        assert!(!text.contains("line 00000 "), "the oldest line went");
        assert!(
            text.lines()
                .all(|l| l.contains("spyc-jar") && l.ends_with('x')),
            "every line whole"
        );
    }
}
