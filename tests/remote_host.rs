#![cfg(unix)]
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

//! spyc's connection to a remote host and the bootstrap through it
//! (#2182), against real OpenSSH (`common/ssh_host.rs`): one master per
//! host, every helper through it, the far side's target and directories, the
//! store entry spyc expects there, and the push of this build when it isn't
//! there. The fault points: the master killed or stalled while the bootstrap
//! asks the far side, and while a push is half sent; a store that can't be
//! written; a far side of a target with no build; an entry someone else could
//! have planted or written. Each skips, saying why,
//! where OpenSSH can't run; on CI's Linux jobs it fails instead.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use spyc::remote::{Alive, Failure, Hosts, Ready, Source, Sources, Ssh, Target, Waits};

#[path = "../src/patience.rs"]
mod patience;
#[path = "../src/running.rs"]
mod running;
#[path = "../src/test_programs.rs"]
mod test_programs;

#[path = "../src/fork_lock.rs"]
mod fork_lock;
use fork_lock::Fork;

#[path = "common/ssh_host.rs"]
mod ssh_host;
use ssh_host::{Setup, SshHost};

#[path = "../src/test_jars.rs"]
mod test_jars;

#[path = "common/screen.rs"]
mod screen;

#[path = "remote_host/compression.rs"]
mod compression;

#[path = "remote_host/quit.rs"]
mod quit;

#[path = "remote_host/far_names.rs"]
mod far_names;

#[path = "remote_host/store_rules.rs"]
mod store_rules;

#[path = "remote_host/forwards.rs"]
mod forwards;

#[path = "remote_host/far_jar.rs"]
mod far_jar;

#[path = "remote_host/old_tools.rs"]
mod old_tools;

#[path = "remote_host/own_starts.rs"]
mod own_starts;

#[path = "remote_host/lost.rs"]
mod lost;

#[path = "remote_host/jar_first.rs"]
mod jar_first;

#[path = "remote_host/hangs.rs"]
mod hangs;

use patience::Patience;

/// The name the tests give the host, as `[remote.hosts]` would.
const NAME: &str = "far";

/// A remote host, spyc's registry of masters, and how spyc's `ssh` reaches
/// the host: the harness's configuration, its control sockets in a directory
/// of the test's, and spyc's own keepalive, which a busy machine doesn't reach.
struct Far {
    host: SshHost,
    hosts: Arc<Hosts>,
    ssh: Ssh,
}

impl Far {
    fn start() -> Option<Self> {
        Self::start_far_env(&[])
    }

    /// [`Self::start`], the far side's environment also holding `vars`.
    fn start_far_env(vars: &[(&str, &str)]) -> Option<Self> {
        Self::start_set_up(&Setup {
            far_env: vars,
            ..Setup::default()
        })
    }

    /// [`Self::start`], the host as `setup` asks.
    fn start_set_up(setup: &Setup) -> Option<Self> {
        let host = SshHost::start_set_up(setup)?;
        let control = host.local_dir().join("ctl");
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
            .create(&control)
            .expect("the control sockets' directory");
        let client = host.client();
        let ssh = Ssh {
            program: client.program,
            args: client.args,
            env: client.env,
            control_dir: control,
            alive: Alive::default(),
            compression: true,
            waits: Waits::default(),
        };
        Some(Self {
            host,
            hosts: Arc::new(Hosts::default()),
            ssh,
        })
    }

    /// Have the keepalive give up on a stalled link in about two seconds: for
    /// a test that stalls one and connects no more.
    fn give_up_soon(&mut self) {
        self.ssh.alive = Alive {
            interval_secs: 1,
            count: 2,
        };
    }

    /// Connect and bootstrap, as `:remote connect` does.
    fn connect(&self) -> Result<Ready, Failure> {
        connect(
            &self.hosts,
            &self.ssh,
            NAME,
            self.host.client().host,
            &this_build,
        )
    }

    /// The far side's store, where spyc's state directory puts it.
    fn store(&self) -> PathBuf {
        self.host.remote_dir().join(".local/state/spyc/jar-bin")
    }

    /// The control sockets in the test's directory for them.
    fn sockets(&self) -> Vec<PathBuf> {
        std::fs::read_dir(&self.ssh.control_dir)
            .expect("read the control directory")
            .map(|e| e.expect("an entry").path())
            .collect()
    }
}

/// [`spyc::remote::connect`], then the wait for the `spyc` that follows its jar.
fn connect(
    hosts: &Hosts,
    ssh: &Ssh,
    name: &str,
    alias: &str,
    sources: &(dyn Fn(Target) -> Result<Sources, Failure> + Sync),
) -> Result<Ready, Failure> {
    let ready = spyc::remote::connect(hosts, ssh, name, alias, sources)?;
    hosts.wait_for_spyc(name).map_err(Failure::Other)?;
    Ok(ready)
}

/// What stands in for `spyc` where a test only connects: no test runs the one on the
/// far side, and each connect waits for it. A debug build's is a thousand times this,
/// and goes at the pace that leaves room for keys. Nothing of `spyc-jar`'s, so that one
/// put in the other's place is seen.
const SMALL_SPYC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.lock");

/// This test build's `spyc-jar` and [`SMALL_SPYC`], for this machine's own target; no
/// other.
fn this_build(target: Target) -> Result<Sources, Failure> {
    build_with(target, SMALL_SPYC)
}

/// This test build's two binaries: for a test of the copy itself, which is to last.
fn this_build_whole(target: Target) -> Result<Sources, Failure> {
    build_with(target, env!("CARGO_BIN_EXE_spyc"))
}

fn build_with(target: Target, spyc: &str) -> Result<Sources, Failure> {
    let own = Target::own().expect("premise: the tests run on a target spyc ships for");
    if target != own {
        return Err(Failure::NotCarried {
            target,
            looked: PathBuf::from("/nowhere"),
        });
    }
    let jar = PathBuf::from(env!("CARGO_BIN_EXE_spyc-jar"));
    let build = build_info(&jar).expect("the test's spyc-jar says its build");
    Ok(Sources {
        jar: Source::open(jar)?,
        spyc: Source::open(PathBuf::from(spyc))?,
        build,
    })
}

/// What `binary build-info` says, or why it said nothing.
fn build_info(binary: &Path) -> Result<(String, String), String> {
    let out = Command::new(binary)
        .arg("build-info")
        .fork_output()
        .map_err(|e| format!("run {}: {e}", binary.display()))?;
    if !out.status.success() {
        return Err(format!("{} build-info: {}", binary.display(), out.status));
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut lines = text.lines();
    Ok((
        lines.next().unwrap_or_default().to_string(),
        lines.next().unwrap_or_default().to_string(),
    ))
}

/// The entries of `dir`, by name; none when it isn't there.
fn names_in(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |entries| {
            entries
                .map(|e| {
                    e.expect("an entry")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        },
    )
}

/// A `uname -sm` of a target this machine isn't.
fn another_target() -> &'static str {
    match Target::own() {
        Some(Target::LinuxX86_64) => "Linux aarch64",
        _ => "Linux x86_64",
    }
}

/// A fresh far side: spyc puts both its binaries in the far side's store,
/// `0555`, in the entry this build's `spyc-jar` names, and that entry runs
/// as this build.
#[test]
fn a_fresh_far_side_gets_this_build_in_its_store() {
    let Some(far) = Far::start() else { return };
    let ready = far
        .connect()
        .unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    assert!(
        ready.pushed,
        "premise: an empty far side needs the build: {ready:?}"
    );
    let entry = PathBuf::from(&ready.entry);
    assert_eq!(entry.parent(), Some(far.store().as_path()), "{ready:?}");
    for name in ["spyc-jar", "spyc"] {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(entry.join(name))
            .unwrap_or_else(|e| panic!("{name} in {}: {e}", entry.display()))
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, 0o555, "{name}'s mode");
    }
    let jar = PathBuf::from(env!("CARGO_BIN_EXE_spyc-jar"));
    assert_eq!(
        build_info(&entry.join("spyc-jar")),
        build_info(&jar),
        "the far entry runs as this build"
    );
    assert_eq!(Some(ready.target), Target::own());
    assert_eq!(ready.jar, format!("{}/spyc-jar", ready.entry));
    assert!(
        ready.sockets.starts_with(&ready.runtime) && ready.sockets.ends_with("/jars"),
        "the far jars' sockets beside the far runtime directory: {ready:?}"
    );
    for path in [&ready.entry, &ready.jar, &ready.sockets] {
        assert_eq!(spyc::remote::word(path), Ok(()), "{path}");
    }
    assert!(
        names_in(&entry).iter().all(|n| !n.starts_with(".incoming")),
        "no temporary file left: {:?}",
        names_in(&entry)
    );
}

/// Connected again, spyc finds its build there and pushes nothing, through
/// the one connection it made the first time.
#[test]
fn a_second_connect_reuses_the_connection_and_pushes_nothing() {
    let Some(far) = Far::start() else { return };
    let first = far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    assert!(first.pushed, "premise: {first:?}");
    let again = far.connect().unwrap_or_else(|f| panic!("again: {f}"));
    assert!(!again.pushed, "the build was there: {again:?}");
    assert_eq!(again.entry, first.entry);
    assert_eq!(
        far.host.connections(),
        2,
        "the harness's connection and spyc's one master: {}",
        far.host.said()
    );
    assert_eq!(
        far.sockets().len(),
        1,
        "one control socket: {:?}",
        far.sockets()
    );
}

/// A readied host hands out how to reach it: a link through its one master
/// that answers, with the far paths it was readied with; a host whose master
/// has gone hands out none.
#[test]
fn a_readied_host_hands_out_its_link_while_its_master_runs() {
    let Some(far) = Far::start() else { return };
    assert_eq!(far.hosts.connected(NAME), None, "premise: nothing readied");
    let ready = far.connect().unwrap_or_else(|f| panic!("connect: {f}"));
    let (link, readied) = far.hosts.connected(NAME).expect("the host readied");
    assert_eq!(readied, ready);
    assert_eq!(link.alias, far.host.client().host);
    let args: Vec<String> = link
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let options: [&[&str]; 7] = [
        &["-T"],
        &["-e", "none"],
        &["-o", "ProxyCommand=false"],
        &["-o", "RemoteCommand=none"],
        &["-o", "BatchMode=yes"],
        &["-o", "ClearAllForwardings=yes"],
        &["-o", "ForkAfterAuthentication=no"],
    ];
    for wanted in options {
        assert!(
            args.windows(wanted.len()).any(|w| w == wanted),
            "every command built from the link takes {wanted:?}: {args:?}"
        );
    }
    let control = link.control.clone().expect("the master's socket");
    let mut check = Command::new(&link.program);
    check.args(&link.args);
    for (key, value) in &link.env {
        match value {
            Some(v) => check.env(key, v),
            None => check.env_remove(key),
        };
    }
    let checked = check
        .arg("-S")
        .arg(&control)
        .args(["-O", "check"])
        .arg(&link.alias)
        .fork_output()
        .expect("run ssh -O check");
    assert!(
        checked.status.success(),
        "the link's master answers: {}",
        String::from_utf8_lossy(&checked.stderr)
    );
    far.hosts.end_all();
    assert_eq!(
        far.hosts.connected(NAME),
        None,
        "no link once the master has gone"
    );
}

/// An entry that holds another build is replaced by this one.
#[test]
fn an_entry_of_another_build_is_replaced() {
    let Some(far) = Far::start() else { return };
    let first = far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    let jar = PathBuf::from(&first.entry).join("spyc-jar");
    std::fs::remove_file(&jar).expect("take the far entry's spyc-jar away");
    fork_lock::write_program(&jar, "#!/bin/sh\necho another\necho build\n")
        .expect("put another build in its place");
    let again = far.connect().unwrap_or_else(|f| panic!("again: {f}"));
    assert!(again.pushed, "another build is replaced: {again:?}");
    assert_eq!(
        build_info(&jar),
        build_info(Path::new(env!("CARGO_BIN_EXE_spyc-jar"))),
    );
}

/// Ending the hosts ends the master: its socket goes and the far side
/// serves the harness's connection alone.
#[test]
fn ending_the_hosts_ends_the_master() {
    let Some(far) = Far::start() else { return };
    far.connect().unwrap_or_else(|f| panic!("connect: {f}"));
    assert_eq!(far.sockets().len(), 1, "premise: a master's socket");
    far.hosts.end_all();
    assert_eq!(
        far.sockets(),
        Vec::<PathBuf>::new(),
        "the master's socket goes with it"
    );
    let mut patience = Patience::new("the far side to drop spyc's connection");
    while far.host.connections() != 1 {
        patience.tick(|| far.host.said());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Run `far.connect()` on a thread of the test's, `fault` meanwhile once
/// the far side has run `held` as far as its hold, and say what the
/// connect came to.
fn connect_through(
    far: &mut Far,
    held: &ssh_host::Held,
    fault: impl FnOnce(&mut SshHost),
) -> Result<Ready, Failure> {
    let Far { host, hosts, ssh } = far;
    let (hosts, ssh, alias) = (&*hosts, &*ssh, host.client().host);
    std::thread::scope(|s| {
        let connecting = s.spawn(|| connect(hosts, ssh, NAME, alias, &this_build));
        held.wait_began(|| host.said());
        fault(host);
        connecting.join().expect("the connect's thread")
    })
}

/// The link killed while the bootstrap asks the far side its target: the
/// connect says the connection was lost and writes nothing, and the next
/// connect makes a new one and finishes.
#[test]
fn a_link_killed_during_the_bootstrap_is_lost_and_the_next_connect_finishes() {
    let Some(mut far) = Far::start() else { return };
    let held = far.host.hold_far("uname", ":");
    let got = connect_through(&mut far, &held, SshHost::kill_link);
    assert!(
        matches!(got, Err(Failure::Lost { .. })),
        "the connection was lost: {got:?}\n{}",
        far.host.said()
    );
    assert_eq!(
        names_in(&far.store()),
        Vec::<String>::new(),
        "nothing written"
    );
    held.go();
    drop(held);
    far.host.reconnect();
    let ready = far
        .connect()
        .unwrap_or_else(|f| panic!("the next connect: {f}\n{}", far.host.said()));
    assert!(ready.pushed, "{ready:?}");
}

/// The link stalled while the bootstrap asks the far side its target: the
/// master's keepalive gives up, and the connect says the connection was lost.
#[test]
fn a_link_stalled_during_the_bootstrap_is_lost() {
    let Some(mut far) = Far::start() else { return };
    far.give_up_soon();
    let held = far.host.hold_far("uname", ":");
    let mut stall = None;
    let got = connect_through(&mut far, &held, |host| stall = Some(host.stall_link()));
    drop(stall);
    held.go();
    assert!(
        matches!(got, Err(Failure::Lost { .. })),
        "the connection was lost: {got:?}\n{}",
        far.host.said()
    );
    assert_eq!(
        names_in(&far.store()),
        Vec::<String>::new(),
        "nothing written"
    );
}

/// Wait until no entry of the far store holds a temporary file, and say
/// what the entries hold then.
fn settled_entry(far: &Far) -> Vec<String> {
    let mut patience = Patience::new("the far side to take its temporary file away");
    loop {
        let entries: Vec<String> = names_in(&far.store())
            .into_iter()
            .flat_map(|e| names_in(&far.store().join(e)))
            .collect();
        if entries.iter().all(|n| !n.starts_with(".incoming")) {
            return entries;
        }
        patience.tick(|| format!("{entries:?}\n{}", far.host.said()));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The link killed with a push half sent: the connect says the connection
/// was lost, the far side keeps neither the binary nor its temporary file,
/// and the next connect pushes it whole.
#[test]
fn a_link_killed_during_a_push_leaves_nothing_half_written() {
    let Some(mut far) = Far::start() else { return };
    let held = far.host.hold_far("cat", "head -c 65536 || exit 1");
    let got = connect_through(&mut far, &held, SshHost::kill_link);
    assert!(
        matches!(got, Err(Failure::Lost { .. })),
        "the connection was lost: {got:?}\n{}",
        far.host.said()
    );
    held.go();
    let left = settled_entry(&far);
    assert!(
        !left.iter().any(|n| n == "spyc-jar" || n == "spyc"),
        "no binary placed: {left:?}"
    );
    drop(held);
    far.host.reconnect();
    let ready = far
        .connect()
        .unwrap_or_else(|f| panic!("the next connect: {f}\n{}", far.host.said()));
    assert!(ready.pushed, "{ready:?}");
    assert_eq!(
        build_info(&PathBuf::from(&ready.entry).join("spyc-jar")),
        build_info(Path::new(env!("CARGO_BIN_EXE_spyc-jar"))),
    );
}

/// The link stalled with a push half sent: the keepalive gives up, the
/// connect says the connection was lost, and nothing is placed.
#[test]
fn a_link_stalled_during_a_push_leaves_nothing_half_written() {
    let Some(mut far) = Far::start() else { return };
    far.give_up_soon();
    let held = far.host.hold_far("cat", "head -c 65536 || exit 1");
    let mut stall = None;
    let got = connect_through(&mut far, &held, |host| stall = Some(host.stall_link()));
    drop(stall);
    held.go();
    assert!(
        matches!(got, Err(Failure::Lost { .. })),
        "the connection was lost: {got:?}\n{}",
        far.host.said()
    );
    let left = settled_entry(&far);
    assert!(
        !left.iter().any(|n| n == "spyc-jar" || n == "spyc"),
        "no binary placed: {left:?}"
    );
}

/// A far state directory spyc can't write: the connect says so, naming it.
#[test]
fn a_store_that_cant_be_written_says_so() {
    use std::os::unix::fs::PermissionsExt;
    let Some(far) = Far::start() else { return };
    let state = far.host.remote_dir().join(".local/state");
    std::fs::create_dir_all(&state).expect("the far state directory");
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o500)).expect("chmod");
    if rustix::process::geteuid().is_root() {
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        eprintln!("skipped: root writes a 0500 directory");
        return;
    }
    let got = far.connect();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).expect("chmod back");
    match &got {
        Err(Failure::CantWrite { dir, .. }) => assert!(
            dir.contains(".local/state/spyc"),
            "names the store: {got:?}"
        ),
        other => panic!("can't write: {other:?}\n{}", far.host.said()),
    }
    assert_eq!(names_in(&state), Vec::<String>::new(), "nothing made");
}

/// A far side whose `uname` names no target spyc ships for: the connect
/// says what it runs, and writes nothing.
#[test]
fn a_far_side_of_no_shipped_target_says_so_and_writes_nothing() {
    let Some(far) = Far::start() else { return };
    far.host.put_far("uname", "Linux riscv64");
    let got = far.connect();
    match &got {
        Err(Failure::NoBuild { uname }) => assert_eq!(uname, "Linux riscv64"),
        other => panic!("no build for riscv64: {other:?}\n{}", far.host.said()),
    }
    assert!(
        !far.host.remote_dir().join(".local").exists(),
        "nothing written"
    );
}

/// A far side of a shipped target this spyc carries no build for: the
/// connect says so, and writes nothing.
#[test]
fn a_target_this_spyc_doesnt_carry_says_so_and_writes_nothing() {
    let Some(far) = Far::start() else { return };
    far.host.put_far("uname", another_target());
    let got = far.connect();
    assert!(
        matches!(got, Err(Failure::NotCarried { .. })),
        "not carried: {got:?}\n{}",
        far.host.said()
    );
    assert!(
        !far.host.remote_dir().join(".local").exists(),
        "nothing written"
    );
}

/// The build this test's `spyc-jar` says it is.
fn this_builds_info() -> (String, String) {
    build_info(Path::new(env!("CARGO_BIN_EXE_spyc-jar")))
        .expect("the test's spyc-jar says its build")
}

/// Put at `at` a program that makes `ran` when it runs and says it is
/// `build`: what someone else could plant in a store.
fn plant(at: &Path, ran: &Path, (commit, built): &(String, String)) {
    let _ = std::fs::remove_file(at);
    fork_lock::write_program(
        at,
        format!(
            "#!/bin/sh\n: > '{}'\necho '{commit}'\necho '{built}'\n",
            ran.display()
        ),
    )
    .unwrap_or_else(|e| panic!("plant {}: {e}", at.display()));
}

fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .unwrap_or_else(|e| panic!("chmod {}: {e}", path.display()));
}

fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::symlink_metadata(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .permissions()
        .mode()
        & 0o7777
}

/// Whether the far entry holds the two files of [`this_build`], byte for byte.
fn holds_this_build(entry: &Path) -> bool {
    holds(entry, SMALL_SPYC)
}

/// Whether the far entry holds the two binaries of [`this_build_whole`], byte for byte.
fn holds_this_build_whole(entry: &Path) -> bool {
    holds(entry, env!("CARGO_BIN_EXE_spyc"))
}

fn holds(entry: &Path, spyc: &str) -> bool {
    let same = |name: &str, ours: &str| {
        let ours = std::fs::read(ours).unwrap_or_else(|e| panic!("read {ours}: {e}"));
        std::fs::read(entry.join(name)).is_ok_and(|there| there == ours)
    };
    same("spyc-jar", env!("CARGO_BIN_EXE_spyc-jar")) && same("spyc", spyc)
}

/// An entry others can write, its `spyc-jar` a planted program that says
/// it is this build: spyc never runs it, makes the entry its own alone again
/// and puts this build in it.
#[test]
fn a_planted_entry_others_can_write_is_never_run_and_is_replaced() {
    let Some(far) = Far::start() else { return };
    let first = far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    let entry = PathBuf::from(&first.entry);
    let ran = far.host.local_dir().join("planted-ran");
    chmod(&entry, 0o777);
    plant(&entry.join("spyc-jar"), &ran, &this_builds_info());
    let got = far.connect();
    assert!(!ran.exists(), "the planted spyc-jar ran: {got:?}");
    let again = got.unwrap_or_else(|f| panic!("again: {f}\n{}", far.host.said()));
    assert!(again.pushed, "a lax entry's files are replaced: {again:?}");
    assert_eq!(
        mode_of(&entry) & 0o022,
        0,
        "only its user writes the entry now"
    );
    assert!(
        holds_this_build(&entry),
        "this build in {}",
        entry.display()
    );
}

/// A store others can write: its entry is replaced, unrun, and the store
/// is made its user's alone.
#[test]
fn a_store_others_can_write_is_made_private_and_its_entry_replaced() {
    let Some(far) = Far::start() else { return };
    let first = far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    let entry = PathBuf::from(&first.entry);
    let ran = far.host.local_dir().join("planted-ran");
    chmod(&far.store(), 0o777);
    plant(&entry.join("spyc-jar"), &ran, &this_builds_info());
    let got = far.connect();
    assert!(!ran.exists(), "the planted spyc-jar ran: {got:?}");
    let again = got.unwrap_or_else(|f| panic!("again: {f}\n{}", far.host.said()));
    assert!(again.pushed, "{again:?}");
    assert_eq!(
        mode_of(&far.store()) & 0o022,
        0,
        "only its user writes the store now"
    );
    assert!(
        holds_this_build(&entry),
        "this build in {}",
        entry.display()
    );
}

/// The entry's `spyc-jar` a link to a program elsewhere that says it is
/// this build: spyc never runs it, and puts this build's file in the link's
/// place.
#[test]
fn a_spyc_jar_that_is_a_link_is_never_run_and_is_replaced() {
    let Some(far) = Far::start() else { return };
    let first = far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    let entry = PathBuf::from(&first.entry);
    let ran = far.host.local_dir().join("planted-ran");
    let elsewhere = far.host.local_dir().join("elsewhere");
    plant(&elsewhere, &ran, &this_builds_info());
    std::fs::remove_file(entry.join("spyc-jar")).expect("take the far spyc-jar away");
    std::os::unix::fs::symlink(&elsewhere, entry.join("spyc-jar")).expect("link it elsewhere");
    let got = far.connect();
    assert!(!ran.exists(), "the linked program ran: {got:?}");
    let again = got.unwrap_or_else(|f| panic!("again: {f}\n{}", far.host.said()));
    assert!(again.pushed, "{again:?}");
    assert!(
        !std::fs::symlink_metadata(entry.join("spyc-jar"))
            .expect("the far spyc-jar")
            .file_type()
            .is_symlink(),
        "the link is replaced"
    );
    assert!(
        holds_this_build(&entry),
        "this build in {}",
        entry.display()
    );
}

/// The far files are this build's, and yet the `spyc-jar` there says another build than
/// the one spyc takes them for: the host isn't readied, and the connect says so.
#[test]
fn a_far_jar_that_says_another_build_readies_no_host() {
    let Some(far) = Far::start() else { return };
    far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    let another = |target| {
        let mut sources = this_build(target)?;
        sources.build.0 = "another".into();
        Ok(sources)
    };
    let alias = far.host.client().host;
    let got = connect(&far.hosts, &far.ssh, NAME, alias, &another);
    assert!(matches!(got, Err(Failure::NotThisBuild { .. })), "{got:?}");
}

/// The entry's `spyc-jar` this build's but its `spyc` another file:
/// spyc checks the far `spyc` too, and replaces it.
#[test]
fn a_far_spyc_that_isnt_this_builds_is_replaced() {
    let Some(far) = Far::start() else { return };
    let first = far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    let entry = PathBuf::from(&first.entry);
    std::fs::remove_file(entry.join("spyc")).expect("take the far spyc away");
    fork_lock::write_program(entry.join("spyc"), "#!/bin/sh\necho not spyc\n")
        .expect("put another spyc in its place");
    let again = far
        .connect()
        .unwrap_or_else(|f| panic!("again: {f}\n{}", far.host.said()));
    assert!(again.pushed, "another spyc is replaced: {again:?}");
    assert!(
        holds_this_build(&entry),
        "this build in {}",
        entry.display()
    );
}

/// An entry of another build is replaced without being run first.
#[test]
fn another_builds_entry_is_replaced_without_being_run() {
    let Some(far) = Far::start() else { return };
    let first = far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    let entry = PathBuf::from(&first.entry);
    let ran = far.host.local_dir().join("other-build-ran");
    plant(
        &entry.join("spyc-jar"),
        &ran,
        &("another".to_string(), "build".to_string()),
    );
    let got = far.connect();
    assert!(!ran.exists(), "another build's spyc-jar ran: {got:?}");
    let again = got.unwrap_or_else(|f| panic!("again: {f}\n{}", far.host.said()));
    assert!(again.pushed, "{again:?}");
    assert!(
        holds_this_build(&entry),
        "this build in {}",
        entry.display()
    );
}

/// The entry itself a link to a directory elsewhere, holding a program that
/// says it is this build: spyc refuses the store, saying why, and runs and
/// writes nothing there.
#[test]
fn an_entry_that_is_a_link_is_refused_and_nothing_in_it_runs() {
    let Some(far) = Far::start() else { return };
    let first = far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    let entry = PathBuf::from(&first.entry);
    let ran = far.host.local_dir().join("planted-ran");
    let elsewhere = far.host.local_dir().join("elsewhere");
    std::fs::create_dir(&elsewhere).expect("a directory elsewhere");
    plant(&elsewhere.join("spyc-jar"), &ran, &this_builds_info());
    fork_lock::copy_program(SMALL_SPYC, elsewhere.join("spyc")).expect("a spyc beside it");
    std::fs::remove_dir_all(&entry).expect("take the far entry away");
    std::os::unix::fs::symlink(&elsewhere, &entry).expect("link the entry elsewhere");
    let got = far.connect();
    assert!(!ran.exists(), "the linked entry's spyc-jar ran: {got:?}");
    match &got {
        Err(failure) => assert!(
            failure
                .to_string()
                .contains(&format!("{} is a link", entry.display())),
            "names the link: {failure}"
        ),
        Ok(ready) => panic!("a linked entry is refused: {ready:?}"),
    }
    let mut there = names_in(&elsewhere);
    there.sort();
    assert_eq!(there, ["spyc", "spyc-jar"], "nothing written there");
}

/// Connect on a thread of its own and wait for it within the hang guard, so
/// a connect that never lands fails the test instead of holding it.
fn connect_bounded(far: &Far) -> Result<Ready, Failure> {
    let (hosts, ssh, alias) = (
        Arc::clone(&far.hosts),
        far.ssh.clone(),
        far.host.client().host,
    );
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(connect(&hosts, &ssh, NAME, alias, &this_build));
    });
    let mut patience = Patience::new("the connect to land");
    loop {
        if let Ok(got) = rx.try_recv() {
            return got;
        }
        patience.tick(|| far.host.said());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The harness's client configuration with `lines` added to its host, as
/// the user's own `~/.ssh/config` may have them, for spyc's `ssh`.
fn with_config(far: &mut Far, lines: &str) {
    let at = far
        .ssh
        .args
        .iter()
        .position(|a| a == "-F")
        .expect("the harness names its configuration")
        + 1;
    let given = PathBuf::from(&far.ssh.args[at]);
    let text = std::fs::read_to_string(&given).expect("read the harness's configuration");
    let (host, rest) = text.split_once('\n').expect("its Host line first");
    let changed = far.host.local_dir().join("ssh_config_of_the_user");
    fork_lock::write_file(&changed, format!("{host}\n{lines}{rest}"))
        .expect("write the configuration");
    far.ssh.args[at] = changed.into_os_string();
}

/// A host the user's ssh configuration gives a terminal (`RequestTTY
/// force`): spyc's commands take none, so the bootstrap finishes and the
/// binaries arrive whole, never through a terminal's line discipline.
#[test]
fn a_host_whose_ssh_config_forces_a_terminal_gets_this_build_whole() {
    let Some(mut far) = Far::start() else { return };
    with_config(&mut far, "  RequestTTY force\n");
    let ready =
        connect_bounded(&far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    assert!(ready.pushed, "{ready:?}");
    assert!(
        holds_this_build(Path::new(&ready.entry)),
        "this build in {}",
        ready.entry
    );
}

/// A host the user's ssh configuration gives a `RemoteCommand`: spyc's
/// commands run there, and that one doesn't.
#[test]
fn a_host_whose_ssh_config_names_a_remote_command_runs_spycs_commands() {
    let Some(mut far) = Far::start() else { return };
    let ran = far.host.local_dir().join("remote-command-ran");
    with_config(
        &mut far,
        &format!("  RemoteCommand touch {}\n", ran.display()),
    );
    let ready =
        connect_bounded(&far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    assert!(ready.pushed, "{ready:?}");
    assert!(
        holds_this_build(Path::new(&ready.entry)),
        "this build in {}",
        ready.entry
    );
    assert!(!ran.exists(), "the configuration's command ran");
}

/// Two connects of one host at once, as two projects' are: the second waits
/// for the master the first started to answer, never takes it before, and
/// both ready the host through that one master. Five rounds, a fresh far
/// side each.
#[test]
fn two_connects_of_one_host_at_once_both_ready_it_through_one_master() {
    for round in 0..5 {
        let Some(far) = Far::start() else { return };
        let barrier = std::sync::Barrier::new(2);
        let (hosts, ssh, alias) = (&*far.hosts, &far.ssh, far.host.client().host);
        let (one, two) = std::thread::scope(|s| {
            let connecting = || {
                barrier.wait();
                connect(hosts, ssh, NAME, alias, &this_build)
            };
            let one = s.spawn(connecting);
            let two = s.spawn(connecting);
            (
                one.join().expect("the first connect's thread"),
                two.join().expect("the second connect's thread"),
            )
        });
        assert!(
            one.is_ok() && two.is_ok(),
            "round {round}: {one:?} | {two:?}\n{}",
            far.host.said()
        );
        assert_eq!(
            far.host.connections(),
            2,
            "round {round}: the harness's connection and spyc's one master: {}",
            far.host.said()
        );
    }
}

/// A far state directory holding a character a shell reads (`&`): spyc
/// refuses it by name before anything runs there, and leaves alone the
/// user's file a shell would have read part of the name as.
#[test]
fn a_far_path_holding_a_character_a_shell_reads_is_refused_before_anything_runs() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .prefix("rw")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .expect("a directory for the far state");
    let root = std::fs::canonicalize(dir.path()).expect("its real path");
    let users = root.join("s");
    fork_lock::write_file(&users, b"the user's file").expect("the user's file");
    let state = root.join("s&x").display().to_string();
    let Some(far) = Far::start_far_env(&[("XDG_STATE_HOME", &state)]) else {
        return;
    };
    far.host.put_far("wc", "1");
    let got = far.connect();
    match &got {
        Err(Failure::Other(said)) => assert!(said.contains("'&'"), "names it: {said}"),
        other => panic!("refused: {other:?}\n{}", far.host.said()),
    }
    assert!(users.exists(), "the user's file is still there");
    assert_eq!(names_in(&root), ["s"], "nothing made beside it");
}

/// The live processes whose command line holds `word`, a path of the test's
/// own: each one's pid and command line. `pgrep` finds them, so no other
/// program's is read.
fn processes_naming(word: &str) -> Vec<(u32, String)> {
    let pattern = word.replace('.', "\\.");
    let pids = ssh_host::listed("pgrep", &["-f", "--", &pattern], &[0, 1])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(",");
    if pids.is_empty() {
        return Vec::new();
    }
    let shown = ["-ww", "-o", "pid=,stat=,args=", "-p", &pids];
    ssh_host::listed("ps", &shown, &[0, 1])
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let stat = fields.next()?;
            let args = fields.collect::<Vec<_>>().join(" ");
            (!stat.starts_with('Z') && args.contains(word)).then_some((pid, args))
        })
        .collect()
}

/// With its master gone, an `ssh` through the host's link fails, and never
/// logs in afresh.
#[test]
fn a_helper_through_a_gone_master_never_logs_in_afresh() {
    let Some(mut far) = Far::start() else { return };
    far.connect().unwrap_or_else(|f| panic!("connect: {f}"));
    let (link, _) = far.hosts.connected(NAME).expect("the host readied");
    far.host.kill_link();
    let mut patience = Patience::new("spyc's master to end with its link");
    while far.hosts.connected(NAME).is_some() {
        patience.tick(|| far.host.said());
        std::thread::sleep(Duration::from_millis(20));
    }
    let tried = link
        .far_command()
        .arg("echo logged-in-afresh")
        .fork_output()
        .expect("run ssh through the link");
    let said = String::from_utf8_lossy(&tried.stderr);
    assert_eq!(
        String::from_utf8_lossy(&tried.stdout).trim(),
        "",
        "logged in afresh: {said}"
    );
    assert_eq!(tried.status.code(), Some(255), "ssh failed itself: {said}");
}

/// A master that dies while it logs in (a host that refuses the
/// connection) says ssh's reason, and leaves no master, socket or helper.
#[test]
fn a_master_that_dies_logging_in_says_why_and_leaves_nothing() {
    let Some(mut far) = Far::start() else { return };
    far.ssh.args.extend(["-o".into(), "Port=1".into()]);
    let got = far.connect();
    match &got {
        Err(Failure::CantConnect(said)) => {
            assert!(said.contains("port 1"), "ssh's reason: {said}");
        }
        other => panic!("can't connect: {other:?}\n{}", far.host.said()),
    }
    assert_eq!(far.sockets(), Vec::<PathBuf>::new(), "no control socket");
    assert_eq!(far.hosts.connected(NAME), None, "nothing readied");
    let control = far.ssh.control_dir.display().to_string();
    assert_eq!(
        processes_naming(&control),
        Vec::<(u32, String)>::new(),
        "no master or helper left"
    );
}

/// A connect whose master spyc ends while it logs in, as `:q` meanwhile
/// does: it says spyc ended it, never a bare "can't connect: ".
#[test]
fn a_connect_spyc_ends_while_it_logs_in_says_why() {
    let Some(mut far) = Far::start() else { return };
    let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("a port that never answers");
    let port = silent.local_addr().expect("its address").port();
    far.ssh
        .args
        .extend(["-o".into(), format!("Port={port}").into()]);
    let control = far.ssh.control_dir.display().to_string();
    let (hosts, ssh, alias) = (&*far.hosts, &far.ssh, far.host.client().host);
    let got = std::thread::scope(|s| {
        let connecting = s.spawn(|| connect(hosts, ssh, NAME, alias, &this_build));
        let mut patience = Patience::new("spyc's master to start logging in");
        while processes_naming(&control).is_empty() {
            patience.tick(|| far.host.said());
            std::thread::sleep(Duration::from_millis(20));
        }
        hosts.end_all();
        connecting.join().expect("the connect's thread")
    });
    match &got {
        Err(failure @ Failure::CantConnect(_)) => assert!(
            failure.to_string().contains("spyc ended"),
            "says why: {failure:?}"
        ),
        other => panic!("can't connect: {other:?}\n{}", far.host.said()),
    }
    drop(silent);
}

/// A temporary file a cut-off push left, the user's own and two hours old,
/// is swept by the next push; one as new as a push running now is left to
/// that push.
#[test]
fn a_cut_off_pushs_temporary_file_is_swept_by_the_next_push() {
    let Some(far) = Far::start() else { return };
    swept_by_the_next_push(&far);
}

/// Ready `far`, take its binaries away beside an old temporary file and a
/// new one, and check that the next connect puts this build back, takes the
/// old file away and leaves the new one.
fn swept_by_the_next_push(far: &Far) {
    let first = far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    let entry = PathBuf::from(&first.entry);
    for name in ["spyc-jar", "spyc"] {
        std::fs::remove_file(entry.join(name)).expect("take the far binaries away");
    }
    let old = entry.join(".incoming.99999");
    fork_lock::write_file(&old, vec![0u8; 4096]).expect("a cut-off push's file");
    std::fs::File::options()
        .write(true)
        .open(&old)
        .and_then(|f| f.set_modified(std::time::SystemTime::now() - Duration::from_hours(2)))
        .expect("two hours old");
    let running = entry.join(".incoming.99998");
    fork_lock::write_file(&running, b"a push running now").expect("a running push's file");
    let again = far
        .connect()
        .unwrap_or_else(|f| panic!("again: {f}\n{}", far.host.said()));
    assert!(again.pushed, "{again:?}");
    let mut names = names_in(&entry);
    names.sort();
    assert_eq!(names, [".incoming.99998", "spyc", "spyc-jar"]);
}

/// An entry spyc can't write (`0555`, its files gone): the connect says
/// spyc's store can't be written, naming it.
#[test]
fn a_read_only_entry_says_the_store_cant_be_written() {
    let Some(far) = Far::start() else { return };
    let first = far.connect().unwrap_or_else(|f| panic!("first: {f}"));
    let entry = PathBuf::from(&first.entry);
    for name in ["spyc-jar", "spyc"] {
        std::fs::remove_file(entry.join(name)).expect("take the far binaries away");
    }
    chmod(&entry, 0o555);
    if rustix::process::geteuid().is_root() {
        chmod(&entry, 0o700);
        eprintln!("skipped: root writes a 0555 directory");
        return;
    }
    let got = far.connect();
    chmod(&entry, 0o700);
    match &got {
        Err(Failure::CantWrite { dir, .. }) => assert!(dir.ends_with("/jar-bin"), "{got:?}"),
        other => panic!("can't write: {other:?}\n{}", far.host.said()),
    }
}

/// A runtime directory holding `%`, as `XDG_RUNTIME_DIR` or `TMPDIR`
/// may: ssh reads none of it as one of its `%` tokens, so the master's
/// socket is where spyc names it, the bootstrap runs through it, and a
/// forward is asked of it. It is under `/tmp`: beneath macOS's own `TMPDIR`
/// the socket's path would be too long.
#[test]
fn a_runtime_directory_holding_a_percent_sign_holds_the_masters_socket() {
    use spyc::remote::{ForwardRequest, ForwardSpec};
    let short = tempfile::Builder::new()
        .prefix("rp")
        .tempdir_in("/tmp")
        .expect("a short directory");
    let Some(mut far) = Far::start() else { return };
    let control = short.path().join("run%h%%d/spyc/ssh");
    std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700)
        .create(&control)
        .expect("the control sockets' directory");
    far.ssh.control_dir = control;
    let ready =
        connect_bounded(&far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    assert!(ready.pushed, "{ready:?}");
    assert_eq!(far.sockets().len(), 1, "the master's socket");
    let (link, _) = far.hosts.connected(NAME).expect("the host readied");
    let near = far.host.local_dir().join("forwarded.sock");
    let far_socket = far.host.remote_dir().join("far.sock");
    let spec = format!("{}:{}", near.display(), far_socket.display());
    let asked = link
        .forward_command(ForwardRequest::Forward, ForwardSpec::Local(&spec))
        .expect("a link with a socket")
        .fork_output()
        .expect("run ssh -O forward");
    assert!(
        asked.status.success(),
        "the master took the forward: {}",
        String::from_utf8_lossy(&asked.stderr)
    );
    assert!(near.exists(), "the forward's socket at {}", near.display());
}
