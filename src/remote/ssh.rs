//! The one ssh connection spyc keeps to each remote host, and the commands
//! it runs through it.
//!
//! A host's connection is a master, `ssh -N -o ControlMaster=yes`, whose
//! control socket is `<runtime>/spyc/ssh/<hash>`, the hash of the host's
//! name and this spyc's pid, so two spycs never share one. Every helper
//! command runs through it (`ssh -S <socket>`) with [`HELPER_OPTIONS`]:
//! `ProxyCommand=false`, so with the master gone a helper fails rather than
//! logging in again, and no terminal, no `RemoteCommand` and none of the
//! host's port forwards whatever the user's ssh configuration says. The
//! master takes none of those forwards either (`ClearAllForwardings`): they
//! are the user's own session's, which may hold their ports already. No
//! `ssh` spyc runs forwards an agent or X11 ([`NO_FORWARDING`]): every one
//! is made by one function, which puts those options first. The
//! master's keepalive (`ServerAliveInterval`) ends a master whose link
//! stalled, and a helper through it with it.
//!
//! [`Hosts`] holds the masters, spyc's in one for the process ([`hosts`]).
//! Each is ended through its own unreaped
//! `Child`, so by its pid and never by a name, by [`Hosts::end_all`] when
//! spyc ends or hands its session over, and when the registry drops.
//! Every process starts through `crate::fork_lock`, its output to a nameless
//! file (`crate::child_io`), never a pipe.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::File;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Context as _;

use super::Failure;

/// How the master notices a dead link: a keepalive every `interval_secs`,
/// given up after `count` unanswered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Alive {
    pub interval_secs: u32,
    pub count: u32,
}

impl Default for Alive {
    fn default() -> Self {
        Self {
            interval_secs: 15,
            count: 3,
        }
    }
}

/// How spyc runs `ssh`.
///
/// The program, any arguments before spyc's own, its environment (a
/// variable with no value taken out), where the control sockets go, and the
/// keepalive. [`Ssh::system`] is spyc's own: `ssh` on
/// `PATH` as the user has it; a test hands its harness's configuration.
#[derive(Debug, Clone)]
pub struct Ssh {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, Option<OsString>)>,
    pub control_dir: PathBuf,
    pub alive: Alive,
}

impl Ssh {
    /// `ssh` as the user runs it, its control sockets in `control_dir`.
    pub fn system(control_dir: PathBuf) -> Self {
        Self {
            program: PathBuf::from("ssh"),
            args: Vec::new(),
            env: Vec::new(),
            control_dir,
            alive: Alive::default(),
        }
    }

    /// The control sockets' directory for this user:
    /// `<runtime>/spyc/ssh`, beside the jars' (`pane::jar::place`).
    pub fn this_users_control_dir() -> PathBuf {
        let dirs = crate::pane::jar::place::socket_dirs(
            std::env::var_os("XDG_RUNTIME_DIR"),
            std::env::var_os("TMPDIR"),
            rustix::process::getuid().as_raw(),
        );
        dirs.first()
            .map_or_else(|| PathBuf::from("/"), |base| base.join("ssh"))
    }

    fn command(&self) -> Command {
        ssh_command(&self.program, &self.args, &self.env)
    }

    /// The control socket of host `name` for this spyc.
    fn control_path(&self, name: &str) -> PathBuf {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(name.as_bytes());
        hasher.update(std::process::id().to_le_bytes());
        let hash = hasher.finalize();
        let hex = hash.iter().take(8).fold(String::new(), |mut s, b| {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
            s
        });
        self.control_dir.join(hex)
    }
}

/// How long a new master has to answer: past ssh's own `ConnectTimeout`,
/// for a login that connects and then waits.
const MASTER_WAIT: Duration = Duration::from_secs(60);
/// ssh's own bound on making the connection, in seconds.
const CONNECT_TIMEOUT_SECS: u32 = 30;
/// How often a new master is looked at while it logs in.
const MASTER_POLL: Duration = Duration::from_millis(50);
/// How long a master sent `SIGTERM` has before it is killed.
const END_WAIT: Duration = Duration::from_secs(2);
/// The most of a command's output read back.
const OUTPUT_MAX: u64 = 64 * 1024;

/// What a command run on the far side came to.
#[derive(Debug)]
pub struct Ran {
    /// Its exit code; `None` when a signal ended the local `ssh`.
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

/// The first options of every `ssh` spyc runs: no agent and no X11 forwarding.
///
/// They hold whatever the user's ssh configuration says for the host, the
/// master included: ssh keeps the first value of an `-o` option or a
/// configuration keyword, so neither a later `-o` nor the configuration
/// turns either on. Only ssh's `-A`, `-X` and `-Y` would, and spyc passes
/// none (`ssh_guard`). A remote tab's program therefore has no agent of
/// this machine's, and git there uses the host's own keys.
///
/// `ClearAllForwardings` isn't among them: a forward spyc asks a master for
/// (`-O forward`, [`Link::forward_command`]) is built here too, and it
/// would clear that forward.
pub const NO_FORWARDING: [&str; 4] = ["-o", "ForwardAgent=no", "-o", "ForwardX11=no"];

/// `program` with [`NO_FORWARDING`], then `args`; `env` laid over spyc's
/// own environment (a variable with no value taken out); standard input
/// `/dev/null`. Every `ssh` spyc runs is made here (`ssh_guard`).
fn ssh_command(
    program: &std::path::Path,
    args: &[OsString],
    env: &[(OsString, Option<OsString>)],
) -> Command {
    let mut command = Command::new(program);
    command.args(NO_FORWARDING).args(args).stdin(Stdio::null());
    for (key, value) in env {
        match value {
            Some(v) => command.env(key, v),
            None => command.env_remove(key),
        };
    }
    command
}

/// The options of every `ssh` spyc runs through a host's master.
///
/// `ProxyCommand=false`: with the master gone, it fails rather than logging
/// in again. `BatchMode`: it never asks. `-T` and `-e none`: no terminal
/// and no escape character, whatever the user's configuration asks
/// (`RequestTTY force` would put a terminal's line discipline between spyc
/// and the far side). `RemoteCommand=none`: the command spyc gives runs,
/// not the configuration's. `ClearAllForwardings`: it asks the master for
/// none of the forwards the user's configuration names for the host, which
/// are the user's own session's.
pub const HELPER_OPTIONS: [&str; 13] = [
    "-T",
    "-e",
    "none",
    "-o",
    "ControlMaster=no",
    "-o",
    "ProxyCommand=false",
    "-o",
    "BatchMode=yes",
    "-o",
    "RemoteCommand=none",
    "-o",
    "ClearAllForwardings=yes",
];

/// How to run `ssh` through a host's master, for what later runs on the
/// far side (a jar's start, a probe) and the forwards it carries.
///
/// `ssh` as spyc runs it (program, leading arguments, environment), the
/// master's control socket (`None`: the ssh configuration's `ControlPath`)
/// and the host's alias. Its `args` end with [`HELPER_OPTIONS`], so every
/// command built from it takes them; [`Link::command`] builds one:
/// `ssh <args> -S <control> <alias> …`. A forward and its cancel go only
/// through [`Link::forward_command`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, Option<OsString>)>,
    pub control: Option<PathBuf>,
    pub alias: String,
}

impl Link {
    /// A link whose commands run `program` with `args`, then
    /// [`HELPER_OPTIONS`], through the master at `control` (`None`: the ssh
    /// configuration's `ControlPath`) to `alias`.
    pub fn helper(
        program: PathBuf,
        args: Vec<OsString>,
        env: Vec<(OsString, Option<OsString>)>,
        control: Option<PathBuf>,
        alias: String,
    ) -> Self {
        Self {
            program,
            args: args
                .into_iter()
                .chain(HELPER_OPTIONS.iter().map(OsString::from))
                .collect(),
            env,
            control,
            alias,
        }
    }

    /// `ssh` through the master, its arguments (which hold
    /// [`HELPER_OPTIONS`]) first, to the alias, its standard input
    /// `/dev/null`: the caller adds the far command.
    pub fn command(&self) -> Command {
        let mut command = ssh_command(&self.program, &self.args, &self.env);
        if let Some(control) = &self.control {
            command.arg("-S").arg(control);
        }
        command.arg(&self.alias);
        command
    }

    /// [`Self::command`] running `script` in `/bin/sh` there. A script holds
    /// no single quote and no `!`: it goes to the far side's login shell
    /// inside single quotes, whichever shell that is, and csh reads `!` there.
    pub fn script(&self, script: &str) -> anyhow::Result<Command> {
        anyhow::ensure!(
            !script.contains(['\'', '!']),
            "a far command with a quote or a `!`: {script}"
        );
        let mut command = self.command();
        command.arg(format!("exec /bin/sh -c '{script}'"));
        Ok(command)
    }

    /// Run `script` there, `input` on its standard input, and give back
    /// what it printed.
    pub fn run(&self, script: &str, input: &[u8]) -> anyhow::Result<String> {
        let stdin = crate::child_io::input(input).context("ssh's input")?;
        let out = self.run_capped(script, stdin.into(), OUTPUT_MAX)?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// [`Self::run`] with `stdin` as the far script's standard input, and up
    /// to `cap` bytes of what it printed, kept whole.
    pub fn run_capped(&self, script: &str, stdin: Stdio, cap: u64) -> anyhow::Result<Vec<u8>> {
        let command = self.script(script)?;
        let what = script.split_whitespace().nth(1).unwrap_or(script);
        self.ran(command, stdin, what, cap)
    }

    /// Run `command` (one of [`Self::command`]'s), `stdin` on its standard
    /// input, its output and errors to files (`crate::child_io`), and give
    /// back up to `cap` bytes of what it printed; one that fails says so,
    /// naming `what`, with what it said.
    pub fn ran(
        &self,
        mut command: Command,
        stdin: Stdio,
        what: &str,
        cap: u64,
    ) -> anyhow::Result<Vec<u8>> {
        let (mut out, out_theirs) = crate::child_io::output().context("ssh's output")?;
        let (mut err, err_theirs) = crate::child_io::output().context("ssh's errors")?;
        command.stdin(stdin).stdout(out_theirs).stderr(err_theirs);
        let status = crate::fork_lock::forking(|| command.spawn())
            .and_then(|mut c| c.wait())
            .with_context(|| format!("run {}", self.program.display()))?;
        drop(command);
        let err = crate::child_io::written(&mut err, OUTPUT_MAX).unwrap_or_default();
        anyhow::ensure!(
            status.success(),
            "{what} on {} ({status}): {}",
            self.alias,
            String::from_utf8_lossy(&err).trim()
        );
        crate::child_io::written(&mut out, cap).context("ssh's output")
    }

    /// `ssh` asking the master to forward `spec`, or to cancel that forward.
    ///
    /// `ssh <NO_FORWARDING> -F /dev/null -S <control> -O forward|cancel
    /// -L|-R <spec> <alias>`, with the link's program and environment.
    ///
    /// Every forward and cancel goes through this, never through
    /// [`Link::command`]: the link's arguments hold `ClearAllForwardings`
    /// ([`HELPER_OPTIONS`]), which clears a command line's `-L` and `-R`
    /// too, so `-O forward` built from them succeeds and forwards nothing.
    /// A request to a master needs only its socket, so it reads no ssh
    /// configuration (`-F /dev/null`), and the user's own forwards for the
    /// host don't come with it. A link with no socket of its own
    /// (`control` `None`) is refused: which master would answer is the
    /// user's configuration's guess.
    pub fn forward_command(
        &self,
        request: ForwardRequest,
        spec: ForwardSpec<'_>,
    ) -> Result<Command, Failure> {
        let Some(control) = &self.control else {
            return Err(Failure::Other(format!(
                "the link to {} names no master's socket to ask for a forward",
                self.alias
            )));
        };
        let mut command = ssh_command(&self.program, &[], &self.env);
        let (flag, spec) = match spec {
            ForwardSpec::Local(spec) => ("-L", spec),
            ForwardSpec::Remote(spec) => ("-R", spec),
        };
        let request = match request {
            ForwardRequest::Forward => "forward",
            ForwardRequest::Cancel => "cancel",
        };
        command
            .args(["-F", "/dev/null", "-S"])
            .arg(control)
            .args(["-O", request, flag, spec])
            .arg(&self.alias);
        Ok(command)
    }
}

/// What [`Link::forward_command`] asks of the master: a new forward, or the
/// cancel of one it carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardRequest {
    /// `-O forward`.
    Forward,
    /// `-O cancel`.
    Cancel,
}

/// A forward, in `ssh`'s own words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardSpec<'a> {
    /// `-L <spec>`: a connection here reaches the far side.
    Local(&'a str),
    /// `-R <spec>`: a connection on the far side reaches here.
    Remote(&'a str),
}

/// One host's master: its alias, its control socket, its process and what
/// that process said.
pub struct Master {
    alias: String,
    control: PathBuf,
    child: Mutex<Option<Child>>,
    said: Mutex<File>,
    /// How its login went, once the connect that started it knows, for
    /// every connect of the host meanwhile.
    answered: Mutex<Option<Result<(), Failure>>>,
    answered_cv: Condvar,
}

impl Master {
    /// Start the master for `alias` at `control`, not yet waited for.
    fn spawn(ssh: &Ssh, alias: &str, control: PathBuf) -> Result<Self, Failure> {
        crate::state::private::make_dir(&ssh.control_dir)
            .map_err(|e| Failure::Other(format!("create {}: {e}", ssh.control_dir.display())))?;
        crate::state::private::private_dir(&ssh.control_dir)
            .map_err(|e| Failure::Other(format!("{e:#}")))?;
        // A socket left by an earlier spyc of this pid: the directory is
        // this user's alone, so nothing in it is anyone else's.
        let _ = crate::state::private::remove(&control);
        let (said, theirs) = crate::child_io::output()
            .map_err(|e| Failure::Other(format!("a file for ssh: {e}")))?;
        let mut command = Self::command(ssh, alias, &control);
        command.stdout(Stdio::null()).stderr(theirs);
        let child = crate::fork_lock::forking(|| command.spawn())
            .map_err(|e| Failure::CantConnect(format!("run {}: {e}", ssh.program.display())))?;
        Ok(Self {
            alias: alias.to_string(),
            control,
            child: Mutex::new(Some(child)),
            said: Mutex::new(said),
            answered: Mutex::new(None),
            answered_cv: Condvar::new(),
        })
    }

    /// The master's `ssh` for `alias`, its control socket `control`.
    fn command(ssh: &Ssh, alias: &str, control: &std::path::Path) -> Command {
        let mut command = ssh.command();
        command
            .args(["-N", "-T", "-o", "RemoteCommand=none"])
            .args(["-o", "ClearAllForwardings=yes"])
            .args(["-o", "ControlMaster=yes", "-o", "ControlPersist=no"])
            .arg("-o")
            .arg(format!("ControlPath={}", control.display()))
            .arg("-o")
            .arg(format!("ServerAliveInterval={}", ssh.alive.interval_secs))
            .arg("-o")
            .arg(format!("ServerAliveCountMax={}", ssh.alive.count))
            .arg("-o")
            .arg(format!("ConnectTimeout={CONNECT_TIMEOUT_SECS}"))
            .args(["-o", "BatchMode=yes", "-o", "ExitOnForwardFailure=yes"])
            .args(["-o", "StreamLocalBindUnlink=yes"])
            .arg(alias);
        command
    }

    /// Say how the master's login went, once: to every connect waiting in
    /// [`Self::answered`].
    fn answer(&self, how: Result<(), Failure>) {
        let mut answered = self.answered.lock().unwrap_or_else(PoisonError::into_inner);
        if answered.is_none() {
            *answered = Some(how);
        }
        drop(answered);
        self.answered_cv.notify_all();
    }

    /// How the master's login went, waiting for the connect that started it
    /// to say ([`Self::ready`]'s bound is that wait's).
    fn answered(&self) -> Result<(), Failure> {
        let mut answered = self.answered.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(how) = answered.as_ref() {
                return how.clone();
            }
            answered = self
                .answered_cv
                .wait(answered)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Wait until the master answers on its socket, or say why it won't.
    fn ready(&self, ssh: &Ssh) -> Result<(), Failure> {
        let until = Instant::now() + MASTER_WAIT;
        loop {
            if !self.alive() {
                return Err(Failure::CantConnect(self.why_gone()));
            }
            if crate::state::private::look(&self.control).is_ok() && self.check(ssh) {
                return Ok(());
            }
            if Instant::now() >= until {
                self.end();
                return Err(Failure::CantConnect(format!(
                    "no answer within {} s",
                    MASTER_WAIT.as_secs()
                )));
            }
            std::thread::sleep(MASTER_POLL);
        }
    }

    /// Whether the master answers `-O check`.
    fn check(&self, ssh: &Ssh) -> bool {
        let mut command = ssh.command();
        command
            .arg("-S")
            .arg(&self.control)
            .args(["-O", "check"])
            .arg(&self.alias)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::fork_lock::forking(|| command.spawn())
            .and_then(|mut c| c.wait())
            .is_ok_and(|s| s.success())
    }

    /// How to run `ssh` through this master: `ssh`'s own arguments, then
    /// [`HELPER_OPTIONS`].
    pub fn link(&self, ssh: &Ssh) -> Link {
        Link::helper(
            ssh.program.clone(),
            ssh.args.clone(),
            ssh.env.clone(),
            Some(self.control.clone()),
            self.alias.clone(),
        )
    }

    /// Whether the master's process still runs.
    pub fn alive(&self) -> bool {
        let mut child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    /// Why the master no longer runs: spyc ended it, or what its `ssh` said
    /// last.
    fn why_gone(&self) -> String {
        let ended = self
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none();
        if ended {
            return "spyc ended the connection while it logged in".into();
        }
        let said = self.last_said();
        if said.is_empty() {
            "ssh ended, saying nothing".into()
        } else {
            said
        }
    }

    /// The last line the master's `ssh` said, or that it said nothing.
    fn last_said(&self) -> String {
        let text = crate::child_io::written(
            &mut self.said.lock().unwrap_or_else(PoisonError::into_inner),
            OUTPUT_MAX,
        )
        .unwrap_or_default();
        last_line(&String::from_utf8_lossy(&text))
    }

    /// End the master by its own pid: `SIGTERM`, which lets ssh take its
    /// socket away, then `SIGKILL` if it hasn't gone within [`END_WAIT`].
    pub fn end(&self) {
        let mut child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(mut c) = child.take() {
            if matches!(c.try_wait(), Ok(None)) {
                // Unreaped, so its pid is still this process's own child.
                if let Some(pid) = i32::try_from(c.id())
                    .ok()
                    .and_then(rustix::process::Pid::from_raw)
                {
                    let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
                }
                let until = Instant::now() + END_WAIT;
                while matches!(c.try_wait(), Ok(None)) && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let _ = c.kill();
            }
            let _ = c.wait();
        }
        drop(child);
        let _ = crate::state::private::remove(&self.control);
    }

    /// Run `script` in `/bin/sh` on the far side through the master, with
    /// `input` as its standard input. A script holds no single quote: it
    /// goes to the far side's login shell inside one, whichever shell that is.
    /// An `ssh` that fails itself (255) means the connection went, while
    /// doing `step`.
    pub fn run(
        &self,
        ssh: &Ssh,
        script: &str,
        input: Option<File>,
        step: &'static str,
    ) -> Result<Ran, Failure> {
        let io = || -> std::io::Result<_> {
            let (out, out_theirs) = crate::child_io::output()?;
            let (err, err_theirs) = crate::child_io::output()?;
            Ok((out, out_theirs, err, err_theirs))
        };
        let (mut out, out_theirs, mut err, err_theirs) =
            io().map_err(|e| Failure::Other(format!("files for ssh: {e}")))?;
        let mut command = self
            .link(ssh)
            .script(script)
            .map_err(|e| Failure::Other(format!("{e:#}")))?;
        command.stdout(out_theirs).stderr(err_theirs);
        if let Some(input) = input {
            command.stdin(input);
        }
        let status = crate::fork_lock::forking(|| command.spawn())
            .and_then(|mut c| c.wait())
            .map_err(|e| Failure::Other(format!("run {}: {e}", ssh.program.display())))?;
        drop(command);
        let read = |f: &mut File| {
            String::from_utf8_lossy(&crate::child_io::written(f, OUTPUT_MAX).unwrap_or_default())
                .into_owned()
        };
        let ran = Ran {
            code: status.code(),
            out: read(&mut out),
            err: read(&mut err),
        };
        if ran.code == Some(255) || ran.code.is_none() {
            return Err(Failure::Lost {
                step,
                said: last_line(&ran.err),
            });
        }
        Ok(ran)
    }
}

/// The last line of `text` that says something.
pub fn last_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or_default()
        .to_string()
}

/// Every host's master this spyc has made, by the host's name, and each
/// host readied, with how to reach it.
#[derive(Default)]
pub struct Hosts {
    masters: Mutex<HashMap<String, Arc<Master>>>,
    readied: Mutex<HashMap<String, (Link, super::Ready)>>,
    /// How to connect each host again once its master has gone, as the
    /// connect that readied it was made.
    again: Mutex<HashMap<String, Again>>,
}

/// A connect to make again: it readies its host, through a new master when
/// the old one has gone.
pub type Again = Arc<dyn Fn() -> Result<super::Ready, Failure> + Send + Sync>;

impl Hosts {
    /// The master for host `name` at `alias`, answering: the one there is
    /// when it still runs, else a new one. A master that has gone is ended
    /// and forgotten. A connect that finds the master another connect
    /// started still logging in waits for that connect's answer, and shares
    /// it.
    pub fn master(&self, ssh: &Ssh, name: &str, alias: &str) -> Result<Arc<Master>, Failure> {
        let mut masters = self.masters.lock().unwrap_or_else(PoisonError::into_inner);
        let running = masters
            .get(name)
            .filter(|m| m.alias == alias && m.alive())
            .cloned();
        let (master, started) = if let Some(master) = running {
            drop(masters);
            (master, false)
        } else {
            if let Some(old) = masters.remove(name) {
                old.end();
            }
            // Registered before it answers, so an end meanwhile ends it.
            let master = Arc::new(Master::spawn(ssh, alias, ssh.control_path(name))?);
            masters.insert(name.to_string(), Arc::clone(&master));
            drop(masters);
            (master, true)
        };
        if !started {
            master.answered()?;
            return Ok(master);
        }
        let answering = Answering(&master);
        let readied = master.ready(ssh);
        master.answer(readied.clone());
        drop(answering);
        if let Err(e) = readied {
            self.forget(name, &master);
            return Err(e);
        }
        Ok(master)
    }

    /// Note host `name` readied through `link`.
    pub fn note_ready(&self, name: &str, link: Link, ready: super::Ready) {
        self.readied
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name.to_string(), (link, ready));
    }

    /// Host `name` as last readied, with how to reach it, while its master
    /// runs; `None` for a host not readied or whose master has gone.
    pub fn connected(&self, name: &str) -> Option<(Link, super::Ready)> {
        let alive = self
            .masters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .is_some_and(|m| m.alive());
        if !alive {
            return None;
        }
        self.readied
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .cloned()
    }

    /// Keep `again` as the way to connect host `name` again.
    pub fn note_again(&self, name: &str, again: Again) {
        self.again
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name.to_string(), again);
    }

    /// Whether spyc knows how to connect host `name` again.
    pub fn knows(&self, name: &str) -> bool {
        self.again
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(name)
    }

    /// Connect host `name` again as it was last connected, and ready it.
    pub fn reconnect(&self, name: &str) -> Result<super::Ready, Failure> {
        let again = self
            .again
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .cloned();
        match again {
            Some(again) => again(),
            None => Err(Failure::Other(format!("spyc hasn't connected {name}"))),
        }
    }

    /// Host `name`'s master while it runs.
    pub fn current(&self, name: &str) -> Option<Arc<Master>> {
        self.masters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .filter(|m| m.alive())
            .cloned()
    }

    /// End `master`, and forget it when it is still `name`'s.
    pub fn forget(&self, name: &str, master: &Arc<Master>) {
        master.end();
        let mut masters = self.masters.lock().unwrap_or_else(PoisonError::into_inner);
        if masters.get(name).is_some_and(|m| Arc::ptr_eq(m, master)) {
            masters.remove(name);
            drop(masters);
            self.readied
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(name);
        }
    }

    /// End every master, each by its own pid.
    pub fn end_all(&self) {
        let masters: Vec<Arc<Master>> = self
            .masters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, m)| m)
            .collect();
        for master in masters {
            master.end();
        }
    }
}

/// Answers a master's waiting connects should the one that started it
/// unwind before it could say: they never wait on a login no one watches.
struct Answering<'a>(&'a Master);

impl Drop for Answering<'_> {
    fn drop(&mut self) {
        self.0.answer(Err(Failure::Other(
            "the connect that started the master stopped".into(),
        )));
    }
}

/// This spyc's masters: one registry for the process, as each master is
/// this process's child and ends with it ([`Hosts::end_all`] at its end).
pub fn hosts() -> &'static Hosts {
    static HOSTS: std::sync::LazyLock<Hosts> = std::sync::LazyLock::new(Hosts::default);
    &HOSTS
}

impl Drop for Hosts {
    fn drop(&mut self) {
        self.end_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host's control socket is the same for one spyc and differs by
    /// host, and its name is short enough for a socket's path.
    #[test]
    fn control_paths_differ_by_host() {
        let ssh = Ssh::system(PathBuf::from("/run/user/1/spyc/ssh"));
        assert_eq!(ssh.control_path("a"), ssh.control_path("a"));
        assert_ne!(ssh.control_path("a"), ssh.control_path("b"));
        let name = ssh.control_path("a");
        assert_eq!(name.file_name().map(std::ffi::OsStr::len), Some(16));
    }

    /// A forward's request is `ssh` with no configuration, through the
    /// link's socket, to its alias; a link with no socket refuses.
    #[test]
    fn a_forward_goes_to_the_masters_socket_with_no_ssh_configuration() {
        let mut link = Link {
            program: PathBuf::from("/usr/bin/ssh"),
            args: vec!["-F".into(), "/home/me/.ssh/other".into()],
            env: vec![("HOME".into(), Some("/home/me".into()))],
            control: Some(PathBuf::from("/run/user/1/spyc/ssh/0123456789abcdef")),
            alias: "buildbox".into(),
        };
        let argv = |command: &Command| -> Vec<String> {
            std::iter::once(command.get_program())
                .chain(command.get_args())
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let forward = link
            .forward_command(
                ForwardRequest::Forward,
                ForwardSpec::Local("8080:localhost:80"),
            )
            .expect("a link with a socket");
        assert_eq!(
            argv(&forward),
            [
                "/usr/bin/ssh",
                "-o",
                "ForwardAgent=no",
                "-o",
                "ForwardX11=no",
                "-F",
                "/dev/null",
                "-S",
                "/run/user/1/spyc/ssh/0123456789abcdef",
                "-O",
                "forward",
                "-L",
                "8080:localhost:80",
                "buildbox",
            ]
        );
        let cancel = link
            .forward_command(
                ForwardRequest::Cancel,
                ForwardSpec::Remote("/far/s:/near/s"),
            )
            .expect("a link with a socket");
        assert_eq!(
            argv(&cancel)[9..13],
            ["-O", "cancel", "-R", "/far/s:/near/s"]
        );
        link.control = None;
        let refused = link.forward_command(ForwardRequest::Forward, ForwardSpec::Local("1:h:2"));
        assert!(refused.is_err(), "no socket, no guess");
    }

    /// Every `ssh` spyc runs, whatever it is for, asks for no agent and no
    /// X11 forwarding before anything else on its command line: ssh keeps an
    /// option's first value, so neither the user's ssh configuration (here a
    /// `-F` naming one that says `ForwardAgent yes`) nor a later argument
    /// turns either on.
    #[test]
    fn every_ssh_spyc_runs_forwards_no_agent_and_no_x11() {
        let ssh = Ssh {
            program: PathBuf::from("/usr/bin/ssh"),
            args: vec!["-F".into(), "/home/me/.ssh/forwards-agent".into()],
            env: Vec::new(),
            control_dir: PathBuf::from("/run/user/1/spyc/ssh"),
            alive: Alive::default(),
        };
        let control = ssh.control_path("buildbox");
        let link = Link::helper(
            ssh.program.clone(),
            ssh.args.clone(),
            Vec::new(),
            Some(control.clone()),
            "buildbox".into(),
        );
        let commands = [
            ("the master", Master::command(&ssh, "buildbox", &control)),
            ("a check of the master", ssh.command()),
            ("a helper", link.command()),
            (
                "a far script",
                link.script("exec true").expect("a plain script"),
            ),
            (
                "a forward",
                link.forward_command(ForwardRequest::Forward, ForwardSpec::Remote("/f:/n"))
                    .expect("a link with a socket"),
            ),
            (
                "a forward's cancel",
                link.forward_command(ForwardRequest::Cancel, ForwardSpec::Local("/n:/f"))
                    .expect("a link with a socket"),
            ),
        ];
        for (what, command) in commands {
            let args: Vec<String> = command
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            assert_eq!(
                args.get(..4),
                Some(&["-o", "ForwardAgent=no", "-o", "ForwardX11=no"].map(String::from)[..]),
                "{what}: {args:?}"
            );
        }
    }

    /// The last line that says something is what a failure shows.
    #[test]
    fn last_line_skips_blank_ones() {
        assert_eq!(last_line("one\ntwo\n\n  \n"), "two");
        assert_eq!(last_line(""), "");
    }
}
