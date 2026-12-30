//! Rule 3, a downgrade: a released jar as an upgrade's target. It takes the
//! blob of a jar whose version it reads (this build's), and the upgrade
//! completes with the program running on; it refuses the blob of a later
//! version (a jar built to differ writes version 2) with reason 6, upgrade
//! rejected, and that jar runs on, its program with it.

use std::path::{Path, PathBuf};

use spyc_jar::limits::UPGRADE_AT_MOST;
use spyc_jar::proto::{JarSignal, Msg, reason};

use super::{DIFFER_BIN, OldJar, Owner, released_jar, test_programs};

/// Ask `owner`'s jar to upgrade into `binary`: its build, or its refusal.
fn upgrade_into(owner: &mut Owner, binary: &Path) -> Result<String, (u16, String)> {
    owner
        .send(&Msg::Upgrade {
            binary: binary.display().to_string(),
        })
        .expect("upgrade");
    let mut answer = None;
    owner.until_within(UPGRADE_AT_MOST, "the upgrade's answer", |m, _| {
        answer = match m {
            Msg::Upgraded { build } => Some(Ok(build.clone())),
            Msg::Refused { reason, why } => Some(Err((*reason, why.clone()))),
            _ => None,
        };
        answer.is_some()
    });
    answer.expect("the upgrade's answer")
}

/// Send `line` to the program and wait for its answer.
fn echoes(owner: &mut Owner, line: &str) {
    owner.input(format!("{line}\n").as_bytes());
    let want = format!("got={line}");
    owner.until(&want, |m, s| {
        matches!(m, Msg::Output { .. }) && s.text().contains(&want)
    });
}

/// The value of `key` in `jar`'s description.
fn field(jar: &OldJar, key: &str) -> Option<String> {
    jar.describe()
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// Whether the jar's image is the binary at `path`: the file its `jar` key
/// names holds the same bytes (an upgrade runs its own copy of the target).
fn runs(jar: &OldJar, path: &Path) -> bool {
    let binary = std::fs::read(path).expect("the binary");
    field(jar, "jar").is_some_and(|image| {
        image
            .split_once(' ')
            .is_some_and(|(_, at)| std::fs::read(at).is_ok_and(|b| b == binary))
    })
}

/// End the jar's program, as a closing tab does, and see the jar end.
fn end(jar: &mut OldJar, owner: &mut Owner) {
    owner
        .send(&Msg::Signal {
            signal: JarSignal::Terminate as i32,
        })
        .expect("signal");
    owner.until("the program's exit", |m, _| matches!(m, Msg::Exited { .. }));
    owner.send(&Msg::AckExit).expect("ack the exit");
    jar.ends();
}

/// A blob of a version the released jar reads: this build's jar upgrades
/// into it, the same process with the same program, which goes on answering.
/// Every release from 3.0.0-rc.1 reads version 1, and a binary reads every
/// version a released jar writes; once this build writes a later one, a
/// release may refuse it with reason 6 instead, and the jar runs on.
#[test]
fn a_released_jar_as_the_upgrade_target_takes_a_blob_it_reads() {
    let (released, _) = released_jar();
    let this = PathBuf::from(env!("CARGO_BIN_EXE_spyc-jar"));
    let mut jar = OldJar::start_from(this, false, &[], &test_programs::echoes_lines_quietly());
    let mut owner = jar.owner();
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    echoes(&mut owner, "one");
    let (pid, program) = (field(&jar, "pid"), field(&jar, "program_pid"));
    let target = jar.copy_of(&released);
    let taken = match upgrade_into(&mut owner, &target) {
        Ok(_) => true,
        Err((reason::UPGRADE_REJECTED, _)) if spyc_jar::handover::VERSION > 1 => false,
        Err((reason, why)) => {
            panic!("the released jar refused this build's blob ({reason}): {why}")
        }
    };
    echoes(&mut owner, "two");
    assert_eq!(field(&jar, "pid"), pid, "the same jar");
    assert_eq!(field(&jar, "program_pid"), program, "the same program");
    assert!(
        taken || !runs(&jar, &target),
        "a jar that refused the upgrade runs the released image"
    );
    assert!(
        !taken || runs(&jar, &target),
        "the jar runs the released image, {}, not {:?}",
        target.display(),
        field(&jar, "jar")
    );
    end(&mut jar, &mut owner);
}

const RING: u64 = 62_976;

/// What the program prints before it waits again: all that a jar whose owner
/// acknowledged 8189 bytes reads with the ring not yet full. The next read,
/// whatever its size, is more than fits beside a whole first event.
const NEARLY_FULL: u64 = RING - 3;

/// A `!` capture's jar of `binary`'s whose owner acknowledged `acked` of the 8190
/// bytes printed, a place inside one event of the log, and went; and the
/// directory in which a file `go` lets its program print up to [`NEARLY_FULL`], and
/// a file `more` the rest of a million `b`s and `END`.
fn acknowledged_inside_an_event(binary: PathBuf, acked: u64) -> (OldJar, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let first = NEARLY_FULL - 8190;
    let program = format!(
        "stty -echo; head -c 8190 /dev/zero | tr '\\0' a; {}; head -c {first} /dev/zero | tr '\\0' b; {}; head -c {} /dev/zero | tr '\\0' b; echo; echo END",
        test_programs::held_until(&dir.path().join("go")),
        test_programs::held_until(&dir.path().join("more")),
        1_000_000 - first
    );
    let mut jar = OldJar::start_lingering(
        binary,
        false,
        &["--ring", &RING.to_string(), "--window", "32768"],
        &program,
        Some(spyc_jar::cli::UNTIL_READ),
    );
    let mut owner = jar.owner();
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    owner.until("the first event", |_, s| s.end == 8190);
    acknowledges(owner, acked);
    (jar, dir)
}

/// `owner` acknowledges up to `acked`, and goes once the jar has taken it.
fn acknowledges(mut owner: Owner, acked: u64) {
    owner.send(&Msg::Ack { offset: acked }).expect("ack");
    owner.send(&Msg::Ping { n: 1 }).expect("ping");
    owner.until("the ack taken", |m, _| matches!(m, Msg::Pong { n: 1 }));
}

/// The next owner of `jar`, once the last has gone.
fn next_owner(jar: &mut OldJar) -> Owner {
    let mut patience = super::patience::Patience::new("the last owner to go");
    while field(jar, "owner").as_deref() == Some("connected") {
        patience.tick(String::new);
        std::thread::sleep(super::READ_POLL);
    }
    jar.owner()
}

/// Let `jar`'s program print, with nobody there, until it waits for room, all
/// from the last byte of the first event on unread.
fn fills(jar: &OldJar, dir: &Path) {
    std::fs::write(dir.join("go"), "").expect("let the program print");
    has_printed(jar, NEARLY_FULL);
    std::fs::write(dir.join("more"), "").expect("let the program print the rest");
    has_printed(jar, NEARLY_FULL + 1);
}

/// Wait for `jar` to have read `least` bytes.
fn has_printed(jar: &OldJar, least: u64) {
    let mut patience = super::patience::Patience::new("the jar to fill its ring");
    let printed = || -> u64 {
        let log = field(jar, "log").expect("the log");
        let n = log.split(", ").nth(1).and_then(|s| s.split(' ').next());
        n.and_then(|n| n.parse().ok()).expect("what it printed")
    };
    while printed() < least {
        patience.tick(String::new);
        std::thread::sleep(super::READ_POLL);
    }
}

/// The first byte `jar` holds.
fn holds_from(jar: &OldJar) -> u64 {
    let log = field(jar, "log").expect("the log");
    let from = log.rsplit(' ').next().and_then(|n| n.parse().ok());
    from.unwrap_or_else(|| panic!("no first byte in {log:?}"))
}

/// `owner` asks from the last byte of the first event, unread, and has every
/// byte from there on.
fn has_every_byte(jar: &mut OldJar, mut owner: Owner) {
    owner.seen.output.clear();
    owner.send(&Msg::Replay { from: 8189 }).expect("replay");
    let mut end = 8189;
    while !owner.seen.output.ends_with(b"END\r\n") {
        owner.until("more of the output", |m, _| match m {
            Msg::Output { offset, bytes } => {
                assert_eq!(*offset, end, "no hole");
                end += bytes.len() as u64;
                true
            }
            Msg::Gap { .. } => panic!("{m:?}"),
            _ => false,
        });
        owner.send(&Msg::Ack { offset: end }).expect("ack");
    }
    assert_eq!(owner.seen.output.len(), 1 + 1_000_000 + "\r\nEND\r\n".len());
    owner.until("the program's exit", |m, _| matches!(m, Msg::Exited { .. }));
    owner.send(&Msg::AckExit).expect("ack the exit");
    jar.ends();
}

/// A log that starts inside an event, as this build's jar cuts one, is a blob a
/// released jar takes: it goes on with every byte.
#[test]
fn a_released_jar_takes_a_log_that_starts_inside_an_event() {
    let (released, _) = released_jar();
    let this = PathBuf::from(env!("CARGO_BIN_EXE_spyc-jar"));
    let (mut jar, dir) = acknowledged_inside_an_event(this, 8189);
    drop(next_owner(&mut jar));
    fills(&jar, dir.path());
    let mut owner = next_owner(&mut jar);
    let target = jar.copy_of(&released);
    upgrade_into(&mut owner, &target).expect("the released jar takes it");
    assert!(runs(&jar, &target), "the jar runs the released image");
    has_every_byte(&mut jar, owner);
}

/// A released jar whose owner's place is inside an event, upgraded to this
/// build before it fills, drops nothing unread as it does.
#[test]
fn a_released_jar_upgraded_before_it_fills_keeps_every_byte() {
    let (released, _) = released_jar();
    let (mut jar, dir) = acknowledged_inside_an_event(released, 8189);
    let mut owner = next_owner(&mut jar);
    let target = jar.next_binary();
    upgrade_into(&mut owner, &target).expect("the upgrade");
    drop(owner);
    drop(next_owner(&mut jar));
    fills(&jar, dir.path());
    let owner = next_owner(&mut jar);
    has_every_byte(&mut jar, owner);
}

/// A released jar that stands full, its owner's place inside its first event
/// and none of it dropped yet, upgraded to this build as it stands: it has every
/// byte for the next owner, and still has once that one has acknowledged more of
/// the event and gone, and the ring has filled again.
#[test]
fn a_full_released_jar_upgraded_as_it_stands_keeps_every_byte() {
    // So little of the event read that a full ring still holds it whole.
    const FIRST: u64 = 1001;
    let (released, _) = released_jar();
    let (mut jar, dir) = acknowledged_inside_an_event(released, FIRST);
    drop(next_owner(&mut jar));
    // Full to a jar that waits, and still short of a ring that must drop some.
    std::fs::write(dir.path().join("go"), "").expect("let the program print");
    has_printed(&jar, FIRST + RING - 8_192 + 1);
    assert_eq!(holds_from(&jar), 0, "premise: the first event is whole");
    let mut owner = next_owner(&mut jar);
    let target = jar.next_binary();
    upgrade_into(&mut owner, &target).expect("the upgrade");
    assert!(runs(&jar, &target), "the jar runs this build's image");
    owner.send(&Msg::Replay { from: FIRST }).expect("replay");
    owner.until("the unread output", |m, _| match m {
        Msg::Output { offset, .. } => {
            assert_eq!(*offset, FIRST, "no hole");
            true
        }
        Msg::Gap { .. } => panic!("{m:?}"),
        _ => false,
    });
    acknowledges(owner, 8189);
    drop(next_owner(&mut jar));
    fills(&jar, dir.path());
    assert_eq!(holds_from(&jar), 8189, "only the read part went");
    let owner = next_owner(&mut jar);
    has_every_byte(&mut jar, owner);
}

/// A blob of a later version than the released jar reads: a jar built to
/// differ (blob version 2) asks to upgrade into it, is refused with reason 6,
/// and runs on, its program still answering.
#[test]
#[ignore = "needs SPYC_JAR_DIFFER_BIN: `make test-jar-differ`"]
fn a_released_jar_as_the_upgrade_target_refuses_a_later_blob_and_the_jar_runs_on() {
    let (released, _) = released_jar();
    let differ = PathBuf::from(
        std::env::var_os(DIFFER_BIN).expect("SPYC_JAR_DIFFER_BIN names a jar built to differ"),
    );
    let mut jar = OldJar::start_from(
        differ.clone(),
        false,
        &[],
        &test_programs::echoes_lines_quietly(),
    );
    let mut owner = jar.owner();
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    echoes(&mut owner, "one");
    let (pid, program) = (field(&jar, "pid"), field(&jar, "program_pid"));
    let target = jar.copy_of(&released);
    match upgrade_into(&mut owner, &target) {
        Err((reason, _)) if reason == reason::UPGRADE_REJECTED => {}
        other => panic!("a later blob is rejected (reason 6), not {other:?}"),
    }
    echoes(&mut owner, "two");
    assert_eq!(field(&jar, "pid"), pid, "the same jar");
    assert_eq!(field(&jar, "program_pid"), program, "the same program");
    assert!(runs(&jar, &differ), "the jar runs its own image still");
    end(&mut jar, &mut owner);
}
