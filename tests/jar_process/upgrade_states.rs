//! #1723: the upgrade analysis's suggested tests. Each puts a jar in one of
//! its upgrade's states and shows it can be asked again, or held: a released
//! jar that can't be upgraded is stuck for good. `upgrade_claim`'s module
//! doc maps all 19 states to their tests.

use spyc_jar::proto::reason;

use super::pause_points::Pause;
use super::timers::{counting, counting_in, on_call};
use super::upgrade::{assert_program_survives, count_on, held_until, jar_script, upgrade_answer};
use super::*;
use crate::fork_lock::Fork;

/// The reason in a refusal, or `None` for anything else.
fn reason_of(answer: Option<&Msg>) -> Option<u16> {
    match answer {
        Some(Msg::Refused { reason, .. }) => Some(*reason),
        _ => None,
    }
}

/// Whether `answer` is an upgrade done.
fn upgraded(answer: Option<&Msg>) -> bool {
    matches!(answer, Some(Msg::Upgraded { .. }))
}

/// S1: asked before its program starts (decision M's hold), a jar is busy
/// and copies or runs nothing; once its first owner has started the
/// program, the next request upgrades it.
#[test]
fn s01_a_jar_asked_before_its_program_starts_upgrades_once_it_has() {
    let mut jar = Jar::holding(600_000, &[], &counter());
    let mut reader = jar.connect(Role::Reader);
    let next = next_binary(jar.dir.path());
    let mut seen = Seen::default();
    let (answer, _) = upgrade_answer(&mut reader, &mut seen, &next, UPGRADE_AT_MOST);
    assert_eq!(
        reason_of(answer.as_ref()),
        Some(reason::UPGRADE_BUSY),
        "busy before the program starts: {answer:?}"
    );
    let mut owner = jar.connect(Role::Owner);
    eventually("the program to start", || {
        described(&jar, "program_pid") != "0"
    });
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert!(upgraded(answer.as_ref()), "{answer:?}");
    assert_program_survives(&mut jar, owner, "an upgrade after the hold");
}

/// S3: a jar whose token is lost can still be found and ended: a lookup's
/// description names the jar's pid and its program's, before an upgrade and
/// after. The jar itself stays askable by whoever holds the token.
#[test]
fn s03_a_jar_found_by_a_lookup_names_itself_and_its_program() {
    let mut jar = Jar::start(&[], &counter());
    let mut owner = jar.connect(Role::Owner);
    let program = jar.program.expect("the program's pid").to_string();
    let pid = jar.process.id().to_string();
    assert_eq!(described(&jar, "pid"), pid);
    assert_eq!(described(&jar, "program_pid"), program);
    upgrade(&jar, &mut owner).expect("the token's holder upgrades it");
    assert_eq!(described(&jar, "pid"), pid, "after the upgrade");
    assert_eq!(described(&jar, "program_pid"), program, "after the upgrade");
}

/// The total of what `send` gave the jar that it kept, until it refused
/// one: the answer to a ping after each tells which.
fn kept_until_refused(owner: &mut Client, budget: u64, send: impl Fn(u64) -> Msg) -> u64 {
    let mut kept = 0;
    for i in 0..budget {
        owner.send(&send(i)).expect("send");
        owner.send(&Msg::Ping { n: i }).expect("ping");
        let answer = recv_matching(owner, |m| {
            matches!(m, Msg::Pong { n } if *n == i) || matches!(m, Msg::Refused { .. })
        });
        if matches!(answer, Msg::Refused { .. }) {
            return kept;
        }
        kept += 1;
    }
    kept
}

/// One MiB.
const MIB: usize = 1 << 20;

/// S5, the owner's pairs (#1723, the owner's ruling): `set_info` keys can't
/// be removed and there was no limit on them, so an owner could grow the
/// blob past what any new image reads, and every upgrade after was refused
/// for the jar's life. The jar keeps 256 pairs at most and refuses the next,
/// though a pair it has may still change; the jar upgrades after.
#[test]
fn s05_the_owner_keeps_256_pairs_at_most() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    let kept = kept_until_refused(&mut owner, 300, |i| Msg::SetInfo {
        key: format!("key-{i}"),
        value: "x".into(),
    });
    assert_eq!(kept, 256, "the jar keeps 256 pairs");
    let changed = kept_until_refused(&mut owner, 1, |_| Msg::SetInfo {
        key: "key-0".into(),
        value: "changed".into(),
    });
    assert_eq!(changed, 1, "a pair the jar has may still change");
    upgrade(&jar, &mut owner).expect("the jar upgrades after the refusal");
}

/// S5, the owner's pairs by size: 1 MiB of keys and values at most. Pairs
/// of 64 KiB: 15 fit, the 16th doesn't.
#[test]
fn s05_the_owners_pairs_hold_1_mib_at_most() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    let value = "x".repeat(64 << 10);
    let kept = kept_until_refused(&mut owner, 64, |i| Msg::SetInfo {
        key: format!("key-{i}"),
        value: value.clone(),
    });
    assert_eq!(kept, 15, "1 MiB of pairs at most");
    upgrade(&jar, &mut owner).expect("the jar upgrades after the refusal");
}

/// S5, round 4: `owner_left` and `kitty_owner` are the jar's to set. Set
/// by the owner, they were never counted, so each could hold 16 MiB, and the
/// owner could overwrite the kitty flags' owner that the jar keeps. The
/// owner's set of either is refused.
#[test]
fn s05_the_owner_cant_set_the_jars_own_pairs() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    for key in [spyc_jar::state::OWNER_LEFT, spyc_jar::state::KITTY_OWNER] {
        let kept = kept_until_refused(&mut owner, 1, |_| Msg::SetInfo {
            key: key.into(),
            value: "1".into(),
        });
        assert_eq!(kept, 0, "the owner's {key} is refused");
        // The refused round's pong, read before the next key's round.
        owner.send(&Msg::Ping { n: 99 }).expect("ping");
        recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: 99 }));
    }
    upgrade(&jar, &mut owner).expect("the jar upgrades after the refusals");
}

/// S5, the snapshots: one is kept for each format, and a format can be any
/// u16, so their number had no limit either. The jar keeps twice a frame's
/// worth of snapshots (32 MiB) at most, of any formats, since it never
/// reads one: of 1 MiB each, 32. One of a format it has may still be
/// replaced.
#[test]
fn s05_the_snapshots_kept_hold_32_mib_at_most() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    let snapshot = |format: u64| {
        Msg::StoreSnapshot(Snapshot {
            format: u16::try_from(format).expect("a format"),
            offset: 0,
            rows: 24,
            cols: 80,
            blob: vec![0; MIB],
        })
    };
    let kept = kept_until_refused(&mut owner, 64, |i| snapshot(i + 3));
    assert_eq!(kept, 32, "32 MiB of snapshots at most");
    let replaced = kept_until_refused(&mut owner, 1, |_| snapshot(3));
    assert_eq!(replaced, 1, "a format the jar has may still be replaced");
    upgrade(&jar, &mut owner).expect("the jar upgrades after the refusal");
}

/// Raise this process's open-file limit to `n`, if its hard limit allows,
/// for a test and the jars it starts, which inherit it.
fn allow_open_files(n: u64) {
    use rustix::process::{Resource, getrlimit, setrlimit};
    let mut limit = getrlimit(Resource::Nofile);
    if limit.current.is_some_and(|c| c < n) {
        limit.current = Some(limit.maximum.map_or(n, |m| m.min(n)));
        setrlimit(Resource::Nofile, limit).expect("raise the open-file limit");
    }
}

/// S7: a handover carries at most 200 connections (`handover::MAX_CONNS`),
/// and the jar admits no more than that, one place kept for its owner, so
/// an upgrade's connections always fit (S7(b), #1723). With 199 readers the
/// 200th reader is refused, saying why; an owner is welcomed; and the
/// upgrade carries all 200, each reader hearing it and answered after it.
#[test]
fn s07_the_jar_admits_what_a_handover_carries_its_owner_included() {
    allow_open_files(2048);
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut readers: Vec<Client> = (0..199).map(|_| jar.connect(Role::Reader)).collect();
    let refused = answered_at(&jar.socket, Role::Reader, TOKEN).map(|_| ());
    let full = refused
        .as_ref()
        .err()
        .and_then(|e| e.downcast_ref::<spyc_jar::client::Refusal>())
        .is_some_and(|r| {
            r.reason == reason::UNSPECIFIED
                && r.why.contains("as many connections as an upgrade carries")
        });
    assert!(full, "the 200th reader is refused, saying why: {refused:?}");
    let mut owner = jar.connect(Role::Owner);
    let next = next_binary(jar.dir.path());
    let mut seen = Seen::default();
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert!(
        upgraded(answer.as_ref()),
        "200 connections cross: {answer:?}"
    );
    for (i, reader) in readers.iter_mut().enumerate() {
        let heard = recv_matching(reader, |m| matches!(m, Msg::Upgraded { .. }));
        assert!(matches!(heard, Msg::Upgraded { .. }), "reader {i}");
        reader.send(&Msg::Ping { n: 7 }).expect("ping");
        recv_matching(reader, |m| matches!(m, Msg::Pong { n: 7 }));
    }
}

/// The threads process `pid` runs.
fn threads_of(pid: u32) -> usize {
    if cfg!(target_os = "linux") {
        std::fs::read_dir(format!("/proc/{pid}/task")).map_or(0, Iterator::count)
    } else {
        let out = Command::new(crate::fork_lock::tool("ps"))
            .args(["-M", "-p", &pid.to_string()])
            .fork_output()
            .expect("ps");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .count()
            .saturating_sub(1)
    }
}

/// S10: a validator whose child leaves its group (`setsid`), keeping the
/// validator's output open, and which refuses. The jar answers, and is asked
/// again, but its threads reading that output, and a copy of the blob,
/// lived as long as the child: each refusal leaked more. After three, the
/// jar runs no more threads than before.
#[test]
fn s10_a_validators_child_that_leaves_its_group_leaks_no_thread() {
    let (mut jar, mut owner, mut seen) = counting();
    let pids = jar.dir.path().join("children.pid");
    let _strays = super::upgrade_claim::Strays(vec![pids.clone()]);
    let leaving = jar_script(
        jar.dir.path(),
        "jar-leaving-child",
        &format!(
            "validate-handover) ( exec perl -e 'use POSIX; POSIX::setsid() or die; sleep 3600' ) & echo $! >> {}; exit 1;;",
            pids.display()
        ),
    );
    let before = threads_of(jar.process.id());
    for round in 1..=3 {
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &leaving, UPGRADE_AT_MOST);
        assert_eq!(
            reason_of(answer.as_ref()),
            Some(reason::UPGRADE_REJECTED),
            "round {round}: refused for what it did: {answer:?}"
        );
        count_on(&mut owner, &mut seen, 10, "after the refusal");
    }
    let mut patience = Patience::new("the validations' threads to end");
    let pid = jar.process.id();
    while threads_of(pid) > before {
        patience.tick(|| format!("{} threads, {before} before", threads_of(pid)));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_program_survives(&mut jar, owner, "a validator's child out of its group");
}

/// S12: after an `exec` that failed (the new binary lost its execute bit
/// while it held the sockets), the jar upgrades, and its new image upgrades
/// again: `SIGPIPE` at its default, the signal mask cleared and standard
/// input on `/dev/null` cost it nothing.
#[test]
fn s12_a_jar_whose_exec_failed_upgrades_after() {
    let (mut jar, mut owner, mut seen) = counting();
    let flaky = jar_script(
        jar.dir.path(),
        "jar-flaky",
        "hold-handover) chmod -x \"$0\";;",
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &flaky, UPGRADE_AT_MOST);
    assert_eq!(
        reason_of(answer.as_ref()),
        Some(reason::UPGRADE_FAILED),
        "premise: the exec fails: {answer:?}"
    );
    count_on(&mut owner, &mut seen, 20, "after the failed exec");
    for round in 1..=2 {
        let next = next_binary(jar.dir.path());
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
        assert!(upgraded(answer.as_ref()), "upgrade {round}: {answer:?}");
        count_on(&mut owner, &mut seen, 20, "after the upgrade");
    }
    assert_unbroken(&seen);
    assert_program_survives(&mut jar, owner, "upgrades after a failed exec");
}

/// S17: parked and unparked again and again, by a validator that refuses
/// each parked validation, the jar wakes every thread each time: the
/// program counts on unbroken after each, and the last request upgrades.
#[test]
fn s17_a_jar_parked_and_unparked_again_and_again_still_upgrades() {
    let (mut jar, mut owner, mut seen) = counting();
    let calls = jar.dir.path().join("validations");
    let parked_no = jar_script(
        jar.dir.path(),
        "jar-parked-no",
        &format!(
            "validate-handover) c=$(cat {f} 2>/dev/null || echo 0); c=$((c+1)); echo $c > {f}; [ $((c % 2)) -ne 0 ] || exit 1;;",
            f = calls.display()
        ),
    );
    for round in 1..=5 {
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &parked_no, UPGRADE_AT_MOST);
        assert_eq!(
            reason_of(answer.as_ref()),
            Some(reason::UPGRADE_REJECTED),
            "round {round}: the parked validation refuses: {answer:?}"
        );
        count_on(&mut owner, &mut seen, 10, "after the park");
    }
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert!(upgraded(answer.as_ref()), "{answer:?}");
    assert_unbroken(&seen);
    assert_program_survives(&mut jar, owner, "five parks");
}

/// S18: a capture's program that has ended, its exit kept until an owner
/// collects it (an exit linger of 2^64 - 1). The jar upgrades, the blob
/// carrying the exit; the new image replays the output and the exit, and
/// collecting the exit ends the jar.
#[test]
fn s18_a_jar_whose_program_has_ended_upgrades() {
    let mut jar = Jar::keeping_its_exit(&[], &sh("echo bye"));
    eventually("the program's exit", || !described(&jar, "exit").is_empty());
    let mut reader = jar.connect(Role::Reader);
    upgrade(&jar, &mut reader).expect("a jar whose program has ended upgrades");
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_until(&mut owner, true, |s| {
        s.frames.iter().any(|f| matches!(f, Msg::Exited { .. }))
    });
    assert!(seen.contains("bye"), "the output crossed");
    owner.send(&Msg::AckExit).expect("collect the exit");
    assert!(jar.ended(), "collecting the exit ends the jar");
}

/// S19: a second request while one runs is busy ("already under way"),
/// the first goes ahead, and a third, after it, upgrades the new image.
#[test]
fn s19_a_second_request_is_busy_and_the_first_goes_ahead() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    let mut reader = jar.connect(Role::Reader);
    let began = jar.dir.path().join("began");
    let go = jar.dir.path().join("go");
    let slow = jar_script(
        jar.dir.path(),
        "jar-slow-first",
        &format!(
            "validate-handover) [ -e {began} ] || {{ touch {began}; {held}; }};;",
            began = began.display(),
            held = held_until(&go)
        ),
    );
    owner
        .send(&Msg::Upgrade {
            binary: slow.display().to_string(),
        })
        .expect("upgrade");
    eventually("the first validation to begin", || began.exists());
    let next = next_binary(jar.dir.path());
    let mut seen = Seen::default();
    let (second, _) = upgrade_answer(&mut reader, &mut seen, &next, UPGRADE_AT_MOST);
    assert!(
        matches!(&second, Some(Msg::Refused { reason: reason::UPGRADE_BUSY, why }) if why.contains("already under way")),
        "{second:?}"
    );
    std::fs::write(&go, "").expect("let the first validation go");
    let first = upgrade_answer_pinging(&mut owner, |m| {
        matches!(m, Msg::Upgraded { .. } | Msg::Refused { .. })
    });
    assert!(matches!(first, Msg::Upgraded { .. }), "{first:?}");
    let third = upgrade(&jar, &mut owner);
    assert!(third.is_ok(), "{third:?}");
}

/// The jar's copies, kept beside its socket when it has no store.
fn copies_dir(jar: &Jar) -> PathBuf {
    jar.dir.path().join(spyc_jar::store::COPIES)
}

/// A jar with no store keeps its copies in a `0700` directory beside its
/// socket. One of this user's that someone opened to others is closed again
/// (the owner's ruling on #1723), and the upgrade runs.
#[test]
fn a_copies_directory_others_could_reach_is_closed_and_the_upgrade_runs() {
    use std::os::unix::fs::PermissionsExt;
    let (mut jar, mut owner, mut seen) = counting();
    let copies = copies_dir(&jar);
    std::fs::create_dir(&copies).expect("the copies' directory");
    std::fs::set_permissions(&copies, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert!(upgraded(answer.as_ref()), "{answer:?}");
    let mode = std::fs::metadata(&copies)
        .expect("the copies' directory")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700, "closed to everyone else: {mode:o}");
    assert_program_survives(&mut jar, owner, "a copies directory closed again");
}

/// Refuter round 3: the copies directory is closed through what was
/// checked. Swapped for a link between the check and the close (held at
/// `copies-closing`), the link's target is left as it was, where a close
/// by name followed the link and changed the target's mode.
#[test]
fn a_copies_directory_swapped_for_a_link_as_it_is_closed_leaves_the_target_alone() {
    use std::os::unix::fs::PermissionsExt;
    let pause = super::pause_points::Pause::new(&["copies-closing"]);
    let mut jar = Jar::start_env(&pause.env(), &[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let copies = copies_dir(&jar);
    let elsewhere = jar.dir.path().join("elsewhere");
    for dir in [&copies, &elsewhere] {
        std::fs::create_dir(dir).expect("a directory");
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let fifo = pause.dir.path().join("copies-closing");
    let (swapped, target) = (copies, elsewhere.clone());
    let swap = std::thread::spawn(move || {
        // The open returns once the jar is at the point; closing it lets
        // the jar go.
        let at = std::fs::OpenOptions::new()
            .write(true)
            .open(&fifo)
            .expect("the pause's FIFO");
        std::fs::remove_dir(&swapped).expect("the checked directory goes");
        std::os::unix::fs::symlink(&target, &swapped).expect("a link in its place");
        drop(at);
    });
    let (answer, _) = upgrade_answer(
        &mut owner,
        &mut seen,
        &next_binary(jar.dir.path()),
        UPGRADE_AT_MOST,
    );
    swap.join().expect("the swap");
    let mode = std::fs::metadata(&elsewhere)
        .expect("the link's target")
        .permissions()
        .mode();
    assert_eq!(
        mode & 0o777,
        0o755,
        "the link's target is left alone: {mode:o}; the upgrade: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a copies directory swapped for a link");
}

/// A copies directory the jar can't make its own (here a link, which it
/// never follows) refuses the upgrade (reason 6), naming the folder, and
/// leaves it alone.
#[test]
fn a_copies_directory_that_is_a_link_is_refused_naming_it() {
    let (mut jar, mut owner, mut seen) = counting();
    let copies = copies_dir(&jar);
    let elsewhere = jar.dir.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).expect("a directory");
    std::os::unix::fs::symlink(&elsewhere, &copies).expect("the link");
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    let named = matches!(
        &answer,
        Some(Msg::Refused { reason: reason::UPGRADE_REJECTED, why })
            if why.contains(&copies.display().to_string())
    );
    assert!(named, "refused, naming the folder: {answer:?}");
    assert!(
        copies
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink()),
        "the link is left as it was"
    );
    assert_program_survives(&mut jar, owner, "a copies directory that is a link");
}

/// The proof is the validator's first line, read within its first 4,096
/// bytes (#1722, the frozen text's): a validator that prints anything
/// before it is refused (reason 6) by every version-1 jar.
#[test]
fn a_line_before_the_proof_is_a_refusal() {
    let (mut jar, mut owner, mut seen) = counting();
    let chatty = jar_script(
        jar.dir.path(),
        "jar-chatty",
        "validate-handover) echo hello; exec \"$REAL\" \"$@\";;",
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &chatty, UPGRADE_AT_MOST);
    assert_eq!(
        reason_of(answer.as_ref()),
        Some(reason::UPGRADE_REJECTED),
        "{answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a line before the proof");
}

/// A proof whose three fields lie in the first 4,096 bytes proves, however
/// long the line runs on with fields a later validator adds; three fields
/// past them are no proof (reason 6).
#[test]
fn the_proof_is_read_within_the_first_4096_bytes() {
    let (mut jar, mut owner, mut seen) = counting();
    let past = jar_script(
        jar.dir.path(),
        "jar-proof-past",
        "validate-handover) set -- $(\"$REAL\" validate-handover); printf '%5000s%s %s %s\\n' '' $1 $2 $3; exit 0;;",
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &past, UPGRADE_AT_MOST);
    assert_eq!(
        reason_of(answer.as_ref()),
        Some(reason::UPGRADE_REJECTED),
        "a proof past the first 4,096 bytes: {answer:?}"
    );
    count_on(&mut owner, &mut seen, 10, "after the refusal");
    let long = jar_script(
        jar.dir.path(),
        "jar-proof-long",
        "validate-handover) set -- $(\"$REAL\" validate-handover); printf '%s %s %s %5000s\\n' $1 $2 $3 more; exit 0;;",
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &long, UPGRADE_AT_MOST);
    assert!(
        upgraded(answer.as_ref()),
        "a proof line that runs on past 4,096 bytes: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a long proof line");
}

/// The entries of the copies directory a jar with no store keeps beside
/// its socket, by name.
fn copy_entries(jar: &Jar) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(copies_dir(jar)).map_or_else(
        |_| Vec::new(),
        |d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        },
    );
    names.sort();
    names
}

/// A binary at `name` whose holder exits 71, the machine's shortage (busy),
/// the first time it holds, and that otherwise runs the real jar. `mark`
/// is a comment in it: another mark, another content. Its new image writes
/// the path it was run as ([`ran_entry`]).
fn busy_once(jar: &Jar, name: &str, mark: &str) -> PathBuf {
    let holds = jar.dir.path().join(format!("{name}.holds"));
    let ran = jar.dir.path().join(format!("{name}.ran"));
    jar_script(
        jar.dir.path(),
        name,
        &format!(
            "hold-handover) # {mark}\n{};;\nresume-handover) echo \"$0\" > {};;",
            on_call(&holds, 1, "exit 71"),
            ran.display()
        ),
    )
}

/// The copies-directory entry the new image of [`busy_once`]'s `name` ran
/// from.
fn ran_entry(jar: &Jar, name: &str) -> String {
    let ran = std::fs::read_to_string(jar.dir.path().join(format!("{name}.ran")))
        .expect("the new image says where it ran from");
    std::path::Path::new(ran.trim())
        .parent()
        .and_then(std::path::Path::file_name)
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// A jar with no store, its binary's first upgrade busy: the copy it made
/// is kept, and the single entry of its copies directory is its name.
fn kept_after_busy(
    jar: &Jar,
    owner: &mut Client,
    seen: &mut Seen,
    named: &std::path::Path,
) -> String {
    let (answer, _) = upgrade_answer(owner, seen, named, UPGRADE_AT_MOST);
    assert_eq!(
        reason_of(answer.as_ref()),
        Some(reason::UPGRADE_BUSY),
        "premise: the first upgrade is busy: {answer:?}"
    );
    let kept = copy_entries(jar);
    assert_eq!(kept.len(), 1, "the busy upgrade's copy is kept: {kept:?}");
    kept[0].clone()
}

/// The owner's ruling on refuter round 3's sweep: a jar holds a lock on the
/// copy it keeps after a busy upgrade, so a sweep that may remove only a
/// copy it can lock leaves it, however long it goes untouched.
#[test]
fn a_kept_copy_is_locked_while_the_jar_keeps_it() {
    use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
    let (mut jar, mut owner, mut seen) = counting();
    let named = busy_once(&jar, "jar-busy-once", "locked");
    let kept = kept_after_busy(&jar, &mut owner, &mut seen, &named);
    let entry = open(
        copies_dir(&jar).join(&kept),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .expect("the kept copy's entry");
    let free = flock(&entry, FlockOperation::NonBlockingLockExclusive).is_ok();
    let _ = flock(&entry, FlockOperation::Unlock);
    assert!(
        !free,
        "the kept copy {kept} is locked while the jar keeps it"
    );
    assert_program_survives(&mut jar, owner, "a kept copy locked");
}

/// A jar whose first lock of a copy fails with `fault`
/// (`SPYC_JAR_LOCK_FAULT`), its owner, and what the owner has seen.
fn lock_failing(fault: &str) -> (Jar, Client, Seen) {
    let at: &std::path::Path = fault.as_ref();
    let mut jar = Jar::start_env(&[("SPYC_JAR_LOCK_FAULT", at)], &[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    (jar, owner, seen)
}

/// Whether someone holds a lock on the copy `kept`: no exclusive lock can
/// be had on its entry.
fn copy_locked(jar: &Jar, kept: &str) -> bool {
    use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
    let entry = open(
        copies_dir(jar).join(kept),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .expect("the kept copy's entry");
    let free = flock(&entry, FlockOperation::NonBlockingLockExclusive).is_ok();
    let _ = flock(&entry, FlockOperation::Unlock);
    !free
}

/// An upgrade whose copy fails at `step` (`lock /` or `open /`, what its
/// refusal names) with `fault` (`SPYC_JAR_LOCK_FAULT`), the machine's: it
/// is busy (reason 5), to be asked again, never the binary rejected, and no
/// copy is left.
fn copy_fails_busy(fault: &str, step: &str) {
    let (mut jar, mut owner, mut seen) = lock_failing(fault);
    let next = next_binary(jar.dir.path());
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    assert_eq!(
        reason_of(answer.as_ref()),
        Some(reason::UPGRADE_BUSY),
        "the machine's failure is busy: {answer:?}"
    );
    assert!(
        matches!(&answer, Some(Msg::Refused { why, .. }) if why.contains(step)),
        "the refusal names the {step:?} that failed: {answer:?}"
    );
    let left = copy_entries(&jar);
    assert!(left.is_empty(), "no copy is left: {left:?}");
    assert_program_survives(&mut jar, owner, "a copy that failed");
}

/// A copy's lock that fails other than by its file system's refusal
/// (`EMFILE`, injected) fails the copy, and the upgrade: a copy kept
/// unlocked where locks are taken would be swept by its age alone. Running
/// out of descriptors is the machine's, so the upgrade is busy.
#[test]
fn a_copys_lock_that_fails_otherwise_fails_the_copy() {
    copy_fails_busy("MFILE", "lock /");
}

/// The entry a copy is locked through that can't be opened (`EMFILE`,
/// injected) fails the copy as busy too.
#[test]
fn a_copys_entry_that_cant_be_opened_to_lock_fails_the_copy_as_busy() {
    copy_fails_busy("open:MFILE", "open /");
}

/// A file system that refuses a directory's lock (`ENOLCK`, injected) lets
/// the copy go on unlocked, as the sweep can't lock it there either: a busy
/// upgrade's copy is kept, and nobody holds its lock.
#[test]
fn a_copy_goes_unlocked_where_its_file_system_refuses_locks() {
    let (mut jar, mut owner, mut seen) = lock_failing("NOLCK");
    let named = busy_once(&jar, "jar-busy-once", "refused");
    let kept = kept_after_busy(&jar, &mut owner, &mut seen, &named);
    assert!(
        !copy_locked(&jar, &kept),
        "the copy {kept} is kept unlocked"
    );
    assert_program_survives(&mut jar, owner, "a copy kept unlocked");
}

/// A copy's lock that a signal interrupts (`EINTR`, injected) is taken
/// again: a busy upgrade's copy is kept, locked.
#[test]
fn a_copys_lock_that_a_signal_interrupts_is_taken_again() {
    let (mut jar, mut owner, mut seen) = lock_failing("INTR");
    let named = busy_once(&jar, "jar-busy-once", "interrupted");
    let kept = kept_after_busy(&jar, &mut owner, &mut seen, &named);
    assert!(copy_locked(&jar, &kept), "the copy {kept} is kept locked");
    assert_program_survives(&mut jar, owner, "a copy's lock interrupted");
}

/// Refuter round 3's nit: an upgrade that took a kept copy and panicked
/// (here at its second validation, the first upgrade's being the first)
/// removes the copy as the panic unwinds, where it was left for a sweep.
#[test]
fn a_panic_after_taking_a_kept_copy_removes_it() {
    let at: &std::path::Path = "upgrade-validated#2".as_ref();
    let mut jar = Jar::start_env(&[("SPYC_JAR_PANIC_AT", at)], &[], &counter());
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let named = busy_once(&jar, "jar-busy-once", "panics");
    kept_after_busy(&jar, &mut owner, &mut seen, &named);
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &named, UPGRADE_AT_MOST);
    assert_eq!(
        reason_of(answer.as_ref()),
        Some(reason::UPGRADE_FAILED),
        "the panic is answered: {answer:?}"
    );
    eventually("the kept copy to go with the panic", || {
        copy_entries(&jar).is_empty()
    });
    assert_program_survives(&mut jar, owner, "a panic after taking a kept copy");
}

/// The owner's ruling on the storeless copy (refuter round 2's R2): a busy
/// upgrade keeps its copy, and the next request naming the same file,
/// unchanged by content, runs that copy, so a new file's first-run check on
/// macOS is paid once. Each request copied anew, and a check slower than
/// `FIRST_START` made every one busy.
#[test]
fn a_busy_upgrades_copy_runs_the_next_request_for_the_same_file() {
    let (mut jar, mut owner, mut seen) = counting();
    let named = busy_once(&jar, "jar-busy-once", "first");
    let kept = kept_after_busy(&jar, &mut owner, &mut seen, &named);
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &named, UPGRADE_AT_MOST);
    assert!(upgraded(answer.as_ref()), "{answer:?}");
    assert_eq!(ran_entry(&jar, "jar-busy-once"), kept, "the kept copy runs");
    assert_program_survives(&mut jar, owner, "a kept copy");
}

/// #1964: a busy upgrade keeps its copy before it answers. With its thread
/// held just after the answer (a debug pause point), the next request for
/// the same file runs the kept copy. Kept only after the answer, a request
/// asked as soon as the refusal came found none and copied the file anew.
#[test]
fn a_busy_upgrades_copy_is_kept_before_it_answers() {
    let pause = Pause::new(&["upgrade-answered"]);
    let (mut jar, mut owner, mut seen) = counting_in(Jar::start_env(&pause.env(), &[], &counter()));
    let named = busy_once(&jar, "jar-kept-first", "first");
    let kept = kept_after_busy(&jar, &mut owner, &mut seen, &named);
    let held = pause.reached("upgrade-answered");
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &named, UPGRADE_AT_MOST);
    assert!(upgraded(answer.as_ref()), "{answer:?}");
    assert_eq!(
        ran_entry(&jar, "jar-kept-first"),
        kept,
        "the kept copy runs while the busy upgrade is held after its answer"
    );
    drop(held);
    assert_program_survives(&mut jar, owner, "a copy kept before the answer");
}

/// A file named again whose content has changed since its copy was kept is
/// copied anew: the kept copy is not the file named now.
#[test]
fn a_kept_copy_of_a_file_since_changed_is_not_run() {
    let (mut jar, mut owner, mut seen) = counting();
    let named = busy_once(&jar, "jar-changing", "first");
    let kept = kept_after_busy(&jar, &mut owner, &mut seen, &named);
    busy_once(&jar, "jar-changing", "second");
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &named, UPGRADE_AT_MOST);
    assert!(upgraded(answer.as_ref()), "{answer:?}");
    assert_ne!(ran_entry(&jar, "jar-changing"), kept, "a new copy runs");
    assert_program_survives(&mut jar, owner, "a changed file");
}

/// #1999: a kept copy replaced by one of the file's new content goes once the
/// upgrade that replaced it ends, here busy, so the jar runs on.
#[test]
fn a_replaced_kept_copy_is_removed() {
    let (mut jar, mut owner, mut seen) = counting();
    let named = busy_once(&jar, "jar-replaced", "first");
    let kept = kept_after_busy(&jar, &mut owner, &mut seen, &named);
    std::fs::remove_file(jar.dir.path().join("jar-replaced.holds")).expect("busy again");
    let named = busy_once(&jar, "jar-replaced", "second");
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &named, UPGRADE_AT_MOST);
    assert!(
        !upgraded(answer.as_ref()),
        "premise: busy again: {answer:?}"
    );
    eventually("the replaced copy to go", || {
        let entries = copy_entries(&jar);
        !entries.contains(&kept) && entries.len() == 1
    });
    assert_program_survives(&mut jar, owner, "a replaced kept copy");
}

/// A kept copy that has changed since it was made is checked before it
/// runs, as any store entry is, and isn't run: the file named is copied
/// anew.
#[test]
fn a_kept_copy_changed_since_it_was_made_is_not_run() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let (mut jar, mut owner, mut seen) = counting();
    let named = busy_once(&jar, "jar-tampered", "first");
    let kept = kept_after_busy(&jar, &mut owner, &mut seen, &named);
    let copy = copies_dir(&jar).join(&kept).join("spyc-jar");
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    std::fs::OpenOptions::new()
        .append(true)
        .open(&copy)
        .and_then(|mut f| f.write_all(b"\n# changed\n"))
        .expect("change the kept copy");
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &named, UPGRADE_AT_MOST);
    assert!(upgraded(answer.as_ref()), "{answer:?}");
    assert_ne!(ran_entry(&jar, "jar-tampered"), kept, "a new copy runs");
    assert_program_survives(&mut jar, owner, "a changed copy");
}
