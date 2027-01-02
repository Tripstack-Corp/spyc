//! A remote host for a test: real OpenSSH on this machine, so a test reaches
//! a jar through the forwards a remote tab will use (#2182). The harness
//! makes everything in a scratch directory of its own and nothing outside it:
//! an unprivileged `sshd` on `127.0.0.1` with its own configuration, host
//! key and `AuthorizedKeysFile`, a throwaway client key, a `known_hosts`
//! naming that host key alone, and a `HOME` for each side. No root, no second
//! account, no agent: the far side is this user with a `HOME` of its own,
//! and reads none of the account's own files: `PermitUserRC no` keeps
//! `~/.ssh/rc` from running, and the account's shell starts with the far
//! side's `HOME` (`SetEnv`), so the start-up files it reads are under it. Its
//! `XDG_RUNTIME_DIR` is the scratch directory's `r`, a short name as a socket's
//! path is limited, so its jars are never among the user's, and a host whose
//! far side says otherwise doesn't start.
//!
//! One connection, a `ControlMaster`, carries every forward (`-L` and
//! `-R` of Unix sockets) and every command run on the far side. Its fault
//! points: [`SshHost::kill_link`] ends the far side of the connection mid
//! whatever it carries, [`SshHost::stall_link`] stops it (a half-open link),
//! [`SshHost::drop_reverse`] cancels a reverse forward, and
//! [`SshHost::reconnect`] makes a new connection with the same forwards.
//!
//! A [`Setup`] asks for a harder host. With a relay, every client goes
//! through one (`relay.rs`, [`SshHost::relay`]) that makes the link slow or
//! takes it down, for every connection to the host, a client's of the
//! test's own too. A host that refuses forwarding still takes logins and
//! runs commands. Where the tests run as root, [`give_away`] makes a far
//! file another user's.
//!
//! The far side's `PATH` starts with a directory of the test's own
//! ([`SshHost::far_bin`]), so a test puts a program there in place of a
//! system one: [`SshHost::put_far`] one that says a fixed line, and
//! [`SshHost::hold_far`] one held where the test chooses, until it lets it
//! go ([`Held`]), the point at which a test kills or stalls the link. A
//! client of the test's own, a master spyc makes say, reaches the far side
//! through [`SshHost::client`]: the harness's configuration, keys and
//! `known_hosts`, and none of the account's.
//!
//! Where it runs: on Linux wherever `sshd`, `ssh` and `ssh-keygen` are
//! found, and on macOS only when `SPYC_TEST_SSHD` names an `sshd`, so a
//! test run on a Mac makes no key unasked. Elsewhere [`SshHost::start`]
//! prints why and the test skips, except on Linux in CI (`CI` set, as the
//! zsh tests read it, or `GITHUB_ACTIONS=true`), where a missing tool fails
//! the test: `ci.yml` installs `openssh-server`, and a skip there would hide
//! every remote test.
//!
//! The processes it starts end when it is dropped, a test's panic included,
//! and so does each jar in the far side's runtime folder, its program with it,
//! by the pids the jar and its lock name. A test process killed outright leaves
//! its `sshd` behind, but no jar: each is tied to it (`test_jars::lifeline`).
//!
//! Include it with `#[path = "common/ssh_host.rs"] mod ssh_host;` beside
//! `patience`, `fork_lock` and `test_jars`.

#![allow(dead_code)]

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::fork_lock::Fork;
use crate::patience::Patience;

#[path = "relay.rs"]
mod relay;
pub use relay::Relay;

/// The variable that names the `sshd` to run; on macOS, the only way the
/// harness runs.
pub const SSHD_VAR: &str = "SPYC_TEST_SSHD";

/// The name the client's configuration gives the far side.
const HOST: &str = "spyc-test-remote";

/// Where an `sshd` is looked for on Linux when [`SSHD_VAR`] names none.
const SSHD_PLACES: [&str; 3] = ["/usr/sbin/sshd", "/usr/bin/sshd", "/sbin/sshd"];

/// The three OpenSSH programs the harness runs.
#[derive(Clone, Debug)]
pub struct Tools {
    pub sshd: PathBuf,
    pub ssh: PathBuf,
    pub keygen: PathBuf,
}

/// What a test does when the tools are missing.
#[derive(Debug, PartialEq, Eq)]
pub enum Missing {
    /// Skip, saying why.
    Skip(String),
    /// Fail: a skip would hide the test where it must run.
    Fail(String),
}

/// What to do about `missing`, the tools not found and why, on a machine
/// that `must_run` says is CI's Linux.
pub fn when_missing(missing: String, must_run: bool) -> Missing {
    if must_run {
        Missing::Fail(format!(
            "{missing}: CI's Linux jobs run the remote jar tests, so ci.yml installs \
             openssh-server; a skip here would pass them unrun"
        ))
    } else {
        Missing::Skip(missing)
    }
}

/// Whether this is one of CI's Linux jobs, where the tools must be there.
pub fn must_run_here() -> bool {
    must_run(
        cfg!(target_os = "linux"),
        std::env::var_os("CI").as_deref(),
        std::env::var_os("GITHUB_ACTIONS").as_deref(),
    )
}

/// Whether a machine must run the remote tests, given whether it is Linux
/// and its `CI` and `GITHUB_ACTIONS`: Linux in CI must.
pub fn must_run(linux: bool, ci: Option<&OsStr>, github_actions: Option<&OsStr>) -> bool {
    linux && (ci.is_some() || github_actions.is_some_and(|v| v == "true"))
}

/// The OpenSSH programs, or why they can't be used here.
pub fn find_tools() -> Result<Tools, String> {
    let named = std::env::var_os(SSHD_VAR).map(PathBuf::from);
    let sshd = match named {
        Some(sshd) => sshd,
        None if cfg!(target_os = "linux") => SSHD_PLACES
            .iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
            .ok_or_else(|| format!("no sshd at {SSHD_PLACES:?} and no {SSHD_VAR}"))?,
        None => {
            return Err(format!(
                "not run on this system unless {SSHD_VAR} names an sshd: the harness makes keys"
            ));
        }
    };
    if !sshd.is_absolute() || !sshd.is_file() {
        return Err(format!(
            "{} is no sshd (sshd runs only by an absolute path)",
            sshd.display()
        ));
    }
    let ssh = on_path("ssh").ok_or("no ssh on PATH")?;
    let keygen = on_path("ssh-keygen").ok_or("no ssh-keygen on PATH")?;
    Ok(Tools { sshd, ssh, keygen })
}

/// `name` on `PATH`, or in `/usr/bin`.
fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(std::iter::once(PathBuf::from("/usr/bin")))
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// What a process has said on a stream, kept for a failure's message.
#[derive(Clone, Default)]
struct Said(Arc<Mutex<String>>);

impl Said {
    /// Keep what `who` says on `from`, on a thread that ends with the stream.
    fn hear(
        &self,
        from: impl std::io::Read + Send + 'static,
        who: &'static str,
    ) -> std::thread::JoinHandle<()> {
        let said = self.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(from).lines().map_while(Result::ok) {
                let mut s = said.0.lock().unwrap_or_else(PoisonError::into_inner);
                s.push_str(who);
                s.push_str(": ");
                s.push_str(&line);
                s.push('\n');
            }
        })
    }

    fn text(&self) -> String {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// A forward the connection carries, added again by [`SshHost::reconnect`].
#[derive(Clone, Debug, PartialEq, Eq)]
enum Forward {
    /// `-L local:remote`: a connection to `local` here reaches `remote`
    /// on the far side.
    Local { local: PathBuf, remote: PathBuf },
    /// `-R remote:local`: a connection to `remote` on the far side
    /// reaches `local` here.
    Reverse { remote: PathBuf, local: PathBuf },
}

impl Forward {
    fn args(&self) -> [String; 2] {
        match self {
            Self::Local { local, remote } => [
                "-L".into(),
                format!("{}:{}", local.display(), remote.display()),
            ],
            Self::Reverse { remote, local } => [
                "-R".into(),
                format!("{}:{}", remote.display(), local.display()),
            ],
        }
    }
}

/// A remote host on this machine, reached through one `ssh` connection.
pub struct SshHost {
    tools: Tools,
    dir: tempfile::TempDir,
    /// The far side's `XDG_RUNTIME_DIR`, once it is seen to be this test's: the
    /// jars there are ended with the host.
    runtime: PathBuf,
    sshd: Child,
    relay: Option<Relay>,
    master: Option<Child>,
    forwards: Vec<Forward>,
    said: Said,
}

/// What a test asks of its host beyond the plain one.
#[derive(Clone, Copy, Debug, Default)]
pub struct Setup<'a> {
    /// Variables the far side's environment also holds (sshd's `SetEnv`),
    /// each value without a double quote. A `HOME` among them is the far
    /// side's in place of [`SshHost::remote_dir`].
    pub far_env: &'a [(&'a str, &'a str)],
    /// Whether the client sends the far side's `XDG_RUNTIME_DIR` itself
    /// (`SendEnv`), which `sshd` takes only where it sets none: for a test whose
    /// value starts nothing there.
    pub runtime_sent: bool,
    /// Whether clients reach the host through a [`Relay`].
    pub relay: bool,
    /// Whether the host refuses every forward, of a port and of a Unix
    /// socket, both ways: `sshd` has an option for each kind.
    pub refuses_forwarding: bool,
    /// Whether the host refuses to compress a connection.
    pub refuses_compression: bool,
    /// Whether the host allows a connection one session at a time.
    pub one_session: bool,
    /// Whether the far side's login shell runs `~/start-up`, while there is
    /// one, before each command. A stand-in for `.zshenv` or `.bashrc` that
    /// needs no certain shell: busybox's reads no such file for a command.
    pub start_up: bool,
}

/// How a client reaches the far side ([`SshHost::client`]): its program,
/// the arguments it takes before any of its own, and its environment, a
/// variable with no value taken out.
#[derive(Clone, Debug)]
pub struct Client {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, Option<OsString>)>,
    pub host: &'static str,
}

/// A program on the far side held until the test lets it go
/// ([`SshHost::hold_far`]). Dropped, it lets the program go and takes it
/// off the far side's `PATH`.
pub struct Held {
    program: PathBuf,
    began: PathBuf,
    go: PathBuf,
}

impl Held {
    /// Wait until the far side has run the program as far as its hold.
    pub fn wait_began(&self, said: impl Fn() -> String) {
        let mut patience = Patience::new("the held program on the far side to start");
        while !self.began.exists() {
            patience.tick(&said);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Let the program go: it fails, as the step it stood in for, or goes on as
    /// the system's ([`SshHost::hold_far_back`]).
    pub fn go(&self) {
        crate::fork_lock::write_file(&self.go, b"")
            .unwrap_or_else(|e| panic!("let the held program go: {e}"));
    }

    /// Take the program off the far side's `PATH`, so the system's runs
    /// again; one already held stays held.
    pub fn remove(&self) {
        let _ = std::fs::remove_file(&self.program);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.remove();
        let _ = crate::fork_lock::write_file(&self.go, b"");
    }
}

/// A stalled link: the far side's `sshd` processes stopped until this is
/// dropped.
pub struct Stall {
    pids: Vec<u32>,
}

impl Stall {
    pub fn pids(&self) -> &[u32] {
        &self.pids
    }
}

impl Drop for Stall {
    fn drop(&mut self) {
        for &pid in &self.pids {
            signal(pid, rustix::process::Signal::CONT);
        }
    }
}

/// The shell lines of a stand-in that go on as the system's `name`: its directory,
/// `far_bin`, is the first on its `PATH`.
fn as_the_systems(name: &str) -> String {
    format!("PATH=${{PATH#*:}}\nexec {name} \"$@\"")
}

impl SshHost {
    /// A remote host with its connection made, or `None` where the tools
    /// are missing, said on standard error. Fails on CI's Linux jobs instead
    /// of skipping.
    pub fn start() -> Option<Self> {
        Self::start_far_env(&[])
    }

    /// [`Self::start`], the far side's environment also holding `vars`
    /// ([`Setup::far_env`]).
    pub fn start_far_env(vars: &[(&str, &str)]) -> Option<Self> {
        Self::start_set_up(&Setup {
            far_env: vars,
            ..Setup::default()
        })
    }

    /// [`Self::start`], the host as `setup` asks.
    pub fn start_set_up(setup: &Setup) -> Option<Self> {
        match find_tools() {
            Ok(tools) => Some(Self::start_with(tools, setup)),
            Err(missing) => match when_missing(missing, must_run_here()) {
                Missing::Skip(why) => {
                    eprintln!("skipped, no remote host: {why}");
                    None
                }
                Missing::Fail(why) => panic!("no remote host: {why}"),
            },
        }
    }

    /// A remote host run with `tools` as `setup` asks, its connection made.
    pub fn start_with(tools: Tools, setup: &Setup) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let vars = setup.far_env;
        let dir = tempfile::Builder::new()
            .prefix("rj")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(std::env::temp_dir())
            .expect("the remote host's scratch directory");
        for sub in ["local", "remote", "local-home", "far-bin", "r"] {
            std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
                .create(dir.path().join(sub))
                .expect("a side's directory");
        }
        let said = Said::default();
        let root = dir.path();
        keygen(&tools, &root.join("host_key"));
        keygen(&tools, &root.join("client_key"));
        let read = |name: &str| {
            std::fs::read_to_string(root.join(name)).unwrap_or_else(|e| panic!("read {name}: {e}"))
        };
        std::fs::write(root.join("authorized_keys"), read("client_key.pub"))
            .expect("write authorized_keys");
        std::fs::write(
            root.join("known_hosts"),
            format!("{HOST} {}", read("host_key.pub")),
        )
        .expect("write known_hosts");
        let home = match vars.iter().find(|(key, _)| *key == "HOME") {
            Some((_, value)) => (*value).to_string(),
            None => root.join("remote").display().to_string(),
        };
        // A login shell's own start-up files put the system's folders first
        // (macOS's `path_helper`): these come after them.
        for profile in [".profile", ".zprofile"] {
            let _ = std::fs::write(
                Path::new(&home).join(profile),
                format!(
                    "PATH=\"{}:{}:$PATH\"\n",
                    root.join("far-bin").display(),
                    crate::fork_lock::no_agents::folder().display()
                ),
            );
        }
        let named = vars.iter().find(|(key, _)| *key == "XDG_RUNTIME_DIR");
        let runtime = named.map_or_else(|| root.join("r"), |(_, dir)| PathBuf::from(dir));
        let far_env = vars.iter().fold(String::new(), |mut words, (key, value)| {
            use std::fmt::Write as _;
            assert!(
                !key.contains('"') && !value.contains('"'),
                "a far variable without a double quote: {key}={value}"
            );
            if *key != "HOME" {
                let _ = write!(words, " \"{key}={value}\"");
            }
            words
        });
        let far_env = if named.is_some() || setup.runtime_sent {
            far_env
        } else {
            format!("{far_env} \"XDG_RUNTIME_DIR={}\"", runtime.display())
        };
        // A debug build's far jar goes with this process, however that ends.
        let far_env = format!(
            "{far_env} \"{}={}\"",
            crate::test_jars::LIFELINE,
            crate::test_jars::lifeline().display()
        );
        let door = setup
            .relay
            .then(|| TcpListener::bind("127.0.0.1:0").expect("a port for the relay"));
        let far = FarSide {
            home,
            env: far_env,
            forwards: !setup.refuses_forwarding,
            compresses: !setup.refuses_compression,
            one_session: setup.one_session,
            start_up: setup.start_up,
            relay: door
                .as_ref()
                .map(|l| l.local_addr().expect("the relay's address").port()),
        };
        let (sshd, port) = start_sshd(&tools, root, &said, &far);
        let mut host = Self {
            tools,
            runtime: dir.path().join("r"),
            dir,
            sshd,
            relay: door.map(|listener| Relay::start(listener, port)),
            master: None,
            forwards: Vec::new(),
            said,
        };
        host.connect();
        if !setup.runtime_sent {
            host.has_a_runtime_of_its_own(&runtime);
            host.runtime = runtime;
        }
        host
    }

    /// Refuse a far side whose jars would go to a folder that isn't `runtime`,
    /// or one that is somebody's, the user's own above all: asked there, as
    /// spyc asks, since what `sshd` and a login shell make of the environment
    /// is theirs. macOS's `sshd` gives a login the user's own `TMPDIR`,
    /// whatever the test's is.
    fn has_a_runtime_of_its_own(&self, runtime: &Path) {
        let asked = self.run(r#"printf %s "${XDG_RUNTIME_DIR:-${TMPDIR:-/tmp}}""#);
        let there = String::from_utf8_lossy(&asked.stdout).into_owned();
        assert!(
            asked.status.success() && Path::new(&there) == runtime,
            "the far side's jars would go to {there}, not to the test's own {}: {}",
            runtime.display(),
            self.said()
        );
        assert!(
            !runtime.join("spyc").exists(),
            "{there} has a spyc's folder already, so it is somebody's"
        );
    }

    /// The directory for this side's sockets.
    pub fn local_dir(&self) -> PathBuf {
        self.dir.path().join("local")
    }

    /// The far side's `HOME`, where its sockets go too, unless the host
    /// was started with a `HOME` of the test's.
    pub fn remote_dir(&self) -> PathBuf {
        self.dir.path().join("remote")
    }

    /// The link's relay, on a host set up with one.
    pub fn relay(&self) -> &Relay {
        self.relay
            .as_ref()
            .expect("premise: a host set up with a relay")
    }

    /// The port a client reaches the far side at, as its configuration
    /// names it: `sshd`'s, or the relay's.
    pub fn port(&self) -> u16 {
        let config = std::fs::read_to_string(self.dir.path().join("ssh_config"))
            .expect("read the client's configuration");
        config
            .lines()
            .find_map(|line| line.trim().strip_prefix("Port "))
            .and_then(|port| port.trim().parse().ok())
            .expect("the client's configuration names the port")
    }

    /// What `sshd` and `ssh` have said, for a failure's message.
    pub fn said(&self) -> String {
        self.said.text()
    }

    /// The directory first on the far side's `PATH`.
    pub fn far_bin(&self) -> PathBuf {
        self.dir.path().join("far-bin")
    }

    /// How a client of the test's own reaches the far side: `ssh` with this
    /// host's configuration, the near side's `HOME`, no agent. A client
    /// that names its own `ControlPath` on the command line makes a
    /// connection of its own.
    pub fn client(&self) -> Client {
        Client {
            program: self.tools.ssh.clone(),
            args: vec![
                OsString::from("-F"),
                self.dir.path().join("ssh_config").into_os_string(),
            ],
            env: vec![
                (
                    OsString::from("HOME"),
                    Some(self.dir.path().join("local-home").into_os_string()),
                ),
                (OsString::from("SSH_AUTH_SOCK"), None),
            ],
            host: HOST,
        }
    }

    /// Put `name` on the far side's `PATH`, a program that prints `line`
    /// and ends, in place of the system's.
    pub fn put_far(&self, name: &str, line: &str) {
        assert!(!line.contains('\''), "a line with no single quote: {line}");
        crate::fork_lock::write_program(
            self.far_bin().join(name),
            format!("#!/bin/sh\necho '{line}'\n"),
        )
        .unwrap_or_else(|e| panic!("put {name} on the far side: {e}"));
    }

    /// Fault point: put `name` on the far side's `PATH`, a program that
    /// runs `before` (a shell line, given its input and output), then holds
    /// until the [`Held`] lets it go, and then fails. A test waits for
    /// [`Held::wait_began`], then kills or stalls the link.
    pub fn hold_far(&self, name: &str, before: &str) -> Held {
        self.hold_far_then(name, "", before, "exit 1")
    }

    /// [`Self::hold_far`], but let go it runs the system's `name`, so what the
    /// far side was asked is answered, late.
    pub fn hold_far_back(&self, name: &str) -> Held {
        self.hold_far_then(name, "", "", &as_the_systems(name))
    }

    /// [`Self::hold_far_back`], but only where its first argument is `first`: any
    /// other is the system's at once.
    pub fn hold_far_back_with(&self, name: &str, first: &str) -> Held {
        self.hold_far_back_when(name, &format!("test \"$1\" = '{first}'"))
    }

    /// [`Self::hold_far_back`], but only where the shell's `when` holds of its
    /// arguments: any other is the system's at once.
    pub fn hold_far_back_when(&self, name: &str, when: &str) -> Held {
        let systems = as_the_systems(name);
        let others = format!("if ! {when}; then\n{systems}\nfi\n");
        self.hold_far_then(name, &others, "", &systems)
    }

    fn hold_far_then(&self, name: &str, others: &str, before: &str, then: &str) -> Held {
        // Each hold's own files: by an earlier one's this would have begun already,
        // and been let go.
        static HOLDS: AtomicU64 = AtomicU64::new(0);
        let hold = HOLDS.fetch_add(1, Ordering::Relaxed);
        let held = Held {
            program: self.far_bin().join(name),
            began: self.dir.path().join(format!("{name}.{hold}.began")),
            go: self.dir.path().join(format!("{name}.{hold}.go")),
        };
        crate::fork_lock::write_program(
            &held.program,
            crate::test_programs::far_side_held(&held.began, &held.go, before, then).replacen(
                "#!/bin/sh\n",
                &format!("#!/bin/sh\n{others}"),
                1,
            ),
        )
        .unwrap_or_else(|e| panic!("put a held {name} on the far side: {e}"));
        held
    }

    /// How many connections the far side's `sshd` serves: its children.
    pub fn connections(&self) -> usize {
        children(self.sshd.id())
            .iter()
            .filter(|(_, name)| is_sshd(name))
            .count()
    }

    /// `ssh` with this host's configuration, its `HOME` the near side's
    /// own and no agent.
    fn ssh(&self) -> Command {
        let mut ssh = Command::new(&self.tools.ssh);
        ssh.arg("-F")
            .arg(self.dir.path().join("ssh_config"))
            .env("HOME", self.dir.path().join("local-home"))
            .env_remove("SSH_AUTH_SOCK")
            .stdin(Stdio::null());
        ssh
    }

    /// Make the connection, the master every later `ssh` reuses, and wait
    /// until it answers.
    fn connect(&mut self) {
        let mut master = self
            .ssh()
            .args(["-N", "-o", "ControlMaster=yes", HOST])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .fork_spawn()
            .expect("start ssh's master");
        self.said
            .hear(master.stderr.take().expect("its stderr"), "ssh");
        let mut patience = Patience::new("ssh's master to answer");
        loop {
            if let Ok(Some(status)) = master.try_wait() {
                panic!("ssh's master ended ({status}): {}", self.said());
            }
            let checked = self
                .ssh()
                .args(["-O", "check", HOST])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .fork_status();
            if checked.is_ok_and(|s| s.success()) {
                break;
            }
            patience.tick(|| self.said());
            std::thread::sleep(Duration::from_millis(50));
        }
        self.master = Some(master);
    }

    /// Ask the master to do `args` (`-O forward -L …`), failing the test
    /// with what it said when it can't.
    fn control(&self, args: &[String]) {
        if let Err(said) = self.try_control(args) {
            panic!("ssh -O {args:?}: {said}\n{}", self.said());
        }
    }

    /// Ask the master to do `args`: what it said when it can't.
    fn try_control(&self, args: &[String]) -> Result<(), String> {
        let out = self
            .ssh()
            .arg("-O")
            .args(args)
            .arg(HOST)
            .fork_output()
            .expect("run ssh -O");
        if out.status.success() {
            return Ok(());
        }
        Err(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }

    fn add(&mut self, forward: Forward) {
        let mut args = vec!["forward".to_string()];
        args.extend(forward.args());
        self.control(&args);
        self.forwards.push(forward);
    }

    /// Forward `local` here to `remote` on the far side (`-L`).
    pub fn forward(&mut self, local: &Path, remote: &Path) {
        self.add(Forward::Local {
            local: local.to_path_buf(),
            remote: remote.to_path_buf(),
        });
    }

    /// Forward `remote` on the far side to `local` here (`-R`).
    pub fn reverse(&mut self, remote: &Path, local: &Path) {
        self.add(Forward::Reverse {
            remote: remote.to_path_buf(),
            local: local.to_path_buf(),
        });
    }

    /// Ask for `remote` on the far side to reach `local` here, of a host
    /// that may refuse it: what `ssh` said then. One it allows isn't kept
    /// for [`Self::reconnect`].
    pub fn try_reverse(&self, remote: &Path, local: &Path) -> Result<(), String> {
        let mut args = vec!["forward".to_string()];
        args.extend(
            Forward::Reverse {
                remote: remote.to_path_buf(),
                local: local.to_path_buf(),
            }
            .args(),
        );
        self.try_control(&args)
    }

    /// Fault point: cancel the reverse forward at `remote`, the connection
    /// left up. The far side's socket then takes no connection.
    pub fn drop_reverse(&mut self, remote: &Path) {
        let at = self
            .forwards
            .iter()
            .position(|f| matches!(f, Forward::Reverse { remote: r, .. } if r == remote))
            .unwrap_or_else(|| panic!("no reverse forward at {}", remote.display()));
        let forward = self.forwards.remove(at);
        let mut args = vec!["cancel".to_string()];
        args.extend(forward.args());
        self.control(&args);
    }

    /// Run `script` in `sh` on the far side, through the connection, its
    /// `HOME` the far side's. Only through the master: with none, `ssh`
    /// would connect by itself, and its `ProxyCommand` makes that fail.
    pub fn run(&self, script: &str) -> Output {
        let line = format!(
            "cd {home} && exec /bin/sh -c {script}",
            home = quoted(&self.remote_dir().display().to_string()),
            script = quoted(script),
        );
        self.ssh()
            .args(["-o", "ProxyCommand=false", HOST])
            .arg(line)
            .fork_output()
            .expect("run a command on the far side")
    }

    /// The far side of the connection: the `sshd` processes under the
    /// listener, one connection's.
    pub fn far_end_pids(&self) -> Vec<u32> {
        let mut found = Vec::new();
        let mut parents = vec![self.sshd.id()];
        while let Some(parent) = parents.pop() {
            for (pid, name) in children(parent) {
                if !found.contains(&pid) {
                    parents.push(pid);
                    if is_sshd(&name) {
                        found.push(pid);
                    }
                }
            }
        }
        found.sort_unstable();
        found
    }

    /// [`Self::far_end_pids`], each of them stopped before its children are
    /// listed. One still being logged in to starts its next process at any
    /// moment: missed, that one outlives its parent and keeps the link up.
    fn stop_far_end(&self) -> Vec<u32> {
        let mut found = Vec::new();
        let mut parents = vec![self.sshd.id()];
        while let Some(parent) = parents.pop() {
            for (pid, name) in children(parent) {
                if found.contains(&pid) || !is_sshd(&name) {
                    continue;
                }
                signal(pid, rustix::process::Signal::STOP);
                let mut patience = Patience::new("an sshd process to stop");
                while !stopped_or_gone(pid) {
                    patience.tick(|| self.said());
                    std::thread::sleep(Duration::from_millis(5));
                }
                found.push(pid);
                parents.push(pid);
            }
        }
        found
    }

    /// Fault point: kill the far side of every connection, as a link that
    /// drops does, and leave each master to find out.
    pub fn drop_link(&self) {
        assert!(
            self.drop_any_link(),
            "premise: the connection has a far side: {}",
            self.said()
        );
    }

    /// [`Self::drop_link`] where a connection may not be up, or may end by
    /// itself: whether there was one.
    pub fn drop_any_link(&self) -> bool {
        let far = self.stop_far_end();
        for &pid in &far {
            signal(pid, rustix::process::Signal::KILL);
        }
        !far.is_empty()
    }

    /// Fault point: [`Self::drop_link`], and wait for the master to see it.
    /// Every forward goes with it; [`Self::reconnect`] brings them back.
    pub fn kill_link(&mut self) {
        self.drop_link();
        let mut master = self.master.take().expect("premise: a connection is up");
        let mut patience = Patience::new("ssh's master to end with its link");
        while master.try_wait().ok().flatten().is_none() {
            patience.tick(|| self.said());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Fault point: stop the far side of the connection, a half-open link:
    /// nothing crosses it and neither end hears of it. It runs again once
    /// the [`Stall`] goes.
    pub fn stall_link(&self) -> Stall {
        let pids = self.stop_far_end();
        assert!(
            !pids.is_empty(),
            "premise: the connection has a far side: {}",
            self.said()
        );
        Stall { pids }
    }

    /// A new connection after [`Self::kill_link`], carrying the forwards
    /// the last one did.
    pub fn reconnect(&mut self) {
        self.end_master();
        self.connect();
        for forward in std::mem::take(&mut self.forwards) {
            self.add(forward);
        }
    }

    fn end_master(&mut self) {
        if let Some(mut master) = self.master.take() {
            let _ = master.kill();
            let _ = master.wait();
        }
    }
}

impl Drop for SshHost {
    fn drop(&mut self) {
        self.end_master();
        let far = self.stop_far_end();
        let _ = self.sshd.kill();
        let _ = self.sshd.wait();
        for pid in far {
            signal(pid, rustix::process::Signal::KILL);
        }
        // No start can come there now.
        crate::test_jars::end_jars_in(&self.runtime);
    }
}

/// The user [`give_away`] gives a file to: `daemon` or `bin`, neither of
/// them a test's.
pub const STRANGER: u32 = 1;

/// Whether a test can make a file another user's, which only root can.
/// Where it can't, the test skips, said on standard error, on CI's Linux
/// jobs too: they don't run as root.
pub fn can_give_away() -> bool {
    let root = rustix::process::geteuid().is_root();
    if !root {
        eprintln!("skipped, no second user: only root can give a file away");
    }
    root
}

/// Make `path` the user `to`'s ([`STRANGER`], or root to take it back).
pub fn give_away(path: &Path, to: u32) {
    std::os::unix::fs::chown(path, Some(to), None)
        .unwrap_or_else(|e| panic!("give {} to user {to}: {e}", path.display()));
}

/// Send `sig` to `pid`, which may have gone.
fn signal(pid: u32, sig: rustix::process::Signal) {
    if let Some(pid) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process(pid, sig);
    }
}

/// Whether `pid` is stopped, or has ended.
fn stopped_or_gone(pid: u32) -> bool {
    let state = listed("ps", &["-o", "stat=", "-p", &pid.to_string()], &[0, 1]);
    state.trim().is_empty() || state.trim_start().starts_with(['T', 'Z'])
}

/// Whether a process's name, a path on macOS, is one of `sshd`'s.
fn is_sshd(name: &str) -> bool {
    name.rsplit('/')
        .next()
        .is_some_and(|n| n.starts_with("sshd"))
}

/// The processes `parent` started that still run: each one's pid and name.
/// Only its own are asked about, so a test on a user's machine reads nothing
/// of any other program there.
fn children(parent: u32) -> Vec<(u32, String)> {
    let pids = listed("pgrep", &["-P", &parent.to_string()], &[0, 1])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(",");
    if pids.is_empty() {
        return Vec::new();
    }
    listed("ps", &["-o", "pid=,comm=", "-p", &pids], &[0, 1])
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            Some((pid, fields.collect::<Vec<_>>().join(" ")))
        })
        .collect()
}

/// What the program `name` prints, which must end with one of `codes`: 1 is
/// `pgrep`'s and `ps`'s for a process that isn't there. Read from a file, as
/// a pipe's end waits for every process that holds it.
pub fn listed(name: &str, args: &[&str], codes: &[i32]) -> String {
    use std::io::{Read, Seek};
    let mut out = tempfile::tempfile().expect("a file for its output");
    let to = out.try_clone().expect("its output");
    let ran = Command::new(crate::fork_lock::tool(name))
        .args(args)
        .stdin(Stdio::null())
        .stdout(to)
        .stderr(Stdio::null())
        .fork_status()
        .unwrap_or_else(|e| panic!("run {name}: {e}"));
    assert!(
        ran.code().is_some_and(|c| codes.contains(&c)),
        "{name} {args:?}: {ran}"
    );
    let mut said = String::new();
    out.rewind().expect("rewind its output");
    out.read_to_string(&mut said).expect("read its output");
    said
}

/// `s` in single quotes, for a shell.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A new ed25519 key with no passphrase at `path`, its public half beside it.
fn keygen(tools: &Tools, path: &Path) {
    let out = Command::new(&tools.keygen)
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "spyc-test", "-f"])
        .arg(path)
        .stdin(Stdio::null())
        .fork_output()
        .expect("run ssh-keygen");
    assert!(
        out.status.success(),
        "ssh-keygen {}: {}",
        path.display(),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A port on `127.0.0.1` that was free a moment ago.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("a free port")
        .port()
}

/// What the two configurations say of the far side.
struct FarSide {
    home: String,
    /// `SetEnv` words its environment holds too.
    env: String,
    /// Whether it lets a client forward.
    forwards: bool,
    /// Whether it compresses for a client that asks.
    compresses: bool,
    /// Whether a connection has one session at a time.
    one_session: bool,
    /// Whether its login shell runs `~/start-up` first.
    start_up: bool,
    /// The port clients go to in place of `sshd`'s.
    relay: Option<u16>,
}

/// The `sshd` of the far side, listening, and its port, with the
/// configuration of each side under `root`. A port taken between its choice
/// and `sshd`'s bind is chosen again.
fn start_sshd(tools: &Tools, root: &Path, said: &Said, far: &FarSide) -> (Child, u16) {
    loop {
        let port = free_port();
        write_configs(root, port, &helper_paths(&tools.sshd), far);
        let mut sshd = Command::new(&tools.sshd)
            .args(["-D", "-e", "-f"])
            .arg(root.join("sshd_config"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .fork_spawn()
            .expect("start sshd");
        let from = said.text().len();
        let mut hearing = Some(said.hear(sshd.stderr.take().expect("its stderr"), "sshd"));
        let heard = || said.text()[from..].to_string();
        let mut patience = Patience::new("sshd to listen");
        let listening = loop {
            if heard().contains("Server listening on") {
                break true;
            }
            if let Ok(Some(status)) = sshd.try_wait() {
                // It has said why, but that may still be on its way here.
                if let Some(hearing) = hearing.take() {
                    hearing.join().expect("the thread that hears sshd");
                }
                let text = heard();
                // OpenSSH 10 says "Address in use", earlier ones "Address
                // already in use".
                assert!(
                    text.contains("Address already in use") || text.contains("Address in use"),
                    "sshd ended ({status}): {text}"
                );
                break false;
            }
            patience.tick(heard);
            std::thread::sleep(Duration::from_millis(20));
        };
        if listening {
            return (sshd, port);
        }
    }
}

/// The `sshd_config` lines naming `sshd`'s helpers when they sit beside it
/// in a tree of their own (`<prefix>/sbin/sshd`, `<prefix>/lib/ssh/`), as
/// in OpenSSH unpacked outside the system for a test: an `sshd` from 9.8 on
/// runs its `sshd-session` (and from 10.0 its `sshd-auth`) by a path it was
/// built with, which there names nothing. None for a system's `sshd` whose
/// helpers are where it was built to look, or that has none.
fn helper_paths(sshd: &Path) -> String {
    let Some(lib) = sshd
        .parent()
        .and_then(Path::parent)
        .map(|prefix| prefix.join("lib/ssh"))
    else {
        return String::new();
    };
    use std::fmt::Write as _;
    let mut lines = String::new();
    for (key, name) in [
        ("SshdSessionPath", "sshd-session"),
        ("SshdAuthPath", "sshd-auth"),
    ] {
        let helper = lib.join(name);
        let built_in = Path::new("/usr/lib/ssh").join(name);
        if helper.is_file() && helper != built_in {
            let _ = writeln!(lines, "{key} {}", helper.display());
        }
    }
    lines
}

/// `sshd_config` and `ssh_config` under `root`, for `sshd`'s `port`, with
/// `helpers` (`helper_paths`) and what `far` says. The far side takes
/// `XDG_STATE_HOME` and `XDG_RUNTIME_DIR` from a client that sends them
/// (`SendEnv`). It has the instrumented build's `LLVM_PROFILE_FILE` too:
/// without it the far programs leave their `default_*.profraw` in the
/// folder they start in, which is spyc's own there.
fn write_configs(root: &Path, port: u16, helpers: &str, far: &FarSide) {
    let FarSide { home, env, .. } = far;
    let forwards = if far.forwards { "yes" } else { "no" };
    let compresses = if far.compresses { "yes" } else { "no" };
    // The login shell reads this line itself, on the command's own input. A `.`
    // of no file would end it.
    let start_up = if far.start_up {
        "ForceCommand [ ! -f ~/start-up ] || . ~/start-up; eval \"$SSH_ORIGINAL_COMMAND\"\n"
    } else {
        ""
    };
    let sessions = if far.one_session {
        "MaxSessions 1\n"
    } else {
        ""
    };
    let client_port = far.relay.unwrap_or(port);
    let at = |name: &str| root.join(name).display().to_string();
    let profile = std::env::var("LLVM_PROFILE_FILE")
        .map_or_else(|_| String::new(), |f| format!(" \"LLVM_PROFILE_FILE={f}\""));
    let sshd = format!(
        "ListenAddress 127.0.0.1\n\
         Port {port}\n\
         HostKey {host_key}\n\
         PidFile none\n\
         AuthorizedKeysFile {authorized}\n\
         StrictModes no\n\
         PubkeyAuthentication yes\n\
         PasswordAuthentication no\n\
         KbdInteractiveAuthentication no\n\
         AllowTcpForwarding {forwards}\n\
         AllowStreamLocalForwarding {forwards}\n\
         Compression {compresses}\n\
         StreamLocalBindUnlink yes\n\
         PermitUserRC no\n\
         AcceptEnv XDG_STATE_HOME XDG_RUNTIME_DIR\n\
         SetEnv \"HOME={home}\" \"PATH={far_bin}:{no_agents}:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin\"{env}{profile}\n\
         LogLevel VERBOSE\n\
         {sessions}{start_up}{helpers}",
        host_key = at("host_key"),
        authorized = at("authorized_keys"),
        far_bin = at("far-bin"),
        no_agents = crate::fork_lock::no_agents::folder().display(),
    );
    let ssh = format!(
        "Host {HOST}\n\
         \x20 HostName 127.0.0.1\n\
         \x20 Port {client_port}\n\
         \x20 HostKeyAlias {HOST}\n\
         \x20 IdentityFile {key}\n\
         \x20 IdentitiesOnly yes\n\
         \x20 IdentityAgent none\n\
         \x20 UserKnownHostsFile {known}\n\
         \x20 GlobalKnownHostsFile /dev/null\n\
         \x20 StrictHostKeyChecking yes\n\
         \x20 BatchMode yes\n\
         \x20 ControlPath {control}\n\
         \x20 StreamLocalBindUnlink yes\n\
         \x20 ExitOnForwardFailure yes\n\
         \x20 ServerAliveInterval 0\n\
         \x20 ForwardAgent no\n\
         \x20 LogLevel ERROR\n",
        key = at("client_key"),
        known = at("known_hosts"),
        control = at("control"),
    );
    std::fs::write(root.join("sshd_config"), sshd).expect("write sshd_config");
    std::fs::write(root.join("ssh_config"), ssh).expect("write ssh_config");
}
