//! What an upgrade answers, and what it leaves, when it doesn't happen:
//! review findings A2 (running out of time, and a transient error, is busy,
//! reason 5, never rejected, reason 6: spyc stops upgrading for the session
//! on a 6), A3 (the copy step takes only a regular file, without blocking,
//! and removes what it refused) and A9 (a validator's process group ends
//! with it, whatever the outcome). A machine that ends a validator with a
//! signal other than a crash's (owner ruling 76.6), or refuses an upgrade's
//! `exec` for now, is busy too, and a binary
//! whose interpreter can't be run (`ELIBBAD`) is rejected at its validator's
//! start and fails the upgrade only at its `exec` (#2070).

use super::*;
use crate::fork_lock::{Fork, write_program};
use spyc_jar::proto::reason;

/// A new binary at `name` in the jar's directory: `case` does `arm` for its
/// first argument and runs the real jar for anything else. `$DIR` is the
/// jar's directory and `$REAL` the real jar.
fn script(jar: &Jar, name: &str, arm: &str) -> PathBuf {
    let path = jar.dir.path().join(name);
    write_program(
        &path,
        format!(
            "#!/bin/sh\nREAL='{}'\nDIR='{}'\ncase \"$1\" in\n{arm}\n*) exec \"$REAL\" \"$@\" ;;\nesac\n",
            env!("CARGO_BIN_EXE_spyc-jar"),
            jar.dir.path().display()
        ),
    )
    .expect("write the binary");
    path
}

/// Ask for an upgrade to `binary` on `owner` and take the answer.
fn upgrade_to(owner: &mut Client, binary: &std::path::Path) -> Msg {
    owner
        .send(&Msg::Upgrade {
            binary: binary.display().to_string(),
        })
        .expect("upgrade");
    upgrade_answer_pinging(owner, |m| {
        matches!(m, Msg::Refused { .. } | Msg::Upgraded { .. })
    })
}

/// The reason in a refusal, or what came instead.
fn reason_of(m: &Msg) -> Result<u16, String> {
    match m {
        Msg::Refused { reason, .. } => Ok(*reason),
        other => Err(format!("{other:?}")),
    }
}

/// The copies the jar keeps beside its socket.
fn copies(jar: &Jar) -> Vec<String> {
    std::fs::read_dir(jar.dir.path().join(spyc_jar::store::COPIES)).map_or_else(
        |_| Vec::new(),
        |d| {
            d.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        },
    )
}

/// A2: a validator that exits 0 at once while a child of it prints the proof
/// after the parked validation's deadline has run out of time: the upgrade is
/// busy, and the next one runs. The old image called it rejected (6), and
/// spyc then stopped upgrading every jar for the session.
#[test]
fn a_proof_that_comes_after_the_deadline_is_busy_and_the_next_upgrade_runs() {
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    // The second validation, the parked one, proves its blob only after
    // its deadline. The others are the real jar's.
    let late = script(
        &jar,
        "jar-late",
        "validate-handover)\n  n=$(cat \"$DIR/count\" 2>/dev/null || echo 0); n=$((n + 1)); echo $n > \"$DIR/count\"\n  if [ $n = 2 ]; then proof=$(\"$REAL\" validate-handover); ( sleep 8; echo \"$proof\" ) & exit 0; fi\n  exec \"$REAL\" \"$@\" ;;",
    );
    let answer = upgrade_to(&mut owner, &late);
    assert_eq!(
        reason_of(&answer),
        Ok(reason::UPGRADE_BUSY),
        "a proof after the deadline is busy: {answer:?}"
    );
    let again = upgrade_to(&mut owner, &late);
    assert!(
        matches!(again, Msg::Upgraded { .. }),
        "the next upgrade runs: {again:?}"
    );
}

/// A3: an upgrade naming a FIFO is refused at once, not left waiting in
/// `open` with the jar's upgrade claimed for as long as nothing writes to it;
/// the next upgrade runs.
#[test]
fn an_upgrade_naming_a_fifo_is_refused_and_the_next_one_runs() {
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let fifo = jar.dir.path().join("jar-fifo");
    let made = Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success(), "mkfifo");
    let answer = upgrade_to(&mut owner, &fifo);
    assert_eq!(
        reason_of(&answer),
        Ok(reason::UPGRADE_REJECTED),
        "a FIFO is no binary: {answer:?}"
    );
    let again = upgrade(&jar, &mut owner);
    assert!(again.is_ok(), "the next upgrade runs: {again:?}");
}

/// A3: a copy the jar made for an upgrade that didn't happen is removed,
/// after the answer (#1721: a removal a hung file system holds must hold
/// neither the answer nor the claim).
#[test]
fn a_refused_upgrade_leaves_no_copy_behind() {
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let junk = script(&jar, "jar-junk", "validate-handover) exit 3 ;;");
    let answer = upgrade_to(&mut owner, &junk);
    assert_eq!(
        reason_of(&answer),
        Ok(reason::UPGRADE_REJECTED),
        "{answer:?}"
    );
    eventually("the refused copy to go", || copies(&jar).is_empty());
}

/// A9: a child a validator leaves behind is ended with the validator's
/// process group once the validation is over, however it ended: only a
/// validator that ran out of time had its group ended.
#[test]
fn a_validators_children_end_with_the_validation() {
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let leaving = script(
        &jar,
        "jar-leaving",
        "validate-handover) sleep 60 </dev/null >/dev/null 2>&1 & echo $! >> \"$DIR/children\"; exec \"$REAL\" \"$@\" ;;",
    );
    let answer = upgrade_to(&mut owner, &leaving);
    assert!(matches!(answer, Msg::Upgraded { .. }), "{answer:?}");
    let children: Vec<u32> = std::fs::read_to_string(jar.dir.path().join("children"))
        .expect("the validators' children")
        .lines()
        .map(|l| l.trim().parse().expect("a pid"))
        .collect();
    assert_eq!(children.len(), 2, "one child for each validation");
    let mut patience = Patience::new("the validators' children to go");
    while children.iter().any(|c| running(*c)) {
        if patience.over() {
            for c in &children {
                let _ = Command::new(crate::fork_lock::tool("kill"))
                    .arg(c.to_string())
                    .fork_status();
            }
            panic!("a validator's child outlived its validation: {children:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The jar's soft `RLIMIT_NOFILE` set to `n` while this lives, put back
/// when it is dropped.
#[cfg(target_os = "linux")]
struct Descriptors {
    pid: rustix::process::Pid,
    was: rustix::process::Rlimit,
}

#[cfg(target_os = "linux")]
impl Descriptors {
    /// No descriptor the jar opens may be numbered `n` or above.
    fn below(jar: &Jar, n: u64) -> Self {
        use rustix::process::{Pid, Resource, Rlimit};
        let pid =
            Pid::from_raw(i32::try_from(jar.process.id()).expect("a pid")).expect("the jar's pid");
        let hard = rustix::process::getrlimit(Resource::Nofile).maximum;
        let was = rustix::process::prlimit(
            Some(pid),
            Resource::Nofile,
            Rlimit {
                current: Some(n),
                maximum: hard,
            },
        )
        .expect("set the jar's RLIMIT_NOFILE");
        Self { pid, was }
    }
}

#[cfg(target_os = "linux")]
impl Drop for Descriptors {
    fn drop(&mut self) {
        let _ =
            rustix::process::prlimit(Some(self.pid), rustix::process::Resource::Nofile, self.was);
    }
}

/// The `n` lowest descriptor numbers the jar has free: the next ones it
/// opens, since the kernel always hands out the lowest.
#[cfg(target_os = "linux")]
fn free_descriptors(jar: &Jar, n: usize) -> Vec<u64> {
    let open: std::collections::BTreeSet<u64> =
        std::fs::read_dir(format!("/proc/{}/fd", jar.process.id()))
            .expect("the jar's descriptors")
            .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
            .collect();
    (0..).filter(|fd| !open.contains(fd)).take(n).collect()
}

/// A2: an upgrade whose copy of the new binary can't open it for want of a
/// descriptor (`EMFILE`, as a disk that is full is `ENOSPC`) is busy, not
/// rejected; with descriptors again, the next one runs.
#[cfg(target_os = "linux")]
#[test]
fn an_upgrade_that_cant_copy_for_want_of_a_descriptor_is_busy() {
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let next = next_binary(jar.dir.path());
    let answer = {
        let free = free_descriptors(&jar, 1);
        let _none = Descriptors::below(&jar, free[0]);
        upgrade_to(&mut owner, &next)
    };
    assert_eq!(
        reason_of(&answer),
        Ok(reason::UPGRADE_BUSY),
        "a copy short of descriptors is busy: {answer:?}"
    );
    let again = upgrade(&jar, &mut owner);
    assert!(again.is_ok(), "the next upgrade runs: {again:?}");
}

/// A jar that has upgraded holds its lifeline by the time its owner hears
/// `Upgraded` (#2097): the new image opens it as it resumes, before it
/// serves anyone. So an upgrade short of a descriptor right then is busy, and
/// the next one runs, as it is for a jar that never upgraded.
#[cfg(target_os = "linux")]
#[test]
fn an_upgraded_jar_holds_its_lifeline_and_an_upgrade_short_of_a_descriptor_is_busy() {
    let lifeline = std::fs::canonicalize(test_jars::lifeline()).expect("the lifeline's path");
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let dir = jar.dir.path().to_path_buf();
    let copy = |name: &str| {
        let p = dir.join(name);
        crate::fork_lock::copy_program(env!("CARGO_BIN_EXE_spyc-jar"), &p).expect("copy the jar");
        p
    };
    let first = upgrade_binary(&mut owner, &copy("jar-1"));
    assert!(first.is_ok(), "premise: the first upgrade runs: {first:?}");
    let held = std::fs::read_dir(format!("/proc/{}/fd", jar.process.id()))
        .expect("the jar's descriptors")
        .filter_map(Result::ok)
        .any(|e| std::fs::read_link(e.path()).is_ok_and(|p| p == lifeline));
    assert!(
        held,
        "the upgraded jar holds its lifeline {} once its owner heard it upgraded",
        lifeline.display()
    );
    let second = copy("jar-2");
    let answer = {
        let free = free_descriptors(&jar, 1);
        let _none = Descriptors::below(&jar, free[0]);
        upgrade_to(&mut owner, &second)
    };
    assert_eq!(
        reason_of(&answer),
        Ok(reason::UPGRADE_BUSY),
        "an upgrade short of a descriptor is busy: {answer:?}"
    );
    let again = upgrade_binary(&mut owner, &copy("jar-3"));
    assert!(
        again.is_ok(),
        "the next upgrade runs: {again:?}; the jar: {:?}",
        jar.process.try_wait()
    );
}

/// A2: an upgrade whose validator can't start for want of a descriptor is
/// busy, not rejected: the copy takes two descriptors and gives them back,
/// the socketpair to the validator takes the same two, and its pipes find
/// none.
#[cfg(target_os = "linux")]
#[test]
fn an_upgrade_whose_validator_cant_start_for_want_of_a_descriptor_is_busy() {
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let next = next_binary(jar.dir.path());
    let answer = {
        let free = free_descriptors(&jar, 2);
        let _two = Descriptors::below(&jar, free[1] + 1);
        upgrade_to(&mut owner, &next)
    };
    assert_eq!(
        reason_of(&answer),
        Ok(reason::UPGRADE_BUSY),
        "a validator short of descriptors is busy: {answer:?}"
    );
    let again = upgrade(&jar, &mut owner);
    assert!(again.is_ok(), "the next upgrade runs: {again:?}");
}

/// The validator of a parked upgrade's second validation, as `script`
/// writes one: it proves the blob, then runs `python3` on `limit` with the
/// jar's pid (its parent) as `p`, and exits 0. The jar's next steps then
/// meet whatever `limit` took from it.
#[cfg(target_os = "linux")]
fn starving(jar: &Jar, name: &str, limit: &str) -> PathBuf {
    script(
        jar,
        name,
        &format!(
            "validate-handover)\n  n=$(cat \"$DIR/count\" 2>/dev/null || echo 0); n=$((n + 1)); echo $n > \"$DIR/count\"\n  if [ $n = 2 ]; then proof=$(\"$REAL\" validate-handover) || exit 1; python3 -c 'import resource,sys; p=int(sys.argv[1]); {limit}' \"$PPID\" || exit 1; echo \"$proof\"; exit 0; fi\n  exec \"$REAL\" \"$@\" ;;"
        ),
    )
}

/// Put the jar's `resource` limit back to this process's.
#[cfg(target_os = "linux")]
fn give_back(jar: &Jar, resource: rustix::process::Resource) {
    use rustix::process::Pid;
    let pid =
        Pid::from_raw(i32::try_from(jar.process.id()).expect("a pid")).expect("the jar's pid");
    let ours = rustix::process::getrlimit(resource);
    let _ = rustix::process::prlimit(Some(pid), resource, ours);
}

/// A2, after the parked validation: a handover short of a descriptor for its
/// pipe is the machine's for now, so busy (5), as one short at the copy or
/// the validator's start is; with descriptors again, the next upgrade runs.
/// The parked validator proves, then lowers the jar's soft `RLIMIT_NOFILE`
/// to 3 before it exits, so the jar's next descriptor is refused by
/// construction (the refuter's test of slice C).
#[cfg(target_os = "linux")]
#[test]
fn a_handover_short_of_a_descriptor_is_busy() {
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let starved = starving(
        &jar,
        "jar-starved",
        "h=resource.prlimit(p, resource.RLIMIT_NOFILE)[1]; resource.prlimit(p, resource.RLIMIT_NOFILE, (3, h))",
    );
    let answer = upgrade_to(&mut owner, &starved);
    give_back(&jar, rustix::process::Resource::Nofile);
    assert_eq!(
        reason_of(&answer),
        Ok(reason::UPGRADE_BUSY),
        "a handover short of a descriptor is busy: {answer:?}"
    );
    let again = upgrade(&jar, &mut owner);
    assert!(again.is_ok(), "the next upgrade runs: {again:?}");
}

/// A2, after the parked validation: a holder the OS won't start (`EAGAIN`
/// at the process limit) is the machine's for now, so busy (5); with
/// processes again, the next upgrade runs. The parked validator proves, then
/// sets the jar's soft `RLIMIT_NPROC` to 0 before it exits, so the next
/// process the jar starts, its holder, is refused by construction: nothing
/// between the parked validation and the holder starts a thread.
#[cfg(target_os = "linux")]
#[test]
fn a_holder_the_os_wont_start_is_busy() {
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let starved = starving(
        &jar,
        "jar-no-holder",
        "h=resource.prlimit(p, resource.RLIMIT_NPROC)[1]; resource.prlimit(p, resource.RLIMIT_NPROC, (0, h))",
    );
    let answer = upgrade_to(&mut owner, &starved);
    give_back(&jar, rustix::process::Resource::Nproc);
    assert_eq!(
        reason_of(&answer),
        Ok(reason::UPGRADE_BUSY),
        "a holder the OS won't start is busy: {answer:?}"
    );
    let again = upgrade(&jar, &mut owner);
    assert!(again.is_ok(), "the next upgrade runs: {again:?}");
}

/// A2: a binary that can never run on this machine is rejected (6), not
/// busy: asking again can't help, and spyc would ask three times more. A
/// 64-bit Mach-O header for a PowerPC: macOS refuses it with `EBADARCH`,
/// Linux with `ENOEXEC`.
#[test]
fn a_binary_for_another_machine_is_rejected() {
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let foreign = jar.dir.path().join("jar-foreign");
    let header: Vec<u8> = [0xfeed_facf_u32, 0x0100_0012, 0, 2, 0, 0, 0, 0]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    write_program(&foreign, header).expect("write the binary");
    let answer = upgrade_to(&mut owner, &foreign);
    assert_eq!(
        reason_of(&answer),
        Ok(reason::UPGRADE_REJECTED),
        "a binary for another machine is rejected: {answer:?}"
    );
}

/// A2, the owner's choice: a holder that goes before it answers for a
/// reason of its own (its binary's failure, here an exit of 3) still fails
/// the upgrade (7). Only the holder that says the machine refused it (its
/// exit status `HOLDER_BUSY`) makes it busy.
#[test]
fn a_holder_that_fails_on_its_own_fails_the_upgrade() {
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let failing = script(&jar, "jar-failing-holder", "hold-handover) exit 3 ;;");
    let answer = upgrade_to(&mut owner, &failing);
    assert_eq!(
        reason_of(&answer),
        Ok(reason::UPGRADE_FAILED),
        "a holder that fails on its own fails the upgrade: {answer:?}"
    );
    owner.send(&Msg::Ping { n: 6 }).expect("ping");
    recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: 6 }));
}

/// A2: a holder from a binary that doesn't know `hold-handover` (a later
/// one that drops it) exits as any unknown subcommand does,
/// `WIRE_NOT_SERVED`, and the upgrade fails (7). Were that status the
/// holder's busy one, every jar of this build would read such a binary as
/// busy and retry it for the session.
#[test]
fn a_holder_that_doesnt_know_its_subcommand_fails_the_upgrade() {
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let later = script(
        &jar,
        "jar-without-hold",
        "hold-handover) exec \"$REAL\" no-such-subcommand ;;",
    );
    let answer = upgrade_to(&mut owner, &later);
    assert_eq!(reason_of(&answer), Ok(reason::UPGRADE_FAILED), "{answer:?}");
    owner.send(&Msg::Ping { n: 8 }).expect("ping");
    recv_matching(&mut owner, |m| matches!(m, Msg::Pong { n: 8 }));
}

/// #2070: a validator ended by a signal other than a crash's (the kernel's
/// out-of-memory killer, macOS's jetsam) is the machine's doing, not the
/// binary's (owner ruling 76.6): the upgrade is
/// busy (5), never rejected (6), and the next one runs. The first
/// validation is killed with `SIGKILL`, and in a second jar the parked one
/// is ended with `SIGTERM`.
#[test]
fn a_validator_ended_by_a_signal_is_busy_and_the_next_upgrade_runs() {
    for (at, signal) in [(1, "KILL"), (2, "TERM")] {
        let mut jar = Jar::start(&[], &sh("cat"));
        let mut owner = jar.connect(Role::Owner);
        owner.send(&Msg::Replay { from: 0 }).expect("replay");
        let ended = script(
            &jar,
            "jar-validator-ended",
            &format!(
                "validate-handover)\n  n=$(cat \"$DIR/count\" 2>/dev/null || echo 0); n=$((n + 1)); echo $n > \"$DIR/count\"\n  [ $n != {at} ] || kill -{signal} $$\n  exec \"$REAL\" \"$@\" ;;"
            ),
        );
        let answer = upgrade_to(&mut owner, &ended);
        assert_eq!(
            reason_of(&answer),
            Ok(reason::UPGRADE_BUSY),
            "validation {at} ended by SIG{signal} is busy: {answer:?}"
        );
        let again = upgrade(&jar, &mut owner);
        assert!(
            again.is_ok(),
            "validation {at}: the next upgrade runs: {again:?}"
        );
    }
}

/// #2070: an upgrade's `exec` the machine refuses for now (`ENOMEM`, no
/// memory for the new image; `EAGAIN`, a resource short for now), here the
/// first one a debug build's `SPYC_JAR_EXEC_FAULT` fails, is busy (5), not
/// failed (7): spyc stops upgrading for the session on a 7. The jar runs on,
/// and the next upgrade runs.
#[test]
fn an_exec_the_machine_refuses_for_now_is_busy_and_the_next_upgrade_runs() {
    for errno in ["NOMEM", "AGAIN"] {
        let mut jar = Jar::start_env(
            &[("SPYC_JAR_EXEC_FAULT", std::path::Path::new(errno))],
            &[],
            &sh("cat"),
        );
        let mut owner = jar.connect(Role::Owner);
        owner.send(&Msg::Replay { from: 0 }).expect("replay");
        let answer = upgrade_to(&mut owner, &next_binary(jar.dir.path()));
        assert_eq!(
            reason_of(&answer),
            Ok(reason::UPGRADE_BUSY),
            "an exec refused with E{errno} is busy: {answer:?}"
        );
        let again = upgrade(&jar, &mut owner);
        assert!(again.is_ok(), "E{errno}: the next upgrade runs: {again:?}");
    }
}

/// #2070, the holder: one ended by a signal other than a crash's before it
/// answers (an out-of-memory killer's) is the machine's doing, so busy (5),
/// not failed (7), and the next upgrade runs (owner ruling 76.6).
#[test]
fn a_holder_ended_by_a_signal_is_busy_and_the_next_upgrade_runs() {
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let ended = script(&jar, "jar-holder-ended", "hold-handover) kill -KILL $$ ;;");
    let answer = upgrade_to(&mut owner, &ended);
    assert_eq!(
        reason_of(&answer),
        Ok(reason::UPGRADE_BUSY),
        "a holder ended by SIGKILL is busy: {answer:?}"
    );
    let again = upgrade(&jar, &mut owner);
    assert!(again.is_ok(), "the next upgrade runs: {again:?}");
}

/// #2070, made by run on Linux, where `/proc` shows what a busy answer
/// left and the kernel's own `exec` errors can be had at will: a holder
/// ended by `SIGUSR1` and one that crashes, the jar's real `exec` refused
/// `ETXTBSY`, and a binary whose interpreter can't be run (`ELIBBAD`).
#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::path::Path;

    /// A jar running `cat`, and its owner.
    fn started() -> (Jar, Client) {
        let mut jar = Jar::start(&[], &sh("cat"));
        let owner = jar.connect(Role::Owner);
        owner.send(&Msg::Replay { from: 0 }).expect("replay");
        (jar, owner)
    }

    /// The reason and text of a refusal.
    fn refused(m: &Msg) -> (u16, String) {
        match m {
            Msg::Refused { reason, why } => (*reason, why.clone()),
            other => panic!("not a refusal: {other:?}"),
        }
    }

    /// The processes whose command line names `marker`.
    fn running(marker: &str) -> Vec<String> {
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        dir.flatten()
            .filter(|e| e.file_name().to_string_lossy().parse::<u32>().is_ok())
            .filter_map(|e| {
                let cmd = std::fs::read(e.path().join("cmdline")).ok()?;
                let cmd = String::from_utf8_lossy(&cmd).replace('\0', " ");
                cmd.contains(marker)
                    .then(|| format!("{:?}: {cmd}", e.file_name()))
            })
            .collect()
    }

    /// After a refusal: at most the one kept copy, nothing of the binary
    /// left running, and the program still served.
    fn nothing_left(jar: &Jar, owner: &mut Client, marker: &str, n: u64) {
        assert!(
            copies(jar).len() <= 1,
            "one kept copy at most: {:?}",
            copies(jar)
        );
        eventually(&format!("nothing of {marker} left running"), || {
            running(marker).is_empty()
        });
        owner.send(&Msg::Ping { n }).expect("ping");
        recv_matching(owner, |m| matches!(m, Msg::Pong { n: got } if *got == n));
    }

    /// A holder that exits 71, then is ended by `SIGUSR1`, then crashes
    /// (`SIGSEGV`), then holds: busy, busy, failed, then upgraded to that
    /// same binary. Any signal but a crash's is the machine's, not `SIGKILL`
    /// alone, and a crash is the holder's own (owner ruling 76.6).
    #[test]
    fn a_holder_that_exits_71_then_is_signalled_then_crashes_is_busy_twice_then_failed() {
        let (jar, mut owner) = started();
        let holder = script(
            &jar,
            "jar-h71",
            "hold-handover)\n  n=$(cat \"$DIR/h\" 2>/dev/null || echo 0); n=$((n + 1)); echo $n > \"$DIR/h\"\n  [ $n != 1 ] || exit 71\n  [ $n != 2 ] || kill -USR1 $$\n  [ $n != 3 ] || kill -SEGV $$\n  exec \"$REAL\" \"$@\" ;;",
        );
        for (round, want) in [
            (1u64, reason::UPGRADE_BUSY),
            (2, reason::UPGRADE_BUSY),
            (3, reason::UPGRADE_FAILED),
        ] {
            let (r, why) = refused(&upgrade_to(&mut owner, &holder));
            assert_eq!(r, want, "holder round {round}: {why}");
            nothing_left(&jar, &mut owner, "jar-h71", 10 + round);
        }
        let fourth = upgrade_to(&mut owner, &holder);
        assert!(matches!(fourth, Msg::Upgraded { .. }), "fourth: {fourth:?}");
    }

    /// The holder keeps the jar's copy of the binary open for writing, so
    /// the jar's real `exec` of it fails `ETXTBSY`: the machine's for now,
    /// busy (5), and the next upgrade runs.
    #[test]
    fn exec_txtbsy_is_busy_and_the_next_upgrade_runs() {
        let (jar, mut owner) = started();
        let bin = script(
            &jar,
            "jar-txtbsy",
            "hold-handover) chmod u+w \"$0\" && exec 9>>\"$0\"; exec \"$REAL\" \"$@\" ;;",
        );
        let (r, why) = refused(&upgrade_to(&mut owner, &bin));
        assert!(
            why.contains("os error 26"),
            "premise: the exec failed ETXTBSY: {why}"
        );
        assert_eq!(r, reason::UPGRADE_BUSY, "ETXTBSY: {why}");
        nothing_left(&jar, &mut owner, "jar-txtbsy", 31);
        let again = upgrade(&jar, &mut owner);
        assert!(again.is_ok(), "the next upgrade runs: {again:?}");
    }

    /// A copy of a dynamically linked binary of this machine at `dest`,
    /// with `interp` as its interpreter.
    fn elf_with_interp(dest: &Path, interp: &str) {
        let u16_at = |b: &[u8], o: usize| usize::from(u16::from_le_bytes([b[o], b[o + 1]]));
        let u64_at = |b: &[u8], o: usize| {
            usize::try_from(u64::from_le_bytes(b[o..o + 8].try_into().unwrap())).unwrap()
        };
        for cand in ["/bin/busybox", "/usr/bin/env", "/bin/ls", "/bin/sh"] {
            let Ok(mut b) = std::fs::read(cand) else {
                continue;
            };
            // A 64-bit little-endian ELF.
            if b.len() < 64 || &b[..4] != b"\x7fELF" || b[4] != 2 || b[5] != 1 {
                continue;
            }
            let (phoff, phentsize, phnum) = (u64_at(&b, 0x20), u16_at(&b, 0x36), u16_at(&b, 0x38));
            for i in 0..phnum {
                let ph = phoff + i * phentsize;
                // PT_INTERP
                if u32::from_le_bytes(b[ph..ph + 4].try_into().unwrap()) != 3 {
                    continue;
                }
                let (off, size) = (u64_at(&b, ph + 8), u64_at(&b, ph + 32));
                assert!(interp.len() < size, "{interp} fits {cand}'s interpreter");
                b[off..off + size].fill(0);
                b[off..off + interp.len()].copy_from_slice(interp.as_bytes());
                write_program(dest, &b).expect("write the ELF");
                return;
            }
        }
        panic!("no dynamically linked ELF on this machine");
    }

    /// An ELF in the jar's directory at `name` whose interpreter, `interp`
    /// there, isn't an ELF: the kernel refuses it `ELIBBAD`.
    fn bad_interpreter(jar: &Jar, name: &str, interp: &str) -> PathBuf {
        let interp = jar.dir.path().join(interp);
        write_program(&interp, vec![b'x'; 256]).expect("write the interpreter");
        let path = jar.dir.path().join(name);
        elf_with_interp(&path, &interp.display().to_string());
        path
    }

    /// The owner's ruling: a binary whose interpreter can't be run is the
    /// binary's fault, and the upgrade fails (7). The holder puts such a
    /// binary in place of the jar's copy, so the jar's real `exec` of it
    /// fails `ELIBBAD`.
    #[test]
    fn an_exec_refused_elibbad_fails_the_upgrade() {
        let (jar, mut owner) = started();
        bad_interpreter(&jar, "libbad", "L");
        let bin = script(
            &jar,
            "jar-libbad",
            "hold-handover) d=$(dirname \"$0\"); chmod u+w \"$d\"; cp \"$DIR/libbad\" \"$d/n\" && chmod 755 \"$d/n\" && mv -f \"$d/n\" \"$0\"; exec \"$REAL\" \"$@\" ;;",
        );
        let (r, why) = refused(&upgrade_to(&mut owner, &bin));
        assert!(
            why.contains("os error 80"),
            "premise: the exec failed ELIBBAD: {why}"
        );
        assert_eq!(r, reason::UPGRADE_FAILED, "ELIBBAD at the exec: {why}");
    }

    /// The owner's ruling, at the validator's start: the same binary named
    /// in the upgrade can't start its validator (`ELIBBAD`), and the
    /// upgrade is rejected (6), as for any binary that can't start there.
    #[test]
    fn a_validator_refused_elibbad_is_rejected() {
        let (jar, mut owner) = started();
        let bin = bad_interpreter(&jar, "jar-libbad-v", "V");
        let (r, why) = refused(&upgrade_to(&mut owner, &bin));
        assert!(
            why.contains("os error 80"),
            "premise: the start failed ELIBBAD: {why}"
        );
        assert_eq!(
            r,
            reason::UPGRADE_REJECTED,
            "ELIBBAD at the validator's start: {why}"
        );
    }
}

/// #2090, F22: an ack of the exit sent before there is one isn't taken for
/// it. The jar still sends its owner the exit when it comes, runs on until
/// that is acknowledged, and then ends.
#[test]
fn an_ack_before_the_exit_is_not_taken_for_it() {
    let mut jar = Jar::start(&[], &sh("read go; exit 3"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    owner.send(&Msg::AckExit).expect("an ack of no exit");
    owner
        .send(&Msg::Input {
            bytes: b"go\n".to_vec(),
        })
        .expect("end the program");
    loop {
        match next_msg(&mut owner) {
            Ok(Some(Msg::Exited { code, .. })) => {
                assert_eq!(code, 3, "the program's exit");
                break;
            }
            Ok(Some(Msg::Refused { reason, why })) => panic!("refused: {reason} {why}"),
            Ok(_) => {}
            Err(e) => panic!("the jar went with its program's exit unsent: {e:#}"),
        }
    }
    let answered = owner.send(&Msg::Ping { n: 1 }).map(|()| {
        loop {
            match next_msg(&mut owner) {
                Ok(Some(Msg::Pong { n: 1 })) => break true,
                Ok(_) => {}
                Err(_) => break false,
            }
        }
    });
    assert!(
        matches!(answered, Ok(true)),
        "the jar went before its exit was acknowledged: {answered:?}"
    );
    owner.send(&Msg::AckExit).expect("the exit's ack");
    assert!(jar.ended(), "the jar outlived its collected exit");
}
