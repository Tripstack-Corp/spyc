//! A remote host for a test: real OpenSSH on this machine, so a test reaches
//! a jar through the forwards a remote tab will use (#2182). The harness
//! makes everything in a scratch directory of its own and nothing outside it:
//! an unprivileged `sshd` on `127.0.0.1` with its own configuration, host
//! key and `AuthorizedKeysFile`, a throwaway client key, a `known_hosts`
//! naming that host key alone, and a `HOME` for each side. No root, no second
//! account, no agent unless a test asks for one
//! ([`SshHost::agent_forwarding_client`]): the far side is this user with a
//! `HOME` of its own, and reads none of the account's own files:
//! `PermitUserRC no` keeps `~/.ssh/rc` from running, and the account's shell
//! starts with the far side's `HOME` (`SetEnv`), so the start-up files it
//! reads are under it.
//!
//! One connection, a `ControlMaster`, carries every forward (`-L` and
//! `-R` of Unix sockets) and every command run on the far side. Its fault
//! points: [`SshHost::kill_link`] ends the far side of the connection mid
//! whatever it carries, [`SshHost::kill_master`] this side's master,
//! [`SshHost::stall_link`] stops it (a half-open link),
//! [`SshHost::drop_reverse`] cancels a reverse forward, and
//! [`SshHost::reconnect`] makes a new connection with the same forwards.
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
//! The processes it starts end when it is dropped, a test's panic included.
//! A test process killed outright leaves its `sshd` behind. Dropped, it
//! also waits for every process that names its scratch directory to end
//! ([`nothing_runs_from`]): a master or a far build that a test or spyc
//! started through it and left running fails the test.
//!
//! Include it with `#[path = "common/ssh_host.rs"] mod ssh_host;` beside
//! `patience`, `fork_lock` and `test_jars`.

#![allow(dead_code)]

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::fork_lock::Fork;
use crate::patience::Patience;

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
    fn hear(&self, from: impl std::io::Read + Send + 'static, who: &'static str) {
        let said = self.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(from).lines().map_while(Result::ok) {
                let mut s = said.0.lock().unwrap_or_else(PoisonError::into_inner);
                s.push_str(who);
                s.push_str(": ");
                s.push_str(&line);
                s.push('\n');
            }
        });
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
    sshd: Child,
    master: Option<Child>,
    forwards: Vec<Forward>,
    said: Said,
    /// The throwaway `ssh-agent` [`SshHost::agent_forwarding_client`]
    /// started, ended with the host.
    agent: Option<Child>,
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

    /// Let the program go: it fails, as the step it stood in for.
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

impl SshHost {
    /// A remote host with its connection made, or `None` where the tools
    /// are missing, said on standard error. Fails on CI's Linux jobs instead
    /// of skipping.
    pub fn start() -> Option<Self> {
        Self::start_far_env(&[])
    }

    /// [`Self::start`], the far side's environment also holding `vars`
    /// (sshd's `SetEnv`), each value without a double quote. A `HOME`
    /// among them is the far side's in place of [`Self::remote_dir`].
    pub fn start_far_env(vars: &[(&str, &str)]) -> Option<Self> {
        match find_tools() {
            Ok(tools) => Some(Self::start_with_far_env(tools, vars)),
            Err(missing) => match when_missing(missing, must_run_here()) {
                Missing::Skip(why) => {
                    eprintln!("skipped, no remote host: {why}");
                    None
                }
                Missing::Fail(why) => panic!("no remote host: {why}"),
            },
        }
    }

    /// A remote host run with `tools`, its connection made.
    pub fn start_with(tools: Tools) -> Self {
        Self::start_with_far_env(tools, &[])
    }

    /// [`Self::start_with`], the far side's environment also holding `vars`.
    pub fn start_with_far_env(tools: Tools, vars: &[(&str, &str)]) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .prefix("rj")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(std::env::temp_dir())
            .expect("the remote host's scratch directory");
        for sub in ["local", "remote", "local-home", "far-bin"] {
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
        let sshd = start_sshd(&tools, root, &said, &home, &far_env);
        let mut host = Self {
            tools,
            dir,
            sshd,
            master: None,
            forwards: Vec::new(),
            said,
            agent: None,
        };
        host.connect();
        host
    }

    /// The scratch directory everything of the host's is in. Each process
    /// started through it names it: `sshd` and every client by their
    /// configuration, a far build put under the far side's `HOME` by its path.
    pub fn scratch(&self) -> PathBuf {
        self.dir.path().to_path_buf()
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

    /// The port the far side's `sshd` listens on, as the client's
    /// configuration names it.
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

    /// The control socket of the master the test's configuration names
    /// (`ControlPath`), which a forward is asked of by its path alone.
    pub fn control_socket(&self) -> PathBuf {
        self.dir.path().join("control")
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

    /// A client as [`Self::client`] gives, but whose configuration says
    /// `ForwardAgent` for the host, naming a throwaway `ssh-agent` this
    /// starts in the scratch directory, holding the client's key: what a
    /// user with agent forwarding on in their own `~/.ssh/config` hands
    /// spyc. The agent ends with the host.
    pub fn agent_forwarding_client(&mut self) -> Client {
        let root = self.dir.path().to_path_buf();
        let socket = root.join("agent.sock");
        if self.agent.is_none() {
            let agent = Command::new(on_path("ssh-agent").expect("ssh-agent on PATH"))
                .arg("-D")
                .arg("-a")
                .arg(&socket)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .fork_spawn()
                .expect("start ssh-agent");
            self.agent = Some(agent);
            let mut patience = Patience::new("ssh-agent to listen");
            while !socket.exists() {
                patience.tick(|| self.said());
                std::thread::sleep(Duration::from_millis(20));
            }
            let added = Command::new(on_path("ssh-add").expect("ssh-add on PATH"))
                .arg(root.join("client_key"))
                .env("SSH_AUTH_SOCK", &socket)
                .stdin(Stdio::null())
                .fork_output()
                .expect("run ssh-add");
            assert!(
                added.status.success(),
                "ssh-add: {}",
                String::from_utf8_lossy(&added.stderr)
            );
        }
        let config = std::fs::read_to_string(root.join("ssh_config"))
            .expect("read the client's configuration")
            .replace(
                "ForwardAgent no",
                &format!("ForwardAgent {}", socket.display()),
            );
        assert!(config.contains("ForwardAgent /"), "premise: {config}");
        let forwarding = root.join("ssh_config_agent");
        std::fs::write(&forwarding, config).expect("write the forwarding configuration");
        let mut client = self.client();
        client.args = vec![OsString::from("-F"), forwarding.into_os_string()];
        client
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
        let held = Held {
            program: self.far_bin().join(name),
            began: self.dir.path().join(format!("{name}.began")),
            go: self.dir.path().join(format!("{name}.go")),
        };
        crate::fork_lock::write_program(
            &held.program,
            crate::test_programs::far_side_held(&held.began, &held.go, before),
        )
        .unwrap_or_else(|e| panic!("put a held {name} on the far side: {e}"));
        held
    }

    /// How many connections the far side's `sshd` serves: its children.
    pub fn connections(&self) -> usize {
        let listener = self.sshd.id();
        processes()
            .iter()
            .filter(|(_, ppid, name)| {
                *ppid == listener
                    && name
                        .rsplit('/')
                        .next()
                        .is_some_and(|n| n.starts_with("sshd"))
            })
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
        let out = self
            .ssh()
            .arg("-O")
            .args(args)
            .arg(HOST)
            .fork_output()
            .expect("run ssh -O");
        assert!(
            out.status.success(),
            "ssh -O {args:?}: {}{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
            self.said()
        );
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
        let table = processes();
        let mut found = Vec::new();
        let mut parents = vec![self.sshd.id()];
        while let Some(parent) = parents.pop() {
            for (pid, ppid, name) in &table {
                if *ppid == parent && !found.contains(pid) {
                    parents.push(*pid);
                    if name
                        .rsplit('/')
                        .next()
                        .is_some_and(|n| n.starts_with("sshd"))
                    {
                        found.push(*pid);
                    }
                }
            }
        }
        found.sort_unstable();
        found
    }

    /// Fault point: kill the far side of the connection, as a link that
    /// dies does, and wait for the master to see it. Every forward goes
    /// with it; [`Self::reconnect`] brings them back.
    pub fn kill_link(&mut self) {
        let far = self.far_end_pids();
        assert!(
            !far.is_empty(),
            "premise: the connection has a far side: {}",
            self.said()
        );
        for &pid in &far {
            signal(pid, rustix::process::Signal::KILL);
        }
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
        let pids = self.far_end_pids();
        assert!(
            !pids.is_empty(),
            "premise: the connection has a far side: {}",
            self.said()
        );
        for &pid in &pids {
            signal(pid, rustix::process::Signal::STOP);
        }
        Stall { pids }
    }

    /// Fault point: kill this side's master, as an `ssh` that dies does:
    /// every forward goes with it, and the far side hears the connection
    /// close. [`Self::reconnect`] brings them back.
    pub fn kill_master(&mut self) {
        assert!(self.master.is_some(), "premise: a connection is up");
        self.end_master();
        // ssh removes its control socket only on a clean end; one killed
        // leaves it, and the next master can't bind there.
        let _ = std::fs::remove_file(self.dir.path().join("control"));
    }

    /// A new connection after [`Self::kill_link`] or [`Self::kill_master`],
    /// carrying the forwards the last one did.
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
        if let Some(mut agent) = self.agent.take() {
            let _ = agent.kill();
            let _ = agent.wait();
        }
        let far = self.far_end_pids();
        let _ = self.sshd.kill();
        let _ = self.sshd.wait();
        for pid in far {
            signal(pid, rustix::process::Signal::CONT);
            signal(pid, rustix::process::Signal::KILL);
        }
        if !std::thread::panicking() {
            nothing_runs_from(self.dir.path());
        }
    }
}

/// Wait until no process names `scratch` on its command line: whatever a
/// test started through the host there has ended. A process still running
/// fails the test once the hang guard runs out.
pub fn nothing_runs_from(scratch: &Path) {
    let mut patience = Patience::new(format!(
        "every process started from {} to end",
        scratch.display()
    ));
    loop {
        let left = naming(scratch);
        if left.is_empty() {
            return;
        }
        patience.tick(|| format!("still running: {left:?}"));
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The live processes, other than this one, whose command line names a
/// path in `dir`.
fn naming(dir: &Path) -> Vec<String> {
    let inside = format!("{}/", dir.display());
    let me = std::process::id().to_string();
    ps(&["-A", "-ww", "-o", "pid=,stat=,args="])
        .lines()
        .filter(|line| {
            let mut fields = line.split_whitespace();
            let (pid, stat) = (fields.next(), fields.next());
            pid != Some(me.as_str())
                && stat.is_some_and(|s| !s.starts_with('Z'))
                && line.contains(&inside)
        })
        .map(str::to_string)
        .collect()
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

/// What `ps` says given `args`, read from a file: a pipe's reader waits
/// for its end, which a child another thread spawns meanwhile can hold.
fn ps(args: &[&str]) -> String {
    use std::io::{Read, Seek};
    let mut out = tempfile::tempfile().expect("a file for ps");
    let to = out.try_clone().expect("ps's output");
    let ran = Command::new("ps")
        .args(args)
        .stdin(Stdio::null())
        .stdout(to)
        .stderr(Stdio::null())
        .fork_status();
    assert!(ran.is_ok_and(|s| s.success()), "ps ran");
    let mut said = String::new();
    out.rewind().expect("rewind ps's output");
    out.read_to_string(&mut said).expect("read ps's output");
    said
}

/// Every process: its pid, its parent's and its name, as `ps` says.
fn processes() -> Vec<(u32, u32, String)> {
    ps(&["-A", "-o", "pid=,ppid=,comm="])
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let ppid = fields.next()?.parse().ok()?;
            Some((pid, ppid, fields.collect::<Vec<_>>().join(" ")))
        })
        .collect()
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

/// The `sshd` of the far side, listening, and the client's configuration
/// that reaches it, both under `root`, the far side's `HOME` `home` and
/// its environment holding `far_env`'s `SetEnv` words too. A port taken
/// between its choice and `sshd`'s bind is chosen again.
fn start_sshd(tools: &Tools, root: &Path, said: &Said, home: &str, far_env: &str) -> Child {
    loop {
        let port = free_port();
        write_configs(root, port, &helper_paths(&tools.sshd), home, far_env);
        let mut sshd = Command::new(&tools.sshd)
            .args(["-D", "-e", "-f"])
            .arg(root.join("sshd_config"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .fork_spawn()
            .expect("start sshd");
        let from = said.text().len();
        said.hear(sshd.stderr.take().expect("its stderr"), "sshd");
        let heard = || said.text()[from..].to_string();
        let mut patience = Patience::new("sshd to listen");
        let listening = loop {
            if heard().contains("Server listening on") {
                break true;
            }
            if let Ok(Some(status)) = sshd.try_wait() {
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
            return sshd;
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

/// `sshd_config` and `ssh_config` under `root`, for `port`, with
/// `helpers` (`helper_paths`), the far side's `HOME` `home` and
/// `far_env` (`SetEnv` words). The far side takes `XDG_STATE_HOME` and
/// `XDG_RUNTIME_DIR` from a client that sends them (`SendEnv`).
fn write_configs(root: &Path, port: u16, helpers: &str, home: &str, far_env: &str) {
    let at = |name: &str| root.join(name).display().to_string();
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
         AllowTcpForwarding yes\n\
         AllowStreamLocalForwarding yes\n\
         StreamLocalBindUnlink yes\n\
         PermitUserRC no\n\
         AcceptEnv XDG_STATE_HOME XDG_RUNTIME_DIR\n\
         SetEnv \"HOME={home}\" \"PATH={far_bin}:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin\"{far_env}\n\
         LogLevel VERBOSE\n\
         {helpers}",
        host_key = at("host_key"),
        authorized = at("authorized_keys"),
        far_bin = at("far-bin"),
    );
    let ssh = format!(
        "Host {HOST}\n\
         \x20 HostName 127.0.0.1\n\
         \x20 Port {port}\n\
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
