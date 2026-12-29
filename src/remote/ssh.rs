//! The one ssh connection spyc keeps to each remote host, and the commands
//! it runs through it.
//!
//! A host's connection is a master, `ssh -N -o ControlMaster=yes`, whose
//! control socket is `<runtime>/spyc/ssh/<hash>`, the hash of the host's
//! name and this spyc's pid, so two spycs never share one. ssh expands `%`
//! tokens in a `ControlPath` and a `-S`, so spyc gives it that path with
//! each `%` doubled, a runtime directory's own included. Every helper
//! command runs through it (`ssh -S <socket>`) with [`HELPER_OPTIONS`]:
//! `ProxyCommand=false`, so with the master gone a helper fails rather than
//! logging in again, and no terminal, no `RemoteCommand` and none of the
//! host's port forwards whatever the user's ssh configuration says. The
//! master takes none of those forwards either (`ClearAllForwardings`): they
//! are the user's own session's, which may hold their ports already. No
//! `ssh` spyc runs forwards an agent or X11 ([`NO_FORWARDING`]): every one
//! is made by one function, which puts those options first. The master
//! compresses what it carries, unless the user turned that off for the host
//! (`super::may_know`). It doesn't fork once it has logged in ([`FOREGROUND`]): the
//! master is the child spyc started, which spyc ends by its pid. The
//! master's keepalive (`ServerAliveInterval`) ends a master whose link
//! stalled, and a helper through it with it. Every `ssh` runs in a session
//! of its own, with no terminal (`super::own_session`).
//!
//! [`Hosts`] holds the masters, spyc's in one for the process ([`hosts`]).
//! Each is ended, with what it started, by its own unreaped pid and never by
//! a name, by [`Hosts::end_all`] when
//! spyc ends or hands its session over, and when the registry drops; a signal
//! that ends spyc ends them too (`super::own_session`).
//! Every process starts through `crate::fork_lock`, its output to a nameless
//! file (`crate::child_io`), never a pipe.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use super::Failure;
use super::may_know::MayKnow;
use super::own_session::{self, Leader, NoPlace, Place};
use super::tools_dir::ToolsDir;
use super::{control, given_up};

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
/// variable with no value taken out), where the control sockets go, the
/// keepalive, and whether spyc asks for compression (`super::may_know`).
/// [`Ssh::system`] is spyc's own: `ssh` on
/// `PATH` as the user has it; a test hands its harness's configuration.
#[derive(Debug, Clone)]
pub struct Ssh {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, Option<OsString>)>,
    pub control_dir: PathBuf,
    pub alive: Alive,
    pub compression: bool,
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
            compression: true,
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

    pub(super) fn base_command(&self) -> Command {
        ssh_command(&self.program, &self.args, &self.env)
    }

    /// The master's `ssh` for `alias`, its control socket `control`, with
    /// the options it `knows`.
    fn master_command(&self, alias: &str, control: &Path, knows: MayKnow) -> Command {
        let mut control_option = OsString::from("ControlPath=");
        control_option.push(as_ssh_path(control));
        let mut command = self.base_command();
        command
            .args(["-N", "-T", "-o", "RemoteCommand=none"])
            .args(knows.foreground)
            .args(knows.compression)
            .args(["-o", "ClearAllForwardings=yes", "-o", "GatewayPorts=no"])
            .args(["-o", "ControlMaster=yes", "-o", "ControlPersist=no"])
            .arg("-o")
            .arg(control_option)
            .arg("-o")
            .arg(format!("ServerAliveInterval={}", self.alive.interval_secs))
            .arg("-o")
            .arg(format!("ServerAliveCountMax={}", self.alive.count))
            .arg("-o")
            .arg(format!("ConnectTimeout={CONNECT_TIMEOUT_SECS}"))
            .args(["-o", "BatchMode=yes", "-o", "ExitOnForwardFailure=yes"])
            .args(["-o", "StreamLocalBindUnlink=yes"])
            .arg(alias);
        command
    }

    /// The control socket of host `name` for this spyc.
    fn control_path(&self, name: &str) -> PathBuf {
        self.control_dir
            .join(control::name(name, std::process::id()))
    }
}

/// The first options of every `ssh` spyc runs: no agent and no X11
/// forwarding.
///
/// They hold whatever the user's ssh configuration says for the host: ssh
/// keeps the first value it is given, so neither a later `-o` nor the
/// configuration turns either on. Only ssh's `-A`, `-X` and `-Y` would, and
/// spyc passes none (`ssh_guard`). A program on the host therefore can't use
/// this machine's agent, and git there uses the host's own keys.
///
/// `ClearAllForwardings` isn't among them: a forward spyc asks a master for
/// ([`Link::forward_command`]) is built here too, and it would clear that
/// forward.
pub const NO_FORWARDING: [&str; 4] = ["-o", "ForwardAgent=no", "-o", "ForwardX11=no"];

/// `program` with [`NO_FORWARDING`], then `args`; `env` laid over spyc's
/// own environment (a variable with no value taken out); standard input
/// `/dev/null`, in a session of its own ([`own_session::apart`]). Every `ssh`
/// spyc runs is made here (`ssh_guard`).
fn ssh_command(program: &Path, args: &[OsString], env: &[(OsString, Option<OsString>)]) -> Command {
    let mut command = Command::new(program);
    command.args(NO_FORWARDING).args(args).stdin(Stdio::null());
    for (key, value) in env {
        match value {
            Some(v) => command.env(key, v),
            None => command.env_remove(key),
        };
    }
    own_session::apart(&mut command);
    command
}

/// `ssh -O exit` to the master at `control`, which needs only that socket, so it
/// reads no configuration; the host it wants named reaches nothing.
pub(super) fn exit_command(ssh: &Ssh, control: &Path) -> Command {
    let mut command = ssh_command(&ssh.program, &[], &ssh.env);
    command
        .args(["-F", "/dev/null", "-S"])
        .arg(as_ssh_path(control))
        .args(["-O", "exit", "left"]);
    command
}

/// `path` for an `ssh` that expands it, as it does a `ControlPath` and a
/// `-S`: each `%` doubled, so ssh reads none as one of its tokens.
fn as_ssh_path(path: &Path) -> OsString {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let mut bytes = Vec::with_capacity(path.as_os_str().len());
    for &b in path.as_os_str().as_bytes() {
        if b == b'%' {
            bytes.push(b'%');
        }
        bytes.push(b);
    }
    OsString::from_vec(bytes)
}

/// How long a new master has to answer: past ssh's own `ConnectTimeout`,
/// for a login that connects and then waits.
const MASTER_WAIT: Duration = Duration::from_secs(60);
/// ssh's own bound on making the connection, in seconds.
const CONNECT_TIMEOUT_SECS: u32 = 30;
/// How often a new master is looked at while it logs in.
const MASTER_POLL: Duration = Duration::from_millis(50);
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

/// The options that keep an `ssh` in the foreground and its standard input
/// what spyc gave it, whatever the user's configuration says.
///
/// Its status and output are then the command's, a master stays the child
/// spyc started, and a push reads the file it sends (`StdinNull yes` would
/// have it read nothing). An `ssh` before OpenSSH 8.7 knows neither and
/// refuses to run with them (`super::may_know`); nor can the user's
/// configuration ask either of such an `ssh`.
pub const FOREGROUND: [&str; 4] = ["-o", "ForkAfterAuthentication=no", "-o", "StdinNull=no"];

/// How to run `ssh` through a host's master, for what later runs on the
/// far side (a jar's start, a probe) and the forwards it carries.
///
/// `ssh` as spyc runs it (program, leading arguments, environment), the
/// master's control socket (`None`: the ssh configuration's `ControlPath`),
/// as a path, which the commands built here give ssh with each `%` doubled,
/// and the host's alias. Its `args` end with [`HELPER_OPTIONS`], so every
/// command built from it takes them; [`Link::far_command`] builds one:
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
    /// `ssh` through the master, its arguments (which hold
    /// [`HELPER_OPTIONS`]) first, to the alias, its standard input
    /// `/dev/null`: the caller adds the far command.
    pub fn far_command(&self) -> Command {
        let mut command = ssh_command(&self.program, &self.args, &self.env);
        if let Some(control) = &self.control {
            command.arg("-S").arg(as_ssh_path(control));
        }
        command.arg(&self.alias);
        command
    }

    /// `ssh` asking the master to forward `spec`, or to cancel that forward.
    ///
    /// `ssh <NO_FORWARDING> -F /dev/null -S <control> -O forward|cancel
    /// -L|-R <spec> <alias>`, with the link's program and environment.
    ///
    /// Every forward and cancel goes through this, never through
    /// [`Link::far_command`]: the link's arguments hold `ClearAllForwardings`
    /// ([`HELPER_OPTIONS`]), which clears a command line's `-L` and `-R`
    /// too, so `-O forward` built from them succeeds and forwards nothing.
    /// A request to a master needs only its socket, so it reads no ssh
    /// configuration (`-F /dev/null`), and the user's own forwards for the
    /// host don't come with it. A link with no socket of its own
    /// (`control` `None`) is refused: which master would answer is the
    /// user's configuration's guess. A TCP `-L` that names no address of its
    /// own listens on loopback alone, as the master takes `GatewayPorts=no`.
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
            .arg(as_ssh_path(control))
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
    /// What every `ssh` through it takes too ([`MayKnow::foreground`]).
    foreground: &'static [&'static str],
    process: Mutex<Option<Leader>>,
    said: Mutex<File>,
    /// When its login is given up.
    until: Instant,
    /// Held by the connect that looks at its login.
    looks: Mutex<()>,
    /// How its login went, once a connect has seen that, for every connect
    /// of the host meanwhile.
    answered: Mutex<Option<Result<(), Failure>>>,
    answered_cv: Condvar,
    /// The directory there for spyc's tools (`super::tools_dir`).
    pub(super) tools: Mutex<Option<ToolsDir>>,
}

impl Master {
    /// Start the master for `alias` at `control`, with the options `ssh`
    /// `knows`, not yet waited for.
    fn spawn(ssh: &Ssh, alias: &str, control: PathBuf, knows: MayKnow) -> Result<Self, Failure> {
        // ssh has no way to be given a `${` it won't read as a variable's.
        if control.to_string_lossy().contains("${") {
            return Err(Failure::Other(format!(
                "the runtime directory {} holds ${{, which ssh reads as a variable, so spyc \
                 can't keep a connection there",
                ssh.control_dir.display()
            )));
        }
        control::fits(&control)?;
        crate::state::private::make_dir(&ssh.control_dir)
            .map_err(|e| Failure::Other(format!("create {}: {e}", ssh.control_dir.display())))?;
        crate::state::private::private_dir(&ssh.control_dir)
            .map_err(|e| Failure::Other(format!("{e:#}")))?;
        // A socket left by an earlier spyc of this pid: the directory is
        // this user's alone, so nothing in it is anyone else's.
        let _ = crate::state::private::remove(&control);
        let (said, theirs) = crate::child_io::output()
            .map_err(|e| Failure::Other(format!("a file for ssh: {e}")))?;
        let mut command = ssh.master_command(alias, &control, knows);
        command.stdout(Stdio::null()).stderr(theirs);
        let place = Place::take().map_err(|why| {
            Failure::CantConnect(match why {
                NoPlace::Full => format!("spyc keeps {} connections at most", own_session::MOST),
                NoPlace::Ending => "spyc is ending".into(),
            })
        })?;
        place.signals_as_before(&mut command);
        let child = crate::fork_lock::forking(|| command.spawn())
            .map_err(|e| Failure::CantConnect(format!("run {}: {e}", ssh.program.display())))?;
        crate::pause::at("remote.master-started");
        Ok(Self {
            alias: alias.to_string(),
            control,
            foreground: knows.foreground,
            process: Mutex::new(Some(place.lead(child))),
            said: Mutex::new(said),
            until: Instant::now() + MASTER_WAIT,
            looks: Mutex::new(()),
            answered: Mutex::new(None),
            answered_cv: Condvar::new(),
            tools: Mutex::new(None),
        })
    }

    /// Say how the master's login went, once: to every connect waiting in
    /// [`Self::login`].
    fn answer(&self, how: Result<(), Failure>) {
        let mut answered = self.answered.lock().unwrap_or_else(PoisonError::into_inner);
        if answered.is_none() {
            *answered = Some(how);
        }
        drop(answered);
        self.answered_cv.notify_all();
    }

    /// Whether nobody has seen yet how its login went.
    pub(super) fn logs_in(&self) -> bool {
        let answered = self.answered.lock().unwrap_or_else(PoisonError::into_inner);
        answered.is_none()
    }

    /// How the master's login went, once that is seen, or that this thread
    /// wants it no more. One at a time of those who wait looks, so any of them
    /// may leave and the others go on.
    fn login(&self, ssh: &Ssh) -> Result<(), Failure> {
        loop {
            let answered = self.answered.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(how) = answered.as_ref() {
                return how.clone();
            }
            // Asked with no lock held: a start that spyc left never comes back.
            drop(answered);
            if !spyc_jar::client::rest::still_wanted() {
                return Err(given_up::unwanted());
            }
            let looks = match self.looks.try_lock() {
                Ok(looks) => Some(looks),
                Err(TryLockError::Poisoned(looks)) => Some(looks.into_inner()),
                Err(TryLockError::WouldBlock) => None,
            };
            if let Some(how) = looks.as_ref().and_then(|_| self.look_at_login(ssh)) {
                self.answer(how);
            }
            drop(looks);
            let answered = self.answered.lock().unwrap_or_else(PoisonError::into_inner);
            let unseen = |how: &mut Option<_>| how.is_none();
            drop((self.answered_cv).wait_timeout_while(answered, MASTER_POLL, unseen));
        }
    }

    /// Whether the master answers on its socket, or why it won't; `None` while
    /// it logs in.
    fn look_at_login(&self, ssh: &Ssh) -> Option<Result<(), Failure>> {
        if !self.alive() {
            return Some(Err(Failure::CantConnect(self.why_gone())));
        }
        if crate::state::private::look(&self.control).is_ok() && self.check(ssh) {
            return Some(Ok(()));
        }
        (Instant::now() >= self.until).then(|| {
            // Read first: an `ssh` may say something of its end.
            let said = self.last_said();
            self.end_by_pid();
            Err(Failure::CantConnect(gave_up(&said)))
        })
    }

    /// Whether the master answers `-O check`. ssh won't go to the
    /// background with no command to run, so a user's
    /// `ForkAfterAuthentication yes` would fail the check: it takes
    /// [`FOREGROUND`], as the master does.
    fn check(&self, ssh: &Ssh) -> bool {
        let mut command = ssh.base_command();
        command
            .arg("-S")
            .arg(as_ssh_path(&self.control))
            .args(self.foreground)
            .args(["-O", "check"])
            .arg(&self.alias)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::fork_lock::forking(|| command.spawn())
            .and_then(|mut c| c.wait())
            .is_ok_and(|s| s.code() == Some(0))
    }

    /// How to run `ssh` through this master: `ssh`'s own arguments, then
    /// [`HELPER_OPTIONS`] and [`FOREGROUND`] where `ssh` knows it.
    pub fn link(&self, ssh: &Ssh) -> Link {
        Link {
            program: ssh.program.clone(),
            args: ssh
                .args
                .iter()
                .cloned()
                .chain(HELPER_OPTIONS.iter().map(OsString::from))
                .chain(self.foreground.iter().map(OsString::from))
                .collect(),
            env: ssh.env.clone(),
            control: Some(self.control.clone()),
            alias: self.alias.clone(),
        }
    }

    /// Whether the master's process still runs.
    pub fn alive(&self) -> bool {
        self.process
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(Leader::alive)
    }

    /// Why the master no longer runs: spyc ended it, or what its `ssh` said
    /// last.
    fn why_gone(&self) -> String {
        let ended = self
            .process
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none();
        if ended {
            return "spyc ended the connection while it logged in".into();
        }
        let said = self.last_said();
        if said.is_empty() {
            "ssh ended and gave no reason".into()
        } else {
            said
        }
    }

    /// Why the master's `ssh` ended, in its words ([`why_ended`]); empty when
    /// it gave no reason.
    fn last_said(&self) -> String {
        let text = crate::child_io::written(
            &mut self.said.lock().unwrap_or_else(PoisonError::into_inner),
            OUTPUT_MAX,
        )
        .unwrap_or_default();
        why_ended(&String::from_utf8_lossy(&text))
    }

    /// End the master and what it started, by its own pid ([`Leader::end`]),
    /// whether or not it still runs.
    pub fn end_by_pid(&self) {
        self.end_tools();
        let mut process = self.process.lock().unwrap_or_else(PoisonError::into_inner);
        // Ended once: the socket's path is the next master's from then on.
        if let Some(leader) = process.take() {
            leader.end();
            let _ = crate::state::private::remove(&self.control);
        }
    }

    /// Run `script` in `/bin/sh` on the far side through the master, with
    /// `input` as its standard input. A script holds no single quote: it
    /// goes to the far side's login shell inside one, whichever shell that is.
    /// Its output is what follows [`ANSWER`], so a greeting that shell's
    /// start-up files print is no part of it. An `ssh` that fails itself (255) means the connection went, while
    /// doing `step`.
    pub fn run_far(
        &self,
        ssh: &Ssh,
        script: &str,
        input: Option<File>,
        step: &'static str,
    ) -> Result<Ran, Failure> {
        self.link(ssh)
            .script_with(script, input, step)
            .map_err(Unrun::into_failure)
    }
}

/// Why a script on the far side gave no answer.
#[derive(Debug)]
pub enum Unrun {
    /// It was never sent: this side failed first.
    NotSent(String),
    /// Its `ssh` ended with no answer: it may have run, or run on.
    Cut(Failure),
}

impl Unrun {
    pub fn into_failure(self) -> Failure {
        match self {
            Self::NotSent(why) => Failure::Other(why),
            Self::Cut(failure) => failure,
        }
    }
}

impl Link {
    /// [`Master::run_far`] through this link, `input` on the script's
    /// standard input.
    pub fn run_script(&self, script: &str, input: &[u8], step: &'static str) -> Result<Ran, Unrun> {
        let input = crate::child_io::input(input)
            .map_err(|e| Unrun::NotSent(format!("a file for ssh: {e}")))?;
        self.script_with(script, Some(input), step)
    }

    /// Ask the master to add or cancel the forward `spec`.
    pub fn ask_forward(&self, request: ForwardRequest, spec: ForwardSpec) -> Result<(), Failure> {
        let mut command = self.forward_command(request, spec)?;
        let (mut err, theirs) = crate::child_io::output()
            .map_err(|e| Failure::Other(format!("a file for ssh: {e}")))?;
        command.stdout(Stdio::null()).stderr(theirs);
        let status = crate::fork_lock::forking(|| command.spawn())
            .and_then(|mut c| c.wait())
            .map_err(|e| Failure::Other(format!("run {}: {e}", self.program.display())))?;
        drop(command);
        if status.success() {
            return Ok(());
        }
        let said = crate::child_io::written(&mut err, OUTPUT_MAX).unwrap_or_default();
        Err(Failure::Lost {
            step: "asking for a forward",
            said: last_line(&String::from_utf8_lossy(&said)),
        })
    }

    /// The `ssh` that runs `script` there in `/bin/sh`, its answer after the
    /// line [`ANSWER`]; why not, for one that holds a single quote.
    pub(super) fn script_command(&self, script: &str) -> Result<Command, String> {
        if script.contains('\'') {
            return Err(format!("a script with a quote: {script}"));
        }
        let mut command = self.far_command();
        command.arg(format!("exec /bin/sh -c 'echo; echo {ANSWER}; {script}'"));
        Ok(command)
    }

    fn script_with(
        &self,
        script: &str,
        input: Option<File>,
        step: &'static str,
    ) -> Result<Ran, Unrun> {
        let mut command = self.script_command(script).map_err(Unrun::NotSent)?;
        let io = || -> std::io::Result<_> {
            let (out, out_theirs) = crate::child_io::output()?;
            let (err, err_theirs) = crate::child_io::output()?;
            Ok((out, out_theirs, err, err_theirs))
        };
        let (mut out, out_theirs, mut err, err_theirs) =
            io().map_err(|e| Unrun::NotSent(format!("files for ssh: {e}")))?;
        command.stdout(out_theirs).stderr(err_theirs);
        if let Some(input) = input {
            command.stdin(input);
        }
        let status = crate::fork_lock::forking(|| command.spawn())
            .map_err(|e| Unrun::NotSent(format!("run {}: {e}", self.program.display())))
            .and_then(|mut c| {
                given_up::waited(&mut c).map_err(|e| {
                    Unrun::Cut(Failure::Other(format!(
                        "wait for {}: {e}",
                        self.program.display()
                    )))
                })
            })?;
        drop(command);
        let read = |f: &mut File| {
            String::from_utf8_lossy(&crate::child_io::written(f, OUTPUT_MAX).unwrap_or_default())
                .into_owned()
        };
        let ran = Ran {
            code: status.code(),
            out: answer(&read(&mut out)).to_string(),
            err: read(&mut err),
        };
        if ran.code == Some(255) || ran.code.is_none() {
            return Err(Unrun::Cut(Failure::Lost {
                step,
                said: last_line(&ran.err),
            }));
        }
        Ok(ran)
    }
}

/// The line a far script says before its answer.
pub(super) const ANSWER: &str = "spyc-answers";

/// What a far script said: all after its first [`ANSWER`] line. The whole
/// output when there is none, for the failure to show.
fn answer(out: &str) -> &str {
    let mut rest = out;
    while let Some((line, after)) = rest.split_once('\n') {
        if line == ANSWER {
            return after;
        }
        rest = after;
    }
    out
}

/// The line of `said`, all an `ssh` said, that tells why it ended.
///
/// Its last, but for a host reached through a jump host's `ssh` or a
/// `ProxyCommand`: that one says the reason, then spyc's `ssh` only that the
/// pipe to it closed, naming its end `UNKNOWN port`. A jump's that couldn't
/// reach the host says why, then `stdio forwarding failed`. The last line
/// before those is taken there, as before `Disconnected from`, which follows
/// a host's own reason for hanging up. A warning (`Warning: `, or `** ` as for a
/// weak key exchange) is never the reason; empty when there is nothing else.
///
/// A jump host's banner is taken for one when its `ssh` then gives none: ssh
/// prints a banner as it came, with nothing to mark it, so it reads as a
/// `ProxyCommand`'s own words do.
fn why_ended(said: &str) -> String {
    let warning = |l: &str| {
        l.starts_with("** ")
            || l.get(..8)
                .is_some_and(|w| w.eq_ignore_ascii_case("warning:"))
    };
    let closed = |l: &str| {
        l.contains("UNKNOWN port")
            || l.starts_with("kex_exchange_")
            || l == "stdio forwarding failed"
            || l.starts_with("Disconnected from ")
    };
    let mut last = None;
    for line in said.lines().rev().map(str::trim) {
        if line.is_empty() || warning(line) {
            continue;
        }
        if !closed(line) {
            return line.to_string();
        }
        last = last.or(Some(line));
    }
    last.unwrap_or_default().to_string()
}

/// What is said of a login given up after [`MASTER_WAIT`], its `ssh` having
/// `said` that last: a login that waits for the user elsewhere, a check in a
/// browser, says where.
fn gave_up(said: &str) -> String {
    let within = format!("{NO_ANSWER} {} s", MASTER_WAIT.as_secs());
    if said.is_empty() {
        within
    } else {
        format!("{within}; ssh last said: {said}")
    }
}

/// Whether a program of this file name is ssh, its shell on another machine.
pub fn is_ssh(name: &str) -> bool {
    name == "ssh"
}

/// How [`gave_up`]'s words start.
const NO_ANSWER: &str = "no answer within";

/// Whether `said` is [`gave_up`]'s.
pub(super) fn login_gave_up(said: &str) -> bool {
    said.starts_with(NO_ANSWER)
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
    pub(super) masters: Mutex<HashMap<String, Arc<Master>>>,
    /// How many may use each host's login ([`given_up::Wanting`]). Taken after
    /// `masters`' lock, never before it.
    pub(super) wanted: Mutex<HashMap<String, usize>>,
    /// Set by [`Hosts::end_all`], under `masters`' lock: no master starts
    /// after it.
    ended: AtomicBool,
    readied: Mutex<HashMap<String, (Link, super::Ready)>>,
    /// How to connect each host a tab may need, whether or not it has been.
    ways: Mutex<HashMap<String, super::Way>>,
    /// What this build is for each target it was readied on.
    pub(super) builds: super::bootstrap::Builds,
    /// The tries at each host its tabs wait for.
    pub(super) away: super::away::Away,
}

impl Hosts {
    /// Keep `way` as how to connect host `name`, in place of an older one, and
    /// have a tab that waits for it try that way at once.
    pub fn note_way(&self, name: &str, way: super::Way) {
        self.ways
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name.to_string(), way);
        self.hurry(name);
    }

    /// Whether the next connection to host `name` asks for compression, where a
    /// way there by `alias` is noted. One that stands stays as it was made.
    pub fn set_compression(&self, name: &str, alias: &str, on: bool) {
        let mut ways = self.ways.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(way) = ways.get_mut(name).filter(|way| way.alias == alias) {
            way.ssh.compression = on;
        }
    }

    /// Whether the way noted for host `name` asks for compression.
    #[cfg(test)]
    pub fn way_compresses(&self, name: &str) -> Option<bool> {
        let ways = self.ways.lock().unwrap_or_else(PoisonError::into_inner);
        ways.get(name).map(|way| way.ssh.compression)
    }

    /// Whether a way to the host `name` is noted.
    #[cfg(test)]
    pub fn has_way(&self, name: &str) -> bool {
        self.ways
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(name)
    }

    /// End host `name`'s master, as a link that dies does.
    #[cfg(test)]
    pub fn end(&self, name: &str) {
        let masters = self.masters.lock().unwrap_or_else(PoisonError::into_inner);
        let master = masters.get(name).cloned();
        drop(masters);
        if let Some(master) = master {
            self.forget_master(name, &master);
        }
    }

    /// Host `name` readied, with how to reach it: as it stands, or connected
    /// now by the way kept for it.
    pub fn reach(&self, name: &str) -> Result<(Link, super::Ready), Failure> {
        if let Some(standing) = self.connected(name) {
            return Ok(standing);
        }
        let way = self
            .ways
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .cloned()
            .ok_or_else(|| Failure::Other(format!("no host named {name} in [remote.hosts]")))?;
        way.ready(self, name)?;
        self.connected(name).ok_or_else(|| Failure::Lost {
            step: "using it",
            said: String::new(),
        })
    }

    /// The master for host `name` at `alias`, answering: the one there is
    /// when it still runs, else a new one. A master that has gone is ended
    /// and forgotten. A connect that finds the master another connect
    /// started still logging in waits for that login too. Once
    /// [`Self::end_all`] has run, none is given: a connect that
    /// was still asking its `ssh` what it knows would start one nothing ends.
    pub fn master(&self, ssh: &Ssh, name: &str, alias: &str) -> Result<Arc<Master>, Failure> {
        let _wanting = self.wanting(name);
        // Asked before the lock is taken, which the loop takes to end them.
        let knows = MayKnow::of(ssh);
        let mut masters = self.masters.lock().unwrap_or_else(PoisonError::into_inner);
        if self.ended.load(Ordering::SeqCst) {
            return Err(Failure::CantConnect("spyc is ending".into()));
        }
        let running = masters
            .get(name)
            .filter(|m| m.alias == alias && m.alive())
            .cloned();
        let master = if let Some(master) = running {
            drop(masters);
            master
        } else {
            if let Some(old) = masters.remove(name) {
                old.end_by_pid();
            }
            // What was readied went with it: `connected` never gives a host
            // whose new master is still logging in.
            self.readied
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(name);
            // Registered before it answers, so an end meanwhile ends it.
            let control = ssh.control_path(name);
            let master = Arc::new(Master::spawn(ssh, alias, control, knows)?);
            masters.insert(name.to_string(), Arc::clone(&master));
            drop(masters);
            control::end_left(ssh);
            master
        };
        match master.login(ssh) {
            Ok(()) => Ok(master),
            Err(e) => {
                // One left goes on for the others, or ends with the last of them.
                if e != given_up::unwanted() {
                    self.forget_master(name, &master);
                }
                Err(e)
            }
        }
    }

    /// Note host `name` readied through `link`.
    pub fn note_ready(&self, name: &str, link: Link, ready: super::Ready) {
        self.readied
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name.to_string(), (link, ready));
        self.away.connected(name);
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

    /// End `master`, and forget it when it is still `name`'s.
    pub fn forget_master(&self, name: &str, master: &Arc<Master>) {
        master.end_by_pid();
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

    /// End every master, each by its own pid, and start none after.
    pub fn end_all(&self) {
        let mut masters = self.masters.lock().unwrap_or_else(PoisonError::into_inner);
        self.ended.store(true, Ordering::SeqCst);
        let ending: Vec<Arc<Master>> = masters.drain().map(|(_, m)| m).collect();
        drop(masters);
        for master in ending {
            master.end_by_pid();
        }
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
    use super::super::may_know::COMPRESSION;
    use super::*;

    /// What an `ssh` that knows every option is given.
    const ALL: MayKnow = MayKnow {
        foreground: &FOREGROUND,
        compression: &COMPRESSION,
    };

    /// A host's control socket is the same for one spyc and differs by
    /// host, and its name is short enough for a socket's path.
    #[test]
    fn control_paths_differ_by_host() {
        let ssh = Ssh::system(PathBuf::from("/run/user/1/spyc/ssh"));
        assert_eq!(ssh.control_path("a"), ssh.control_path("a"));
        assert_ne!(ssh.control_path("a"), ssh.control_path("b"));
        let name = ssh.control_path("a");
        assert_eq!(name.file_name().map(std::ffi::OsStr::len), Some(18));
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

    /// A `%` in the master's socket's path reaches ssh doubled wherever ssh
    /// expands the path (`-S`), so ssh reads none as one of its tokens.
    #[test]
    fn a_percent_in_a_sockets_path_reaches_ssh_doubled() {
        let link = Link {
            program: PathBuf::from("/usr/bin/ssh"),
            args: Vec::new(),
            env: Vec::new(),
            control: Some(PathBuf::from("/run/a%h%%b/spyc/ssh/0123456789abcdef")),
            alias: "buildbox".into(),
        };
        let doubled = "/run/a%%h%%%%b/spyc/ssh/0123456789abcdef";
        let args = |command: &Command| -> Vec<String> {
            command
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(args(&link.far_command())[4..], ["-S", doubled, "buildbox"]);
        let forward = link
            .forward_command(ForwardRequest::Forward, ForwardSpec::Local("1:h:2"))
            .expect("a link with a socket");
        assert_eq!(args(&forward)[6..8], ["-S", doubled]);
    }

    /// `command`'s arguments, as text.
    fn args_of(command: &Command) -> Vec<String> {
        command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    /// Every `ssh` spyc runs, whatever it is for, asks for no agent and no
    /// X11 forwarding before anything else on its command line: ssh keeps an
    /// option's first value, so neither the user's ssh configuration nor a
    /// later argument turns either on.
    #[test]
    fn every_ssh_spyc_runs_forwards_no_agent_and_no_x11() {
        let ssh = Ssh {
            args: vec!["-F".into(), "/home/me/.ssh/forwards-agent".into()],
            ..Ssh::system(PathBuf::from("/run/user/1/spyc/ssh"))
        };
        let control = ssh.control_path("buildbox");
        let link = Link {
            program: ssh.program.clone(),
            args: ssh.args.clone(),
            env: Vec::new(),
            control: Some(control.clone()),
            alias: "buildbox".into(),
        };
        let forward = |request| {
            link.forward_command(request, ForwardSpec::Remote("/f:/n"))
                .expect("a link with a socket")
        };
        for (what, command) in [
            ("the master", ssh.master_command("buildbox", &control, ALL)),
            ("a check of the master", ssh.base_command()),
            ("a helper", link.far_command()),
            ("a forward", forward(ForwardRequest::Forward)),
            ("a forward's cancel", forward(ForwardRequest::Cancel)),
        ] {
            let args = args_of(&command);
            assert_eq!(
                args.get(..4),
                Some(&["-o", "ForwardAgent=no", "-o", "ForwardX11=no"].map(String::from)[..]),
                "{what}: {args:?}"
            );
        }
    }

    /// What the user's ssh configuration asks for a host and spyc's own
    /// connection must not take, as `ssh -G` itself reads the master's command
    /// line: no agent, no X11, and a forward with no address of its own on
    /// loopback alone (#2293).
    #[test]
    fn ssh_reads_spycs_master_as_forwarding_nothing_and_listening_on_loopback() {
        let program = crate::fork_lock::tool("ssh");
        if !program.is_file() {
            eprintln!("skipped: no ssh on PATH");
            return;
        }
        let dir = tempfile::tempdir().expect("a directory");
        let config = dir.path().join("config");
        crate::fork_lock::write_file(
            &config,
            "Host buildbox\n  ForwardAgent yes\n  ForwardX11 yes\n  GatewayPorts yes\n",
        )
        .expect("the user's configuration");
        let ssh = Ssh {
            program,
            args: vec!["-F".into(), config.into()],
            ..Ssh::system(dir.path().join("ctl"))
        };
        let read = |args: &[String]| -> String {
            use crate::fork_lock::Fork as _;
            let out = Command::new(&ssh.program)
                .arg("-G")
                .args(args)
                .fork_output()
                .expect("run ssh -G");
            assert!(out.status.success(), "ssh -G {args:?}: {out:?}");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let keywords = ["forwardagent", "forwardx11", "gatewayports"];
        let mut users = args_of(&ssh_command(&ssh.program, &ssh.args, &[]));
        // Without the options `ssh_command` puts first.
        users.drain(..users.iter().position(|a| a == "-F").expect("its -F"));
        users.push("buildbox".into());
        let asked = read(&users);
        for keyword in keywords {
            assert!(
                asked.lines().any(|l| l == format!("{keyword} yes")),
                "premise: the user's configuration asks for {keyword}: {asked}"
            );
        }
        let control = ssh.control_path("buildbox");
        let taken = read(&args_of(&ssh.master_command("buildbox", &control, ALL)));
        for keyword in keywords {
            assert!(
                taken.lines().any(|l| l == format!("{keyword} no")),
                "the master takes no {keyword}: {taken}"
            );
        }
    }

    /// The master asks for compression, over the user's `Compression no`;
    /// turned off for the host, it says nothing of it.
    #[test]
    fn the_master_asks_for_compression_unless_it_is_turned_off() {
        let program = crate::fork_lock::tool("ssh");
        if !program.is_file() {
            eprintln!("skipped: no ssh on PATH");
            return;
        }
        for (compression, asked) in [(true, vec!["Compression=yes"]), (false, vec![])] {
            let ssh = Ssh {
                program: program.clone(),
                compression,
                ..Ssh::system(PathBuf::from("/run/user/1/spyc/ssh"))
            };
            let control = ssh.control_path("buildbox");
            let args = args_of(&ssh.master_command("buildbox", &control, MayKnow::of(&ssh)));
            assert!(
                args.iter().any(|a| a == "StdinNull=no"),
                "premise: it knows the others: {args:?}"
            );
            let said: Vec<&String> = args.iter().filter(|a| a.contains("ompression")).collect();
            assert_eq!(said, asked, "{args:?}");
        }
    }

    /// A runtime directory holding `${` is refused, naming it and why: ssh
    /// would read a variable there and put the socket somewhere else. Nothing
    /// is made and no `ssh` runs (#2305).
    #[test]
    fn a_runtime_directory_ssh_would_expand_is_refused_before_any_ssh_runs() {
        let dir = tempfile::tempdir().expect("a directory");
        let control_dir = dir.path().join("run${HOME}/spyc/ssh");
        let ssh = Ssh {
            program: dir.path().join("no-such-ssh"),
            ..Ssh::system(control_dir.clone())
        };
        let Err(failure) = Hosts::default().master(&ssh, "far", "buildbox") else {
            panic!("premise: there is no such ssh to connect with");
        };
        let said = failure.to_string();
        assert!(
            said.contains(&control_dir.display().to_string()) && said.contains("variable"),
            "names the directory and why: {said}"
        );
        assert!(!control_dir.exists(), "nothing made");
    }

    /// A script's answer is what follows its marker's line, whatever the far
    /// shell printed first; the marker inside another line isn't one.
    #[test]
    fn an_answer_starts_after_the_markers_line() {
        for greeting in [
            "",
            "Welcome\n",
            "not ended by a line break",
            "a spyc-answers\n",
        ] {
            let out = format!("{greeting}\n{ANSWER}\nuname=Linux\n\nuid=1\r\n");
            assert_eq!(answer(&out), "uname=Linux\n\nuid=1\r\n", "{greeting:?}");
        }
        assert_eq!(
            answer(&format!("\n{ANSWER}\n")),
            "",
            "a script that says nothing"
        );
        assert_eq!(answer("no such shell\n"), "no such shell\n");
    }

    /// A jump host's reason is shown, not that spyc's own `ssh` then found
    /// its pipe closed; with no reason given, that is.
    #[test]
    fn a_jump_hosts_reason_is_shown() {
        let closed = "kex_exchange_identification: Connection closed by remote host\n\
                      Connection closed by UNKNOWN port 65535\n";
        assert_eq!(
            why_ended(&format!("Host key verification failed.\r\n{closed}")),
            "Host key verification failed."
        );
        assert_eq!(why_ended(closed), "Connection closed by UNKNOWN port 65535");
        assert_eq!(
            why_ended("a warning\nme@h: Permission denied (publickey).\n"),
            "me@h: Permission denied (publickey)."
        );
        let many = "Received disconnect from 10.0.0.2 port 22:2: Too many authentication failures";
        let said = why_ended(&format!("{many}\r\nDisconnected from 10.0.0.2 port 22\r\n"));
        assert_eq!(said, many);
        assert!(super::super::Failure::CantConnect(said).would_ask());
        assert_eq!(why_ended(""), "");
    }

    /// A host the jump host couldn't reach: the jump's `ssh` says why, then
    /// that its forwarding failed, which is no reason.
    #[test]
    fn a_host_a_jump_host_couldnt_reach_says_why() {
        assert_eq!(
            why_ended(
                "channel 0: open failed: connect failed: Connection refused\r\n\
                 stdio forwarding failed\r\nConnection closed by UNKNOWN port 65535\r\n"
            ),
            "channel 0: open failed: connect failed: Connection refused"
        );
    }

    /// A warning of ssh's, wherever it stands, isn't why it ended: the line
    /// that says so is taken, and none when it only warned.
    #[test]
    fn a_warning_is_never_the_reason() {
        let warned = "Warning: Permanently added 'h' (ED25519) to the list of known hosts.\r\n\
                      ** WARNING: connection is not using a post-quantum key exchange algorithm.\r\n\
                      ** The server may need to be upgraded.\r\n";
        let closed = "Connection closed by UNKNOWN port 65535";
        assert_eq!(why_ended(&format!("{warned}{closed}\r\n")), closed);
        let refused = "me@h: Permission denied (publickey).";
        assert_eq!(why_ended(&format!("{refused}\r\n{warned}")), refused);
        assert_eq!(why_ended(warned), "");
    }

    /// A login given up says what `ssh` said last, and nothing of it when it
    /// said nothing.
    #[test]
    fn a_login_given_up_ends_well_with_nothing_said() {
        assert_eq!(gave_up(""), "no answer within 60 s");
        assert_eq!(
            gave_up("visit https://login.example/a1b2"),
            "no answer within 60 s; ssh last said: visit https://login.example/a1b2"
        );
    }

    /// The last line that says something is what a failure shows.
    #[test]
    fn last_line_skips_blank_ones() {
        assert_eq!(last_line("one\ntwo\n\n  \n"), "two");
        assert_eq!(last_line(""), "");
    }
}
