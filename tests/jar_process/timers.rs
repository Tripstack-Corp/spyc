//! Each of a jar's upgrade timers sized by what its expiry costs: a jar starved
//! by load defers an upgrade, and never loses its program, a connection or a
//! byte, nor reports a good binary as rejected. Slowness is injected, never
//! measured: a wrapper binary stalls at a chosen step of a chosen call, or a
//! client stops reading.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use spyc_jar::client::Client;
use spyc_jar::proto::{self, Msg, Role, reason};

use super::upgrade::{
    assert_program_survives, count_on, held_until, holding_its_writers, jar_script,
    parked_then_let_go, upgrade_answer,
};
use super::*;
use crate::fork_lock::Fork;

/// A shell step that runs `then` on the `n`th time it runs, counting in
/// `counter`.
pub fn on_call(counter: &Path, n: u32, then: &str) -> String {
    format!(
        "c=$(cat {f} 2>/dev/null || echo 0); c=$((c+1)); echo $c > {f}; [ $c -ne {n} ] || {{ {then}; }}",
        f = counter.display()
    )
}

/// A jar running [`counter`], its owner having seen the count start.
pub fn counting() -> (Jar, Client, Seen) {
    counting_in(Jar::start(&[], &counter()))
}

/// [`counting`], in a jar that keeps the parked validation's own limit.
pub fn counting_with_the_parked_limit() -> (Jar, Client, Seen) {
    counting_in(Jar::start_env(
        &[parked_validation_limit()],
        &[],
        &counter(),
    ))
}

/// [`counting`], in `jar`, which runs [`counter`].
pub fn counting_in(mut jar: Jar) -> (Jar, Client, Seen) {
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    (jar, owner, seen)
}

/// The answer to an upgrade `owner` has asked for, acknowledging output
/// meanwhile, and how long it took; `None` when none comes within `wait`.
fn answer_to_the_upgrade(
    owner: &mut Client,
    seen: &mut Seen,
    wait: Duration,
) -> (Option<Msg>, Duration) {
    let at = Instant::now();
    if let Some(m) = seen
        .frames
        .iter()
        .find(|f| matches!(f, Msg::Upgraded { .. } | Msg::Refused { .. }))
    {
        return (Some(m.clone()), at.elapsed());
    }
    let mut n = 1 << 40;
    let mut pinged = at;
    while at.elapsed() < wait {
        // Pinging once a second, as spyc's owner does while it waits: one
        // silent past the jar's deadline loses its lease, and the answer.
        if pinged.elapsed() >= Duration::from_secs(1) {
            n += 1;
            let _ = owner.send(&Msg::Ping { n });
            pinged = Instant::now();
        }
        match owner.recv(Duration::from_millis(200)) {
            Ok(Some(m @ (Msg::Upgraded { .. } | Msg::Refused { .. }))) => {
                return (Some(m), at.elapsed());
            }
            Ok(Some(Msg::Pong { .. }) | None) => {}
            Ok(Some(m)) => {
                seen.take(m);
                if let Some(next) = seen.next_offset {
                    let _ = owner.send(&Msg::Ack { offset: next });
                }
            }
            Err(_) => return (None, at.elapsed()),
        }
    }
    (None, at.elapsed())
}

fn reason_of(answer: Option<&Msg>) -> Option<u16> {
    match answer {
        Some(Msg::Refused { reason, .. }) => Some(*reason),
        _ => None,
    }
}

/// The pid a wrapper step wrote to `path`.
fn pid_in(path: &Path) -> u32 {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .trim()
        .parse()
        .expect("a pid")
}

/// Wait for `pid` to be gone, through [`Patience`]; kill it if it isn't,
/// and say so.
fn gone_soon(pid: u32) -> bool {
    let mut patience = Patience::new("a process to go");
    while running(pid) && !patience.over() {
        std::thread::sleep(Duration::from_millis(50));
    }
    let gone = !running(pid);
    if !gone
        && let Some(p) = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
    }
    gone
}

/// #1968: a process that has ended and waits to be reaped has gone, as a
/// test's wait sees it, though `kill(pid, 0)` finds it: where pid 1 reaps
/// nothing, it stays so.
#[test]
fn a_zombie_has_gone_as_a_tests_wait_sees_it() {
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
    let mut child = Command::new(crate::fork_lock::tool("true"))
        .fork_spawn()
        .expect("a child starts");
    let pid = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
    let ended = waitid(
        WaitId::Pid(pid.expect("a child's pid")),
        WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
    );
    let runs = running(child.id());
    child.wait().expect("reap");
    assert!(matches!(ended, Ok(Some(_))), "premise: it ended: {ended:?}");
    assert!(!runs, "a zombie reads as running");
}

/// The descriptors process `pid` has open.
pub fn open_fds(pid: u32) -> usize {
    fds(pid).len()
}

/// The descriptors process `pid` has open, each as its number and what it
/// is, for a failure to name the one too many (#1471).
fn fds(pid: u32) -> Vec<String> {
    if cfg!(target_os = "linux") {
        std::fs::read_dir(format!("/proc/{pid}/fd")).map_or_else(
            |_| Vec::new(),
            |d| {
                d.flatten()
                    .map(|e| {
                        let to = std::fs::read_link(e.path()).unwrap_or_default();
                        format!("{} {}", e.file_name().to_string_lossy(), to.display())
                    })
                    .collect()
            },
        )
    } else {
        // lsof's fields, one per line: `f` a descriptor, then its `t` type
        // and `n` name.
        let out = Command::new(crate::fork_lock::tool("lsof"))
            .args(["-n", "-P", "-F", "ftn", "-p", &pid.to_string()])
            .fork_output()
            .expect("lsof");
        let mut found: Vec<String> = Vec::new();
        let mut numbered = false;
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            match line.split_at_checked(1) {
                Some(("f", fd)) => {
                    numbered = fd.starts_with(|c: char| c.is_ascii_digit());
                    if numbered {
                        found.push(fd.to_string());
                    }
                }
                Some(("t" | "n", v)) if numbered => {
                    if let Some(last) = found.last_mut() {
                        last.push(' ');
                        last.push_str(v);
                    }
                }
                _ => {}
            }
        }
        found
    }
}

/// (1) A new binary's first run that takes longer than a parked validation
/// may (a cold file under load, a jar with no store) is paid with the
/// program still served: the upgrade goes ahead, and the program counts on
/// while that first run is past a parked validation's 5 s and still going.
///
/// The first run is held until the test has seen the count go on, which a
/// loaded machine can stretch past the first validation's 30 s backstop
/// (#1472), so that backstop is an hour here, as for every test's jar
/// (`STRETCHED`): this tests the first run paid while the program is
/// served, not the backstop.
#[test]
fn a_first_run_slower_than_a_parked_validation_still_upgrades() {
    let (mut jar, mut owner, mut seen) = counting();
    let calls = jar.dir.path().join("validations");
    let slept = jar.dir.path().join("first-run-slept");
    let go = jar.dir.path().join("go");
    let slow_first = jar_script(
        jar.dir.path(),
        "jar-slow-first",
        &format!(
            "validate-handover) {};;",
            on_call(
                &calls,
                1,
                &format!("sleep 6; touch {}; {}", slept.display(), held_until(&go))
            )
        ),
    );
    owner
        .send(&Msg::Upgrade {
            binary: slow_first.display().to_string(),
        })
        .expect("upgrade");
    let mut patience = Patience::new("the first run to get past 6 s");
    while !slept.exists() {
        patience.tick(String::new);
        count_on(&mut owner, &mut seen, 1, "while the first run is paid");
    }
    count_on(&mut owner, &mut seen, 20, "with the first run past 6 s");
    std::fs::write(&go, "").expect("let the first run end");
    let (answer, _) = answer_to_the_upgrade(&mut owner, &mut seen, UPGRADE_AT_MOST);
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "a good binary, only slow to start, takes over: {answer:?}"
    );
    assert_unbroken(&seen);
    assert_program_survives(&mut jar, owner, "a slow first run");
}

/// (1b) A second check of a good binary that takes longer than a parked
/// validation may, as a slow machine's does (#2042), refuses no test's
/// upgrade: a test's jar has both checks' limits stretched (`STRETCHED`).
/// A second jar, which keeps the parked limit, tells when this one's check
/// has run past it: its own check begins after this one's and never ends, so
/// once it has answered busy, this one's has run longer than the limit too.
#[test]
fn a_slow_second_check_still_upgrades() {
    let (mut jar, mut owner, mut seen) = counting();
    let (mut control, mut control_owner, mut control_seen) = counting_with_the_parked_limit();
    let held_check = |jar: &Jar| {
        let dir = jar.dir.path();
        let (calls, go) = (dir.join("validations"), dir.join("go"));
        let step = on_call(&calls, 2, &held_until(&go));
        let binary = jar_script(
            dir,
            "jar-slow-second",
            &format!("validate-handover) {step};;"),
        );
        (binary, calls, go)
    };
    let (slow, calls, go) = held_check(&jar);
    let (late, _, _) = held_check(&control);
    let (answer, told) = std::thread::scope(|s| {
        // Twice, as this answer comes only after the second jar's.
        let asked = s.spawn(|| upgrade_answer(&mut owner, &mut seen, &slow, 2 * UPGRADE_AT_MOST).0);
        let mut patience = Patience::new("the second check to begin");
        while std::fs::read_to_string(&calls).map_or(true, |n| n.trim() != "2") {
            patience.tick(String::new);
            // Its owner reads on meanwhile, or it loses its lease.
            count_on(&mut control_owner, &mut control_seen, 1, "before its ask");
        }
        let (told, _) = upgrade_answer(
            &mut control_owner,
            &mut control_seen,
            &late,
            UPGRADE_AT_MOST,
        );
        std::fs::write(&go, "").expect("let the second check go on");
        (asked.join().expect("the upgrade's answer"), told)
    });
    assert_eq!(
        reason_of(told.as_ref()),
        Some(reason::UPGRADE_BUSY),
        "premise: a second check held as long is past the limit: {told:?}"
    );
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "a good binary, only slow to check, takes over on the one ask: {answer:?}"
    );
    assert_unbroken(&seen);
    assert_program_survives(&mut jar, owner, "a slow second check");
    assert_program_survives(&mut control, control_owner, "a second check past its limit");
}

/// (2) A parked validation that outlasts its limit refuses the upgrade as
/// busy (worth asking again), not rejected: the binary is good, the jar
/// only couldn't wait for it parked. The refusal comes while the stalled
/// validator would still be running (it never ends by itself), the program
/// counts on after it with nothing lost or doubled, and the next attempt
/// goes through.
#[test]
fn a_parked_validation_past_its_limit_is_busy_and_a_retry_succeeds() {
    let (mut jar, mut owner, mut seen) = counting_with_the_parked_limit();
    let calls = jar.dir.path().join("validations");
    let go = jar.dir.path().join("go");
    let slow_parked = jar_script(
        jar.dir.path(),
        "jar-slow-parked",
        &format!(
            "validate-handover) {};;",
            on_call(&calls, 2, &held_until(&go))
        ),
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &slow_parked, Duration::from_secs(60));
    assert_eq!(
        reason_of(answer.as_ref()),
        Some(reason::UPGRADE_BUSY),
        "a stalled parked validation is busy: {answer:?}"
    );
    count_on(&mut owner, &mut seen, 20, "after the busy refusal");
    std::fs::write(&go, "").expect("let a stalled validator go");
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &slow_parked, Duration::from_secs(60));
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "asked again, the upgrade goes through: {answer:?}"
    );
    assert_unbroken(&seen);
    assert_program_survives(&mut jar, owner, "a stalled parked validation");
}

/// (3) A parked validator that never exits: busy, its whole process group
/// ended, and the jar serves on.
#[test]
fn a_parked_validator_that_never_answers_is_busy_and_ended_with_its_group() {
    let (mut jar, mut owner, mut seen) = counting_with_the_parked_limit();
    let calls = jar.dir.path().join("validations");
    let pidfile = jar.dir.path().join("validator-child.pid");
    let hung = jar_script(
        jar.dir.path(),
        "jar-hung",
        &format!(
            "validate-handover) {};;",
            on_call(
                &calls,
                2,
                &format!("sleep 300 & echo $! > {}; sleep 300", pidfile.display())
            )
        ),
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &hung, Duration::from_secs(60));
    assert_eq!(
        reason_of(answer.as_ref()),
        Some(reason::UPGRADE_BUSY),
        "a hung parked validator is busy: {answer:?}"
    );
    assert!(
        gone_soon(pid_in(&pidfile)),
        "the validator's child outlived its deadline"
    );
    assert_program_survives(&mut jar, owner, "a hung parked validator");
}

/// Two checks of a new binary that run past their limit, the parked one's
/// (5 s), each held until `go` exists: a validator still running, and one
/// that exited 0 with its proof line not there yet, a child of its holding
/// its output. Each a binary in `dir` that passes its first check.
fn late_checks(dir: &Path, go: &Path) -> [(&'static str, PathBuf); 2] {
    let held = held_until(go);
    [
        ("jar-still-checking", held.clone()),
        ("jar-proof-late", format!("( {held} ) & exit 0")),
    ]
    .map(|(name, late)| {
        let calls = dir.join(format!("{name}.calls"));
        let step = format!("validate-handover) {};;", on_call(&calls, 2, &late));
        (name, jar_script(dir, name, &step))
    })
}

/// (3b) A check of the new binary that runs past its limit answers busy,
/// and says so: the check didn't finish in time, the jar runs on, and the
/// upgrade can be tried again. A loaded machine is slow to run a good
/// binary, so the answer names neither the binary nor a fault in it
/// (#1780).
#[test]
fn a_check_past_its_limit_says_so_and_blames_no_binary() {
    let (mut jar, mut owner, mut seen) = counting_with_the_parked_limit();
    let dir = jar.dir.path().to_path_buf();
    let go = dir.join("go");
    for (name, binary) in late_checks(&dir, &go) {
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &binary, Duration::from_secs(60));
        let Some(Msg::Refused { reason, why }) = &answer else {
            panic!("{name}: refused: {answer:?}");
        };
        assert_eq!(*reason, reason::UPGRADE_BUSY, "{name}: busy: {why}");
        let blamed = [
            &*dir.display().to_string(),
            name,
            "rejected",
            "didn't answer",
            "didn't prove",
        ];
        assert!(
            !blamed.iter().any(|b| why.contains(b)),
            "{name}: names neither the binary nor a fault in it: {why}"
        );
        assert!(
            ["didn't finish in time", "runs on", "tried again"]
                .iter()
                .all(|said| why.contains(said)),
            "{name}: the check didn't finish in time, the jar runs on, and the upgrade can be tried again: {why}"
        );
    }
    std::fs::write(&go, "").expect("let the late checks go");
    assert_program_survives(&mut jar, owner, "two late checks");
}

/// (3c) A binary whose check ran past its limit isn't held against it: the
/// same binary, asked for again, upgrades the jar (#1780).
#[test]
fn a_binary_whose_check_was_late_upgrades_when_asked_again() {
    let (mut jar, mut owner, mut seen) = counting_with_the_parked_limit();
    let dir = jar.dir.path().to_path_buf();
    for (name, binary) in late_checks(&dir, &dir.join("go")) {
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &binary, Duration::from_secs(60));
        assert_eq!(
            reason_of(answer.as_ref()),
            Some(reason::UPGRADE_BUSY),
            "{name}: a late check is busy: {answer:?}"
        );
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &binary, UPGRADE_AT_MOST);
        assert!(
            matches!(answer, Some(Msg::Upgraded { .. })),
            "{name}: asked again, the same binary upgrades the jar: {answer:?}"
        );
    }
    assert_unbroken(&seen);
    assert_program_survives(&mut jar, owner, "two late checks, then two upgrades");
}

/// (4) Positive evidence still rejects, on that evidence and no deadline: a
/// validator that exits non-zero, one that proves another blob, one that
/// exits 0 and proves nothing.
#[test]
fn a_binary_that_refuses_is_rejected_for_what_it_did() {
    let (mut jar, mut owner, mut seen) = counting();
    let dir = jar.dir.path().to_path_buf();
    for (name, step) in [
        ("jar-exits-3", "exit 3"),
        (
            "jar-wrong-proof",
            "cat >/dev/null; echo spyc-jar-handover-ok 0000000000000000 1; exit 0",
        ),
        ("jar-no-proof", "cat >/dev/null; exit 0"),
    ] {
        let binary = jar_script(&dir, name, &format!("validate-handover) {step};;"));
        let (answer, _) = upgrade_answer(&mut owner, &mut seen, &binary, UPGRADE_AT_MOST);
        let Some(Msg::Refused { reason, why }) = &answer else {
            panic!("{name}: refused: {answer:?}");
        };
        assert_eq!(*reason, reason::UPGRADE_REJECTED, "{name}: rejected: {why}");
        assert!(
            why.contains("rejected the handover") || why.contains("without proving"),
            "{name}: rejected for what the binary did, not for a deadline: {why}"
        );
    }
    assert_program_survives(&mut jar, owner, "three refusals");
}

/// (5) An owner that can't take its last frames before the handover (a
/// spyc starved by load) keeps its connection: the upgrade is refused as
/// busy rather than going ahead without it, and every frame still comes.
///
/// The case needs answers waiting in the owner's outbox as the jar parks, and
/// an owner that reads none of them. While the file a debug jar's
/// `SPYC_JAR_HOLD_WRITERS` names exists, its writers take no new batch, so
/// the answers to the owner's pings wait unsent until the upgrade parks the
/// writer: what a starved owner leaves behind, without the owner having to
/// read a batch inside the jar's park deadline to let its writer park, which
/// a starved test thread can miss (#1368). The hold goes once every thread
/// has parked (the jar's `upgrade-parked` pause); the flush that follows is
/// the owner's to take, and it takes nothing until the upgrade is answered.
#[test]
fn an_owner_that_cant_take_its_last_frames_keeps_its_connection() {
    let (mut jar, pause, hold) = holding_its_writers(
        // The owner is silent from its pings to the answer, a slow
        // validation included: its lease outlasts every wait here.
        &["--deadline-ms", "600000"],
        // No newline: a PTY prints each as `\r\n`, more than the program
        // wrote, and the owner reads to the end of exactly what it printed.
        &sh(
            "yes aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | tr -d '\\n' | head -c 2000000; exec cat",
        ),
    );
    // Its socket's file exists from its `bind`, a moment before it listens:
    // wait for a connection it takes.
    let mut sock = None;
    eventually("the jar to take a connection", || {
        sock = UnixStream::connect(&jar.socket).ok();
        sock.is_some()
    });
    let mut sock = sock.expect("connected");
    proto::write_msg(
        &mut sock,
        &Msg::Hello {
            version: proto::VERSION,
            role: Role::Owner,
            token: TOKEN.to_vec(),
        },
    )
    .expect("hello");
    assert!(
        matches!(proto::read_msg(&mut sock), Ok(Some(Msg::Welcome { .. }))),
        "premise: the owner is welcomed"
    );
    proto::write_msg(&mut sock, &Msg::Replay { from: 0 }).expect("replay");
    // All of it first, acknowledged, so the program has printed everything,
    // nothing paces it, and its writer has nothing left to send.
    let mut head = 0;
    while head < 2_000_000 {
        if let Ok(Some(Msg::Output { offset, bytes })) = proto::read_msg(&mut sock) {
            head = offset + bytes.len() as u64;
            proto::write_msg(&mut sock, &Msg::Ack { offset: head }).expect("ack");
        }
    }
    let mut requester = jar.connect(Role::Reader);
    let mut seen = Seen::default();
    // From here the writers hold their next batch: the answers to the pings
    // wait in the owner's outbox, more than any socket's buffers take.
    std::fs::write(&hold, "").expect("hold the writers");
    let pings: Vec<u8> = (0..PINGS)
        .flat_map(|n| proto::encode(&Msg::Ping { n }))
        .collect();
    (&sock).write_all(&pings).expect("pings");
    // The jar reads a connection's frames in order: once it has stored what
    // the owner set after its pings, every ping's answer is queued.
    proto::write_msg(
        &mut sock,
        &Msg::SetInfo {
            key: "pings".into(),
            value: "read".into(),
        },
    )
    .expect("set info");
    eventually("the jar to read every ping", || {
        described(&jar, "pings") == "read"
    });
    let answered = Arc::new(AtomicBool::new(false));
    let owner = {
        let answered = Arc::clone(&answered);
        std::thread::spawn(move || {
            // Parked, the writers take no batch until the upgrade is
            // answered: the hold can go.
            parked_then_let_go(&pause, &hold, &sock)?;
            while !answered.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(50));
            }
            // Now it reads: every answer still comes, and the connection
            // lives.
            let mut sock = sock;
            let _ = sock.set_read_timeout(Some(SETTLE_GUARD));
            loop {
                match proto::read_msg(&mut sock) {
                    Ok(Some(Msg::Pong { n })) if n == PINGS - 1 => return Ok(()),
                    Ok(_) => {}
                    Err(e) => return Err(format!("the owner's connection ended: {e:?}")),
                }
            }
        })
    };
    let next = jar_script(jar.dir.path(), "jar-next", "");
    // Twice the owner's wait for the park: one that ends unparked lets go of
    // the hold, and a refusal the hold kept back still comes.
    let (answer, _) = upgrade_answer(&mut requester, &mut seen, &next, 2 * UPGRADE_AT_MOST);
    answered.store(true, Ordering::SeqCst);
    let kept = owner.join().expect("the owner");
    assert_eq!(
        reason_of(answer.as_ref()),
        Some(reason::UPGRADE_BUSY),
        "an owner that can't flush makes the upgrade busy: {answer:?}; the owner: {kept:?}"
    );
    // Busy for the flush, as the jar says.
    assert!(
        matches!(&answer, Some(Msg::Refused { why, .. }) if why.contains("last frames")),
        "busy because the owner didn't take its last frames: {answer:?}"
    );
    kept.unwrap_or_else(|e| panic!("{e}"));
}

/// How many pings the owner of (5) sends: answers past any socket's buffers
/// (about 1.4 MB), well inside the jar's outbox cap.
const PINGS: u64 = 100_000;

/// (6) A holder slow to say it has the sockets: busy, the holder ended with
/// everything it started (which would otherwise keep the jar's sockets in
/// flight), no descriptor left open in the jar, and the next upgrade works.
#[test]
fn a_slow_holder_is_busy_leaks_nothing_and_the_next_upgrade_works() {
    let (mut jar, mut owner, mut seen) = counting();
    let calls = jar.dir.path().join("holds");
    let pidfile = jar.dir.path().join("holder-child.pid");
    let slow_holder = jar_script(
        jar.dir.path(),
        "jar-slow-holder",
        &format!(
            "hold-handover) {};;",
            on_call(
                &calls,
                1,
                &format!("sleep 300 & echo $! > {}; wait", pidfile.display())
            )
        ),
    );
    let jar_pid = jar.process.id();
    let before = fds(jar_pid);
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &slow_holder, Duration::from_secs(60));
    assert_eq!(
        reason_of(answer.as_ref()),
        Some(reason::UPGRADE_BUSY),
        "a holder that doesn't answer in time is busy: {answer:?}"
    );
    assert!(
        gone_soon(pid_in(&pidfile)),
        "the holder's child outlived it, holding the jar's sockets in flight"
    );
    let after = fds(jar_pid);
    let new: Vec<&String> = after.iter().filter(|f| !before.contains(f)).collect();
    // The one the jar keeps on purpose: its lock on the copy it keeps for
    // the next request.
    let kept = new
        .iter()
        .filter(|f| f.contains(&format!("/{}/", spyc_jar::store::COPIES)))
        .count();
    assert!(
        kept <= 1 && after.len() <= before.len() + kept,
        "the jar has {} descriptors open after the failed hold, {} before; new: {new:?}",
        after.len(),
        before.len()
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &slow_holder, Duration::from_secs(60));
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "the next upgrade goes through: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a slow holder");
}

/// A holder that never reads the blob, where the blob is far bigger than a
/// socket's buffer: taking it and answering share one deadline, so the jar
/// isn't held parked by the write, and the upgrade is busy.
#[test]
fn a_holder_that_never_takes_the_blob_cannot_hold_the_jar_parked() {
    let mut jar = Jar::start(
        &[],
        &sh(&test_programs::prints_lines_then_echoes(1_000_000)),
    );
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| s.text.len() >= 1_000_000);
    let deaf = jar_script(
        jar.dir.path(),
        "jar-deaf-holder",
        &format!(
            "hold-handover) {};;",
            held_until(&jar.dir.path().join("go"))
        ),
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &deaf, Duration::from_secs(60));
    assert_eq!(
        reason_of(answer.as_ref()),
        Some(reason::UPGRADE_BUSY),
        "a holder that doesn't take the blob is busy: {answer:?}"
    );
    assert_program_survives(&mut jar, owner, "a deaf holder");
}

/// (7) A new image that takes longer to take its descriptors than the
/// holder's old 30 s: the holder keeps every socket until the new image has
/// them, so the owner's connection and the listener survive, and so does
/// the program. A holder that let go on a clock would leave them only in
/// flight, and macOS flushes those.
#[test]
fn a_new_image_slower_than_the_holders_old_limit_keeps_every_connection() {
    let (mut jar, mut owner, mut seen) = counting();
    let calls = jar.dir.path().join("resumes");
    let slow_resume = jar_script(
        jar.dir.path(),
        "jar-slow-resume",
        &format!("resume-handover) {};;", on_call(&calls, 1, "sleep 35")),
    );
    let (answer, _) = upgrade_answer(&mut owner, &mut seen, &slow_resume, Duration::from_secs(60));
    assert!(
        matches!(answer, Some(Msg::Upgraded { .. })),
        "the owner's connection crosses the slow resume: {answer:?}"
    );
    owner.send(&Msg::Ping { n: 3 }).expect("ping");
    recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: 3 }));
    let _ = jar.connect(Role::Reader);
    assert_program_survives(&mut jar, owner, "a slow resume");
}

/// A holder ends with the jar's process, and stays as long as it lives
/// (#2077). A new image that hangs without taking its descriptors, neither
/// taking over nor ending its holder, keeps the holder while it runs; once
/// that process goes there is nothing left to hold the sockets for, and the
/// holder goes too. It learns of that end from an event, not by looking
/// for it now and then: a holder that looked every hour (the red commit's
/// debug knob) failed here at the hang guard, and the guard
/// `an_upgrades_holder_waits_on_an_event_never_a_clock` keeps any such
/// look out.
#[test]
fn a_holder_ends_when_the_jar_does() {
    let (mut jar, mut owner, mut seen) = counting();
    let holder_pid = jar.dir.path().join("holder.pid");
    let stayed = jar.dir.path().join("stayed");
    let looked = jar.dir.path().join("looked");
    let stalled = jar_script(
        jar.dir.path(),
        "jar-hung-resume",
        &format!(
            "hold-handover) echo $$ > {holder};;\n\
             resume-handover) sleep 3; kill -0 \"$(cat {holder})\" && touch {stayed}; \
             touch {looked}; exec sleep 300;;",
            holder = holder_pid.display(),
            stayed = stayed.display(),
            looked = looked.display()
        ),
    );
    owner
        .send(&Msg::Upgrade {
            binary: stalled.display().to_string(),
        })
        .expect("upgrade");
    // Read on meanwhile, as an owner does: one that stops reading can't let
    // the jar park.
    let mut patience = Patience::new("the hung new image to look for its holder");
    while !looked.exists() {
        patience.tick(String::new);
        if let Ok(Some(m)) = owner.recv(Duration::from_millis(50)) {
            assert!(
                !matches!(m, Msg::Refused { .. }),
                "premise: the upgrade goes ahead: {m:?}"
            );
            seen.take(m);
            if let Some(next) = seen.next_offset {
                let _ = owner.send(&Msg::Ack { offset: next });
            }
        }
    }
    let holder = pid_in(&holder_pid);
    assert!(
        stayed.exists() && running(holder),
        "the holder went while the hung new image, the jar's process, still ran"
    );
    jar.process.kill().expect("kill the jar");
    let _ = jar.process.wait();
    assert!(
        gone_soon(holder),
        "the holder outlived the jar's process: it looks for its end now and then, \
         where it should learn of it as it happens"
    );
}
