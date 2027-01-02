//! What a user, a host or a second spyc can do to a `:remote connect` that
//! the branch's own tests don't try: a jump host's `ssh`, a quit before the
//! login, a host's words on the screen, a shell that greets, a host whose
//! disk is full or `noexec`, the link gone at each step, and two spycs.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use spyc::remote::{Failure, Hosts};

use super::super::fork_lock::Fork as _;
use super::super::ssh_host::SshHost;
use super::super::{
    Far, connect, connect_bounded, connect_through, fork_lock, holds_this_build,
    holds_this_build_whole, names_in, patience, processes_naming, settled_entry, this_build,
    this_build_whole, with_config,
};
use super::{ENDED, EndsMasters, Spyc, end_by_pid, masters_under, scratch};

/// Every process naming `root` that is an `ssh`, whatever it is for.
pub fn sshs_under(root: &Path) -> Vec<(u32, String)> {
    processes_naming(&root.display().to_string())
        .into_iter()
        .filter(|(_, args)| args.contains("ssh") && !args.contains(ENDED))
        .collect()
}

/// Ends, when dropped, every `ssh` naming its directory.
pub struct EndsSshs<'a>(pub &'a Path);

impl Drop for EndsSshs<'_> {
    fn drop(&mut self) {
        let pids: Vec<u32> = sshs_under(self.0).into_iter().map(|(p, _)| p).collect();
        end_by_pid(&pids);
    }
}

/// The configuration's lines for a host behind a jump host whose key this
/// machine has never seen: the harness's own `sshd`, under another name.
/// Nothing in it reads the account's own `~/.ssh`.
fn behind_a_jump_host(root: &Path, host: &SshHost) -> String {
    let known = root.join("known_hosts_of_the_jump");
    fork_lock::write_file(&known, "").expect("an empty known_hosts");
    format!(
        "  ProxyJump jumpbox\nHost jumpbox\n  HostName 127.0.0.1\n  Port {}\n  \
         UserKnownHostsFile {}\n  GlobalKnownHostsFile /dev/null\n  IdentityFile {}\n  \
         IdentitiesOnly yes\n  IdentityAgent none\n  ControlPath none\nHost spyc-test-remote\n",
        host.port(),
        known.display(),
        root.join("no-such-key").display(),
    )
}

/// A host behind a jump host whose key was never accepted: spyc never asks,
/// so the jump's `ssh` writes nothing on spyc's terminal and reads none of
/// its keys, and spyc says it can't connect.
#[test]
fn a_jump_host_never_asks_on_spycs_terminal() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let lines = behind_a_jump_host(&root, &host);
    let spyc = Spyc::start_with_config(&root, &host, &lines);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    patience::until_seen(
        "the connect to fail or the jump's ssh to ask",
        Duration::from_millis(50),
        || spyc.text().contains("connect: ") || spyc.text().contains("authenticity"),
        || format!("{:?}", spyc.text()),
    );
    let text = spyc.text();
    let asked = text.find("The authenticity").map(|at| {
        text[at..]
            .chars()
            .take(260)
            .collect::<String>()
            .escape_debug()
            .to_string()
    });
    assert_eq!(asked, None, "ssh asked on spyc's terminal");
}

/// `:q` while the jump's `ssh` waits: no `ssh` is left on the terminal.
#[test]
fn quitting_while_a_jump_host_asks_leaves_no_ssh() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let lines = behind_a_jump_host(&root, &host);
    let spyc = Spyc::start_with_config(&root, &host, &lines);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    patience::until_seen(
        "the connect to fail or the jump's ssh to ask",
        Duration::from_millis(50),
        || spyc.text().contains("connect: ") || spyc.text().contains("authenticity"),
        || format!("{:?}", spyc.text()),
    );
    // The jump's ssh and spyc read one terminal, each taking some of the keys.
    let mut tries = 0;
    while !spyc.text().contains(ENDED) && tries < 60 {
        spyc.type_keys(b"\x1b:q\r");
        std::thread::sleep(Duration::from_millis(250));
        tries += 1;
    }
    eprintln!(":q typed {tries} times before spyc ended");
    std::thread::sleep(Duration::from_secs(1));
    let left = sshs_under(&root);
    assert!(
        spyc.text().contains(ENDED) && tries <= 2 && left.is_empty(),
        "{tries} :q, ended: {}, left: {left:?}",
        spyc.text().contains(ENDED)
    );
}

/// Keys typed to spyc answer no question of a jump host's `ssh`: a `yes`
/// typed in spyc accepts no host key.
#[test]
fn keys_typed_to_spyc_never_accept_a_jump_hosts_key() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let lines = behind_a_jump_host(&root, &host);
    let spyc = Spyc::start_with_config(&root, &host, &lines);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    patience::until_seen(
        "the connect to fail or the jump's ssh to ask",
        Duration::from_millis(50),
        || spyc.text().contains("connect: ") || spyc.text().contains("authenticity"),
        || format!("{:?}", spyc.text()),
    );
    let known = root.join("known_hosts_of_the_jump");
    let accepted = || std::fs::read_to_string(&known).expect("read known_hosts");
    let mut typed = 0;
    while typed < 60 && accepted().is_empty() {
        spyc.type_keys(b"yes\r");
        typed += 1;
        std::thread::sleep(Duration::from_millis(100));
    }
    let text = spyc.text();
    eprintln!(
        "yes typed {typed} times; ssh asked again {} times; the connect ended: {}",
        text.matches("Please type").count(),
        text.contains("connect: ")
    );
    let at = text.find("The authenticity").unwrap_or(0);
    let after: String = text[at..].chars().skip(330).take(400).collect();
    eprintln!("after the question: {after:?}");
    assert_eq!(accepted(), "", "a key accepted after {typed} times yes");
}

/// spyc has given up on a host whose jump asks: nothing of that connect
/// still reads the terminal spyc runs on.
#[test]
fn a_connect_given_up_on_a_jump_host_leaves_no_ssh() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsSshs(&root);
    let lines = behind_a_jump_host(&root, &host);
    let spyc = Spyc::start_with_config(&root, &host, &lines);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    patience::until_seen(
        "the connect to fail",
        Duration::from_millis(100),
        || spyc.text().contains("connect: "),
        || format!("{:?}", spyc.text()),
    );
    let text = spyc.text();
    let at = text.rfind("connect: ").expect("the failure");
    eprintln!(
        "said: {:?}",
        text[at..].chars().take(120).collect::<String>()
    );
    std::thread::sleep(Duration::from_secs(1));
    let left = sshs_under(&root);
    assert!(left.is_empty(), "left: {left:?}");
}

/// The store made a link while spyc makes its entry: spyc refuses it and
/// writes nothing where it points.
#[test]
fn a_store_swapped_for_a_link_during_the_push_is_refused() {
    let Some(far) = Far::start() else { return };
    let elsewhere = far.host.remote_dir().join("elsewhere");
    std::fs::create_dir(&elsewhere).expect("another directory");
    let store = far.store();
    fork_lock::write_program(
        far.host.far_bin().join("mkdir"),
        format!(
            "#!/bin/sh\n/bin/mkdir \"$@\" || exit 1\n/bin/mv '{0}' '{0}.was' && /bin/ln -s '{1}' '{0}'\n",
            store.display(),
            elsewhere.display()
        ),
    )
    .expect("a mkdir that swaps the store");
    let got = far.connect();
    assert!(
        matches!(&got, Err(Failure::Untrusted(why)) if why.contains("is a link")),
        "{got:?}"
    );
    assert_eq!(names_in(&elsewhere), Vec::<String>::new(), "written there");
}

/// `:q` with a connect not yet at its login (its `ssh -V` still running):
/// that one is ended as spyc ends, and once spyc has gone no master runs.
#[test]
fn a_quit_before_the_login_leaves_no_master() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsMasters(&root);
    let (began, go) = (root.join("v.began"), root.join("v.go"));
    let before = format!(
        "case \" $* \" in *\" -V \"*) echo $$ > '{}' || exit 1; read _ < '{}';; esac",
        began.display(),
        go.display(),
    );
    let points = root.join("points");
    std::fs::create_dir(&points).expect("the pause points' directory");
    let fifo = points.join("app.gone");
    let made = std::process::Command::new(fork_lock::tool("mkfifo"))
        .arg(&go)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success());
    let made = std::process::Command::new(fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .expect("mkfifo");
    assert!(made.success());
    let spyc = Spyc::start_as(
        &root,
        &host,
        "",
        &before,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        &[
            ("SPYC_PAUSE", Path::new("app.gone")),
            ("SPYC_PAUSE_DIR", &points),
        ],
    );
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    patience::until_seen(
        "the connect to ask ssh what it knows",
        Duration::from_millis(20),
        || std::fs::read_to_string(&began).is_ok_and(|pid| pid.ends_with('\n')),
        || format!("{:?}", spyc.text()),
    );
    let asked = std::fs::read_to_string(&began).expect("its pid");
    let asked: i32 = asked.trim().parse().expect("a pid");
    spyc.type_keys(b":q\r");
    // spyc has ended its masters and stops with its process still to go.
    spyc.wait_shown("\x1b[?1049l");
    let mut held = std::fs::OpenOptions::new()
        .write(true)
        .open(&fifo)
        .expect("spyc at its pause point");
    assert!(!super::super::running::runs(asked), "ssh -V runs on");
    std::thread::sleep(Duration::from_secs(2));
    let during = masters_under(&root);
    std::io::Write::write_all(&mut held, b"x").expect("let spyc go");
    drop(held);
    spyc.wait_shown(ENDED);
    std::thread::sleep(Duration::from_secs(1));
    let left = masters_under(&root);
    end_by_pid(&left);
    assert_eq!(
        left,
        Vec::<u32>::new(),
        "masters left once spyc ended (as it ended: {during:?})"
    );
}

/// The same with nothing held: `:remote connect` and `:q` typed at once, 20
/// times. How many left a master.
#[test]
fn a_connect_and_a_quit_typed_at_once_leave_no_master() {
    let Some(host) = SshHost::start() else { return };
    let mut left_by = Vec::new();
    for round in 0..20 {
        let (_dir, root) = scratch();
        let _ends = EndsMasters(&root);
        let spyc = Spyc::start(&root, &host);
        spyc.wait_shown("\x1b[?2026l");
        spyc.type_keys(b":remote connect far\r:q\r");
        spyc.wait_shown(ENDED);
        std::thread::sleep(Duration::from_millis(1500));
        let left = masters_under(&root);
        if !left.is_empty() {
            left_by.push(round);
        }
        end_by_pid(&left);
    }
    assert_eq!(left_by, Vec::<i32>::new(), "rounds that left a master");
}

/// A spyc told to end by a signal takes its master with it.
#[test]
fn a_spyc_ended_by_sigterm_leaves_no_master() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsMasters(&root);
    let own = own_copy(&root);
    let spyc = Spyc::start_as(&root, &host, "", "", &own, &[]);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    spyc.wait_shown("ready, ");
    assert_eq!(masters_under(&root).len(), 1, "premise: a master");
    rustix::process::kill_process(spycs_pid(&own), rustix::process::Signal::TERM)
        .expect("signal spyc");
    spyc.wait_shown(ENDED);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(masters_under(&root), Vec::<u32>::new(), "masters left");
}

/// The pid of the spyc running from `own`, a copy of the test's.
pub fn spycs_pid(own: &Path) -> rustix::process::Pid {
    let named = own.display().to_string();
    processes_naming(&named)
        .into_iter()
        .find(|(_, args)| args.starts_with(&named))
        .and_then(|(pid, _)| i32::try_from(pid).ok())
        .and_then(rustix::process::Pid::from_raw)
        .expect("spyc's pid")
}

/// This build's two programs, copied under `root`: the copied spyc.
pub fn own_copy(root: &Path) -> PathBuf {
    let dir = root.join("own");
    std::fs::create_dir(&dir).expect("a directory for spyc");
    for (name, from) in [
        ("spyc", env!("CARGO_BIN_EXE_spyc")),
        ("spyc-jar", env!("CARGO_BIN_EXE_spyc-jar")),
    ] {
        // Copied by `cp`, not here: the library's own forks (its `ssh`s) hold
        // the library's lock, not this file's, and one meanwhile would keep the
        // copy open for writing: "Text file busy".
        let copied = std::process::Command::new(fork_lock::tool("cp"))
            .args([Path::new(from), &dir.join(name)])
            .fork_status()
            .expect("run cp");
        assert!(copied.success(), "copy {from}: {copied}");
    }
    dir.join("spyc")
}

/// spyc upgraded on disk while it runs (`make install`): what it puts in its
/// build's entry on the host is its build, or nothing.
#[test]
fn a_spyc_replaced_on_disk_never_puts_another_spyc_in_its_entry() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsMasters(&root);
    let own = own_copy(&root);
    let spyc = Spyc::start_as(&root, &host, "", "", &own, &[]);
    spyc.wait_shown("\x1b[?2026l");
    let newer = root.join("own/spyc.new");
    fork_lock::write_program(&newer, "#!/bin/sh\necho another build\n").expect("another spyc");
    std::fs::rename(&newer, &own).expect("put it in place");
    spyc.type_keys(b":remote connect far\r");
    patience::until_seen(
        "the connect to land",
        Duration::from_millis(50),
        || spyc.text().contains("ready, ") || spyc.text().contains("another build"),
        || format!("{:?}", spyc.text()),
    );
    let store = host.remote_dir().join(".local/state/spyc/jar-bin");
    for entry in names_in(&store) {
        let put = store.join(&entry).join("spyc");
        if let Ok(bytes) = std::fs::read(&put) {
            assert!(
                bytes == std::fs::read(env!("CARGO_BIN_EXE_spyc")).expect("read spyc"),
                "{} holds {} bytes of another build, and spyc said ready: {}",
                put.display(),
                bytes.len(),
                spyc.text().contains("ready, ")
            );
        }
    }
    let text = spyc.text();
    assert!(text.contains("restart spyc"), "says what to do: {text:?}");
}

/// A host's words reach the terminal escaped: a system's name holding a
/// right-to-left override and an escape sequence.
#[test]
fn a_hosts_words_reach_the_terminal_escaped() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsMasters(&root);
    host.put_far("uname", "Odd\u{202e}OS\u{1b}]0;owned\u{7} riscv64");
    let spyc = Spyc::start(&root, &host);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    spyc.wait_shown("no build");
    let text = spyc.text();
    let at = text
        .find("it runs")
        .expect("premise: what it runs is shown");
    eprintln!(
        "shown: {:?}",
        text[at..].chars().take(80).collect::<String>()
    );
    assert!(!text.contains("\x1b]0;owned"), "an escape sequence whole");
    assert!(
        !text.contains('\u{202e}'),
        "a right-to-left override on the terminal"
    );
}

/// `:q` with a push half sent: no master is left, and the far side keeps no
/// part of the file.
#[test]
fn quitting_during_a_push_leaves_nothing_on_the_host() {
    let Some(mut far) = Far::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsMasters(&root);
    let held = far.host.hold_far("cat", "head -c 65536 || exit 1");
    let spyc = Spyc::start(&root, &far.host);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    held.wait_began(|| far.host.said());
    spyc.type_keys(b":q\r");
    spyc.wait_shown(ENDED);
    held.go();
    let left = settled_entry(&far);
    assert_eq!(left, Vec::<String>::new(), "left in the entry");
    assert_eq!(masters_under(&root), Vec::<u32>::new(), "masters left");
    far.host.kill_link();
}

/// The link killed at each step of a connect: it is lost, nothing partial
/// stays, and the next connect readies the host.
#[test]
fn a_link_killed_at_any_step_is_lost_and_the_next_connect_finishes() {
    for step in [
        "id",
        "ls",
        "mkdir",
        "chmod",
        "wc",
        "sync",
        "mv",
        "sha256sum",
    ] {
        let Some(mut far) = Far::start() else { return };
        if step == "sha256sum" {
            far.connect().unwrap_or_else(|f| panic!("connect: {f}"));
        }
        let held = far.host.hold_far(step, ":");
        let got = connect_through(&mut far, &held, SshHost::kill_link);
        eprintln!("{step}: {:?}", got.as_ref().map_err(ToString::to_string));
        assert!(
            matches!(got, Err(Failure::Lost { .. })),
            "{step}: lost: {got:?}"
        );
        held.go();
        drop(held);
        let _ = settled_entry(&far);
        far.host.reconnect();
        let ready = far
            .connect()
            .unwrap_or_else(|f| panic!("{step}: the next connect: {f}\n{}", far.host.said()));
        assert!(holds_this_build(Path::new(&ready.entry)), "{step}");
    }
}

/// Two spycs readying one fresh host at once, five times: both succeed, and
/// the entry is this build whole with no temporary file.
#[test]
fn two_spycs_readying_a_fresh_host_at_once_both_succeed() {
    let Some(far) = Far::start() else { return };
    for round in 0..5 {
        let _ = std::fs::remove_dir_all(far.store());
        let both = [Arc::new(Hosts::default()), Arc::new(Hosts::default())];
        let got = std::thread::scope(|s| {
            let running = [(&both[0], "one"), (&both[1], "two")].map(|(hosts, name)| {
                let (ssh, alias) = (&far.ssh, far.host.client().host);
                s.spawn(move || {
                    // One copy that lasts, so that the second has one to wait for.
                    let build = if round == 0 {
                        this_build_whole
                    } else {
                        this_build
                    };
                    connect(hosts, ssh, name, alias, &build)
                })
            });
            running.map(|r| r.join().unwrap())
        });
        for one in &got {
            let ready = one
                .as_ref()
                .unwrap_or_else(|f| panic!("round {round}: {f}\n{}", far.host.said()));
            let holds = if round == 0 {
                holds_this_build_whole
            } else {
                holds_this_build
            };
            assert!(holds(Path::new(&ready.entry)), "round {round}");
        }
        let mut left = settled_entry(&far);
        left.sort();
        assert_eq!(left, ["spyc", "spyc-jar"], "round {round}");
    }
}

/// A far account whose shell says something as it starts, as an `echo` in
/// `~/.bashrc` or `~/.zshenv` does: the host is readied, or the failure
/// says what to change.
#[test]
fn a_far_shell_that_greets_is_readied_or_named() {
    let Some(far) = Far::start() else { return };
    for rc in [".zshenv", ".bashrc"] {
        fork_lock::write_file(
            far.host.remote_dir().join(rc),
            "echo Welcome to the build host\n",
        )
        .expect("the far shell's start-up file");
    }
    match far.connect() {
        Ok(ready) => assert!(ready.pushed),
        Err(failure) => {
            let said = failure.to_string();
            assert!(
                said.contains("shell") || said.contains("start-up"),
                "names the cause: {said}"
            );
        }
    }
}

/// Options a user's own `~/.ssh/config` may hold for the host.
#[test]
fn a_host_whose_ssh_config_takes_no_input_gets_this_build() {
    let mut failed = Vec::new();
    for line in ["StdinNull yes", "SessionType none", "LogLevel DEBUG"] {
        let Some(mut far) = Far::start() else { return };
        with_config(&mut far, &format!("  {line}\n"));
        match connect_bounded(&far) {
            Ok(ready) => assert!(holds_this_build(Path::new(&ready.entry)), "{line}"),
            Err(failure) => failed.push(format!("{line}: {failure}")),
        }
    }
    assert_eq!(failed, Vec::<String>::new());
}

/// A far state directory on a file system of the caller's (a full one, one
/// mounted `noexec`), named by `var`: what the user reads.
fn what_a_far_disk_says(var: &str) -> Option<String> {
    let Some(at) = std::env::var_os(var) else {
        eprintln!("skipped: no {var}");
        return None;
    };
    let at = at.into_string().expect("a path");
    let far = Far::start_far_env(&[("XDG_STATE_HOME", &at)])?;
    let got = far.connect();
    let left: Vec<String> = names_in(&Path::new(&at).join("spyc/jar-bin"))
        .into_iter()
        .flat_map(|e| names_in(&Path::new(&at).join("spyc/jar-bin").join(e)))
        .collect();
    eprintln!("{var}: left there: {left:?}");
    Some(match got {
        Ok(ready) => format!("ready: {ready:?}"),
        Err(failure) => failure.to_string(),
    })
}

/// A host whose disk is full says so in words a user can act on.
#[test]
fn a_full_far_disk_says_the_store_cant_be_written() {
    if let Some(said) = what_a_far_disk_says("SPYC_REFUTER_FULL") {
        assert!(said.contains("No space left"), "says why: {said}");
        assert!(
            said.contains("can't write") && !said.contains("Some("),
            "as documented: {said}"
        );
    }
}

/// A host whose state directory is mounted `noexec` says so.
#[test]
fn a_noexec_far_disk_says_so() {
    if let Some(said) = what_a_far_disk_says("SPYC_REFUTER_NOEXEC") {
        assert!(said.contains("noexec"), "says why: {said}");
    }
}

/// A push cut short whose `cat` ends well, as the system's does when its
/// input closes with the link: the part that came is never placed.
#[test]
fn a_push_cut_short_with_a_cat_that_ends_well_places_nothing() {
    let Some(far) = Far::start() else { return };
    fork_lock::write_program(
        far.host.far_bin().join("cat"),
        "#!/bin/sh\nexec head -c 65536\n",
    )
    .expect("a cat whose input ends early");
    let got = far.connect();
    assert!(got.is_err(), "a part of the file taken as whole: {got:?}");
    assert_eq!(settled_entry(&far), Vec::<String>::new(), "placed: {got:?}");
}
