//! A live remote tab on a real OpenSSH host (`tests/common/ssh_host.rs`,
//! #2182), through each way its link fails: the far `sshd` killed
//! mid-output, stopped (a half-open link), and this side's master killed.
//! Each checks the tab's end, what was typed while its host was connected
//! again, and the take-back of the same program by its token and instance.
//! Each skips, saying why, where OpenSSH can't run; on CI's Linux jobs it
//! fails instead.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::super::place::{Place, RemotePlace};
use super::super::test_dir::TestDir;
use super::super::{Jarred, Lost, Spec, spawn, tokens};
use super::ssh_tests::ssh_host::SshHost;
use super::ssh_tests::{field, places, spec};
use super::{Host, RemoteJar, set_host};
use crate::pane::pty_host::PtyHost;
use crate::pane::{Pane, PaneWake};
use crate::patience::Patience;

/// How often a test looks again at what it waits for.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

const SIZE: (u16, u16) = (24, 80);

/// How a test's link fails.
#[derive(Clone, Copy, Debug)]
enum Fault {
    /// The far `sshd` killed, mid-output.
    KillFar,
    /// The far `sshd` stopped past the jar's deadline (R21), then let go.
    Stall,
    /// This side's master killed.
    KillMaster,
}

/// The test's host as spyc's connection to it: the harness's master, made
/// again on asking.
struct Harness {
    ssh: Mutex<SshHost>,
    at: RemotePlace,
    reconnects: AtomicUsize,
}

impl Harness {
    fn ssh(&self) -> std::sync::MutexGuard<'_, SshHost> {
        self.ssh.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Host for Harness {
    fn place(&self) -> Option<RemotePlace> {
        Some(self.at.clone())
    }

    fn reconnect(&self) -> anyhow::Result<RemotePlace> {
        self.reconnects.fetch_add(1, SeqCst);
        self.ssh().reconnect();
        Ok(self.at.clone())
    }
}

/// Start `spec`'s tab running `script` in `sh`.
fn start(spec: &Spec, script: &str, dir: &Path) -> anyhow::Result<Jarred> {
    spawn(
        spec,
        "sh",
        &["sh".into(), "-c".into(), script.into()],
        dir,
        SIZE,
        &[],
        (
            crate::pane::earlier::Earlier::None,
            &crate::pane::earlier::Forget::default(),
        ),
    )
}

/// The tab's end once its connection has recorded one, its output drained
/// meanwhile.
fn end_of(pty: &mut PtyHost, said: &dyn Fn() -> String) -> portable_pty::ExitStatus {
    let mut patience = Patience::new("the remote tab's connection to record its end");
    loop {
        pty.drain(|_| {});
        if let Some(status) = pty.child.try_wait().unwrap() {
            return status;
        }
        patience.tick(said);
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// Wait until the far program has written `line` to `got`.
fn written(got: &Path, line: &str, pty: &mut PtyHost, said: &dyn Fn() -> String) {
    let mut patience = Patience::new("the far program to read what the tab sent");
    while !std::fs::read_to_string(got).is_ok_and(|s| s.lines().any(|l| l == line)) {
        pty.drain(|_| {});
        patience.tick(said);
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// A live remote tab whose link fails by `fault` ends `[detached]`, its
/// token kept; while it is taken back its stand-in holds what is typed and
/// sends none of it anywhere; and the same program is taken back by its
/// token and instance, through a new connection when the old one is gone.
/// Once the test is over, nothing it started through its host runs.
fn a_live_tab_is_taken_back_after(fault: Fault, tag: &str) {
    let Some(ssh) = SshHost::start() else {
        return;
    };
    let scratch = ssh.scratch();
    taken_back_after(ssh, fault, tag);
    super::ssh_tests::ssh_host::nothing_runs_from(&scratch);
}

fn taken_back_after(ssh: SshHost, fault: Fault, tag: &str) {
    let dir = TestDir::new(tag);
    let (place, at) = places(dir.path(), &ssh);
    let name = format!("ssh-{tag}");
    let at = RemotePlace {
        host: name.clone(),
        ..at
    };
    let harness = Arc::new(Harness {
        ssh: Mutex::new(ssh),
        at: at.clone(),
        reconnects: AtomicUsize::new(0),
    });
    let _host = set_host(&name, Arc::clone(&harness) as Arc<dyn Host>);
    let said = || harness.ssh().said();
    // The far side is this machine: what the far program reads, it writes
    // where the test reads it.
    let got = PathBuf::from(&at.sockets).join("got");
    let script = crate::test_programs::ticks_and_copies_to(&got);
    let jarred = start(&spec(place.clone(), at.clone(), None), &script, dir.path())
        .unwrap_or_else(|e| panic!("the remote start: {e:#}\n{}", said()));
    let jar = jarred.remote.clone().expect("the start's record");
    let far = PathBuf::from(&jar.socket);
    let program = field(&far, "program_pid").expect("the program runs");
    let forward = at.forward_of(&jar.socket);
    let mut pty = PtyHost::around_jar(jarred, SIZE).unwrap();
    pty.write_all(b"BEFORE\n").unwrap();
    written(&got, "BEFORE", &mut pty, &said);
    match fault {
        Fault::KillFar => harness.ssh().kill_link(),
        Fault::KillMaster => harness.ssh().kill_master(),
        Fault::Stall => {
            let stall = harness.ssh().stall_link();
            // R21: the jar lets go of an owner silent past its deadline, its
            // program running on; the stopped link carries none of it.
            let mut patience = Patience::new("the far jar to let go of its silent owner");
            while field(&far, "owner").is_some_and(|o| o.starts_with("connected")) {
                pty.drain(|_| {});
                patience.tick(said);
                std::thread::sleep(LOOK_AGAIN);
            }
            drop(stall);
        }
    }
    let status = end_of(&mut pty, &said);
    assert_eq!(
        status.signal(),
        Some(Lost::Held.label()),
        "the tab's end with its link ({fault:?})"
    );
    assert!(
        tokens::load(&place, &forward).is_some(),
        "the far jar's token went with its link ({fault:?})"
    );
    // Taken back as spyc takes back a tab whose connection ended.
    let wake: PaneWake = Arc::new(|| {});
    let (stand_in, watch) = super::super::starting_watched("taking it back", None, SIZE);
    let mut pane = Pane::standing_in(stand_in, true, SIZE, wake)
        .unwrap()
        .started_by(watch.clone());
    watch.reconnecting(&name);
    pane.send_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('t'),
        crossterm::event::KeyModifiers::NONE,
    ))
    .unwrap();
    pane.send_bytes(b"YPED\n").unwrap();
    let back = start(
        &retaking(place, &jar).watched(Some(watch)),
        "echo STARTED-AGAIN",
        dir.path(),
    )
    .unwrap_or_else(|e| panic!("the take-back: {e:#}\n{}", said()));
    assert!(
        back.adoption.is_some(),
        "the tab wasn't taken back ({fault:?})"
    );
    assert_eq!(back.remote.as_ref(), Some(&jar), "the tab's record");
    assert_eq!(back.process, None, "a far jar named as a process here");
    assert_eq!(
        field(&far, "program_pid"),
        Some(program),
        "the program started again ({fault:?})"
    );
    assert_eq!(
        pane.take_held_input().len(),
        2,
        "what was typed while the tab was taken back ({fault:?})"
    );
    assert!(
        !std::fs::read_to_string(&got)
            .unwrap_or_default()
            .contains("YPED"),
        "what was typed while the host was connected again went to the program early"
    );
    let reconnects = harness.reconnects.load(SeqCst);
    match fault {
        Fault::KillFar | Fault::KillMaster => {
            assert!(reconnects >= 1, "the lost connection wasn't made again");
        }
        Fault::Stall => assert_eq!(reconnects, 0, "a standing connection was made again"),
    }
    let mut pty = PtyHost::around_jar(back, SIZE).unwrap();
    pty.write_all(b"AFTER\n").unwrap();
    written(&got, "AFTER", &mut pty, &said);
}

/// `place`'s spec taking back the live tab of `jar` on its host, through
/// spyc's connection to it.
fn retaking(place: Place, jar: &RemoteJar) -> Spec {
    spec(place, host_place(&jar.host), None).retaking_far(jar)
}

/// The place spyc's connection to `name` gives.
fn host_place(name: &str) -> RemotePlace {
    super::host(name)
        .and_then(|h| h.place())
        .expect("the test's host is connected")
}

#[test]
fn a_live_tab_is_taken_back_after_its_far_sshd_is_killed_mid_output() {
    a_live_tab_is_taken_back_after(Fault::KillFar, "lkf");
}

#[test]
fn a_live_tab_is_taken_back_after_its_link_stalls_past_the_jars_deadline() {
    a_live_tab_is_taken_back_after(Fault::Stall, "lks");
}

#[test]
fn a_live_tab_is_taken_back_after_its_master_is_killed() {
    a_live_tab_is_taken_back_after(Fault::KillMaster, "lkm");
}
