//! No `ssh` of spyc's outlives it or a connect it gave up, however spyc ends
//! and whatever the user's configuration makes that `ssh` start: a jump
//! host's `ssh` that waits on a silent host or would ask for a passphrase, a
//! terminal closed under spyc, a hangup, a crash of spyc's own. And no spyc
//! but the one running goes to a host, whatever an upgrade left at its path.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use spyc::remote::Failure;

use super::super::fork_lock::Fork as _;
use super::super::ssh_host::SshHost;
use super::super::{Far, NAME, connect, fork_lock, names_in, patience, running, this_build};
use super::refuter::{EndsSshs, own_copy, spycs_pid, sshs_under};
use super::{ENDED, EndsMasters, Spyc, masters_under, scratch};

/// Wait until no `ssh` naming `root` runs. They end at a signal, a moment
/// after spyc has.
fn wait_no_ssh(root: &Path) {
    patience::until_seen(
        "every ssh spyc started to end",
        Duration::from_millis(50),
        || sshs_under(root).is_empty(),
        || format!("{:?}", sshs_under(root)),
    );
}

/// A spyc killed outright can end no master. The next one to connect ends what it
/// left, and leaves alone the master of a spyc that runs.
#[test]
fn a_killed_spycs_master_is_ended_by_the_next_spyc() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsMasters(&root);
    let own = own_copy(&root);
    let connects = |spyc: Spyc| {
        let before = masters_under(&root);
        spyc.wait_shown("\x1b[?2026l");
        spyc.type_keys(b":remote connect far\r");
        spyc.wait_shown("ready, ");
        let made = masters_under(&root);
        let made: Vec<u32> = made.into_iter().filter(|m| !before.contains(m)).collect();
        let [made] = made.as_slice() else {
            panic!("premise: a master of its own: {made:?}");
        };
        (spyc, *made)
    };
    let (_runs, its) = connects(Spyc::start(&root, &host));
    let (_killed, left) = connects(Spyc::start_as(&root, &host, "", "", &own, &[]));
    let _ = rustix::process::kill_process(spycs_pid(&own), rustix::process::Signal::KILL);
    assert!(masters_under(&root).contains(&left), "premise: it is left");
    let (_next, _) = connects(Spyc::start(&root, &host));
    patience::until_seen(
        "the master left to end",
        Duration::from_millis(50),
        || !masters_under(&root).contains(&left),
        || format!("{:?}", masters_under(&root)),
    );
    assert!(
        masters_under(&root).contains(&its),
        "a running spyc's ended"
    );
}

/// spyc connected to its host, `far`, with one master.
fn connected(spyc: &Spyc, root: &Path) {
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    spyc.wait_shown("ready, ");
    assert_eq!(masters_under(root).len(), 1, "premise: a master");
}

/// The configuration's lines for a host behind the jump host `jumpbox` at
/// `port`, whose entry also holds `lines`.
fn behind(port: u16, lines: &str) -> String {
    format!(
        "  ProxyJump jumpbox\nHost jumpbox\n  HostName 127.0.0.1\n  Port {port}\n  \
         GlobalKnownHostsFile /dev/null\n  IdentitiesOnly yes\n  IdentityAgent none\n  \
         ControlPath none\n{lines}Host spyc-test-remote\n"
    )
}

/// `:q` while the jump's `ssh` waits for a jump host that takes the
/// connection and says nothing: it ends with spyc.
#[test]
fn quitting_while_a_jump_host_says_nothing_leaves_no_ssh() {
    let Some(host) = SshHost::start() else { return };
    let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("a port that never answers");
    let port = silent.local_addr().expect("its address").port();
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let spyc = Spyc::start_with_config(&root, &host, &behind(port, ""));
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    patience::until_seen(
        "the jump's ssh to start",
        Duration::from_millis(50),
        || sshs_under(&root).iter().any(|(_, a)| a.contains("-W")),
        || format!("{:?}", sshs_under(&root)),
    );
    spyc.type_keys(b":q\r");
    spyc.wait_shown(ENDED);
    wait_no_ssh(&root);
}

/// A master that ends by itself and leaves the program it reached the host
/// through running: spyc, which gives the connect up, ends that program too.
#[test]
fn a_connect_given_up_ends_what_its_ssh_left_running() {
    let Some(mut far) = Far::start() else { return };
    let dir = far.host.local_dir();
    let left = dir.join("left.pid");
    let ssh = dir.join("ssh-that-leaves-one");
    fork_lock::write_program(
        &ssh,
        format!(
            "#!/bin/sh\ncase \" $* \" in *\" -V \"*) exit 0;; esac\n\
             sleep 300 &\necho $! > '{}'\necho gave up >&2\nexit 255\n",
            left.display()
        ),
    )
    .expect("an ssh that leaves a program running");
    far.ssh.program = ssh;
    let alias = far.host.client().host;
    let got = connect(&far.hosts, &far.ssh, NAME, alias, &this_build);
    assert!(
        matches!(&got, Err(Failure::CantConnect(said)) if said == "gave up"),
        "{got:?}"
    );
    let pid: i32 = std::fs::read_to_string(&left)
        .expect("premise: the program it started")
        .trim()
        .parse()
        .expect("its pid");
    patience::until_seen(
        "the program its ssh left to end",
        Duration::from_millis(20),
        || !running::runs(pid),
        || format!("{pid} runs"),
    );
}

/// A jump host whose key has a passphrase, on a desktop whose `ssh` would
/// ask for it in a window (`SSH_ASKPASS`): neither the terminal nor a window
/// asks, and spyc says why it can't connect.
#[test]
fn a_jump_hosts_passphrase_is_asked_for_nowhere() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let config = PathBuf::from(&host.client().args[1]);
    let harness = config.parent().expect("the harness's directory");
    let key = root.join("locked_key");
    for (from, to) in [
        ("client_key", key.clone()),
        ("client_key.pub", root.join("locked_key.pub")),
    ] {
        let bytes = std::fs::read(harness.join(from)).expect("read the harness's key");
        fork_lock::write_file(&to, bytes).expect("copy the key");
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o600);
        std::fs::set_permissions(&to, mode).expect("the key's mode");
    }
    let locked = Command::new(fork_lock::tool("ssh-keygen"))
        .args(["-q", "-p", "-P", "", "-N", "a passphrase", "-f"])
        .arg(&key)
        .fork_output()
        .expect("run ssh-keygen");
    assert!(locked.status.success(), "premise: a passphrase: {locked:?}");
    let lines = format!(
        "  HostKeyAlias spyc-test-remote\n  UserKnownHostsFile {}\n  IdentityFile {}\n",
        harness.join("known_hosts").display(),
        key.display()
    );
    let (askpass, asked) = (root.join("askpass"), root.join("asked"));
    fork_lock::write_program(
        &askpass,
        format!("#!/bin/sh\necho \"$*\" >> '{}'\nexit 1\n", asked.display()),
    )
    .expect("a program that asks in a window");
    let spyc = Spyc::start_as(
        &root,
        &host,
        &behind(host.port(), &lines),
        "",
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        &[
            ("DISPLAY", Path::new(":9")),
            ("SSH_ASKPASS", &askpass),
            ("SSH_ASKPASS_REQUIRE", Path::new("prefer")),
        ],
    );
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    patience::until_seen(
        "the connect to fail or ssh to ask",
        Duration::from_millis(50),
        || {
            let text = spyc.text();
            text.contains("connect: ") || text.contains("passphrase") || asked.exists()
        },
        || format!("{:?}", spyc.text()),
    );
    let text = spyc.text();
    assert!(!text.contains("passphrase"), "asked on the terminal");
    assert!(!asked.exists(), "asked in a window");
    spyc.wait_shown("Permission denied");
}

/// The jump host's own reason, which its `ssh` gives before spyc's says only
/// that its connection closed, is what spyc shows. The harness's `LogLevel
/// ERROR` hides that last line, which a user's `ssh` says, so not that level.
#[test]
fn a_jump_hosts_refusal_is_what_the_connect_says() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let known = root.join("no_known_hosts");
    fork_lock::write_file(&known, "").expect("an empty known_hosts");
    let lines = format!("  UserKnownHostsFile {}\n", known.display());
    // The first value ssh reads holds: this level, not the harness's.
    let config = format!("  LogLevel INFO\n{}", behind(host.port(), &lines));
    let spyc = Spyc::start_with_config(&root, &host, &config);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    spyc.wait_shown("connect: ");
    spyc.wait_shown("Host key verification failed");
}

/// The window spyc runs in closed: its master goes with it, though no
/// hangup of the terminal reaches a process in a session of its own.
#[test]
fn a_closed_window_leaves_no_master() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsMasters(&root);
    let mut spyc = Spyc::start(&root, &host);
    connected(&spyc, &root);
    spyc.close_window();
    wait_no_ssh(&root);
}

/// A hangup sent to spyc, as its terminal's close or a logout sends one.
#[test]
fn a_spyc_ended_by_a_hangup_leaves_no_master() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsMasters(&root);
    let own = own_copy(&root);
    let spyc = Spyc::start_as(&root, &host, "", "", &own, &[]);
    connected(&spyc, &root);
    rustix::process::kill_process(spycs_pid(&own), rustix::process::Signal::HUP)
        .expect("signal spyc");
    spyc.wait_shown(ENDED);
    wait_no_ssh(&root);
}

/// A panic that ends spyc (`SPYC_PANIC_AT`, at its second `:` command) ends
/// its master.
#[test]
fn a_spyc_that_panics_leaves_no_master() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsMasters(&root);
    let spyc = Spyc::start_as(
        &root,
        &host,
        "",
        "",
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        &[("SPYC_PANIC_AT", Path::new("tui.command:2"))],
    );
    connected(&spyc, &root);
    spyc.type_keys(b":panic-here\r");
    spyc.wait_shown(ENDED);
    let text = spyc.text();
    assert!(text.contains("a panic at tui.command"), "premise: {text:?}");
    wait_no_ssh(&root);
}

/// spyc's file taken away while it runs, nothing in its place (Linux then
/// says it runs from `<path> (deleted)`): the connect says to restart spyc
/// and sends nothing.
#[test]
fn a_spyc_taken_away_while_it_runs_says_to_restart_it() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsMasters(&root);
    let own = own_copy(&root);
    let spyc = Spyc::start_as(&root, &host, "", "", &own, &[]);
    spyc.wait_shown("\x1b[?2026l");
    std::fs::remove_file(&own).expect("take spyc's file away");
    spyc.type_keys(b":remote connect far\r");
    spyc.wait_shown("restart spyc");
    let store = host.remote_dir().join(".local/state/spyc/jar-bin");
    assert_eq!(names_in(&store), Vec::<String>::new(), "sent");
}

/// A host whose disk fills up as spyc sends its build, in the words its own
/// `cat` has for it: spyc's store can't be written, and why.
#[test]
fn a_disk_that_fills_during_the_push_says_the_store_cant_be_written() {
    let Some(far) = Far::start() else { return };
    fork_lock::write_program(
        far.host.far_bin().join("cat"),
        "#!/bin/sh\nhead -c 65536\necho 'cat: stdout: No space left on device' >&2\nexit 1\n",
    )
    .expect("a cat whose disk is full");
    match far.connect() {
        Err(Failure::CantWrite { dir, said }) => assert!(
            dir.ends_with("/jar-bin") && said.contains("No space left"),
            "{dir}: {said}"
        ),
        other => panic!("can't write: {other:?}"),
    }
}
