//! What an upgrade answers, and what it leaves, when it doesn't happen:
//! review findings A2 (running out of time, and a transient error, is busy,
//! reason 5, never rejected, reason 6: spyc stops upgrading for the session
//! on a 6), A3 (the copy step takes only a regular file, without blocking,
//! and removes what it refused) and A9 (a validator's process group ends
//! with it, whatever the outcome).

use super::*;
use spyc_jar::proto::reason;

/// A new binary at `name` in the jar's directory: `case` does `arm` for its
/// first argument and runs the real jar for anything else. `$DIR` is the
/// jar's directory and `$REAL` the real jar.
fn script(jar: &Jar, name: &str, arm: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = jar.dir.path().join(name);
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nREAL='{}'\nDIR='{}'\ncase \"$1\" in\n{arm}\n*) exec \"$REAL\" \"$@\" ;;\nesac\n",
            env!("CARGO_BIN_EXE_spyc-jar"),
            jar.dir.path().display()
        ),
    )
    .expect("write the binary");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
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
    let made = Command::new("mkfifo").arg(&fifo).status().expect("mkfifo");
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

/// Whether process `pid` runs: there, and not a zombie waiting to be reaped.
fn alive(pid: u32) -> bool {
    if !running(pid) {
        return false;
    }
    let out = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps");
    let stat = String::from_utf8_lossy(&out.stdout);
    !stat.trim().is_empty() && !stat.trim().starts_with('Z')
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
    while children.iter().any(|c| alive(*c)) {
        if patience.over() {
            for c in &children {
                let _ = Command::new("kill").arg(c.to_string()).status();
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
    use std::os::unix::fs::PermissionsExt;
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let foreign = jar.dir.path().join("jar-foreign");
    let header: Vec<u8> = [0xfeed_facf_u32, 0x0100_0012, 0, 2, 0, 0, 0, 0]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    std::fs::write(&foreign, header).expect("write the binary");
    std::fs::set_permissions(&foreign, std::fs::Permissions::from_mode(0o755)).expect("chmod");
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

/// A 64-bit ELF header for the machine this one isn't: AArch64, or x86-64 on
/// an AArch64. Linux refuses it with `ENOEXEC`, as macOS does any ELF.
fn elf_for_another_machine() -> Vec<u8> {
    let machine: u16 = if cfg!(target_arch = "aarch64") {
        62
    } else {
        183
    };
    let mut header = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0];
    header.resize(16, 0);
    header.extend(2u16.to_le_bytes());
    header.extend(machine.to_le_bytes());
    header.extend(1u32.to_le_bytes());
    header.extend(0x40_0000u64.to_le_bytes());
    header.extend(0u64.to_le_bytes());
    header.extend(0u64.to_le_bytes());
    header.extend(0u32.to_le_bytes());
    for half in [64u16, 56, 0, 64, 0, 0] {
        header.extend(half.to_le_bytes());
    }
    header
}

/// An upgrade to a program for another machine's kernel is rejected (6),
/// never busy (5): asking again can't help, on a host of another arch as on
/// this one. Where the platform hands a file it can't run to `/bin/sh`, the
/// shell's failure is a non-zero exit, rejected too.
#[test]
fn an_upgrade_to_a_program_for_another_machine_is_rejected() {
    use std::os::unix::fs::PermissionsExt;
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let foreign = jar.dir.path().join("jar-elf-foreign");
    std::fs::write(&foreign, elf_for_another_machine()).expect("write the binary");
    std::fs::set_permissions(&foreign, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let answer = upgrade_to(&mut owner, &foreign);
    assert_eq!(
        reason_of(&answer),
        Ok(reason::UPGRADE_REJECTED),
        "a program for another machine is rejected: {answer:?}"
    );
}

/// A file that is no program at all, text without a `#!` line or nothing but
/// zeros, is rejected (6), never busy (5), whatever its mode: the jar's copy
/// of it can't run, or runs as a shell script that fails or proves nothing.
#[test]
fn an_upgrade_to_a_file_that_is_no_program_is_rejected() {
    use std::os::unix::fs::PermissionsExt;
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let cases: [(&str, Vec<u8>, u32); 2] = [
        ("jar-text", b"this is not a program\n".to_vec(), 0o644),
        ("jar-zeros", vec![0; 4096], 0o755),
    ];
    for (name, bytes, mode) in cases {
        let path = jar.dir.path().join(name);
        std::fs::write(&path, bytes).expect("write the file");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("chmod");
        let answer = upgrade_to(&mut owner, &path);
        assert_eq!(
            reason_of(&answer),
            Ok(reason::UPGRADE_REJECTED),
            "{name}, mode {mode:o}, is no program: {answer:?}"
        );
    }
}

/// A store entry the jar would run as it is, without its execute bits: its
/// start is refused with `EACCES`, the binary's fault (6), never the
/// machine's (5). The jar runs from a store of its own, as spyc starts it
/// (decision L), so the entry isn't copied.
#[test]
fn an_upgrade_to_a_store_entry_without_its_execute_bits_is_rejected() {
    use std::os::unix::fs::PermissionsExt;
    let place = tempfile::tempdir().expect("tempdir");
    let store = place.path().join("store");
    let entry = |name: &str| store.join(name).join(spyc_jar::store::ENTRY_FILE);
    let running = entry("running");
    let prelude = format!(
        "mkdir -p '{dir}' && cp \"$0\" '{running}' && : > '{marker}' && chmod 700 '{store}' && exec '{running}' \"$@\"",
        dir = store.join("running").display(),
        running = running.display(),
        marker = store.join(spyc_jar::store::MARKER).display(),
        store = store.display(),
    );
    let mut jar = Jar::start_after(&prelude, &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let target = entry("unexecutable");
    std::fs::create_dir_all(target.parent().expect("an entry")).expect("the entry");
    std::fs::copy(env!("CARGO_BIN_EXE_spyc-jar"), &target).expect("copy the jar");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    let build = described(&jar, "build");
    assert_eq!(build, "running", "premise: the jar runs from its store");
    let answer = upgrade_to(&mut owner, &target);
    assert_eq!(
        reason_of(&answer),
        Ok(reason::UPGRADE_REJECTED),
        "a store entry without its execute bits is rejected: {answer:?}"
    );
}

/// A jar's binary outside the store, without its execute bits, is copied
/// into a `0555` copy of the jar's own (decision L), so the bits it lacked
/// decide nothing: whatever the answer, it is never busy (5), which spyc
/// would ask again for.
#[test]
fn an_upgrade_to_a_jar_without_its_execute_bits_is_never_busy() {
    use std::os::unix::fs::PermissionsExt;
    let mut jar = Jar::start(&[], &sh("cat"));
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let unexecutable = jar.dir.path().join("jar-unexecutable");
    std::fs::copy(env!("CARGO_BIN_EXE_spyc-jar"), &unexecutable).expect("copy the jar");
    std::fs::set_permissions(&unexecutable, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    let answer = upgrade_to(&mut owner, &unexecutable);
    assert!(
        matches!(answer, Msg::Upgraded { .. })
            || reason_of(&answer) == Ok(reason::UPGRADE_REJECTED),
        "upgraded or rejected, never busy: {answer:?}"
    );
}
