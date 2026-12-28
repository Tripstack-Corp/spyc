//! `:remote connect` through a jump host's own `ssh` that the user's other
//! sessions share, what a failed connect gives as the reason, a push cut off
//! by a signal or a closed window, and an install that moves a link.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use super::super::fork_lock::{self, Fork as _};
use super::super::ssh_host::SshHost;
use super::super::{Far, NAME, connect, names_in, patience, settled_entry, this_build};
use super::refuter::{EndsSshs, own_copy, spycs_pid, sshs_under};
use super::{ENDED, Spyc, masters_under, scratch};
use spyc::remote::Failure;

/// The configuration's lines for a host behind `jumpbox`, the harness's own
/// `sshd` logged in to with its key, whose entry also holds `lines`.
fn through_jumpbox(host: &SshHost, lines: &str) -> String {
    let config = std::path::PathBuf::from(&host.client().args[1]);
    let harness = config.parent().expect("the harness's directory");
    format!(
        "  ProxyJump jumpbox\nHost jumpbox\n  HostName 127.0.0.1\n  Port {}\n  \
         HostKeyAlias spyc-test-remote\n  UserKnownHostsFile {}\n  \
         GlobalKnownHostsFile /dev/null\n  IdentityFile {}\n  IdentitiesOnly yes\n  \
         IdentityAgent none\n{lines}Host spyc-test-remote\n",
        host.port(),
        harness.join("known_hosts").display(),
        harness.join("client_key").display(),
    )
}

/// The user's own session on the jump host, through the connection the
/// jump's `ssh` keeps (`ControlMaster auto` with a `ControlPersist`), outlives
/// `:q`. With no `ControlPersist` a plain `ssh` to the host cuts it too as it
/// ends.
#[test]
fn quitting_leaves_the_users_own_session_through_a_persisting_jump() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let shared = root.join("jump.sock");
    let lines = format!(
        "  ControlMaster auto\n  ControlPath {}\n  ControlPersist 60\n",
        shared.display()
    );
    let spyc = Spyc::start_with_config(&root, &host, &through_jumpbox(&host, &lines));
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    spyc.wait_shown("ready, ");
    assert!(shared.exists(), "premise: the jump's ssh keeps a master");
    let session = users_session(&host, &root, &shared);
    spyc.type_keys(b":q\r");
    spyc.wait_shown(ENDED);
    assert_eq!(status_of(session), Some(7), "the user's session was cut");
}

/// A session of the user's own on the jump host through the master at
/// `shared`, running: it ends by itself with status 7 after 20 s.
fn users_session(host: &SshHost, root: &Path, shared: &Path) -> std::process::Child {
    let began = root.join("began");
    let session = Command::new(&host.client().program)
        .arg("-F")
        .arg(root.join("ssh_config_of_the_user"))
        .arg("-S")
        .arg(shared)
        .args(["-o", "ProxyCommand=false", "jumpbox"])
        .arg(format!("touch {}; sleep 20; exit 7", began.display()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .fork_spawn()
        .expect("the user's own session");
    patience::until_seen(
        "the user's session to run on the jump host",
        Duration::from_millis(50),
        || began.exists(),
        || format!("{:?}", sshs_under(root)),
    );
    session
}

fn status_of(mut session: std::process::Child) -> Option<i32> {
    session.wait().expect("the user's session's end").code()
}

/// A host that is down behind a jump host that is up: the connect names
/// that, as `ssh` does.
#[test]
fn a_host_down_behind_a_jump_host_says_it_refused() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let port = {
        let free = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
        free.local_addr().expect("its address").port()
    };
    let lines = through_jumpbox(&host, "  ControlPath none\n");
    // The first value ssh reads holds: this port, not the harness's.
    let spyc = Spyc::start_with_config(&root, &host, &format!("  Port {port}\n{lines}"));
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    spyc.wait_shown("connect: ");
    std::thread::sleep(Duration::from_millis(500));
    let text = spyc.text();
    let at = text.rfind("connect: ").expect("the failure");
    let shown: String = text[at..].chars().take(120).collect();
    eprintln!("shown: {shown:?}");
    assert!(shown.contains("refused"), "{shown:?}");
}

/// A host that drops the connection behind a jump host whose `ssh` first
/// warned of something harmless, a key accepted: the warning isn't why.
#[test]
fn a_jump_hosts_warning_is_not_why_a_connect_failed() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let drops = std::net::TcpListener::bind("127.0.0.1:0").expect("a host that drops");
    let port = drops.local_addr().expect("its address").port();
    std::thread::spawn(move || {
        for taken in drops.incoming() {
            drop(taken);
        }
    });
    let known = root.join("known_hosts_of_the_jump");
    fork_lock::write_file(&known, "").expect("an empty known_hosts");
    let lines = through_jumpbox(&host, "  ControlPath none\n").replacen(
        "  UserKnownHostsFile ",
        &format!(
            "  StrictHostKeyChecking accept-new\n  UserKnownHostsFile {}\n  UserKnownHostsFile ",
            known.display()
        ),
        1,
    );
    let config = format!("  Port {port}\n  LogLevel INFO\n{lines}");
    let spyc = Spyc::start_with_config(&root, &host, &config);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    spyc.wait_shown("connect: ");
    std::thread::sleep(Duration::from_millis(500));
    let text = spyc.text();
    let at = text.rfind("connect: ").expect("the failure");
    let shown: String = text[at..].chars().take(160).collect();
    eprintln!("shown: {shown:?}");
    assert!(!shown.contains("Permanently added"), "{shown:?}");
}

/// A login that waits for the user elsewhere (a check in a browser) and says
/// where: when spyc gives it up, what `ssh` said is in the failure.
#[test]
fn a_login_given_up_says_what_ssh_said() {
    let Some(mut far) = Far::start() else { return };
    let ssh = far.host.local_dir().join("ssh-that-waits");
    fork_lock::write_program(
        &ssh,
        "#!/bin/sh\ncase \" $* \" in *\" -V \"*) exit 0;; esac\n\
         echo 'To authenticate, visit: https://login.example/a1b2' >&2\nexec sleep 300\n",
    )
    .expect("an ssh that waits");
    far.ssh.program = ssh;
    let alias = far.host.client().host;
    let got = connect(&far.hosts, &far.ssh, NAME, alias, &this_build);
    eprintln!("got: {got:?}");
    assert!(
        matches!(&got, Err(Failure::CantConnect(said)) if said.contains("login.example")),
        "{got:?}"
    );
}

/// An `ssh` that warned and ended: the warning isn't given as the reason.
#[test]
fn an_ssh_that_only_warned_gave_no_reason() {
    let Some(mut far) = Far::start() else { return };
    let ssh = far.host.local_dir().join("ssh-that-warns");
    fork_lock::write_program(
        &ssh,
        "#!/bin/sh\ncase \" $* \" in *\" -V \"*) exit 0;; esac\n\
         echo 'Warning: Permanently added h to the list of known hosts.' >&2\nexit 255\n",
    )
    .expect("an ssh that warns");
    far.ssh.program = ssh;
    let alias = far.host.client().host;
    let got = connect(&far.hosts, &far.ssh, NAME, alias, &this_build);
    assert!(
        matches!(&got, Err(Failure::CantConnect(said)) if said == "ssh ended and gave no reason"),
        "{got:?}"
    );
}

/// What ends spyc with a push half sent.
enum Cut {
    Signal(rustix::process::Signal),
    Window,
}

/// spyc ended by `how` with a push half sent: no `ssh` of its is left and the
/// host keeps no part of the file.
fn cut_during_a_push(how: &Cut) {
    let Some(mut far) = Far::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let held = far.host.hold_far("cat", "head -c 65536 || exit 1");
    let own = own_copy(&root);
    let mut spyc = Spyc::start_as(&root, &far.host, "", "", &own, &[]);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    held.wait_began(|| far.host.said());
    match how {
        Cut::Signal(signal) => {
            rustix::process::kill_process(spycs_pid(&own), *signal).expect("signal spyc");
        }
        Cut::Window => spyc.close_window(),
    }
    patience::until_seen(
        "every ssh of spyc's to end",
        Duration::from_millis(50),
        || sshs_under(&root).is_empty(),
        || format!("{:?}", sshs_under(&root)),
    );
    held.go();
    assert_eq!(settled_entry(&far), Vec::<String>::new(), "left");
    far.host.kill_link();
}

#[test]
fn sigterm_during_a_push_leaves_no_ssh_and_no_part() {
    cut_during_a_push(&Cut::Signal(rustix::process::Signal::TERM));
}

#[test]
fn a_window_closed_during_a_push_leaves_no_ssh_and_no_part() {
    cut_during_a_push(&Cut::Window);
}

/// `SIGTERM` at any moment of a connect's start, 30 of them spread over the
/// first 600 ms: no `ssh` outlives spyc.
#[test]
fn sigterm_as_a_connect_starts_leaves_no_ssh() {
    let Some(host) = SshHost::start() else { return };
    let mut left = Vec::new();
    for round in 0..30u64 {
        let (_dir, root) = scratch();
        let _ends = EndsSshs(&root);
        let own = own_copy(&root);
        let spyc = Spyc::start_as(&root, &host, "", "", &own, &[]);
        spyc.wait_shown("\x1b[?2026l");
        let pid = spycs_pid(&own);
        spyc.type_keys(b":remote connect far\r");
        std::thread::sleep(Duration::from_millis(round * 20));
        rustix::process::kill_process(pid, rustix::process::Signal::TERM).expect("signal spyc");
        spyc.wait_shown(ENDED);
        std::thread::sleep(Duration::from_secs(1));
        let masters = masters_under(&root);
        if !masters.is_empty() {
            left.push((round * 20, masters));
        }
    }
    assert!(left.is_empty(), "(ms, masters left): {left:?}");
}

/// spyc started by a link that an install then points at another build, as
/// Homebrew does, the old build still where it was or taken away: it sends
/// nothing and says to restart.
#[test]
fn a_link_an_install_moved_says_to_restart_spyc() {
    for take_old in [false, true] {
        let Some(host) = SshHost::start() else { return };
        let (_dir, root) = scratch();
        let _ends = EndsSshs(&root);
        let own = own_copy(&root);
        let link = root.join("linked-spyc");
        let point = |to: &Path| {
            let next = root.join("next");
            std::os::unix::fs::symlink(to, &next).expect("a link");
            std::fs::rename(&next, &link).expect("put it in place");
        };
        point(&own);
        let spyc = Spyc::start_as(&root, &host, "", "", &link, &[]);
        spyc.wait_shown("\x1b[?2026l");
        let newer = root.join("newer-spyc");
        fork_lock::write_program(&newer, "#!/bin/sh\necho another build\n").expect("another");
        point(&newer);
        if take_old {
            std::fs::remove_dir_all(root.join("own")).expect("take the old build away");
        }
        spyc.type_keys(b":remote connect far\r");
        spyc.wait_shown("restart spyc");
        let store = host.remote_dir().join(".local/state/spyc/jar-bin");
        assert_eq!(names_in(&store), Vec::<String>::new(), "sent ({take_old})");
    }
}

/// `:q` with the hosts list open while `ssh -G`, asked where a host is, waits on a
/// command of the user's (`Match exec`): both have ended once spyc has.
#[test]
fn quitting_ends_an_ssh_asked_for_an_address() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let asked = root.join("asked");
    let before = format!(
        "case \" $* \" in *' -G '*) sleep 600 & echo $! $$ > '{0}.new'; \
         mv '{0}.new' '{0}'; wait; exit;; esac",
        asked.display()
    );
    let program = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let spyc = Spyc::start_as(&root, &host, "", &before, program, &[]);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b" h");
    patience::until_seen(
        "spyc to ask ssh for the address",
        Duration::from_millis(20),
        || asked.exists(),
        || format!("{:?}", spyc.text()),
    );
    let pids: Vec<u32> = std::fs::read_to_string(&asked)
        .expect("the stand-in's pids")
        .split_whitespace()
        .map(|pid| pid.parse().expect("a pid"))
        .collect();
    assert_eq!(pids.len(), 2, "premise: {pids:?}");
    spyc.type_keys(b"q");
    spyc.type_keys(b":q\r");
    spyc.wait_shown(ENDED);
    let runs = |pid: &u32| {
        let pid = i32::try_from(*pid).ok();
        let pid = pid.and_then(rustix::process::Pid::from_raw);
        pid.is_some_and(|pid| rustix::process::test_kill_process(pid).is_ok())
    };
    let left: Vec<u32> = pids.into_iter().filter(runs).collect();
    super::end_by_pid(&left);
    assert_eq!(left, Vec::<u32>::new(), "left running once spyc ended");
}
