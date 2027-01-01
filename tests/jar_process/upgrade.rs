//! The upgrade step (`JAR_PROTOCOL.md`, decisions L and M), in
//! `jar_process`'s harness: an upgrade never costs the program it exists to
//! keep, and a pane's jar starts its program for its first owner.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use spyc_jar::client::Client;
use spyc_jar::proto::{Msg, Role};

use super::*;
use crate::fork_lock::write_program;

// The upgrade step's red tests (`docs/archive/JAR_UPGRADE_BRIEF.md` → "1. Red
// tests first"; `JAR_PROTOCOL.md`, decision L): an upgrade must never
// cost the program it exists to keep, whatever binary it's handed.

/// A binary at `dir/name` that runs `cases` (a `case "$1" in` body) and hands
/// anything else to the real jar.
pub fn jar_script(dir: &std::path::Path, name: &str, cases: &str) -> PathBuf {
    let path = dir.join(name);
    write_program(
        &path,
        format!(
            "#!/bin/sh\nREAL={real}\ncase \"$1\" in\n{cases}\nesac\nexec \"$REAL\" \"$@\"\n",
            real = env!("CARGO_BIN_EXE_spyc-jar")
        ),
    )
    .expect("write the script");
    path
}

/// Ask `owner` for an upgrade to `binary`; what the jar answers (`Upgraded`
/// or `Refused`) and how long it took, pinging and acknowledging output
/// meanwhile. `None` when the jar answers neither within `wait`, or the
/// connection ends, which standard error then tells apart.
pub fn upgrade_answer(
    owner: &mut Client,
    seen: &mut Seen,
    binary: &std::path::Path,
    wait: Duration,
) -> (Option<Msg>, Duration) {
    let w = upgrade_wait(owner, seen, binary, wait);
    // The test that fails for want of an answer shows which it was.
    if w.answer.is_none() {
        eprintln!(
            "no answer to the upgrade after {:?}, {} frames read: {:?}",
            w.took, w.frames, w.end
        );
    }
    (w.answer, w.took)
}

/// How an [`upgrade_wait`] ended.
#[derive(Debug)]
pub enum UpgradeEnd {
    /// The jar answered `Upgraded` or `Refused`.
    Answered,
    /// No answer came within the wait.
    TimedOut,
    /// The connection failed: the I/O error's kind, when it is one, and the
    /// error's whole chain.
    Failed {
        kind: Option<std::io::ErrorKind>,
        error: String,
    },
}

/// What an [`upgrade_wait`] saw.
pub struct UpgradeWait {
    pub answer: Option<Msg>,
    pub took: Duration,
    pub end: UpgradeEnd,
    /// The frames read while waiting, the answer included.
    pub frames: usize,
}

/// [`upgrade_answer`], saying how the wait ended and how many frames it read.
pub fn upgrade_wait(
    owner: &mut Client,
    seen: &mut Seen,
    binary: &std::path::Path,
    wait: Duration,
) -> UpgradeWait {
    let at = Instant::now();
    owner
        .send(&Msg::Upgrade {
            binary: binary.display().to_string(),
        })
        .expect("upgrade");
    let mut n = 1 << 40;
    let mut pinged = at;
    let mut frames = 0;
    let ended = |answer, end, frames| UpgradeWait {
        answer,
        took: at.elapsed(),
        end,
        frames,
    };
    while at.elapsed() < wait {
        // Pinging once a second, as spyc's owner does while it waits: one
        // silent past the jar's deadline loses its lease, and the answer.
        if pinged.elapsed() >= Duration::from_secs(1) {
            n += 1;
            let _ = owner.send(&Msg::Ping { n });
            pinged = Instant::now();
        }
        let got = owner.recv(Duration::from_millis(200));
        if let Ok(Some(_)) = &got {
            frames += 1;
        }
        match got {
            Ok(Some(m @ (Msg::Upgraded { .. } | Msg::Refused { .. }))) => {
                return ended(Some(m), UpgradeEnd::Answered, frames);
            }
            Ok(Some(Msg::Pong { .. }) | None) => {}
            Ok(Some(m)) => {
                seen.take(m);
                if let Some(next) = seen.next_offset {
                    let _ = owner.send(&Msg::Ack { offset: next });
                }
            }
            Err(e) => {
                let end = UpgradeEnd::Failed {
                    kind: e.downcast_ref::<std::io::Error>().map(std::io::Error::kind),
                    error: format!("{e:#}"),
                };
                return ended(None, end, frames);
            }
        }
    }
    ended(None, UpgradeEnd::TimedOut, frames)
}

pub use super::test_programs::held_until;

/// Read on `owner`, acknowledging, until `more` counts have come past the
/// last one `seen` holds: the program runs and the jar serves it.
pub fn count_on(owner: &mut Client, seen: &mut Seen, more: u64, what: &str) {
    let from = counts(seen).last().copied().unwrap_or(0);
    let mut patience = Patience::new(what);
    while counts(seen).last().is_none_or(|n| *n < from + more) {
        patience.tick(|| {
            format!(
                "the count stopped at {:?}, frames {:?}",
                counts(seen).last(),
                seen.frames
            )
        });
        if let Some(m) = owner.recv(Duration::from_millis(200)).expect("recv") {
            seen.take(m);
            if let Some(next) = seen.next_offset {
                owner.send(&Msg::Ack { offset: next }).expect("ack");
            }
        }
    }
}

/// The program still counts and reads input, on `owner`'s connection or, if
/// that one ended, a new owner's.
pub fn assert_program_survives(jar: &mut Jar, owner: Client, what: &str) {
    let mut owner = if owner.send(&Msg::Ping { n: 77 }).is_ok() {
        owner
    } else {
        jar.connect(Role::Owner)
    };
    let _ = owner.send(&Msg::Replay { from: 0 });
    owner
        .send(&Msg::Input {
            bytes: b"survived\n".to_vec(),
        })
        .unwrap_or_else(|e| panic!("{what}: the jar is gone: {e}"));
    let mut seen = Seen::default();
    let mut patience = Patience::new(what);
    while !seen.contains("got=survived") {
        patience.tick(|| {
            format!(
                "the program's echo; tail {:?}",
                String::from_utf8_lossy(&seen.text[seen.text.len().saturating_sub(120)..])
            )
        });
        match owner.recv(Duration::from_millis(200)) {
            Ok(Some(Msg::Output { offset, bytes })) => {
                seen.text.extend(&bytes);
                let _ = owner.send(&Msg::Ack {
                    offset: offset + bytes.len() as u64,
                });
            }
            Ok(_) => {}
            Err(e) => panic!("{what}: the jar's connection ended: {e:#}"),
        }
    }
    assert!(
        jar.process.try_wait().expect("try_wait").is_none(),
        "{what}: the jar lives"
    );
}

/// `fake`: a binary that validates and holds but can't resume. Without a
/// proof line its validation proves nothing, and it must be refused before
/// anything is handed to it; today the jar `exec`s it and is lost, and its
/// program gets `SIGHUP`.
#[test]
fn an_upgrade_to_a_binary_that_cant_resume_leaves_the_program_running() {
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let fake = jar_script(
        jar.dir.path(),
        "jar-fake",
        "validate-handover) cat >/dev/null; exit 0;;\nresume-handover) exit 1;;",
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &fake, UPGRADE_AT_MOST);
    assert!(
        matches!(answer, Some(Msg::Refused { .. })),
        "the requester hears a refusal: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "fake");
}

/// `swap`: the named file replaced while the holder starts. The jar must
/// `exec` the image it validated, never the path looked up again; today it
/// runs whatever is at the path by then.
#[test]
fn an_upgrade_runs_the_image_it_validated_though_the_file_is_replaced() {
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let dir = jar.dir.path();
    let broken = jar_script(dir, "jar-broken", "resume-handover) exit 1;;");
    let named = dir.join("jar-swapped");
    jar_script(
        dir,
        "jar-swapped",
        &format!(
            "hold-handover) cp {broken} {named}.new && mv {named}.new {named};;",
            broken = broken.display(),
            named = named.display()
        ),
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &named, UPGRADE_AT_MOST);
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "the image that was validated takes over: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "swap");
}

/// What an upgrade validates is the file it runs: every start of the binary it
/// is handed, its validations, its holder and the `exec` that resumes the jar,
/// is of one file, the jar's own copy, and the named file never starts. The
/// binary writes down the path each start ran from (`$0`, the path the jar
/// started it by), so a start of the named file shows though its bytes are the
/// copy's and nothing replaces it.
#[test]
fn an_upgrade_starts_only_the_file_it_validated() {
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let dir = jar.dir.path();
    let log = dir.join("starts");
    let named = jar_script(
        dir,
        "jar-logged",
        &format!("*) echo \"$1 $0\" >>{log};;", log = log.display()),
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &named, UPGRADE_AT_MOST);
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "the upgrade goes ahead: {answer:?}"
    );
    let text = std::fs::read_to_string(&log).expect("read the starts");
    let starts: Vec<(&str, &std::path::Path)> = text
        .lines()
        .map(|l| {
            let (step, path) = l.split_once(' ').expect("a step and a path");
            (step, std::path::Path::new(path))
        })
        .collect();
    for step in ["validate-handover", "hold-handover", "resume-handover"] {
        assert!(
            starts.iter().any(|(s, _)| *s == step),
            "the binary was started for {step}:\n{text}"
        );
    }
    assert!(
        starts.iter().all(|(_, path)| *path != named),
        "the named file never starts:\n{text}"
    );
    let image = starts[0].1;
    assert!(
        starts.iter().all(|(_, path)| *path == image),
        "every start is of the one file the upgrade validated:\n{text}"
    );
    let in_copies = image
        .parent()
        .and_then(std::path::Path::parent)
        .is_some_and(|d| d.ends_with(spyc_jar::store::COPIES));
    assert!(
        in_copies && image.ends_with(spyc_jar::store::ENTRY_FILE),
        "the file is the jar's own copy: {}",
        image.display()
    );
    assert_program_survives(&mut jar, owner, "an upgrade's starts");
}

/// A validator's exit status proves nothing (`/usr/bin/true` passes it): one
/// that exits 0 without its proof line is refused (reason 6), and the jar
/// runs on as it was.
#[test]
fn a_validator_that_prints_no_proof_is_refused() {
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let silent = jar_script(
        jar.dir.path(),
        "jar-silent",
        "validate-handover) cat >/dev/null; exit 0;;",
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &silent, UPGRADE_AT_MOST);
    assert!(
        matches!(
            answer,
            Some(Msg::Refused {
                reason: spyc_jar::proto::reason::UPGRADE_REJECTED,
                ..
            })
        ),
        "refused with reason 6: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a silent validator");
}

/// A validator that exits while a child of its keeps its standard error: the
/// refusal comes while the child still holds it, so the jar never waited for
/// that standard error's end, and the program runs on. The child holds it
/// until the test lets it go, after the answer; the validation's deadline
/// is an hour, as for every test's jar (`STRETCHED`), so a refusal that
/// waits on the child until that deadline never comes inside the wait.
#[test]
fn a_validators_child_holding_its_stderr_cannot_hold_the_jar() {
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let go = jar.dir.path().join("go");
    let holding = jar_script(
        jar.dir.path(),
        "jar-holding",
        &format!("validate-handover) ( {} ) & exit 1;;", held_until(&go)),
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &holding, UPGRADE_AT_MOST);
    std::fs::write(&go, "").expect("let the validator's child go");
    assert!(
        matches!(answer, Some(Msg::Refused { .. })),
        "refused while the validator's child held its standard error: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a held standard error");
}

/// A validator that outruns its deadline (here the first validation's long
/// backstop, which this jar keeps) is ended with everything it started, its
/// whole process group and not only the direct child, and the upgrade is
/// busy.
#[test]
fn a_validator_past_its_deadline_is_ended_with_its_children() {
    let mut jar = Jar::start_env(&[first_validation_limit()], &[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let pidfile = jar.dir.path().join("validator-child.pid");
    let slow = jar_script(
        jar.dir.path(),
        "jar-slow",
        &format!(
            "validate-handover) sleep 60 & echo $! > {}; sleep 60;;",
            pidfile.display()
        ),
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &slow, Duration::from_secs(60));
    assert!(
        matches!(
            answer,
            Some(Msg::Refused {
                reason: spyc_jar::proto::reason::UPGRADE_BUSY,
                ..
            })
        ),
        "a validator out of time makes the upgrade busy: {answer:?}"
    );
    let child: i32 = std::fs::read_to_string(&pidfile)
        .expect("the validator started a child")
        .trim()
        .parse()
        .expect("a pid");
    let pid = rustix::process::Pid::from_raw(child).expect("a pid");
    let gone = || !crate::running::runs(child);
    let mut patience = Patience::new("the validator's child to go");
    while !gone() && !patience.over() {
        std::thread::sleep(Duration::from_millis(50));
    }
    let alive = !gone();
    if alive {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
    assert!(!alive, "the validator's child outlived its deadline");
    assert_program_survives(&mut jar, owner, "a slow validator");
}

/// A proof line for some other blob proves nothing: the instance and the
/// length must be this blob's.
#[test]
fn a_proof_for_another_blob_is_refused() {
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    // The right length with another instance, and the real validator's
    // line with another length.
    let liars = [
        (
            "jar-other-instance",
            "validate-handover) n=$(wc -c | tr -d ' '); echo spyc-jar-handover-ok 0123456789abcdef $n; exit 0;;",
        ),
        (
            "jar-other-length",
            "validate-handover) set -- $(\"$REAL\" validate-handover); echo $1 $2 1; exit 0;;",
        ),
    ];
    for (name, cases) in liars {
        let liar = jar_script(jar.dir.path(), name, cases);
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &liar, UPGRADE_AT_MOST);
        assert!(
            matches!(
                answer,
                Some(Msg::Refused {
                    reason: spyc_jar::proto::reason::UPGRADE_REJECTED,
                    ..
                })
            ),
            "{name}: {answer:?}"
        );
    }
    assert_program_survives(&mut jar, owner, "a proof for another blob");
}

/// A jar takes an absolute path only (reason 8): a relative one would be
/// looked up from wherever the jar happens to be.
#[test]
fn an_upgrade_to_a_relative_path_is_refused() {
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let (answer, _) = upgrade_answer(
        &mut owner,
        &mut seen,
        std::path::Path::new("relative/spyc-jar"),
        UPGRADE_AT_MOST,
    );
    assert!(
        matches!(
            answer,
            Some(Msg::Refused {
                reason: spyc_jar::proto::reason::INVALID,
                ..
            })
        ),
        "{answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a relative path");
}

/// The new image is told the image it replaced (`PREVIOUS`), the one it
/// would switch back to.
#[test]
fn a_new_image_is_told_the_image_it_replaced() {
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let told = jar.dir.path().join("previous");
    let telling = jar_script(
        jar.dir.path(),
        "jar-telling",
        &format!("resume-handover) printf %s \"$2\" > {};;", told.display()),
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &telling, UPGRADE_AT_MOST);
    assert!(matches!(answer, Some(Msg::Upgraded { .. })), "{answer:?}");
    assert_eq!(
        std::fs::read_to_string(&told).expect("the new image was told"),
        env!("CARGO_BIN_EXE_spyc-jar")
    );
    assert_program_survives(&mut jar, owner, "an upgrade");
}

/// A jar's name, the `argv[0]` its starter gave it and `ps` shows, crosses an
/// upgrade's `exec`.
#[test]
fn a_jars_name_crosses_an_upgrade() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    let pid = jar.process.id();
    assert_eq!(command_line(pid), format!("{NAME} --wire 1"), "premise");
    upgrade(&jar, &mut owner).expect("the jar upgrades");
    let line = command_line(pid);
    assert!(
        line.starts_with(&format!("{NAME} resume-handover ")),
        "{line:?}"
    );
}

/// Across an upgrade, a capture's jar still holds its program rather than drop
/// output, since the exit linger that says so crosses in the blob.
#[test]
fn a_captures_jar_still_loses_no_output_after_an_upgrade() {
    let mut jar = Jar::keeping_its_exit(
        &["--ring", "65536", "--window", "32768"],
        &sh(&format!("read go; {MILLION_BS}; echo; echo END")),
    );
    let mut owner = jar.connect(Role::Owner);
    upgrade(&jar, &mut owner).expect("the jar upgrades");
    owner
        .send(&Msg::Input {
            bytes: b"\n".to_vec(),
        })
        .unwrap();
    owner.send(&Msg::Replay { from: 0 }).unwrap();
    read_until(&mut owner, false, |s| !s.text.is_empty());
    owner.drop_connection();
    eventually("the owner's lease to end", || {
        described(&jar, "owner") != "connected"
    });
    assert_every_byte_replays(&mut jar);
}

/// A new binary's first run is slow (about 263 ms on macOS for a new file):
/// the jar pays it while it still serves the program, validating once before
/// anything parks, and again, parked, on the real blob. The first validation is
/// held until the program has counted on, so it is paid with the program served
/// however long it takes.
#[test]
fn a_slow_first_validation_never_stalls_the_program() {
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let began = jar.dir.path().join("first-run-began");
    let go = jar.dir.path().join("go");
    let slow_once = jar_script(
        jar.dir.path(),
        "jar-slow-once",
        &format!(
            "validate-handover) [ -e {began} ] || {{ touch {began}; {held}; }};;",
            began = began.display(),
            held = held_until(&go)
        ),
    );
    owner
        .send(&Msg::Upgrade {
            binary: slow_once.display().to_string(),
        })
        .expect("upgrade");
    let until = Instant::now() + UPGRADE_AT_MOST;
    while !began.exists() {
        assert!(Instant::now() < until, "the first validation never began");
        count_on(&mut owner, &mut seen, 1, "before the first validation");
    }
    count_on(&mut owner, &mut seen, 20, "while the first validation runs");
    std::fs::write(&go, "").expect("let the first validation end");
    let answered = |s: &Seen| {
        s.frames
            .iter()
            .any(|f| matches!(f, Msg::Upgraded { .. } | Msg::Refused { .. }))
    };
    let until = Instant::now() + UPGRADE_AT_MOST;
    while !answered(&seen) {
        assert!(Instant::now() < until, "no answer to the upgrade");
        if let Some(m) = owner.recv(Duration::from_millis(50)).expect("recv") {
            seen.take(m);
            if let Some(next) = seen.next_offset {
                owner.send(&Msg::Ack { offset: next }).expect("ack");
            }
        }
    }
    assert!(
        seen.frames
            .iter()
            .any(|f| matches!(f, Msg::Upgraded { .. })),
        "{:?}",
        seen.frames
    );
    assert_unbroken(&seen);
    assert_program_survives(&mut jar, owner, "a slow first validation");
}

/// A reader that takes a little every 0.9 s while the jar flushes its last
/// frames before a handover gets one deadline for the whole flush, not one
/// for each write or each wait: it can't keep the jar parked. The jar leaves
/// it behind, closed, and the upgrade goes ahead without it. It takes 4 KiB
/// at a time, which makes the socket writable each time (a byte at a time
/// never does on macOS, which wakes a writer only once 2 KiB are free).
///
/// The answers to the reader's pings wait unsent in its outbox until the
/// upgrade parks its writer: a debug jar's writers take no new batch while
/// the file `SPYC_JAR_HOLD_WRITERS` names exists, which stands in for a
/// reader that stopped reading without the test racing the park deadline
/// (#1368). The hold goes once the jar has parked (its `upgrade-parked`
/// pause), and the reader trickles from then on, through the flush.
#[test]
fn a_reader_trickling_during_the_flush_cannot_keep_the_jar_parked() {
    trickling_reader();
}

/// How a trickling reader's connection ended up.
#[derive(Debug)]
enum Trickled {
    /// The jar closed it: left behind.
    LeftBehind,
    /// Still open once the upgrade was answered: carried.
    Carried,
    /// The jar refused the upgrade: what it said.
    Refused(String),
}

/// What a reader's raw bytes say of a refusal of its upgrade, if anything.
fn refusal_in(bytes: &[u8]) -> Option<String> {
    let needle = b"upgrade refused";
    let at = bytes.windows(needle.len()).position(|w| w == needle)?;
    Some(String::from_utf8_lossy(&bytes[at..(at + 160).min(bytes.len())]).into_owned())
}

/// The reader left behind and the upgrade gone ahead, or a panic.
fn trickling_reader() {
    use spyc_jar::proto::{self, VERSION};
    let (mut jar, pause, hold) = holding_its_writers(
        &["--deadline-ms", "60000"],
        // No newline: a PTY prints each as `\r\n`, more than the program
        // wrote, and the owner reads to the end of exactly what it printed.
        &sh(
            "yes aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | tr -d '\\n' | head -c 2000000; exec cat",
        ),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| s.text.len() >= 2_000_000);
    // A reader whose answers to its pings queue in its outbox, the writers
    // held, more than any socket's buffers take. It asks for the upgrade
    // after its pings, so every answer is queued before the upgrade begins.
    let mut sock = UnixStream::connect(&jar.socket).expect("connect");
    proto::write_msg(
        &mut sock,
        &Msg::Hello {
            version: VERSION,
            role: Role::Reader,
            token: TOKEN.to_vec(),
        },
    )
    .expect("hello");
    assert!(
        matches!(proto::read_msg(&mut sock), Ok(Some(Msg::Welcome { .. }))),
        "premise: the reader is welcomed"
    );
    std::fs::write(&hold, "").expect("hold the writers");
    let next = jar_script(jar.dir.path(), "jar-next", "");
    let mut frames: Vec<u8> = (0..TRICKLE_PINGS)
        .flat_map(|n| proto::encode(&Msg::Ping { n }))
        .collect();
    frames.extend(proto::encode(&Msg::Upgrade {
        binary: next.display().to_string(),
    }));
    (&sock).write_all(&frames).expect("pings, then the upgrade");
    let stop = Arc::new(AtomicBool::new(false));
    let parked = Arc::new(AtomicBool::new(false));
    let trickle = {
        let stop = Arc::clone(&stop);
        let parked = Arc::clone(&parked);
        std::thread::spawn(move || -> Trickled {
            // Once the jar has parked, let go of the hold and take 4 KiB
            // every 0.9 s, through the flush of its outbox.
            let sock = sock;
            let mut taken = Vec::new();
            let mut some = [0u8; 4096];
            if parked_then_let_go(&pause, &hold, &sock).is_ok() {
                parked.store(true, Ordering::SeqCst);
                while !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(900));
                    if let Ok(n) = (&sock).read(&mut some) {
                        taken.extend_from_slice(&some[..n]);
                    }
                }
            }
            // The upgrade is answered, or isn't coming: now read all that's
            // left at once. A reader the jar left behind reaches the end of
            // its connection; one it carried stays open, and goes quiet once
            // it has its `upgraded`; a refusal is in what it read.
            let _ = sock.set_read_timeout(Some(WAIT));
            let ended = loop {
                match (&sock).read(&mut some) {
                    Ok(0) => break true,
                    Ok(n) => taken.extend_from_slice(&some[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        break false;
                    }
                    Err(_) => break true,
                }
            };
            match (refusal_in(&taken), ended) {
                (Some(why), _) => Trickled::Refused(why),
                (None, true) => Trickled::LeftBehind,
                (None, false) => Trickled::Carried,
            }
        })
    };
    let asked = Instant::now();
    let (mut ended, mut parked_by) = (None, None);
    let answer = loop {
        let waited = asked.elapsed();
        if waited >= UPGRADE_AT_MOST {
            break None;
        }
        if parked_by.is_none() && parked.load(Ordering::SeqCst) {
            parked_by = Some(waited);
        }
        match owner.recv(Duration::from_millis(200)) {
            Ok(Some(m @ (Msg::Upgraded { .. } | Msg::Refused { .. }))) => break Some(m),
            Ok(Some(m)) => {
                seen.take(m);
                if let Some(next) = seen.next_offset {
                    let _ = owner.send(&Msg::Ack { offset: next });
                }
            }
            Ok(None) => {}
            Err(e) => {
                ended = Some(format!("{e:#}, {waited:?} after the ask"));
                break None;
            }
        }
    };
    stop.store(true, Ordering::SeqCst);
    let trickled = trickle.join().expect("the trickle");
    // The jar tells only the reader that asked why it refused, and lets a
    // silent owner go at its deadline: what became of the reader, and whether
    // the jar had parked, say which (#2547).
    if let Some(ended) = ended {
        panic!(
            "the owner's connection ended: {ended}; the jar was seen parked after {parked_by:?}; \
             the reader: {trickled:?}"
        );
    }
    if let Trickled::Refused(why) = &trickled {
        panic!("the trickling reader heard the upgrade refused: {why}; the upgrade: {answer:?}");
    }
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "the upgrade goes ahead without the trickling reader: {answer:?}; the reader: {trickled:?}"
    );
    assert!(
        matches!(trickled, Trickled::LeftBehind),
        "the jar leaves the trickling reader behind: {trickled:?}"
    );
}

/// How many pings the trickling reader sends: answers past any socket's
/// buffers (about 1.4 MB), well inside the jar's outbox cap.
const TRICKLE_PINGS: u64 = 100_000;

/// A jar whose writers take no new batch while the file `hold` exists (a
/// debug jar's `SPYC_JAR_HOLD_WRITERS`) until an upgrade parks them, and
/// which stops at its `upgrade-parked` pause once every thread has parked:
/// the jar, its pause and `hold`. A parked jar answers nothing, so the pause
/// is the one sign a client can wait on that the park is done. Its first
/// validation of a new binary has an hour, as every test's jar's has
/// (`STRETCHED`), so a new image a loaded machine is slow to run still
/// leads to the park, rather than to a refusal that its deadline decided.
pub fn holding_its_writers(extra: &[&str], argv: &[&str]) -> (Jar, Pause, PathBuf) {
    let pause = Pause::new(&["upgrade-parked"]);
    let hold = pause.dir.path().join("hold");
    let [paused, dir] = pause.env();
    let jar = Jar::start_env(
        &[paused, dir, ("SPYC_JAR_HOLD_WRITERS", hold.as_path())],
        extra,
        argv,
    );
    (jar, pause, hold)
}

/// Wait, bounded by the upgrade's own [`UPGRADE_AT_MOST`], until the jar of
/// [`holding_its_writers`] has parked every thread for an upgrade, then let
/// go of `hold` and of the pause: the writers, parked, take no batch until
/// the upgrade is answered. A jar that never parks refused the upgrade first,
/// and its writers hold back the refusal: the hold goes then too, and a ping
/// on `poke` wakes them, so the refusal reaches its client with the jar's
/// reason.
pub fn parked_then_let_go(
    pause: &Pause,
    hold: &std::path::Path,
    poke: &UnixStream,
) -> Result<(), String> {
    let fifo = pause.dir.path().join("upgrade-parked");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(std::fs::OpenOptions::new().write(true).open(fifo));
    });
    let parked = rx.recv_timeout(UPGRADE_AT_MOST);
    std::fs::remove_file(hold).expect("let go of the hold");
    if let Ok(at) = parked {
        drop(at.expect("open the pause's FIFO"));
        return Ok(());
    }
    let mut poke = poke;
    let _ = spyc_jar::proto::write_msg(&mut poke, &Msg::Ping { n: u64::MAX });
    Err("the jar never parked for the upgrade".to_string())
}

// A pane's jar starts its program when its first owner's `hello` is accepted
// (the start's hold), so a program's start-up probes are answered by an owner
// that is there, never lost before one connects.

/// Until its first owner, a jar whose start has a hold runs nothing
/// and says so (`program_pid` 0); the owner's welcome carries the program it
/// started, and the program's first output is there to replay.
#[test]
fn a_jar_started_on_owner_runs_its_program_once_the_owner_is_there() {
    let dir = socket_dir();
    let mark = dir.path().join("started");
    let mut jar = Jar::holding(
        10000,
        &[],
        &sh(&format!(
            "touch {}; printf first-words; exec cat",
            mark.display()
        )),
    );
    // A jar answers a lookup only once it serves, which is after it would
    // have started a program it doesn't hold: `program_pid` is the fact.
    eventually("the jar's socket", || jar.socket.exists());
    assert_eq!(
        described(&jar, "program_pid"),
        "0",
        "no program before an owner"
    );
    assert!(!mark.exists(), "the program started before an owner");

    let (mut owner, welcome) = jar.welcome(Role::Owner);
    let Msg::Welcome { child_pid, .. } = welcome else {
        panic!("{welcome:?}");
    };
    assert_ne!(child_pid, 0, "the welcome carries the program it started");
    assert_eq!(described(&jar, "program_pid"), child_pid.to_string());
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    read_until(&mut owner, true, |s| s.contains("first-words"));
    assert!(mark.exists());
}

/// No owner within the wait: the jar ends, having started nothing.
#[test]
fn a_jar_no_owner_comes_for_ends_having_started_nothing() {
    let dir = socket_dir();
    let mark = dir.path().join("started");
    let mut jar = Jar::holding(
        400,
        &[],
        &sh(&format!("touch {}; exec cat", mark.display())),
    );
    assert!(jar.ended(), "the jar waited on for an owner");
    assert!(!mark.exists(), "the program started with no owner");
    assert!(!jar.socket.exists(), "its socket was left behind");
}

/// The blob always has a program: an upgrade asked before the program has
/// started is refused as busy (reason 5), and asking starts nothing.
#[test]
fn an_upgrade_before_the_program_starts_is_refused() {
    let dir = socket_dir();
    let mark = dir.path().join("started");
    let mut jar = Jar::holding(
        10000,
        &[],
        &sh(&format!("touch {}; exec cat", mark.display())),
    );
    let mut reader = jar.connect(Role::Reader);
    let next = next_binary(jar.dir.path());
    reader
        .send(&Msg::Upgrade {
            binary: next.display().to_string(),
        })
        .expect("upgrade");
    let m = recv_matching_within(&mut reader, UPGRADE_AT_MOST, |m| {
        matches!(m, Msg::Refused { .. } | Msg::Upgraded { .. })
    });
    assert!(
        matches!(
            m,
            Msg::Refused {
                reason: spyc_jar::proto::reason::UPGRADE_BUSY,
                ..
            }
        ),
        "{m:?}"
    );
    assert!(!mark.exists(), "a reader started the program");
    assert_eq!(described(&jar, "program_pid"), "0");
}

/// The holder's pid, read from where its script wrote it, killed when the
/// test is done: a stopped one would otherwise outlive it.
struct Holder(Option<u32>);

impl Drop for Holder {
    fn drop(&mut self) {
        if let Some(pid) = self
            .0
            .and_then(|p| i32::try_from(p).ok())
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
    }
}

/// Upgrade a counting jar through a holder that runs `case` first, and
/// want the new image resumed with the program counting on.
fn upgrade_past_a_holder_that_lingers(case: &str, what: &str) {
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_until(&mut owner, true, |s| counts(s).len() > 2);
    let pid_at = jar.dir.path().join("holder.pid");
    let script = jar_script(
        jar.dir.path(),
        "jar-lingering-holder",
        &format!("hold-handover) echo $$ > {}; {case};;", pid_at.display()),
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &script, UPGRADE_AT_MOST);
    let _holder = Holder(
        std::fs::read_to_string(&pid_at)
            .ok()
            .and_then(|s| s.trim().parse().ok()),
    );
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "{what}: the new image didn't resume within {UPGRADE_AT_MOST:?}: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, what);
}

/// The new image ends its holder whatever the holder does with `SIGTERM`, and
/// resumes: here the holder ignores it (#1442).
#[test]
fn a_new_image_resumes_past_a_holder_that_ignores_sigterm() {
    upgrade_past_a_holder_that_lingers("trap '' TERM", "a holder ignoring SIGTERM");
}

/// A holder stopped once the new image has its blob doesn't keep the new image
/// from resuming. It ignores `SIGTERM` too, so whether the new image's signal
/// comes before its stop or after, only one that ends a stopped process ends
/// it.
#[test]
fn a_new_image_resumes_past_a_stopped_holder() {
    upgrade_past_a_holder_that_lingers(
        "trap '' TERM; export SPYC_JAR_HOLDER_FAULT=stop",
        "a stopped holder",
    );
}

/// Unix sockets opened and closed on a thread until dropped: on macOS each
/// close runs the collector that flushes a socket whose every reference is in
/// flight.
struct Churn {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Churn {
    fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let _ = UnixStream::pair();
                }
            })
        };
        Self {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Churn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Whether `client`'s connection answers a `ping`: the I/O error that says
/// it doesn't. Its output is dropped, so it suits a reader that reads none.
fn answers(client: &mut Client, n: u64) -> Result<(), String> {
    client
        .send(&Msg::Ping { n })
        .map_err(|e| format!("{e:#}"))?;
    let mut patience = Patience::new("a pong");
    loop {
        patience.tick(String::new);
        match client.recv(Duration::from_millis(200)) {
            Ok(Some(Msg::Pong { n: got })) if got == n => return Ok(()),
            Ok(_) => {}
            Err(e) => return Err(format!("{e:#}")),
        }
    }
}

/// #2077: a new image that reaches its descriptors long after the `exec`
/// (stopped, or starved on a thrashing machine) still finds every
/// connection alive, while unix sockets close elsewhere. The holder keeps
/// them for as long as the jar's process lives and the new image hasn't
/// ended it: no clock decides that the new image has hung. Here the new
/// image sleeps before it resumes, which a holder that let go on a clock
/// shorter than the sleep fails.
#[test]
fn a_new_image_slow_to_take_its_descriptors_keeps_every_connection() {
    let slow = Duration::from_secs(2);
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    let mut reader = jar.connect(Role::Reader);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let script = jar_script(
        jar.dir.path(),
        "jar-slow-image",
        &format!("resume-handover) sleep {};;", slow.as_secs()),
    );
    let churn = Churn::start();
    let waited = upgrade_wait(&mut owner, &mut seen, &script, UPGRADE_AT_MOST + slow);
    assert!(
        matches!(waited.answer, Some(Msg::Upgraded { .. })),
        "the owner's connection didn't carry the upgrade's answer past a new \
         image {slow:?} slow to resume: {:?} ({:?} after {:?})",
        waited.answer,
        waited.end,
        waited.took
    );
    count_on(
        &mut owner,
        &mut seen,
        5,
        "the owner's count after a slow new image",
    );
    if let Err(e) = answers(&mut reader, 1) {
        panic!("the reader's connection was cut by a new image {slow:?} slow to resume: {e}");
    }
    drop(churn);
    let mut late = jar.connect(Role::Reader);
    if let Err(e) = answers(&mut late, 2) {
        panic!("the listener doesn't serve a new connection after a slow new image: {e}");
    }
    assert_unbroken(&seen);
}

/// An upgrade asked as the owner types goes ahead, and the program gets what
/// was typed. Input that reached the jar as it parked was left in its inbox,
/// unwritten, and the upgrade was refused as busy though the program reads:
/// a loaded CI run refused every upgrade
/// `sequences::no_sequence_lets_a_reader_type` asked so (run 46634333859).
/// The owner's line is held (`input-queues`) until the jar has begun to park
/// (`upgrade-rang`), so it reaches the inbox after the input's writer has
/// parked.
#[test]
fn input_typed_as_the_jar_parks_reaches_the_program_and_the_upgrade_goes_ahead() {
    let pause = Pause::new(&["input-queues", "upgrade-rang"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &sh("exec cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    owner
        .send(&Msg::Input {
            bytes: b"typed-as-it-parks\n".to_vec(),
        })
        .expect("input");
    let acts = pause.reached("input-queues");
    let mut asker = jar.connect(Role::Reader);
    let next = next_binary(jar.dir.path());
    asker
        .send(&Msg::Upgrade {
            binary: next.display().to_string(),
        })
        .expect("upgrade");
    let rang = pause.reached_within("upgrade-rang", UPGRADE_AT_MOST);
    drop(acts);
    drop(rang);
    let answer = recv_matching_within(&mut asker, UPGRADE_AT_MOST, |m| {
        matches!(m, Msg::Upgraded { .. } | Msg::Refused { .. })
    });
    assert!(
        matches!(answer, Msg::Upgraded { .. }),
        "an upgrade asked as the owner typed goes ahead: {answer:?}"
    );
    read_until(&mut owner, true, |s| s.contains("typed-as-it-parks"));
}

/// How long a test holds the holder mid-blob: past the 2 s a new image once
/// waited for the blob's next byte (#1921). A lower bound on the hold, which
/// load only lengthens.
const HOLDER_HELD: Duration = Duration::from_secs(10);

/// #1921: a holder held mid-blob, past the new image's wait for its next
/// byte, still hands the program over once it goes on: its end of the pipe
/// stays open, so the blob is still coming. The upgrade is answered
/// `upgraded`, and the program outlives its owner.
#[test]
fn a_holder_held_mid_blob_still_hands_the_program_over() {
    let pause = Pause::new(&["holder-blob"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &counter());
    let mut owner = jar.connect(Role::Owner);
    let program = jar.program.expect("the program's pid");
    let next = next_binary(jar.dir.path());
    let (tx, rx) = std::sync::mpsc::channel();
    let asking = std::thread::spawn(move || {
        let mut seen = Seen::default();
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
        let _ = tx.send(answer);
        owner
    });
    let held = pause.reached("holder-blob");
    std::thread::sleep(HOLDER_HELD);
    drop(held);
    let answer = received(&rx, "the upgrade's answer");
    let owner = asking.join().expect("the asking thread");
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "a holder held mid-blob lost the upgrade: {answer:?}"
    );
    drop(owner);
    eventually("the jar's owner to have gone", || {
        described(&jar, "owner") != "connected"
    });
    assert!(
        running(program),
        "the program ended with its owner after a holder was held mid-blob"
    );
}

/// A counting jar's upgrade to its own binary, its holder held at
/// `holder-blob`, mid-blob (the blob's length sent, its bytes not), and the
/// new image, which came a second late, in possession of its descriptors
/// (`resume-received`) and going on to read the blob. The owner asks on a
/// thread, which sends the answer and hands the owner back.
struct MidBlob {
    jar: Jar,
    program: u32,
    /// The holder, killed if the test ends before the new image reaps it.
    holder: Holder,
    /// The pause's end, which holds the holder there until dropped.
    held: Gate,
    answer: std::sync::mpsc::Receiver<Option<Msg>>,
    asking: std::thread::JoinHandle<Client>,
    _pause: Pause,
}

impl MidBlob {
    fn start() -> Self {
        let pause = Pause::new(&["holder-blob", "resume-received"]);
        let mut jar = Jar::start_env(&pause.env(), &[], &counter());
        let mut owner = jar.connect(Role::Owner);
        let program = jar.program.expect("the program's pid");
        let pid_at = jar.dir.path().join("holder.pid");
        let script = jar_script(
            jar.dir.path(),
            "jar-telling-holder",
            &format!(
                "hold-handover) echo $$ > {};;\nresume-handover) sleep 1;;",
                pid_at.display()
            ),
        );
        let (tx, answer) = std::sync::mpsc::channel();
        let asking = std::thread::spawn(move || {
            let mut seen = Seen::default();
            let (answer, _) = upgrade_answer(&mut owner, &mut seen, &script, UPGRADE_AT_MOST);
            let _ = tx.send(answer);
            owner
        });
        let held = pause.reached("holder-blob");
        // The new image takes its descriptors only after the holder has
        // answered, before which a holder stopped or killed makes the upgrade
        // busy, or failed if it crashed. Between the two, the holder's copies
        // are all that keep macOS from flushing the sockets.
        drop(pause.reached("resume-received"));
        let holder = std::fs::read_to_string(&pid_at)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .expect("the holder's pid, written before it ran");
        Self {
            jar,
            program,
            holder: Holder(Some(holder)),
            held,
            answer,
            asking,
            _pause: pause,
        }
    }

    /// Send the holder `signal`.
    fn signal_holder(&self, signal: rustix::process::Signal) {
        if let Some(pid) = self
            .holder
            .0
            .and_then(|p| i32::try_from(p).ok())
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process(pid, signal);
        }
    }

    /// Let the holder go on, and want the upgrade answered `upgraded`, the
    /// holder ended by the new image, and the program to outlive its owner.
    fn assert_handed_over(self, what: &str) {
        let Self {
            jar,
            program,
            mut holder,
            held,
            answer,
            asking,
            _pause,
        } = self;
        drop(held);
        let answer = received(&answer, "the upgrade's answer");
        let owner = asking.join().expect("the asking thread");
        assert!(
            matches!(answer, Some(Msg::Upgraded { .. })),
            "{what}: the upgrade was lost: {answer:?}"
        );
        // The new image ended and reaped it before it resumed.
        holder.0 = None;
        drop(owner);
        eventually("the jar's owner to have gone", || {
            described(&jar, "owner") != "connected"
        });
        assert!(running(program), "{what}: the program ended with its owner");
    }
}

/// How long #1921's test keeps a holder stopped mid-blob: past the 2 s a new
/// image once waited for the blob's next byte. A lower bound on the stop,
/// which load only lengthens.
const HOLDER_STOPPED: Duration = Duration::from_secs(5);

/// #1921, the owner's test: a holder stopped mid-blob for 5 s, then
/// continued, still hands the program over. For those 5 s it sends nothing
/// of the blob: it is stopped, and held at `holder-blob` too, so a continue
/// signal from the new image doesn't end its silence early. The upgrade is
/// answered `upgraded`, and the program outlives its owner.
#[test]
fn a_holder_stopped_mid_blob_for_5_s_then_continued_hands_the_program_over() {
    let mid = MidBlob::start();
    mid.signal_holder(rustix::process::Signal::STOP);
    std::thread::sleep(HOLDER_STOPPED);
    mid.signal_holder(rustix::process::Signal::CONT);
    mid.assert_handed_over("a holder stopped mid-blob for 5 s, then continued");
}

/// #1921: a holder stopped mid-blob that nothing else continues is
/// continued by the new image, which sends it `SIGCONT` while the blob
/// doesn't come. The upgrade is answered `upgraded`, and the program
/// outlives its owner.
#[test]
fn a_holder_stopped_mid_blob_is_continued_by_the_new_image() {
    let mid = MidBlob::start();
    mid.signal_holder(rustix::process::Signal::STOP);
    mid.assert_handed_over("a holder stopped mid-blob, continued only by the new image");
}

/// #1921, the way out: a holder that dies mid-blob (here killed, as the
/// person who ends a holder does) closes its end of the pipe, which ends the
/// new image's read, and the jar holds its program. The requester hears the
/// upgrade failed (reason 7) and why; its pings are answered and anything
/// else is refused the same way. A lookup is answered and says the jar is
/// held, and a new reader is refused. The program lives while a connection
/// that crossed is open, and ends once none is. The new image comes a second
/// late to its descriptors while unix sockets close elsewhere, so on macOS a
/// holder killed before it has them loses the requester's connection
/// (SPYC-TRAP `jar-upgrade-holder`).
#[test]
fn a_holder_that_dies_mid_blob_leaves_the_program_held() {
    use spyc_jar::proto::reason::UPGRADE_FAILED;
    let churn = Churn::start();
    let mid = MidBlob::start();
    mid.signal_holder(rustix::process::Signal::KILL);
    let MidBlob {
        jar,
        program,
        mut holder,
        held,
        answer,
        asking,
        _pause,
    } = mid;
    let answer = received(&answer, "the upgrade's answer");
    drop(churn);
    // The new image reaped it as it took the program into its hold.
    holder.0 = None;
    drop(held);
    let mut owner = asking.join().expect("the asking thread");
    assert!(
        matches!(
            &answer,
            Some(Msg::Refused { reason, why }) if *reason == UPGRADE_FAILED && why.contains("the blob")
        ),
        "a holder dead mid-blob: the requester hears the upgrade failed, with the blob's end: {answer:?}"
    );
    owner.send(&Msg::Ping { n: 9 }).expect("ping");
    recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: 9 }));
    owner
        .send(&Msg::Input {
            bytes: b"x".to_vec(),
        })
        .expect("input");
    recv_matching(
        &mut owner,
        |m| matches!(m, Msg::Refused { reason, .. } if *reason == UPGRADE_FAILED),
    );
    let fields = describe_within(&jar.socket).expect("a lookup is answered");
    assert!(
        !field(&fields, "held").is_empty(),
        "the description says the jar is held: {fields:?}"
    );
    assert_eq!(
        refusal(try_connect(&jar, Role::Reader, TOKEN)),
        UPGRADE_FAILED,
        "a new reader is told why it can't read"
    );
    assert!(
        running(program),
        "the program ended though its requester is still connected"
    );
    drop(owner);
    eventually(
        "the held jar to end its program once nobody is connected",
        || !running(program),
    );
}

/// A jar's own pause for an upgrade lengthens a lookup's time to ask
/// (#1788): a lookup welcomed just before the jar parks, whose question
/// comes only after its 5 s from the welcome have passed, while the jar is
/// still parked, is answered once the park is over. That those 5 s have
/// passed is a fact another jar reports: it closes, unasked, a lookup it
/// welcomed after this one. The park is held at `upgrade-parked` until then,
/// and ends with the parked validation's refusal, so the jar runs on.
#[test]
fn a_jars_pause_for_an_upgrade_lengthens_a_lookups_time_to_ask() {
    use spyc_jar::limits::PARKED_AT_MOST;
    use spyc_jar::proto::{self, reason};
    let pause = Pause::new(&["upgrade-validated", "upgrade-parked"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &["/bin/cat"]);
    let other = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let runs = jar.dir.path().join("validations");
    let refused_parked = jar_script(
        jar.dir.path(),
        "jar-refused-parked",
        &format!(
            "validate-handover) c=$(cat {f} 2>/dev/null || echo 0); c=$((c+1)); echo $c > {f}; [ $c -eq 1 ] || exit 1;;",
            f = runs.display()
        ),
    );
    let (answer, closed, reply) = std::thread::scope(|s| {
        let mut seen = Seen::default();
        let asked = s.spawn(move || {
            upgrade_answer(&mut owner, &mut seen, &refused_parked, UPGRADE_AT_MOST).0
        });
        // The first run is done and nothing has parked: the lookup's 5 s
        // start here, and the jar parks within its PARK_DEADLINE of them.
        let validated = pause.reached_within("upgrade-validated", UPGRADE_AT_MOST);
        let lookup = raw_lookup(&jar.socket);
        let control = raw_lookup(&other.socket);
        drop(validated);
        let parked = pause.reached_within("upgrade-parked", PARKED_AT_MOST);
        let closed = read_to_its_close(&control).map_err(|e| e.kind());
        (&lookup)
            .write_all(&proto::encode(&Msg::Describe))
            .expect("the question");
        drop(parked);
        lookup
            .set_read_timeout(Some(PARKED_AT_MOST))
            .expect("timeout");
        let reply = proto::read_msg(&mut &lookup);
        (
            asked.join().expect("the upgrade's requester"),
            closed,
            reply,
        )
    });
    assert!(
        matches!(closed, Ok(0)),
        "the other jar closes the lookup it welcomed later, unasked: {closed:?}"
    );
    assert!(
        matches!(&answer, Some(Msg::Refused { reason: r, .. }) if *r == reason::UPGRADE_REJECTED),
        "the park ends at the parked validation's refusal: {answer:?}"
    );
    assert!(
        matches!(reply, Ok(Some(Msg::Description { .. }))),
        "a question that came while the jar was parked, past 5 s from the welcome, is answered after the park: {reply:?}"
    );
}

/// A jar's pause for an upgrade starts a lookup's 5 s over, and nobody
/// else's (#1788). A lookup and a reader sit through a park held until
/// another jar has closed, unasked, a lookup it welcomed after this one: the
/// lookup's 5 s from its welcome have passed. Once the park is over the
/// lookup is still open, and the jar closes it before a lookup it welcomed
/// after the park is closed unasked: 5 s from the park's end, not from the
/// welcome, nor any later. The reader, which has no 5 s, still has its ping
/// answered then.
#[test]
fn a_jars_pause_for_an_upgrade_starts_a_lookups_5_s_over_and_nobody_elses() {
    use spyc_jar::limits::PARKED_AT_MOST;
    use spyc_jar::proto::reason;
    let pause = Pause::new(&["upgrade-validated", "upgrade-parked"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &["/bin/cat"]);
    let other = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut reader = jar.connect(Role::Reader);
    let runs = jar.dir.path().join("validations");
    let refused_parked = jar_script(
        jar.dir.path(),
        "jar-refused-parked",
        &format!(
            "validate-handover) c=$(cat {f} 2>/dev/null || echo 0); c=$((c+1)); echo $c > {f}; [ $c -eq 1 ] || exit 1;;",
            f = runs.display()
        ),
    );
    let (answer, open_after, shut_before) = std::thread::scope(|s| {
        let mut seen = Seen::default();
        let asked = s.spawn(move || {
            upgrade_answer(&mut owner, &mut seen, &refused_parked, UPGRADE_AT_MOST).0
        });
        let validated = pause.reached_within("upgrade-validated", UPGRADE_AT_MOST);
        let lookup = raw_lookup(&jar.socket);
        let control = raw_lookup(&other.socket);
        drop(validated);
        let parked = pause.reached_within("upgrade-parked", PARKED_AT_MOST);
        let closed = read_to_its_close(&control);
        assert!(
            matches!(closed, Ok(0)),
            "premise: the other jar closes the lookup it welcomed later, unasked: {closed:?}"
        );
        drop(parked);
        let answer = asked.join().expect("the upgrade's requester");
        let after = raw_lookup(&jar.socket);
        let open_after = !shut_by_the_jar(&lookup);
        let closed = read_to_its_close(&after);
        assert!(
            matches!(closed, Ok(0)),
            "premise: the jar closes the lookup it welcomed after the park, unasked: {closed:?}"
        );
        (answer, open_after, shut_by_the_jar(&lookup))
    });
    assert!(
        matches!(&answer, Some(Msg::Refused { reason: r, .. }) if *r == reason::UPGRADE_REJECTED),
        "the park ends at the parked validation's refusal: {answer:?}"
    );
    assert!(
        open_after,
        "a lookup that sat through a pause was closed as it ended: its 5 s start over"
    );
    assert!(
        shut_before,
        "a lookup that sat through a pause outlived one the jar welcomed after it: its 5 s are from the pause's end"
    );
    assert!(
        answers_ping(&mut reader, 9),
        "a reader that sat through a pause lost its connection: the pause starts a lookup's 5 s, and nobody else's"
    );
}

/// #2040: a slow machine's check of the new binary runs past its limit, and
/// the jar answers busy (reason 5): the check didn't finish in time, and the
/// upgrade can be tried again. The test's upgrade asks again and ends with
/// the jar upgraded. Here the second check, the parked one, is held past its
/// limit.
#[test]
fn an_upgrade_answered_busy_is_asked_again_and_upgrades_the_jar() {
    let mut jar = Jar::start_env(&[parked_validation_limit()], &[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    let dir = jar.dir.path().to_path_buf();
    let checks = dir.join("checks");
    let late = super::timers::on_call(&checks, 2, &held_until(&dir.join("go")));
    let late_once = jar_script(
        &dir,
        "jar-late-once",
        &format!("validate-handover) {late};;"),
    );
    let upgraded = upgrade_binary(&mut owner, &late_once);
    assert!(
        upgraded.is_ok(),
        "answered busy once, the upgrade is asked again and goes ahead: {upgraded:?}"
    );
    let ran = std::fs::read_to_string(&checks).expect("the checks counted");
    assert!(
        ran.trim().parse::<u32>().is_ok_and(|n| n >= 4),
        "the late check, then both checks of the upgrade asked again: {ran:?}"
    );
}

/// #2040: only a busy answer is asked again. A binary whose check fails is
/// rejected (reason 6), and that is the answer, its check run once.
#[test]
fn an_upgrade_refused_otherwise_is_not_asked_again() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    let dir = jar.dir.path().to_path_buf();
    let checks = dir.join("checks");
    let fails = super::timers::on_call(&checks, 1, "exit 3");
    let failing = jar_script(
        &dir,
        "jar-fails-once",
        &format!("validate-handover) {fails};;"),
    );
    let answer = upgrade_binary(&mut owner, &failing);
    assert!(
        answer.as_ref().is_err_and(|e| e.starts_with("refused (6)")),
        "a failed check is the answer: {answer:?}"
    );
    let ran = std::fs::read_to_string(&checks).expect("the checks counted");
    assert_eq!(ran.trim(), "1", "the upgrade wasn't asked again");
}

/// What a read of `s`, a connection its jar is to close unasked, comes to. One
/// a signal interrupts is made again, as in `client.rs`.
pub fn read_to_its_close(s: &UnixStream) -> std::io::Result<usize> {
    let mut s = s;
    loop {
        match s.read(&mut [0u8; 1]) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            read => return read,
        }
    }
}

/// #2117: a handled signal on the reading thread is no answer of the jar's:
/// the read goes on to the connection's close. The handler has no
/// `SA_RESTART`, so macOS interrupts the read as Linux does any with a
/// timeout.
#[test]
fn a_read_for_a_close_outlasts_a_signal() {
    use nix::sys::signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, sigaction};
    use std::os::unix::thread::JoinHandleExt;
    static HANDLED: AtomicBool = AtomicBool::new(false);
    extern "C" fn handled(_: std::ffi::c_int) {
        HANDLED.store(true, Ordering::SeqCst);
    }
    let action = SigAction::new(
        SigHandler::Handler(handled),
        SaFlags::empty(),
        SigSet::empty(),
    );
    // SAFETY: the handler only stores to an atomic, and nothing else in this
    // process handles SIGUSR2.
    unsafe { sigaction(Signal::SIGUSR2, &action) }.expect("handle SIGUSR2");
    let (near, far) = UnixStream::pair().expect("a pair");
    near.set_read_timeout(Some(SETTLE_GUARD)).expect("timeout");
    let reader = std::thread::spawn(move || read_to_its_close(&near).map_err(|e| e.kind()));
    // Signals until one has surely found the read waiting.
    for _ in 0..20 {
        if reader.is_finished() {
            break;
        }
        #[allow(clippy::unnecessary_cast, reason = "a cast only on some targets")]
        // SAFETY: `reader` isn't joined yet, so its pthread handle still
        // names that thread; SIGUSR2 has the handler set above.
        unsafe {
            libc::pthread_kill(reader.as_pthread_t() as libc::pthread_t, libc::SIGUSR2);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        HANDLED.load(Ordering::SeqCst),
        "premise: a signal was handled"
    );
    drop(far);
    assert_eq!(reader.join().expect("the reader"), Ok(0), "not the close");
}
