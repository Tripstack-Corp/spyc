//! spyc ended as it starts the `ssh` that holds a host's connection: the
//! process is there and spyc hasn't noted its pid yet. That `ssh` ends too,
//! whatever ends spyc.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::process::Signal;

use super::super::fork_lock::Fork as _;
use super::super::ssh_host::SshHost;
use super::super::{fork_lock, names_in, patience};
use super::refuter::{EndsSshs, own_copy, spycs_pid, sshs_under};
use super::{ENDED, Spyc, masters_under, scratch};

/// The point the start is held at.
const STARTED: &str = "remote.master-started";

/// What ends spyc.
enum End {
    Signal(Signal),
    Window,
    Quit,
}

/// A spyc connecting to `host`, held with its master started and not noted.
fn held_as_it_starts(
    root: &Path,
    host: &SshHost,
) -> (Spyc, rustix::process::Pid, spyc_jar::pause::Gate) {
    let points = root.join("points");
    std::fs::create_dir(&points).expect("the pause points' directory");
    let fifo = points.join(STARTED);
    let made = std::process::Command::new(fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success());
    let own = own_copy(root);
    let vars = [
        ("SPYC_PAUSE", Path::new(STARTED)),
        ("SPYC_PAUSE_DIR", &points),
    ];
    let spyc = Spyc::start_as(root, host, "", "", &own, &vars);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    let mut held = None;
    patience::until_seen(
        "spyc to start its master",
        Duration::from_millis(10),
        || {
            held = spyc_jar::pause::Gate::open_now(&fifo).ok();
            held.is_some()
        },
        || format!("{:?}", spyc.text()),
    );
    let pid = spycs_pid(&own);
    (spyc, pid, held.expect("held at the point"))
}

fn ended_as_its_master_starts(how: &End) {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let (mut spyc, pid, held) = held_as_it_starts(&root, &host);
    match how {
        End::Signal(signal) => {
            rustix::process::kill_process(pid, *signal).expect("signal spyc");
        }
        End::Window => spyc.close_window(),
        End::Quit => spyc.type_keys(b":q\r"),
    }
    // Long enough for one that doesn't wait to be gone, and far less than
    // spyc waits for a start.
    std::thread::sleep(Duration::from_millis(100));
    drop(held);
    patience::until_seen(
        "every ssh of spyc's to end",
        Duration::from_millis(50),
        || sshs_under(&root).is_empty(),
        || format!("{:?}", sshs_under(&root)),
    );
}

#[test]
fn sigterm_as_a_master_starts_leaves_no_ssh() {
    ended_as_its_master_starts(&End::Signal(Signal::TERM));
}

#[test]
fn sighup_as_a_master_starts_leaves_no_ssh() {
    ended_as_its_master_starts(&End::Signal(Signal::HUP));
}

#[test]
fn a_window_closed_as_a_master_starts_leaves_no_ssh() {
    ended_as_its_master_starts(&End::Window);
}

#[test]
fn a_quit_as_a_master_starts_leaves_no_ssh() {
    ended_as_its_master_starts(&End::Quit);
}

/// The thread that started the `ssh` never comes to noting it, as when it waits for a
/// lock of a thread that the signal has stopped: the `ssh` ends too.
#[test]
fn an_ssh_that_spyc_never_came_to_noting_ends_with_it() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let (spyc, pid, held) = held_as_it_starts(&root, &host);
    assert_eq!(masters_under(&root).len(), 1, "premise: its ssh runs");
    rustix::process::kill_process(pid, Signal::TERM).expect("signal spyc");
    spyc.wait_shown(ENDED);
    drop(held);
    patience::until_seen(
        "its ssh to end",
        Duration::from_millis(50),
        || sshs_under(&root).is_empty(),
        || format!("{:?}", sshs_under(&root)),
    );
    assert!(!logged(&root).contains("may run on"), "{}", logged(&root));
}

/// All that spyc's log holds.
fn logged(root: &Path) -> String {
    let logs: PathBuf = root.join("state/spyc/stderr");
    names_in(&logs)
        .iter()
        .map(|name| std::fs::read_to_string(logs.join(name)).expect("spyc's log"))
        .collect()
}

/// A start that doesn't finish: spyc ends all the same, and its log says that
/// an `ssh` may run on.
#[test]
fn a_start_that_never_finishes_doesnt_keep_spyc_from_ending() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let (spyc, pid, held) = held_as_it_starts(&root, &host);
    rustix::process::kill_process(pid, Signal::TERM).expect("signal spyc");
    spyc.wait_shown(ENDED);
    drop(held);
    assert_eq!(masters_under(&root).len(), 1, "premise: its ssh runs");
    let logs: PathBuf = root.join("state/spyc/stderr");
    let said: String = names_in(&logs)
        .iter()
        .map(|name| std::fs::read_to_string(logs.join(name)).expect("spyc's log"))
        .collect();
    assert!(said.contains("may run on"), "{said:?}");
}