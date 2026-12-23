//! A new binary's check of a jar's state (`validate-handover`) and the end of
//! its input (#1998). On macOS a read that waits as the jar shuts its side can
//! miss that end, so the check may not need it: a whole state is answered
//! though the input stays open. A state that isn't whole is still refused at
//! its end, in the same words.

use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::process::ExitStatus;

use spyc_jar::handover::sample_blob;

use super::*;
use crate::fork_lock::{close_unforked, pair_unforked};

/// A `validate-handover` running, this side of its input in the test's hands.
struct Check {
    input: UnixStream,
    process: Child,
    out: File,
    errors: File,
}

/// What a check answered: its exit, its output and its errors.
#[derive(Debug)]
struct Answer {
    status: ExitStatus,
    out: String,
    errors: String,
}

impl Check {
    /// Start one, its input a socket, as a jar gives it. It writes to files,
    /// which end whoever else holds them.
    fn start() -> Self {
        let jar = env!("CARGO_BIN_EXE_spyc-jar");
        warm(jar);
        let (input, theirs) = pair_unforked().expect("a socketpair");
        let out = tempfile::tempfile().expect("its output");
        let errors = tempfile::tempfile().expect("its errors");
        let process = Command::new(jar)
            .arg("validate-handover")
            .env_remove("RUST_BACKTRACE")
            .env_remove("RUST_LIB_BACKTRACE")
            .stdin(std::os::fd::OwnedFd::from(theirs))
            .stdout(out.try_clone().expect("its output"))
            .stderr(errors.try_clone().expect("its errors"))
            .fork_spawn()
            .expect("start the check");
        Self {
            input,
            process,
            out,
            errors,
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        self.input.write_all(bytes).expect("write the state");
    }

    /// Its answer, waited for as long as it takes; `input` is what became of
    /// this side of its input.
    fn answer(mut process: Child, [out, errors]: [File; 2], input: &str) -> Answer {
        let mut status = None;
        eventually(&format!("the check's answer, its input {input}"), || {
            status = process.try_wait().expect("wait for the check");
            status.is_some()
        });
        let read = |mut f: File| {
            let mut text = String::new();
            f.seek(SeekFrom::Start(0)).expect("rewind");
            f.read_to_string(&mut text).expect("read");
            text
        };
        Answer {
            status: status.expect("it ended"),
            out: read(out),
            errors: read(errors),
        }
    }

    /// Its answer while its input stays open.
    fn answer_unended(self) -> Answer {
        let answer = Self::answer(self.process, [self.out, self.errors], "open");
        drop(self.input);
        answer
    }

    /// Its answer once the jar has shut its side, as after the last byte.
    fn answer_shut(self) -> Answer {
        let shut = self.input.shutdown(std::net::Shutdown::Write);
        shut.expect("shut its input");
        Self::answer(self.process, [self.out, self.errors], "shut")
    }

    /// Its answer once the jar's side is closed, as a jar that dies leaves it.
    fn answer_closed(self) -> Answer {
        close_unforked(self.input);
        Self::answer(self.process, [self.out, self.errors], "closed")
    }
}

/// `answer` proves the whole of [`sample_blob`]: its instance, its length.
fn assert_proved(answer: &Answer) {
    let len = sample_blob().len();
    assert!(answer.status.success(), "it refused: {answer:?}");
    assert_eq!(
        answer.out,
        format!("spyc-jar-handover-ok 123456789abcdef0 {len}\n"),
        "its proof: {answer:?}"
    );
}

/// #1998: a check that has the whole state answers, though it never sees its
/// input end.
#[test]
fn a_whole_state_is_answered_though_its_input_never_ends() {
    let mut check = Check::start();
    check.write(&sample_blob());
    assert_proved(&check.answer_unended());
}

/// A state that ends as it should is answered as it was.
#[test]
fn a_whole_state_is_answered_at_its_end() {
    let mut check = Check::start();
    check.write(&sample_blob());
    assert_proved(&check.answer_shut());
}

/// Write `blob` in two halves, the second after a silence longer than any
/// the check takes for a look at what it has.
fn write_slowly(check: &mut Check, blob: &[u8]) {
    let (first, second) = blob.split_at(blob.len() / 2);
    check.write(first);
    std::thread::sleep(Duration::from_secs(2));
    // A check that gave up on the first half has gone: its answer says so.
    let _ = check.input.write_all(second);
}

/// A jar on a loaded machine may fall silent partway through its state: the
/// check waits for the rest, and never judges the half it has.
#[test]
fn a_silence_partway_through_a_state_is_waited_out() {
    let mut check = Check::start();
    write_slowly(&mut check, &sample_blob());
    assert_proved(&check.answer_unended());
}

/// A state cut short, and one a byte too long, are refused in the same words
/// whether the jar shut its side or died.
#[test]
fn a_state_cut_short_or_too_long_is_refused_in_the_same_words() {
    let whole = sample_blob();
    let mut long = whole.clone();
    long.push(0);
    for (what, state, words) in [
        ("nothing at all", &whole[..0], "truncated"),
        ("its first 5 bytes", &whole[..5], "truncated"),
        ("all but a byte", &whole[..whole.len() - 1], "truncated"),
        ("a byte too many", &long[..], "bytes after the end"),
    ] {
        for (ended, answer) in [
            ("shut", Check::answer_shut as fn(Check) -> Answer),
            ("died", Check::answer_closed),
        ] {
            let mut check = Check::start();
            check.write(state);
            let answer = answer(check);
            assert_eq!(
                (
                    answer.status.code(),
                    answer.out.as_str(),
                    answer.errors.trim_end()
                ),
                (
                    Some(1),
                    "",
                    format!("Error: invalid handover blob: {words}").as_str()
                ),
                "{what}, and the jar {ended}"
            );
        }
    }
}
