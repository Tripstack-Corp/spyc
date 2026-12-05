//! #1723: the upgrade analysis's suggested tests. Each puts a jar in one of
//! its upgrade's states and shows it can be asked again, or held: a released
//! jar that can't be upgraded is stuck for good. `upgrade_claim`'s module
//! doc maps all 19 states to their tests.

use spyc_jar::proto::reason;

use super::timers::counting;
use super::upgrade::{assert_program_survives, count_on, jar_script, upgrade_answer};
use super::*;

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

/// S7: a handover carries at most 200 connections. With an owner and 200
/// readers the jar is busy, naming why; with one reader fewer it upgrades,
/// and every connection crosses: the most descriptors a handover ever
/// carries, run end to end. The jar counted its connections only once
/// parked, after the first validation, whose blob carried all 201: the new
/// binary refused that blob, and the jar answered rejected (reason 6), on
/// which spyc stops upgrading for the session.
#[test]
#[ignore = "red until #1723: the first validation's blob carries more than 200 connections, refused (6)"]
fn s07_a_handover_carries_200_connections_and_no_more() {
    allow_open_files(2048);
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let mut owner = jar.connect(Role::Owner);
    let mut readers: Vec<Client> = (0..200).map(|_| jar.connect(Role::Reader)).collect();
    let next = next_binary(jar.dir.path());
    let mut seen = Seen::default();
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
    let too_many = |a: &Option<Msg>| matches!(a, Some(Msg::Refused { reason: reason::UPGRADE_BUSY, why }) if why.contains("more than a handover carries"));
    assert!(too_many(&answer), "201 connections are busy: {answer:?}");
    readers.pop();
    // The jar sees the reader go on its own thread: until it has, it counts
    // 201 still, and says so.
    let mut patience = Patience::new("the jar to count one connection fewer");
    let answer = loop {
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &next, UPGRADE_AT_MOST);
        if !too_many(&answer) {
            break answer;
        }
        patience.tick(String::new);
    };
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
        let out = Command::new("ps")
            .args(["-M", "-p", &pid.to_string()])
            .output()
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
