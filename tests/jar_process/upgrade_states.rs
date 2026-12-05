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
#[ignore = "red until #1723: a validation's reading threads outlive it while a child holds its output"]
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
