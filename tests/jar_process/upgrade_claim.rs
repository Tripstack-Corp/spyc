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

use super::pause_points::Pause;
use super::timers::{counting, counting_in, on_call};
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

/// The binary whose pid is in `pid`, which left its group, is ended: the jar
/// kills its pid, not only the group it left. Not ended, it runs on, a
/// stranger the jar can no longer reach.
fn assert_ended(pid: &Path, what: &str) {
    let pid: u32 = std::fs::read_to_string(pid)
        .expect("its pid")
        .trim()
        .parse()
        .expect("a pid");
    let mut patience = Patience::new("the binary that left its group to be ended");
    while running(pid) {
        patience.tick(|| format!("{what}: pid {pid} runs on"));
        std::thread::sleep(Duration::from_millis(50));
    }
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
/// jar ends, and runs on past the deadline (this jar keeps it), is ended all
/// the same, and the upgrade is busy. The jar ended only the group and then waited on the
/// validator with no limit, its upgrade claimed for good: every later
/// request heard "already under way" for the jar's life.
#[test]
fn s09_a_validator_that_leaves_its_group_cannot_keep_the_upgrade_claimed() {
    let (mut jar, mut owner, mut seen) =
        counting_in(Jar::start_env(&[first_validation_limit()], &[], &counter()));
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
    assert_ended(&pid, "a validator out of its group");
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
    assert_ended(&pid, "a parked validator out of its group");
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
    assert_ended(&pid, "a holder out of its group");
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
        assert_panicked(answer.as_ref(), &format!("round {round}"));
        count_on(&mut owner, &mut seen, 20, "after the panic's refusal");
    }
    assert_program_survives(&mut jar, owner, "a panic in the upgrade");
}

/// An upgrade's panic, as the requester hears it: failed (7), saying so.
fn assert_panicked(answer: Option<&Msg>, what: &str) {
    assert!(
        matches!(
            answer,
            Some(Msg::Refused { reason: reason::UPGRADE_FAILED, why }) if why.contains("panicked")
        ),
        "{what}: the panic is refused as failed: {answer:?}"
    );
}

/// Refuter round 1 on #1721: a holder whose socket closes before its
/// deadline and that hasn't gone by then ran out of its deadline, and the
/// upgrade is busy (5), as for one that never answers. Its status was read
/// only until the deadline, so a holder that exits 71 (the machine's
/// shortage) a moment after it was answered failed (7), and spyc stops
/// upgrading for the session on a 7.
#[test]
fn a_holder_still_running_at_its_deadline_is_busy_though_its_socket_closed() {
    let (mut jar, mut owner, mut seen) = counting();
    let pid = jar.dir.path().join("holder.pid");
    let _strays = Strays(vec![pid.clone()]);
    let late = jar_script(
        jar.dir.path(),
        "jar-late-71",
        &format!(
            "hold-handover) echo $$ > {}; exec 0<&-; sleep 6; exit 71;;",
            pid.display()
        ),
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &late, UPGRADE_AT_MOST);
    assert_busy(answer.as_ref(), "a holder still running at its deadline");
    count_on(&mut owner, &mut seen, 20, "after the busy refusal");
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "asked again, the upgrade goes through: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a holder late with its 71");
}

/// Hold a debug build's pause point `name` of the jar `pause` serves until
/// the returned end is dropped. Opened to read and write, so it never
/// waits, even for a jar that never reaches the point.
fn holding(pause: &Pause, name: &str) -> std::fs::File {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(pause.dir.path().join(name))
        .expect("the pause's FIFO")
}

/// A jar running [`counter`] with `pause`'s points, its owner having seen
/// the count start.
fn counting_paused(pause: &Pause) -> (Jar, Client, Seen) {
    let mut jar = Jar::start_env(&pause.env(), &[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    (jar, owner, seen)
}

/// Refuter round 1 on #1721, every wait in the old image bounded: a step
/// that never finishes, as on a file system that hangs, held here at its
/// debug pause point `point`, is busy by `what`'s deadline, its claim given
/// back and the program served. Let go, the next request upgrades.
fn a_step_that_never_finishes_is_busy(point: &str, what: &str) {
    let pause = Pause::new(&[point]);
    let (mut jar, mut owner, mut seen) = counting_paused(&pause);
    let held = holding(&pause, point);
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert_busy(answer.as_ref(), what);
    // The owner's ruling on a hung mount: the jar's record says what the
    // upgrade gave up waiting on, a note, as the jar runs on (#1792).
    let record = std::fs::read_to_string(spyc_jar::record::path(&jar.socket)).unwrap_or_default();
    assert!(
        noted_only(&record, "gave up waiting on"),
        "{what}: the record says what it waits on, as a note: {record:?}"
    );
    drop(held);
    count_on(&mut owner, &mut seen, 20, "after the busy refusal");
    // Busy until the step let go has ended: then the upgrade goes through.
    let mut patience = Patience::new("the step let go to end and the next request to upgrade");
    loop {
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
        if matches!(answer, Some(Msg::Upgraded { .. })) {
            break;
        }
        assert_busy(answer.as_ref(), what);
        patience.tick(String::new);
    }
    // Upgrades are busy until the step has ended and its end is written.
    let record = std::fs::read_to_string(spyc_jar::record::path(&jar.socket)).unwrap_or_default();
    assert!(
        noted_only(&record, "has finished; upgrades may run again"),
        "{what}: the record says the step has finished, as a note: {record:?}"
    );
    assert_program_survives(&mut jar, owner, what);
}

/// Whether `record`, a jar's record, has a line holding `what` marked a
/// note, and no line marked a failure: the jar ran on (#1792).
fn noted_only(record: &str, what: &str) -> bool {
    use super::record::marked_kind;
    record
        .lines()
        .any(|l| l.contains(what) && marked_kind(l) == Some("note"))
        && record.lines().all(|l| marked_kind(l) != Some("failure"))
}

/// The copy of the new binary into the jar's store, or beside its socket,
/// shares the first validation's deadline.
#[test]
fn a_copy_that_never_finishes_is_busy() {
    a_step_that_never_finishes_is_busy("upgrade-copying", "a copy that never finishes");
}

/// The validator's start is inside its validation's deadline.
#[test]
fn a_validator_that_never_starts_is_busy() {
    a_step_that_never_finishes_is_busy("validator-starting", "a validator that never starts");
}

/// #1780: a validator that doesn't start in time is the check run late: busy,
/// saying the check didn't finish in time, that the jar runs on and that the
/// upgrade can be tried again, and naming no binary.
#[test]
fn a_validator_that_never_starts_says_the_check_was_late() {
    let point = "validator-starting";
    let pause = Pause::new(&[point]);
    let (mut jar, mut owner, mut seen) = counting_paused(&pause);
    let held = holding(&pause, point);
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    let Some(Msg::Refused { reason, why }) = &answer else {
        panic!("a validator that never starts: refused: {answer:?}");
    };
    assert_eq!(*reason, reason::UPGRADE_BUSY, "busy: {why}");
    let dir = jar.dir.path().display().to_string();
    assert!(
        !why.contains(&dir) && !why.contains("validate-handover"),
        "names no binary: {why}"
    );
    assert!(
        ["didn't finish in time", "runs on", "tried again"]
            .iter()
            .all(|said| why.contains(said)),
        "the check didn't finish in time, the jar runs on, and the upgrade can be tried again: {why}"
    );
    drop(held);
    assert_program_survives(&mut jar, owner, "a validator that never starts");
}

/// The holder's start is inside its deadline to answer.
#[test]
fn a_holder_that_never_starts_is_busy() {
    a_step_that_never_finishes_is_busy("holder-starting", "a holder that never starts");
}

/// Refuter round 2 on #1721: a step given up on still runs (here a copy held
/// at its pause point, as a hung file system would hold it), so the next
/// request is busy at once, and starts no thread of its own: requests asked
/// again and again can't leave a thread each behind. Once the step ends,
/// the next request upgrades.
#[test]
fn a_step_still_running_from_an_earlier_request_keeps_the_next_busy() {
    let pause = Pause::new(&["upgrade-copying"]);
    let (mut jar, mut owner, mut seen) = counting_paused(&pause);
    let held = holding(&pause, "upgrade-copying");
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert_busy(answer.as_ref(), "a copy that never finishes");
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert_busy(answer.as_ref(), "a request while the copy still hangs");
    drop(held);
    let mut patience = Patience::new("the held copy to end and the next request to upgrade");
    loop {
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
        if matches!(answer, Some(Msg::Upgraded { .. })) {
            break;
        }
        assert_busy(answer.as_ref(), "a request as the held copy ends");
        patience.tick(String::new);
    }
    assert_program_survives(&mut jar, owner, "a copy that hung, then ended");
}

/// Refuter round 2 on #1721: removing a refused upgrade's copy, which a
/// file system that hangs can hold (here at a debug pause point), comes
/// after the answer and the claim's release: the requester hears the
/// refusal, and the next request runs.
#[test]
fn a_copy_whose_removal_hangs_holds_neither_the_answer_nor_the_claim() {
    let pause = Pause::new(&["copy-removing"]);
    let (mut jar, mut owner, mut seen) = counting_paused(&pause);
    let held = holding(&pause, "copy-removing");
    let refusing = jar_script(
        jar.dir.path(),
        "jar-refusing",
        "validate-handover) exit 1;;",
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &refusing, UPGRADE_AT_MOST);
    assert!(
        matches!(
            answer,
            Some(Msg::Refused {
                reason: reason::UPGRADE_REJECTED,
                ..
            })
        ),
        "the refusal comes while the copy's removal hangs: {answer:?}"
    );
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "the next request runs: {answer:?}"
    );
    drop(held);
    assert_program_survives(&mut jar, owner, "a copy whose removal hung");
}

/// The upgrade's steps a panic is tried at: each a debug build's fault
/// point (`SPYC_JAR_PANIC_AT`), on the upgrade's own thread or one it
/// starts. `validating#2` is the second time the point is reached: the
/// parked validation's.
const PANIC_POINTS: [&str; 9] = [
    "upgrade-copying",
    "validator-starting",
    "validating",
    "validating#2",
    "upgrade-validated",
    "upgrade-rang",
    "upgrade-parked",
    "holder-starting",
    "upgrade-held",
];

/// The owner's ruling on S16 (#1721): a panic in an upgrade's own threads is
/// written to the jar's record and refused, the validator and holder it ran
/// are ended, the program runs on, and the next request upgrades. A jar
/// thread's panic ended the jar, the program with it. Refuter round 3: a
/// panic has one answer wherever it is, failed (7), which spyc doesn't ask
/// again; one in a step on a thread of its own was busy (5), "no thread".
#[test]
fn a_panic_at_any_upgrade_step_is_refused_and_the_jar_runs_on() {
    for point in PANIC_POINTS {
        let at: &std::path::Path = point.as_ref();
        let mut jar = Jar::start_env(&[("SPYC_JAR_PANIC_AT", at)], &[], &counter());
        let mut owner = jar.connect(Role::Owner);
        owner.send(&Msg::Replay { from: 0 }).expect("replay");
        let mut seen = read_while_it_comes(&mut owner, true, |s| {
            counts(s).last().is_some_and(|n| *n >= 5)
        });
        let pids = jar.dir.path().join("children.pid");
        let _strays = Strays(vec![pids.clone()]);
        let watched = jar_script(
            jar.dir.path(),
            "jar-watched",
            &format!(
                "validate-handover|hold-handover) echo $$ >> {};;",
                pids.display()
            ),
        );
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &watched, UPGRADE_AT_MOST);
        assert_panicked(answer.as_ref(), point);
        let name = point.split('#').next().unwrap_or(point);
        let record = spyc_jar::record::path(&jar.socket);
        eventually(&format!("{point}: the panic in the jar's record"), || {
            std::fs::read_to_string(&record).is_ok_and(|r| r.contains(name))
        });
        let text = std::fs::read_to_string(&record).unwrap_or_default();
        assert!(
            noted_only(&text, name),
            "{point}: the panic is a note in the jar's record: {text:?}"
        );
        for pid in std::fs::read_to_string(&pids).unwrap_or_default().lines() {
            let pid: u32 = pid.trim().parse().expect("a pid");
            eventually(&format!("{point}: its child {pid} to be ended"), || {
                !running(pid)
            });
        }
        count_on(&mut owner, &mut seen, 20, "after the panic");
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &watched, UPGRADE_AT_MOST);
        assert!(
            matches!(answer, Some(Msg::Upgraded { .. })),
            "{point}: asked again, the upgrade goes through: {answer:?}"
        );
        assert_program_survives(&mut jar, owner, point);
    }
}

/// Refuter round 3: a panic removing a refused upgrade's copy, after the
/// answer, is written down, and the jar runs on: the next request upgrades.
#[test]
fn a_panic_removing_a_copy_leaves_the_jar_running() {
    let at: &std::path::Path = "copy-removing".as_ref();
    let mut jar = Jar::start_env(&[("SPYC_JAR_PANIC_AT", at)], &[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let refusing = jar_script(
        jar.dir.path(),
        "jar-refusing",
        "validate-handover) exit 1;;",
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &refusing, UPGRADE_AT_MOST);
    assert!(
        matches!(
            answer,
            Some(Msg::Refused {
                reason: reason::UPGRADE_REJECTED,
                ..
            })
        ),
        "the refusal comes first: {answer:?}"
    );
    let record = spyc_jar::record::path(&jar.socket);
    eventually("the panic in the jar's record", || {
        std::fs::read_to_string(&record).is_ok_and(|r| r.contains("copy-removing"))
    });
    count_on(&mut owner, &mut seen, 20, "after the panic");
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "asked again, the upgrade goes through: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a panic removing a copy");
}

/// Refuter round 3: a step given up on (a copy held at its pause point, as
/// a hung file system would hold it) that panics once let go
/// (`upgrade-copied`), or whose clean-up panics (`step-landed`), is written
/// down as `said`, and upgrades run again. A panic in the clean-up left
/// every later request busy for the jar's life, and one in the step left
/// the record without the step's end.
fn a_step_given_up_on_panics(at: &str, said: &str) {
    let pause = Pause::new(&["upgrade-copying"]);
    let [paused, dir] = pause.env();
    let mut jar = Jar::start_env(
        &[paused, dir, ("SPYC_JAR_PANIC_AT", at.as_ref())],
        &[],
        &counter(),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let held = holding(&pause, "upgrade-copying");
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert_busy(answer.as_ref(), at);
    drop(held);
    let record = spyc_jar::record::path(&jar.socket);
    eventually(&format!("{at}: the record says {said:?}"), || {
        std::fs::read_to_string(&record).is_ok_and(|r| r.contains(said))
    });
    count_on(&mut owner, &mut seen, 20, "after the panic");
    let mut patience = Patience::new("the next request to upgrade after the panic");
    loop {
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
        if matches!(answer, Some(Msg::Upgraded { .. })) {
            break;
        }
        assert_busy(answer.as_ref(), at);
        patience.tick(|| format!("{at}: still busy"));
    }
    assert_program_survives(&mut jar, owner, at);
}

#[test]
fn a_step_given_up_on_that_panics_is_written_down() {
    a_step_given_up_on_panics(
        "upgrade-copied",
        "which an upgrade gave up waiting on, panicked",
    );
}

#[test]
fn a_panic_after_a_step_given_up_on_lets_upgrades_run_again() {
    a_step_given_up_on_panics("step-landed", "step-landed");
}

/// #1940: a holder that closes its socket before the jar waits for its answer
/// is refused as one that gave no answer, in the words the closed socket gives:
/// macOS refuses the jar a timeout on that socket, with `EINVAL`, and "Invalid
/// argument" says nothing of the holder. The jar is held at `holder-told` until
/// the holder has closed, and `SPYC_JAR_TIMEOUT_FAULT` refuses the timeout on
/// Linux too.
#[test]
fn a_holder_that_closed_before_its_answer_is_waited_for_is_named_as_gone() {
    // The second is the holder's own, which the jar has no point for.
    let pause = Pause::new(&["holder-told", "holder-close"]);
    let [paused, dir] = pause.env();
    let fault: &std::path::Path = "peer-closed".as_ref();
    let env = [paused, dir, ("SPYC_JAR_TIMEOUT_FAULT", fault)];
    let mut jar = Jar::start_env(&env, &[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let go = pause.dir.path().join("holder-close");
    let closed = jar.dir.path().join("holder.closed");
    let closing = jar_script(
        jar.dir.path(),
        "jar-closing-holder",
        &format!(
            "hold-handover) read -r _ < {}; exec 0<&-; : > {}; exit 3;;",
            go.display(),
            closed.display()
        ),
    );
    let answer = std::thread::scope(|s| {
        s.spawn(|| {
            let told = pause.reached("holder-told");
            std::fs::write(&go, "\n").expect("let the holder close");
            eventually("the holder to close its socket", || closed.exists());
            drop(told);
        });
        upgrade_answer(&mut owner, &mut seen, &closing, UPGRADE_AT_MOST).0
    });
    let Some(Msg::Refused { reason, why }) = &answer else {
        panic!("a holder that closed unanswered is refused: {answer:?}");
    };
    assert_eq!(*reason, reason::UPGRADE_FAILED, "{why}");
    assert!(
        why.contains("no word from the holder") && !why.contains("Invalid argument"),
        "{why}"
    );
    count_on(&mut owner, &mut seen, 20, "after the refusal");
    assert_program_survives(&mut jar, owner, "a holder that closed unanswered");
}

/// Refuter round 3: a holder is ended with its group from its start on. A
/// panic after the sockets are sent to it, before it has answered
/// (`holder-answering`), ends it: one that never reads its end held the
/// jar's sockets until it chose to go. The jar is held at `holder-started`,
/// the holder running and the sockets not yet sent, until the holder has
/// written its pid, which it may do before the jar is there: the test lets
/// go only once its open of the point's FIFO has returned, which says the
/// jar is there. Let go before, the jar waited at the point for good.
#[test]
fn a_panic_before_the_holder_answers_ends_it() {
    let pause = Pause::new(&["holder-started"]);
    let [paused, dir] = pause.env();
    let at: &std::path::Path = "holder-answering".as_ref();
    let mut jar = Jar::start_env(&[paused, dir, ("SPYC_JAR_PANIC_AT", at)], &[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let pids = jar.dir.path().join("holder.pid");
    let _strays = Strays(vec![pids.clone()]);
    let deaf = jar_script(
        jar.dir.path(),
        "jar-deaf-holder",
        &format!(
            "hold-handover) echo $$ >> {}; exec sleep 600;;",
            pids.display()
        ),
    );
    let answer = std::thread::scope(|s| {
        let let_go = s.spawn(|| {
            let started = pause.reached("holder-started");
            eventually("the holder's pid", || {
                std::fs::read_to_string(&pids).is_ok_and(|p| p.ends_with('\n'))
            });
            drop(started);
        });
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &deaf, UPGRADE_AT_MOST);
        let_go.join().expect("the thread that lets the jar go");
        answer
    });
    assert_panicked(answer.as_ref(), "holder-answering");
    let holder = std::fs::read_to_string(&pids).expect("the holder's pid");
    let holder: u32 = holder.trim().parse().expect("a pid");
    eventually("the holder to be ended", || !running(holder));
    count_on(&mut owner, &mut seen, 20, "after the panic");
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "asked again, the upgrade goes through: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a panic before the holder answered");
}

/// Refuter round 3 on the sweep: a panic unwinds through an upgrade whose
/// copy's removal a file system that hangs holds (here at its pause point).
/// The claim goes first, the jar unparked, and the panic is answered; the
/// removal holds a thread of its own. Before, the removal ran first and
/// held the jar parked, its program unserved, until the mount came back.
#[test]
fn a_panic_whose_copy_removal_hangs_is_answered_and_the_jar_runs_on() {
    let pause = Pause::new(&["copy-removing"]);
    let [paused, dir] = pause.env();
    let at: &std::path::Path = "upgrade-parked".as_ref();
    let mut jar = Jar::start_env(&[paused, dir, ("SPYC_JAR_PANIC_AT", at)], &[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let held = holding(&pause, "copy-removing");
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert_panicked(answer.as_ref(), "upgrade-parked");
    count_on(&mut owner, &mut seen, 20, "while the copy's removal hangs");
    drop(held);
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "asked again, the upgrade goes through: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a panic whose copy's removal hung");
}
