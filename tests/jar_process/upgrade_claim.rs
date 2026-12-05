//! #1721: every way out of an upgrade gives its claim back, or the jar is
//! held. A released jar can't be replaced while its program runs, and the
//! upgrade is its only way out: a claim left set answers every later request
//! "already under way" (reason 5) for the jar's life, and a jar left parked
//! serves nothing for good.
//!
//! The upgrade analysis's 19 states, each with the test that puts a jar
//! there and shows it askable again, or held:
//!
//! | State | Test |
//! |---|---|
//! | S1 the program not started | `upgrade_states::s01_a_jar_asked_before_its_program_starts_upgrades_once_it_has` |
//! | S2 held | `contain::a_new_image_that_cant_decode_the_blob_holds_the_program` and its neighbours |
//! | S3 the token lost | `upgrade_states::s03_a_jar_found_by_a_lookup_names_itself_and_its_program` |
//! | S4 a path that isn't UTF-8 | `paths::a_jar_whose_program_runs_in_a_directory_that_isnt_utf8_upgrades` and `a_jar_whose_socket_is_in_a_directory_that_isnt_utf8_upgrades` (Linux) |
//! | S5 a blob that only grows | `upgrade_states::s05_the_owners_pairs_are_bounded`, `s05_the_snapshots_kept_are_bounded` |
//! | S6 input the program never reads | `jar_process::a_paste_the_program_never_reads_does_not_block_its_owner` |
//! | S7 more than 200 connections | `upgrade_states::s07_a_handover_carries_200_connections_and_no_more` |
//! | S8 an owner stopped mid-frame | `ownership::an_owner_paused_mid_frame_makes_an_upgrade_busy` |
//! | S9 a validator or holder that leaves its group | the three `s09_` tests below |
//! | S10 a validator's child that leaves its group | `upgrade_states::s10_a_validators_child_that_leaves_its_group_leaks_no_thread` |
//! | S11 a slow new image | `timers::a_new_image_slower_than_the_holders_old_limit_keeps_every_connection` |
//! | S12 after a failed `exec` | `upgrade_states::s12_a_jar_whose_exec_failed_upgrades_after` |
//! | S13 a jar with no store | `jar_process::a_jar_upgrades_again_after_an_upgrade` |
//! | S14 spyc's policy | `app::jar_upgrades::tests::a_refused_upgrade_stops_this_session_only` |
//! | S15 parked | `jar_attach::a_client_back_while_its_jar_is_parked_attaches_once_the_park_ends` |
//! | S16 a panic in the upgrade | `s16_a_panic_in_the_upgrade_gives_its_claim_back` below |
//! | S17 a park and its wakeups, again and again | `upgrade_states::s17_a_jar_parked_and_unparked_again_and_again_still_upgrades` |
//! | S18 an ended program | `upgrade_states::s18_a_jar_whose_program_has_ended_upgrades` |
//! | S19 a second request | `upgrade_states::s19_a_second_request_is_busy_and_the_first_goes_ahead` |
//!
//! S11's slow image is contained; one that hangs before it takes its
//! descriptors runs after the `exec`, in the new binary, where no code of a
//! version-1 jar runs.

use std::path::Path;

use spyc_jar::proto::reason;

use super::timers::{counting, on_call};
use super::upgrade::{assert_program_survives, count_on, jar_script, upgrade_answer};
use super::*;

/// Processes a test's binary moved out of every group the jar ends, each
/// pid in a file: killed when the test ends, however it ends.
pub struct Strays(pub Vec<PathBuf>);

impl Drop for Strays {
    fn drop(&mut self) {
        for file in &self.0 {
            for pid in std::fs::read_to_string(file).unwrap_or_default().lines() {
                if let Some(pid) = pid
                    .trim()
                    .parse::<i32>()
                    .ok()
                    .and_then(rustix::process::Pid::from_raw)
                {
                    let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
                }
            }
        }
    }
}

/// A shell step that moves itself into the jar's own process group (its
/// parent's, which leads its session), out of the one the jar ends, writes
/// its pid to `pid` and its new group to `left`, and sleeps an hour. A
/// validator or holder can't call `setsid`: it leads a group of its own.
fn leaves_its_group(pid: &Path, left: &Path) -> String {
    format!(
        "echo $$ > {pid}; exec perl -e 'setpgrp(0, getppid()) or die \"setpgrp: $!\"; open(my $f, \">\", $ARGV[0]) or die; print $f getpgrp(); close $f; sleep 3600' {left}",
        pid = pid.display(),
        left = left.display()
    )
}

/// The premise of an `s09_` test: the step in [`leaves_its_group`] left its
/// group for the jar's.
fn assert_left_for(jar: &Jar, left: &Path) {
    eventually("the binary to leave its process group", || left.exists());
    let group = std::fs::read_to_string(left).expect("its group");
    assert_eq!(
        group.trim(),
        jar.process.id().to_string(),
        "premise: it moved into the jar's group"
    );
}

/// The answer to an upgrade that must come within the bound the jar
/// promises, and be busy (reason 5): the jar gave its claim back.
fn assert_busy(answer: Option<&Msg>, what: &str) {
    assert!(
        matches!(
            answer,
            Some(Msg::Refused {
                reason: reason::UPGRADE_BUSY,
                ..
            })
        ),
        "{what}: the jar answers busy within {UPGRADE_AT_MOST:?}, its claim given back: {answer:?}"
    );
}

/// S9, the first validation: a validator that leaves the process group the
/// jar ends, and runs on past the deadline, is ended all the same, and the
/// upgrade is busy. The jar ended only the group and then waited on the
/// validator with no limit, its upgrade claimed for good: every later
/// request heard "already under way" for the jar's life.
#[test]
#[ignore = "red until #1721: the jar waits with no limit on a validator out of its group"]
fn s09_a_validator_that_leaves_its_group_cannot_keep_the_upgrade_claimed() {
    let (mut jar, mut owner, mut seen) = counting();
    let pid = jar.dir.path().join("validator.pid");
    let left = jar.dir.path().join("validator.left");
    let _strays = Strays(vec![pid.clone()]);
    let leaving = jar_script(
        jar.dir.path(),
        "jar-leaving",
        &format!("validate-handover) {};;", leaves_its_group(&pid, &left)),
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &leaving, UPGRADE_AT_MOST);
    assert_left_for(&jar, &left);
    assert_busy(answer.as_ref(), "a validator out of its group");
    count_on(&mut owner, &mut seen, 20, "after the busy refusal");
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "asked again, the upgrade goes through: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a validator out of its group");
}

/// S9, the parked validation: the same validator on its second call, with
/// the jar parked. The jar stayed parked for good: its program unserved,
/// nothing answered.
#[test]
#[ignore = "red until #1721: the jar waits with no limit on a validator out of its group"]
fn s09_a_parked_validator_that_leaves_its_group_cannot_hold_the_jar_parked() {
    let (mut jar, mut owner, mut seen) = counting();
    let calls = jar.dir.path().join("validations");
    let pid = jar.dir.path().join("validator.pid");
    let left = jar.dir.path().join("validator.left");
    let _strays = Strays(vec![pid.clone()]);
    let leaving = jar_script(
        jar.dir.path(),
        "jar-leaving-parked",
        &format!(
            "validate-handover) {};;",
            on_call(&calls, 2, &leaves_its_group(&pid, &left))
        ),
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &leaving, UPGRADE_AT_MOST);
    assert_left_for(&jar, &left);
    assert_busy(answer.as_ref(), "a parked validator out of its group");
    count_on(&mut owner, &mut seen, 20, "after the busy refusal");
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "asked again, the upgrade goes through: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a parked validator out of its group");
}

/// S9, the holder: one that leaves its group and never answers. The jar
/// ended only the group and waited on the holder with no limit, parked for
/// good.
#[test]
#[ignore = "red until #1721: the jar waits with no limit on a holder out of its group"]
fn s09_a_holder_that_leaves_its_group_cannot_hold_the_jar_parked() {
    let (mut jar, mut owner, mut seen) = counting();
    let pid = jar.dir.path().join("holder.pid");
    let left = jar.dir.path().join("holder.left");
    let _strays = Strays(vec![pid.clone()]);
    let leaving = jar_script(
        jar.dir.path(),
        "jar-leaving-holder",
        &format!("hold-handover) {};;", leaves_its_group(&pid, &left)),
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &leaving, UPGRADE_AT_MOST);
    assert_left_for(&jar, &left);
    assert_busy(answer.as_ref(), "a holder out of its group");
    count_on(&mut owner, &mut seen, 20, "after the busy refusal");
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "asked again, the upgrade goes through: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a holder out of its group");
}

/// S16: a panic in the upgrade's own thread (a debug build's
/// `SPYC_JAR_PANIC=jar-upgrade`, a fault point in `run_upgrade`) passes the
/// claim's one release point like any other way out: the requester hears a
/// refusal, the program runs on, and the next request is answered, not
/// "already under way". Without the fault point the upgrade simply happens;
/// a jar thread's panic ends the jar today (SPYC-TRAP
/// `jar-panic-ends-the-jar`), which loses the program.
#[test]
#[ignore = "red until #1721: no fault point in the upgrade's thread, and its panic ends the jar"]
fn s16_a_panic_in_the_upgrade_gives_its_claim_back() {
    let panic: &std::path::Path = "jar-upgrade".as_ref();
    let mut jar = Jar::start_env(&[("SPYC_JAR_PANIC", panic)], &[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let next = next_binary(jar.dir.path());
    for round in 1..=2 {
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
        let contained = matches!(
            &answer,
            Some(Msg::Refused { why, .. }) if why.contains("panic") && !why.contains("already under way")
        );
        assert!(
            contained,
            "round {round}: the upgrade's panic is refused, its claim given back: {answer:?}"
        );
        count_on(&mut owner, &mut seen, 20, "after the panic's refusal");
    }
    assert_program_survives(&mut jar, owner, "a panic in the upgrade");
}
