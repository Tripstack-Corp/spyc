//! What a second refuter presses on in `:remote connect`: a jump host's own
//! `ssh` that the user's other sessions share, a jump host's words, a push cut
//! off by a signal or a closed window, and an install that moves a link.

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
/// jump's `ssh` keeps (`ControlMaster auto`), outlives `:q`, as it does the
/// end of a plain `ssh` to the host. `persist` is the entry's
/// `ControlPersist` line, or nothing.
fn users_session_outlives_a_quit(persist: &str) {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let shared = root.join("jump.sock");
    let lines = format!(
        "  ControlMaster auto\n  ControlPath {}\n{persist}",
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

/// What `ssh` itself does to that session, with no spyc: a plain `ssh` to the
/// host through the shared jump ends, by itself or by `SIGTERM`.
#[test]
fn what_a_plain_ssh_does_to_a_session_through_its_shared_jump() {
    let mut cut = Vec::new();
    for by_signal in [false, true] {
        let Some(host) = SshHost::start() else { return };
        let (_dir, root) = scratch();
        let _ends = EndsSshs(&root);
        let shared = root.join("jump.sock");
        let jump = through_jumpbox(
            &host,
            &format!("  ControlMaster auto\n  ControlPath {}\n", shared.display()),
        );
        let harness = std::fs::read_to_string(&host.client().args[1]).expect("its configuration");
        let (first, rest) = harness.split_once('\n').expect("its Host line first");
        fork_lock::write_file(
            root.join("ssh_config_of_the_user"),
            format!("{first}\n{jump}{rest}"),
        )
        .expect("write the configuration");
        let (on, go) = (root.join("on"), root.join("go"));
        let mut plain = Command::new(&host.client().program)
            .arg("-F")
            .arg(root.join("ssh_config_of_the_user"))
            .args(["-S", "none", "spyc-test-remote"])
            .arg(format!(
                "touch {}; while ! test -e {}; do sleep 0.1; done",
                on.display(),
                go.display()
            ))
            .stdin(Stdio::null())
            .fork_spawn()
            .expect("a plain ssh");
        patience::until_seen(
            "the plain ssh to log in",
            Duration::from_millis(50),
            || on.exists() && shared.exists(),
            || format!("{:?}", sshs_under(&root)),
        );
        let session = users_session(&host, &root, &shared);
        if by_signal {
            let pid = i32::try_from(plain.id()).expect("a pid");
            let pid = rustix::process::Pid::from_raw(pid).expect("a pid");
            rustix::process::kill_process(pid, rustix::process::Signal::TERM).expect("signal it");
        } else {
            fork_lock::write_file(&go, "").expect("let it end");
        }
        plain.wait().expect("the plain ssh's end");
        let code = status_of(session);
        eprintln!("plain ssh, by signal {by_signal}: the user's session ended {code:?}");
        if code != Some(7) {
            cut.push(by_signal);
        }
    }
    assert_eq!(cut, Vec::<bool>::new(), "cut by a plain ssh's end (by signal)");
}

#[test]
fn quitting_leaves_the_users_own_session_through_a_shared_jump() {
    users_session_outlives_a_quit("");
}

#[test]
fn quitting_leaves_the_users_own_session_through_a_persisting_jump() {
    users_session_outlives_a_quit("  ControlPersist 60\n");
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
