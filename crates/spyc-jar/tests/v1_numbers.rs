//! Version 1's numbers, each held at its value (#2091).
//!
//! `wire_v1.rs` pins whole frames, but builds each from this crate's names:
//! a frame carries one signal and one reason, so two that swapped numbers
//! would pass it while a jar released with version 1 read each as the other.
//! Here every number is written out beside its name and checked both ways, as
//! `docs/architecture/jars/wire-v1.md` gives it; each table names the part of
//! that text it holds. A number here never changes: another number is a later version.
use std::time::Duration;

use spyc_jar::proto::{self, JarSignal, Msg, ReadError, Role, Snapshot, reason};
use spyc_jar::{cli, handover, limits, state, store, upgrade};

const fn hello(role: Role) -> Msg {
    Msg::Hello {
        version: 1,
        role,
        token: Vec::new(),
    }
}

/// "The rest of version 1", its kinds table: each kind's number, and a
/// message of it.
fn kinds() -> Vec<(u8, Msg)> {
    let snapshot = Snapshot {
        format: 2,
        offset: 0,
        rows: 24,
        cols: 80,
        blob: Vec::new(),
    };
    vec![
        (1, hello(Role::Owner)),
        (2, Msg::Input { bytes: Vec::new() }),
        (
            3,
            Msg::Resize {
                rows: 24,
                cols: 80,
                px_w: 0,
                px_h: 0,
            },
        ),
        (4, Msg::Ack { offset: 0 }),
        (5, Msg::Replay { from: 0 }),
        (6, Msg::Signal { signal: 1 }),
        (7, Msg::StoreSnapshot(snapshot.clone())),
        (8, Msg::FetchSnapshot),
        (9, Msg::Ping { n: 0 }),
        (10, Msg::AckExit),
        (11, Msg::Reply { bytes: Vec::new() }),
        (
            12,
            Msg::Upgrade {
                binary: String::new(),
            },
        ),
        (13, Msg::Describe),
        (
            15,
            Msg::SetInfo {
                key: String::new(),
                value: String::new(),
            },
        ),
        (16, Msg::Detach),
        (
            64,
            Msg::Welcome {
                version: 1,
                child_pid: 1,
                head: 0,
                base: 0,
                rows: 24,
                cols: 80,
            },
        ),
        (
            65,
            Msg::Output {
                offset: 0,
                bytes: Vec::new(),
            },
        ),
        (
            66,
            Msg::Resized {
                offset: 0,
                rows: 24,
                cols: 80,
            },
        ),
        (67, Msg::Gap { from: 0, to: 0 }),
        (68, Msg::Snapshot(Some(snapshot))),
        (69, Msg::Pong { n: 0 }),
        (
            70,
            Msg::Exited {
                code: 0,
                signaled: false,
            },
        ),
        (
            71,
            Msg::Refused {
                reason: 0,
                why: String::new(),
            },
        ),
        (72, Msg::Unsupported { kind: 0 }),
        (73, Msg::Foreground { pgid: 1 }),
        (
            74,
            Msg::Upgraded {
                build: String::new(),
            },
        ),
        (75, Msg::Description { fields: Vec::new() }),
        (76, Msg::Attached),
        (77, Msg::Detached),
    ]
}

/// "The rest of version 1": each kind by its number, sent and read, every
/// one critical (`0x80`) but `upgraded`, and no other number a kind.
#[test]
fn each_kind_has_its_number_and_no_other_number_is_a_kind() {
    let kinds = kinds();
    for (number, msg) in &kinds {
        let flags = if *number == 74 { 0 } else { 0x80 };
        let frame = proto::encode(msg);
        assert_eq!(
            (frame[4], frame[5]),
            (*number, flags),
            "the kind and flags {msg:?} is sent with"
        );
        let read = proto::decode(*number, flags, &frame[6..])
            .unwrap_or_else(|e| panic!("kind {number} doesn't read as {msg:?}: {e}"));
        assert_eq!(read.as_ref(), Some(msg), "what kind {number} reads as");
    }
    for number in 0..=u8::MAX {
        if kinds.iter().any(|(known, _)| *known == number) {
            continue;
        }
        let critical = proto::decode(number, 0x80, &[]);
        assert!(
            matches!(critical, Err(ReadError::UnknownCritical(n)) if n == number),
            "kind {number}, critical, is one version 1 doesn't know: {critical:?}"
        );
        let ancillary = proto::decode(number, 0, &[]);
        assert!(
            matches!(ancillary, Ok(None)),
            "kind {number}, ancillary, is skipped: {ancillary:?}"
        );
    }
    assert_eq!(proto::RESERVED_KINDS, &[14]);
    assert_eq!(proto::CRITICAL, 0x80);
}

/// "What freezes for good", the `hello`: owner 1, reader 2, lookup 3,
/// program 4.
#[test]
fn each_role_has_its_number() {
    let roles = [
        (1, Role::Owner),
        (2, Role::Reader),
        (3, Role::Lookup),
        (4, Role::Program),
    ];
    for (number, role) in roles {
        assert_eq!(role as u8, number, "{role:?}");
        // The role follows the version, the payload's first two bytes.
        assert_eq!(proto::encode(&hello(role))[8], number, "{role:?} as sent");
    }
    for number in 0..=u8::MAX {
        let named = roles.iter().find(|(n, _)| *n == number).map(|(_, r)| *r);
        assert_eq!(Role::from_wire(number), named, "role {number}");
    }
}

/// "The rest of version 1", `signal`: 1 interrupt, 2 terminate, 3 kill,
/// 4 stop, 5 continue, 6 hang up.
#[test]
fn each_signal_has_its_number() {
    let signals = [
        (1, JarSignal::Interrupt),
        (2, JarSignal::Terminate),
        (3, JarSignal::Kill),
        (4, JarSignal::Stop),
        (5, JarSignal::Continue),
        (6, JarSignal::Hangup),
    ];
    for (number, signal) in signals {
        assert_eq!(signal as i32, number, "{signal:?}");
    }
    for number in (-65..=65).chain([i32::MIN, i32::MAX]) {
        let named = signals.iter().find(|(n, _)| *n == number).map(|(_, s)| *s);
        assert_eq!(JarSignal::from_wire(number), named, "signal {number}");
    }
}

/// "What freezes for good", `refused`: its reasons.
#[test]
fn each_refusal_reason_has_its_number() {
    for (number, named, what) in [
        (0, reason::UNSPECIFIED, "unspecified"),
        (1, reason::WRONG_TOKEN, "wrong token"),
        (2, reason::OWNER_PRESENT, "the jar has an owner"),
        (3, reason::VERSION_NOT_SERVED, "no version this jar speaks"),
        (4, reason::ROLE_NOT_PERMITTED, "not for this role"),
        (5, reason::UPGRADE_BUSY, "an upgrade can't happen now"),
        (6, reason::UPGRADE_REJECTED, "the new binary is refused"),
        (7, reason::UPGRADE_FAILED, "the upgrade failed"),
        (8, reason::INVALID, "invalid"),
        (9, reason::PROGRAM_EXITED, "the program has ended"),
    ] {
        assert_eq!(named, number, "{what}");
    }
}

/// "What freezes for good": the version, the frame's and the `hello`'s most
/// bytes, the start's, an upgrade's binary's and a blob's connections; and
/// "The rest of version 1", `store_snapshot`: its formats.
#[test]
fn the_version_the_formats_and_the_sizes_keep_their_values() {
    assert_eq!(proto::VERSION, 1, "the version a hello carries");
    assert_eq!(handover::VERSION, 1, "the handover blob's version");
    assert_eq!(proto::SNAPSHOT_BINARY, 1, "a binary snapshot");
    assert_eq!(proto::SNAPSHOT_VT, 2, "a VT snapshot");
    assert_eq!(proto::MAX_FRAME, 16_777_216, "a frame, 16 MiB");
    assert_eq!(proto::MAX_HELLO, 65_536, "a hello, 64 KiB");
    assert_eq!(cli::START_MAX, 1_048_576, "a start, 1 MiB");
    assert_eq!(store::MAX_BINARY, 268_435_456, "a named binary, 256 MiB");
    assert_eq!(handover::MAX_CONNS, 200, "a blob's connections");
}

/// "What freezes for good": the exit statuses a starter and an upgrading jar
/// read, and the words that open what crosses an upgrade.
#[test]
fn the_exit_statuses_and_the_handovers_words_keep_their_values() {
    assert_eq!(cli::WIRE_NOT_SERVED, 75, "a wire version not spoken");
    assert_eq!(upgrade::HOLDER_BUSY, 71, "a holder the machine can't serve");
    assert_eq!(upgrade::PROOF, "spyc-jar-handover-ok", "the proof line");
    assert_eq!(upgrade::FDS_TAG, b"SPYCJARF", "the descriptors' message");
    assert_eq!(handover::MAGIC, b"SPYCJARH", "the blob's head");
}

/// "The rest of version 1": the two pairs the jar sets itself, and why an
/// owner left.
#[test]
fn the_jars_own_pairs_keep_their_words() {
    use state::OwnerLeft;
    assert_eq!(state::OWNER_LEFT, "owner_left");
    assert_eq!(state::KITTY_OWNER, "kitty_owner");
    for (word, left) in [
        ("detached", OwnerLeft::Detached),
        ("silent", OwnerLeft::Silent),
        ("closed", OwnerLeft::Closed),
    ] {
        assert_eq!(left.word(), word);
        assert_eq!(OwnerLeft::from_word(word), Some(left));
    }
}

/// "A jar's time limits", and the start's "keeps a capture's exit until an
/// owner collects it".
#[test]
fn the_time_limits_a_client_relies_on_keep_their_values() {
    assert_eq!(limits::PARKED_AT_MOST, Duration::from_secs(15));
    assert_eq!(limits::UPGRADE_AT_MOST, Duration::from_secs(76));
    assert_eq!(limits::OWNER_DEADLINE, Duration::from_secs(10));
    assert_eq!(cli::UNTIL_READ.as_millis(), 18_446_744_073_709_551_615);
}

/// The times and sizes version 1's text gives that this crate keeps to
/// itself, so they are read from its source: each line is there once, as
/// written. The sums in "A jar's time limits" are made of the upgrade's.
#[test]
fn the_times_the_jar_keeps_to_itself_keep_their_values() {
    const UPGRADE: &str = include_str!("../src/upgrade.rs");
    for (source, line, what) in [
        (
            include_str!("../src/jar/mod.rs"),
            "const FRAME_DEADLINE: Duration = Duration::from_secs(5);",
            "a hello, or a frame that has begun",
        ),
        (
            include_str!("../src/jar/conn.rs"),
            "const LOOKUP_DEADLINE: Duration = Duration::from_secs(5);",
            "a lookup's hello, then its question",
        ),
        (
            UPGRADE,
            "const FIRST_START: Duration = Duration::from_secs(30);",
            "a new binary's copy and first start",
        ),
        (
            UPGRADE,
            "const FIRST_VALIDATION: Duration = Duration::from_secs(30);",
            "the first validation",
        ),
        (
            UPGRADE,
            "const PARKED_VALIDATION: Duration = Duration::from_secs(5);",
            "the parked validation",
        ),
        (
            UPGRADE,
            "const PARK_DEADLINE: Duration = Duration::from_secs(3);",
            "reaching the park",
        ),
        (
            UPGRADE,
            "const FLUSH_DEADLINE: Duration = Duration::from_secs(1);",
            "the flush",
        ),
        (
            UPGRADE,
            "const OUTPUT_GRACE: Duration = Duration::from_secs(1);",
            "a validation's output",
        ),
        (
            UPGRADE,
            "const HOLDER_ANSWER: Duration = Duration::from_secs(5);",
            "the holder's answer",
        ),
        (
            include_str!("../src/resume.rs"),
            "const BLOB_NUDGE: Duration = Duration::from_secs(1);",
            "a silent holder's SIGCONT",
        ),
        (
            include_str!("../src/held.rs"),
            "const HANGUP_GRACE: Duration = Duration::from_secs(2);",
            "a held jar's program, from SIGHUP to SIGKILL",
        ),
        (
            include_str!("../src/validation.rs"),
            "let _ = std::io::BufReader::new((&*out).take(4096)).read_line(&mut first);",
            "the proof line's bytes",
        ),
    ] {
        let found = source
            .lines()
            .filter(|l| {
                let l = l.trim();
                let l = l
                    .strip_prefix("pub(crate) ")
                    .or_else(|| l.strip_prefix("pub(super) "))
                    .unwrap_or(l);
                l == line
            })
            .count();
        assert_eq!(found, 1, "{what}: no longer `{line}`");
    }
}
