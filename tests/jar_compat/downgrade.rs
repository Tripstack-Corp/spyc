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
