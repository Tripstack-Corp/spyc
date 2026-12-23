//! A bracketed paste cut by its owner's going (#1843, R21): the jar writes
//! the end of one whose start the program was given and whose end it wasn't,
//! and types nothing otherwise.

use super::*;

const START: &[u8] = b"\x1b[200~";
const END: &[u8] = b"\x1b[201~";
/// More than a program's terminal takes unread.
const MORE_THAN_FITS: usize = 1 << 16;

/// A jar whose program writes its input to a file once the test lets it.
struct Pasted {
    jar: Jar,
    out: tempfile::NamedTempFile,
    gate: std::fs::File,
    _files: tempfile::TempDir,
}

impl Pasted {
    fn new() -> Self {
        let out = tempfile::NamedTempFile::new().expect("a file for the program's input");
        let files = socket_dir();
        let (go, gate) = super::release::fifo_in(&files, "go");
        let mut jar = Jar::start(
            &[],
            &sh(&format!(
                "stty raw -echo; echo READY; read l < '{}'; exec cat > '{}'",
                go.display(),
                out.path().display()
            )),
        );
        let mut first = jar.connect(Role::Owner);
        first.send(&Msg::Replay { from: 0 }).expect("replay");
        read_until(&mut first, true, |s| s.contains("READY"));
        drop(first);
        let pasted = Self {
            jar,
            out,
            gate,
            _files: files,
        };
        pasted.ownerless();
        pasted
    }

    fn ownerless(&self) {
        eventually("the owner's lease to go", || {
            described(&self.jar, "owner").starts_with("none")
        });
    }

    fn read_on(&mut self) {
        self.gate.write_all(b"go\n").expect("let the program read");
    }

    fn got(&self) -> Vec<u8> {
        std::fs::read(self.out.path()).unwrap_or_default()
    }

    /// An owner that sends each of its frames as input and goes, once the
    /// program has read `until` when it is given.
    fn owner_sends(&mut self, frames: &[&[u8]], until: Option<&[u8]>) {
        let owner = self.jar.connect(Role::Owner);
        for bytes in frames {
            owner
                .send(&Msg::Input {
                    bytes: bytes.to_vec(),
                })
                .expect("input");
        }
        if let Some(want) = until {
            eventually("the program to read what its owner sent", || {
                self.got() == want
            });
        }
        drop(owner);
        self.ownerless();
    }

    /// The next owner types an x and Enter: what the program has read by
    /// then, in all.
    fn then_types(&mut self, reads: bool) -> Vec<u8> {
        let next = self.jar.connect(Role::Owner);
        next.send(&Msg::Input {
            bytes: b"x\r".to_vec(),
        })
        .expect("the next owner's keys");
        if reads {
            self.read_on();
        }
        eventually("the next owner's keys", || self.got().ends_with(b"x\r"));
        self.got()
    }
}

/// What the program got, short enough for a failure to show.
fn shown(got: &[u8]) -> String {
    let edge = |b: &[u8]| String::from_utf8_lossy(b).escape_debug().to_string();
    let head = &got[..got.len().min(20)];
    let tail = &got[got.len().saturating_sub(20)..];
    format!("{} bytes, {} ... {}", got.len(), edge(head), edge(tail))
}

/// A paste of more than fits, its start and end around it.
fn long_paste() -> Vec<u8> {
    [START, &vec![b'p'; MORE_THAN_FITS], END].concat()
}

/// The program got a long paste's start and some of its text, its end once,
/// then as much of `between`, an earlier owner's keys, as its terminal took,
/// then the last owner's.
fn assert_closed_once(got: &[u8], between: &[u8]) {
    let after = got
        .strip_prefix(START)
        .and_then(|g| g.strip_suffix(b"x\r"))
        .and_then(|g| {
            let text = g.iter().take_while(|b| **b == b'p').count();
            (text < MORE_THAN_FITS).then(|| &g[text..])
        })
        .and_then(|g| g.strip_prefix(END));
    assert!(
        after.is_some_and(|keys| between.starts_with(keys)),
        "the next owner's keys went into the last owner's paste: {}",
        shown(got)
    );
}

/// Issue #1843: an owner pastes more than the program's terminal takes and
/// goes; the paste is cut, its end dropped with the rest. The next owner's
/// keys must come after the paste's end, or the program takes them as pasted.
#[test]
fn a_paste_cut_by_the_lease_ending_is_closed_before_the_next_owners_keys() {
    let mut p = Pasted::new();
    p.owner_sends(&[&long_paste()], None);
    assert_closed_once(&p.then_types(true), b"");
}

/// The end written for a cut paste is still owed when the program has read
/// none of it by the time the next owner goes too, with keys of its own
/// unread: a third owner's keys come after it. A full terminal can make room
/// with nobody reading, so the second owner's keys may go in, after the end.
#[test]
fn a_cut_pastes_end_outlives_the_next_owner_too() {
    let mut p = Pasted::new();
    p.owner_sends(&[&long_paste()], None);
    p.owner_sends(&[b"unread"], None);
    assert_closed_once(&p.then_types(true), b"unread");
}

/// A paste goes as several frames when it is long (R14). An owner that goes
/// between two leaves the program in a paste whose end was never sent.
#[test]
fn a_paste_whose_last_frames_were_never_sent_is_closed() {
    let mut p = Pasted::new();
    p.read_on();
    let begun = [START, b"abc"].concat();
    p.owner_sends(&[&begun], Some(&begun));
    let got = p.then_types(false);
    assert_eq!(
        got,
        [START, b"abc", END, b"x\r"].concat(),
        "{}",
        shown(&got)
    );
}

/// The end is typed only for a paste whose start went in: one dropped whole,
/// behind input the program wasn't taking, leaves nothing to close.
#[test]
fn a_paste_dropped_whole_is_given_no_end() {
    let mut p = Pasted::new();
    p.owner_sends(
        &[&vec![b'f'; MORE_THAN_FITS], b"\x1b[200~abc\x1b[201~"],
        None,
    );
    let got = p.then_types(true);
    assert!(
        got.strip_suffix(b"x\r")
            .is_some_and(|g| g.iter().all(|b| *b == b'f')),
        "a paste that never began was given an end: {}",
        shown(&got)
    );
}

/// A paste the program was given whole is closed already.
#[test]
fn a_paste_given_whole_is_given_no_second_end() {
    let mut p = Pasted::new();
    p.read_on();
    let whole = [START, b"abc", END].concat();
    p.owner_sends(&[&whole], Some(&whole));
    let got = p.then_types(false);
    assert_eq!(got, [&whole[..], b"x\r"].concat(), "{}", shown(&got));
}
