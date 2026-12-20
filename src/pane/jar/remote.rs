//! A tab's jar on another host (#2182): started there through that host's
//! one ssh connection, reached here through a Unix-socket forward that
//! connection carries, and taken back later by its token and the jar's
//! instance, never by a pid.
//!
//! The host's connection is `crate::remote`'s master; what this module asks
//! of it is [`Far`]: start a jar there (`spyc-jar --wire 1 --detach --env`,
//! the start on ssh's standard input, its `ready` line read back), add a
//! forward (`-O forward -L`), and ask the far jar's lock (`spyc-jar probe`).
//! [`Link`] does it through the master's control socket, and [`connected`]
//! gives a host's place while that connection stands.
//!
//! What tells this tab's jar from any other is what only it and this spyc
//! hold: the token, which the jar checks, and the instance its `ready` line
//! gave, which `describe` repeats. A jar that answers with another instance
//! is another jar, and nothing is taken or started. One that doesn't answer
//! through the forward (a forward accepts and closes when the far side has no
//! jar, or its link is down) is no fact: the host's word on its lock decides,
//! `held` asked again, `free` gone, anything else can't be told. No pid of
//! another host is read, saved or signalled here.
//!
//! A connection to a far jar that ends says nothing of the jar: the tab is
//! `[detached]`, never `[jar lost]`, whatever the forward here looks like,
//! and it is taken back as a local tab whose lease lapsed is
//! ([`is_forward`], SPYC-TRAP `remote-gone-on-evidence`). A take-back that
//! can't reach the host through its connection asks the host's [`Host`] for
//! a new one, after a growing pause, until one is made or the tab closes; its
//! stand-in reads `[reconnecting to <host>]` meanwhile and holds what is
//! typed for the jar. Only the host's word `free` ends a retaken tab and
//! forgets its token.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Context;
use spyc_jar::proto::{Msg, Role};

use super::link::{self, Watch};
use super::place::RemotePlace;
use super::take::{self, Holder, Try};
use super::{Jarred, Lost, Resume, Spec, tokens};
use crate::state::sessions::SavedRemote;

#[path = "far_files.rs"]
pub mod far_files;
#[path = "remote_files.rs"]
pub mod files;

/// A remote tab's jar: its host, as spyc names it, its socket there and its
/// instance, which a saved session records (`SavedTab::remote`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteJar {
    pub host: String,
    pub socket: String,
    pub instance: String,
}

impl RemoteJar {
    /// The record a saved session keeps.
    pub fn saved(&self) -> SavedRemote {
        SavedRemote {
            host: self.host.clone(),
            instance: self.instance.clone(),
            socket: self.socket.clone(),
        }
    }

    /// The jar a saved record names, when it names one whole.
    pub fn from_saved(saved: &SavedRemote) -> Option<Self> {
        saved.is_whole().then(|| Self {
            host: saved.host.clone(),
            socket: saved.socket.clone(),
            instance: saved.instance.clone(),
        })
    }
}

/// A spec's remote side: the host its jar runs on, when spyc has a
/// connection to it, the saved jar a restore takes back, and the far
/// directory a new jar's program starts in (`None`: the far side's home).
#[derive(Debug, Clone, Default)]
pub struct Remote {
    pub place: Option<RemotePlace>,
    pub saved: Option<SavedRemote>,
    pub cwd: Option<String>,
}

/// A new tab's host, as `[remote.hosts]` names it, and the far directory
/// its program starts in (`None`: the far side's home).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnHost {
    pub host: String,
    pub cwd: Option<String>,
}

/// What a host says of a far jar's lock (`spyc-jar probe`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// A jar holds it: it runs, however busy.
    Held,
    /// Free: its jar has gone.
    Free,
    /// No lock to read: nothing can be told.
    None,
}

/// A detached start's `ready` line: the far jar's pid, which nothing here
/// acts on, and its instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub pid: u32,
    pub instance: String,
}

/// What spyc asks of a host through its one connection.
pub trait Far: Send + Sync + std::fmt::Debug {
    /// Start a jar with the far `spyc-jar` at `binary`, whose SHA-256 is
    /// `sha256`, `input` on its standard input, and read its one line.
    fn start(&self, binary: &str, sha256: &str, input: &[u8]) -> anyhow::Result<Ready>;
    /// Forward `local` here to `socket` there; an existing forward is kept.
    fn forward(&self, local: &Path, socket: &str) -> anyhow::Result<()>;
    /// What the far jar's lock at `socket` says, asked of `binary`.
    fn probe(&self, binary: &str, sha256: &str, socket: &str) -> anyhow::Result<Probe>;
    /// Forward `far` there, in a directory `dir` made the user's alone, to
    /// `local` here: the way back to this spyc's MCP server.
    fn reverse(&self, dir: &str, far: &str, local: &Path) -> anyhow::Result<()> {
        let _ = (dir, far, local);
        anyhow::bail!("this host takes no forward back to spyc")
    }
    /// Run the far `spyc` at `spyc` to wire every agent there into the far
    /// user's own configuration (`--install-agents`), and give what it said.
    fn wire(&self, spyc: &str) -> anyhow::Result<String> {
        let _ = spyc;
        anyhow::bail!("this host runs no spyc of this one's")
    }
}

/// A host's connection as a remote tab needs it beyond one call: its place
/// while the connection stands, and a new connection once it is lost.
pub trait Host: Send + Sync {
    /// The host's place, while its connection stands.
    fn place(&self) -> Option<RemotePlace>;
    /// Connect to the host again, its forwards gone with the old connection,
    /// and its place once the new one stands.
    fn reconnect(&self) -> anyhow::Result<RemotePlace>;
}

/// A host as spyc's one connection to it gives it
/// (`crate::remote::ssh::hosts`), by its name in `[remote.hosts]`.
struct Connected(String);

impl Host for Connected {
    fn place(&self) -> Option<RemotePlace> {
        connected(&self.0)
    }

    fn reconnect(&self) -> anyhow::Result<RemotePlace> {
        crate::remote::ssh::hosts()
            .reconnect(&self.0)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        self.place()
            .with_context(|| format!("{} was connected again, and lost at once", self.0))
    }
}

/// The connection to the host named `name`, when spyc has made one.
pub fn host(name: &str) -> Option<Arc<dyn Host>> {
    #[cfg(test)]
    if let Some(host) = test_hosts::find(name) {
        return Some(host);
    }
    crate::remote::ssh::hosts()
        .knows(name)
        .then(|| Arc::new(Connected(name.to_string())) as Arc<dyn Host>)
}

/// Hosts a test stands in for spyc's connections.
#[cfg(test)]
mod test_hosts {
    use super::{Arc, Host, Mutex, PoisonError};

    static HOSTS: Mutex<Vec<(String, Arc<dyn Host>)>> = Mutex::new(Vec::new());

    pub fn find(name: &str) -> Option<Arc<dyn Host>> {
        HOSTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, h)| Arc::clone(h))
    }

    pub fn set(name: &str, host: Arc<dyn Host>) {
        let mut hosts = HOSTS.lock().unwrap_or_else(PoisonError::into_inner);
        hosts.retain(|(n, _)| n != name);
        hosts.push((name.to_string(), host));
    }

    /// A test's host, standing in until this is dropped: the registry is
    /// the process's, and a host it kept would keep what the test started
    /// through it running after the test.
    #[must_use = "the host stands in only until this is dropped"]
    pub struct StandIn(pub(super) String, pub(super) Arc<dyn Host>);

    impl Drop for StandIn {
        fn drop(&mut self) {
            HOSTS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|(n, h)| !(n == &self.0 && Arc::ptr_eq(h, &self.1)));
        }
    }
}

#[cfg(test)]
pub use test_hosts::StandIn;

/// Stand `host` in for spyc's connection to the host named `name`, until
/// the [`StandIn`] it gives is dropped.
#[cfg(test)]
pub fn set_host(name: &str, host: Arc<dyn Host>) -> StandIn {
    test_hosts::set(name, Arc::clone(&host));
    StandIn(name.to_string(), host)
}

/// The directories of forwards to far jars spyc has made ready
/// ([`RemotePlace::prepare`]).
static FORWARD_DIRS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Note `dir` as a directory of forwards to far jars.
pub(super) fn note_forwards(dir: &Path) {
    let mut dirs = FORWARD_DIRS.lock().unwrap_or_else(PoisonError::into_inner);
    if !dirs.iter().any(|d| d == dir) {
        dirs.push(dir.to_path_buf());
    }
}

/// Whether `socket` is a forward to a far jar: nothing this machine shows
/// of it (its file, a lock beside it, an answer at it) says whether that jar
/// runs.
// SPYC-TRAP(remote-gone-on-evidence): a far jar is gone only on its host's
// word (`spyc-jar probe` says `free`); a connection's end, a forward's file
// gone or a forward that accepts and closes never takes it, or its token.
pub fn is_forward(socket: &Path) -> bool {
    socket.parent().is_some_and(|parent| {
        FORWARD_DIRS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|d| d == parent)
    })
}

/// The first pause before a lost host is connected again, doubled each try.
const RECONNECT_FIRST: Duration = Duration::from_secs(1);
/// The longest pause between two tries.
const RECONNECT_MOST: Duration = Duration::from_secs(15);

/// The pause after the `n`th try to reach a lost host: a clock paces the
/// tries, and never concludes anything.
fn pause(n: u32) -> Duration {
    RECONNECT_FIRST
        .saturating_mul(1 << n.min(4))
        .min(RECONNECT_MOST)
}

/// Wait out `pause`, or fail once the tab has closed.
fn paced(watch: Option<&Watch>, pause: Duration) -> anyhow::Result<()> {
    let until = Instant::now() + pause;
    loop {
        anyhow::ensure!(
            watch.is_none_or(Watch::wanted),
            "the tab closed while its host was connected again"
        );
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(take::LET_GO_POLL));
    }
}

/// A new connection to the host `name` for `spec`'s tab, asked again after
/// a growing pause until one is made or the tab closes; `None` when spyc has
/// no way to connect to it. `tries` counts the tries so far, the tab's
/// stand-in reads `[reconnecting to <name>]` meanwhile.
fn reconnected(spec: &Spec, name: &str, tries: &mut u32) -> anyhow::Result<Option<RemotePlace>> {
    let Some(host) = host(name) else {
        return Ok(None);
    };
    let watch = spec.watch.as_ref();
    if let Some(w) = watch {
        w.reconnecting(name);
    }
    loop {
        if *tries > 0 {
            paced(watch, pause(*tries - 1))?;
        }
        *tries = tries.saturating_add(1);
        anyhow::ensure!(
            watch.is_none_or(Watch::wanted),
            "the tab closed while its host was connected again"
        );
        match host.reconnect() {
            Ok(place) => return Ok(Some(place)),
            Err(e) => say(
                watch,
                &format!("Can't reach {name} yet ({e:#}); trying again…"),
            ),
        }
    }
}

/// A `ready` or `failed` line, as a detached start prints it.
pub fn parse_ready(line: &str) -> anyhow::Result<Ready> {
    let line = line.trim_end_matches('\n');
    if let Some(reason) = line.strip_prefix("failed ") {
        anyhow::bail!("{reason}");
    }
    let mut words = line
        .strip_prefix("ready ")
        .map(str::split_whitespace)
        .into_iter()
        .flatten();
    let (Some(pid), Some(instance), None) = (words.next(), words.next(), words.next()) else {
        anyhow::bail!("the start said {line:?}, not a ready line");
    };
    Ok(Ready {
        pid: pid
            .parse()
            .with_context(|| format!("a ready line's pid: {line:?}"))?,
        instance: instance.to_string(),
    })
}

/// What `spyc-jar probe` printed.
pub fn parse_probe(out: &str) -> anyhow::Result<Probe> {
    match out.trim() {
        "held" => Ok(Probe::Held),
        "free" => Ok(Probe::Free),
        "none" => Ok(Probe::None),
        other => anyhow::bail!("the probe said {other:?}"),
    }
}

pub use crate::remote::Link;

/// A far path as one word of a script, by spyc's one rule for far paths
/// ([`crate::remote::word`]); the script quotes it all the same.
pub fn word(path: &str) -> anyhow::Result<&str> {
    anyhow::ensure!(
        !path.is_empty(),
        "the far side's path is empty, which spyc won't put in a command"
    );
    crate::remote::word(path).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(path)
}

/// The far script running `binary`, of SHA-256 `sha256`, with `args`,
/// checked and run from inside its directory (#2289).
// SPYC-TRAP(far-build-run-where-checked): a far jar is started and asked from inside its checked directory, never by its path.
fn from_its_entry(binary: &str, sha256: &str, args: &str) -> anyhow::Result<String> {
    crate::remote::run_checked(word(binary)?, sha256, args)
        .map_err(|e| anyhow::anyhow!("{e}"))
}

impl Far for Link {
    fn start(&self, binary: &str, sha256: &str, input: &[u8]) -> anyhow::Result<Ready> {
        let out = self.run(
            &from_its_entry(binary, sha256, "--wire 1 --detach --env")?,
            input,
        )?;
        parse_ready(out.lines().next().unwrap_or_default())
    }

    fn forward(&self, local: &Path, socket: &str) -> anyhow::Result<()> {
        let mut spec = local.as_os_str().to_owned();
        spec.push(format!(":{}", word(socket)?));
        forwarded(self, Side::Here, &spec, "a forward")
    }

    fn probe(&self, binary: &str, sha256: &str, socket: &str) -> anyhow::Result<Probe> {
        let out = self.run(
            &from_its_entry(binary, sha256, &format!("probe \"{}\"", word(socket)?))?,
            b"",
        )?;
        parse_probe(&out)
    }

    fn reverse(&self, dir: &str, far: &str, local: &Path) -> anyhow::Result<()> {
        let (dir, far) = (word(dir)?, word(far)?);
        // A file left by an earlier forward of this spyc's, which this
        // connection hasn't made: the far sshd binds a new one only in its
        // place.
        self.run(
            &format!(
                "umask 077 && mkdir -p -- \"{dir}\" && chmod 700 -- \"{dir}\" && rm -f -- \"{far}\""
            ),
            b"",
        )?;
        let mut spec = std::ffi::OsString::from(format!("{far}:"));
        spec.push(local);
        forwarded(self, Side::There, &spec, "a forward back")
    }

    fn wire(&self, spyc: &str) -> anyhow::Result<String> {
        self.run(
            &format!("exec \"{}\" --install-agents=all", word(spyc)?),
            b"",
        )
    }
}

/// Which side of a forward listens.
#[derive(Clone, Copy)]
enum Side {
    /// `-L`: a socket here reaches the far side.
    Here,
    /// `-R`: a socket there reaches this side.
    There,
}

/// Add the forward `spec` (`<one end>:<the other>`, listening on `side`)
/// to `link`'s master: every forward spyc makes goes through here, and
/// through the link's forward command, since its other commands clear
/// every forward (`ClearAllForwardings`).
fn forwarded(link: &Link, side: Side, spec: &OsStr, what: &str) -> anyhow::Result<()> {
    use crate::remote::{ForwardRequest, ForwardSpec};
    let spec = spec.to_str().with_context(|| {
        format!(
            "a socket path that isn't UTF-8 can't be forwarded: {}",
            spec.display()
        )
    })?;
    // ssh splits a forward's two ends at a colon: one more is a third end.
    anyhow::ensure!(
        spec.matches(':').count() == 1,
        "a socket path with a colon can't be forwarded: {spec}"
    );
    let spec = match side {
        Side::Here => ForwardSpec::Local(spec),
        Side::There => ForwardSpec::Remote(spec),
    };
    let command = link
        .forward_command(ForwardRequest::Forward, spec)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    link.ran(command, std::process::Stdio::null(), what, 0)
        .map(drop)
}

/// Start `spec`'s tab's jar on `at`'s host, or take back the saved one its
/// record names. A saved record whose host this spyc has no connection to,
/// and no way to connect to, or one that isn't whole, starts nothing
/// anywhere: the tab is left detached saying why (SPYC-TRAP
/// `jar-or-nothing`). A retake whose jar the host says has gone ends the
/// tab, starting nothing.
pub(super) fn spawn(
    spec: &Spec,
    remote: &Remote,
    argv: &[String],
    size: (u16, u16),
    env: &[(String, String)],
) -> anyhow::Result<Jarred> {
    let fallback = spec.place.socket(&spec.name);
    let cwd = remote.cwd.as_deref();
    if let Some(saved) = &remote.saved {
        let Some(jar) = RemoteJar::from_saved(saved) else {
            return Ok(stand_in(&fallback, saved, &unreadable(), size));
        };
        let at = || {
            remote
                .place
                .clone()
                .or_else(|| host(&jar.host).and_then(|h| h.place()))
                .map(|at| beside(spec, at))
        };
        if at().is_none() && host(&jar.host).is_none() {
            return Ok(stand_in(&fallback, saved, &no_host(&jar.host), size));
        }
        match back(spec, at(), &jar, size)? {
            Some(jarred) => return Ok(jarred),
            None if spec.retake => {
                // SPYC-TRAP(remote-gone-on-evidence): the host's word, and
                // only it, lets the token go.
                if let Some(at) = at() {
                    tokens::forget(&spec.place, &at.forward_of(&jar.socket));
                }
                return Ok(gone(&jar, size));
            }
            None => {}
        }
        let Some(at) = at() else {
            return Ok(stand_in(&fallback, saved, &no_host(&jar.host), size));
        };
        return start(spec, &at, argv, cwd, size, env);
    }
    let Some(at) = remote.place.clone() else {
        anyhow::bail!("a remote tab's start named no host");
    };
    start(spec, &beside(spec, at), argv, cwd, size, env)
}

/// `at` with its forwards beside `spec`'s jars, in the directory its place
/// makes: a host's connection names this user's, which a test's place isn't.
fn beside(spec: &Spec, at: RemotePlace) -> RemotePlace {
    RemotePlace {
        forwards: super::place::forwards_dir(&spec.place.dirs),
        ..at
    }
}

/// Make `spec`'s jar directories, then `at`'s forwards' beside them, this
/// user's alone: a remote tab may be the first this spyc starts or takes back.
fn prepare(spec: &Spec, at: &RemotePlace) -> anyhow::Result<()> {
    spec.place
        .prepare()
        .and_then(|()| at.prepare())
        .context("no place here for the remote tab's forward")
}

/// A retaken tab whose jar its host says has gone: ended, nothing started.
fn gone(jar: &RemoteJar, size: (u16, u16)) -> Jarred {
    let why = format!(
        "This tab's jar on {} has gone: its lock there is free, so its program ended with it. \
         Nothing was started.\n^a R starts it again; ^a x closes this tab.",
        jar.host
    );
    super::ended(&why, Lost::Gone, size)
}

/// `spec` restoring `saved`, a remote tab's: its jar is looked for on its
/// host, never at a local socket.
pub(super) fn restoring(mut spec: Spec, saved: &crate::state::sessions::SavedTab) -> Spec {
    spec.remote = Some(Box::new(Remote {
        place: spec.remote.take().and_then(|r| r.place),
        saved: saved.remote.clone(),
        cwd: None,
    }));
    spec
}

/// Host `host`'s place while spyc's connection to it stands
/// (`crate::remote::ssh::hosts`), its forwards beside this user's jars.
pub fn connected(host: &str) -> Option<RemotePlace> {
    let hosts = crate::remote::ssh::hosts();
    let (link, ready) = hosts.connected(host)?;
    let mcp = hosts
        .current(host)
        .and_then(|m| super::mcp_back::of_master(&m));
    let dirs = super::place::socket_dirs(
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("TMPDIR"),
        rustix::process::getuid().as_raw(),
    );
    Some(RemotePlace {
        host: host.to_string(),
        far: Arc::new(link),
        binary: ready.jar,
        jar_sha256: ready.jar_sha256,
        sockets: ready.sockets,
        forwards: super::place::forwards_dir(&dirs),
        mcp,
    })
}

impl Spec {
    /// This spec for a live remote tab whose connection to its jar ended:
    /// the jar `jar` names is taken back on its host, by its token and
    /// instance, never at a socket here, and the tab ends once the host says
    /// it has gone.
    #[must_use]
    pub fn retaking_far(mut self, jar: &RemoteJar) -> Self {
        self.adopt = None;
        self.adopt_process = None;
        self.retake = true;
        self.remote = Some(Box::new(Remote {
            place: None,
            saved: Some(jar.saved()),
            cwd: None,
        }));
        self
    }

    /// This spec for a new tab on `on`'s host: its jar starts there, spyc
    /// connecting the host first when it has no connection to it now.
    pub fn on_host(mut self, on: &OnHost) -> anyhow::Result<Self> {
        let known = host(&on.host)
            .with_context(|| format!("spyc has no host named {} in [remote.hosts]", on.host))?;
        let at = match known.place() {
            Some(at) => at,
            None => known.reconnect()?,
        };
        self.remote = Some(Box::new(Remote {
            place: Some(at),
            saved: None,
            cwd: on.cwd.clone(),
        }));
        Ok(self)
    }
}

/// A detached stand-in for a remote tab, at `socket` here, keeping its record.
fn stand_in(socket: &Path, saved: &SavedRemote, why: &str, size: (u16, u16)) -> Jarred {
    Jarred {
        remote: Some(RemoteJar {
            host: saved.host.clone(),
            socket: saved.socket.clone(),
            instance: saved.instance.clone(),
        }),
        socket: None,
        ..link::detached(socket, why, size)
    }
}

fn unreadable() -> String {
    "This tab ran on another host, and its saved record doesn't say which host, jar or \
     socket, so nothing was taken back or started.\n^a x closes this tab."
        .to_string()
}

fn no_host(host: &str) -> String {
    format!(
        "This tab's program runs on {host}, and this spyc has no connection to it, so nothing \
         was taken back or started.\n^a x closes this tab."
    )
}

/// Start a jar for `spec`'s tab on `at`'s host, forward its socket here and
/// take it as its owner.
fn start(
    spec: &Spec,
    at: &RemotePlace,
    argv: &[String],
    cwd: Option<&str>,
    (rows, cols): (u16, u16),
    env: &[(String, String)],
) -> anyhow::Result<Jarred> {
    let place = &spec.place;
    prepare(spec, at)?;
    let socket = at.socket(&spec.name);
    let forward = at.forward_of(&socket);
    let token = tokens::new()?;
    tokens::save(place, &forward, &token)?;
    let failed = |e: anyhow::Error| {
        tokens::forget(place, &forward);
        e
    };
    // SPYC-TRAP(jar-token-stdin): on ssh's standard input, never an argument.
    let mut input = spyc_jar::cli::Start {
        token: token.clone(),
        socket: PathBuf::from(&socket),
        cwd: cwd.map(PathBuf::from),
        rows,
        cols,
        hold: Some(place.hold),
        exit_linger: spec.exit_linger,
        argv: argv.to_vec(),
    }
    .encode();
    // The way back to this spyc's MCP, named in the program's environment.
    let mcp = super::mcp_back::reach(at);
    let env: Vec<(OsString, OsString)> = super::mcp_back::far_env(env, mcp.as_deref())
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
    input.extend(spyc_jar::cli::Start::env_bytes(&env));
    let ready = at
        .far
        .start(&at.binary, &at.jar_sha256, &input)
        .with_context(|| format!("the tab's jar on {} didn't start", at.host))
        .map_err(failed)?;
    // The far jar holds its program for this spyc until its hold runs out,
    // then ends having started nothing: a forward or a take that fails
    // leaves nothing running there.
    at.far
        .forward(&forward, &socket)
        .with_context(|| format!("no forward to the tab's jar on {}", at.host))
        .map_err(failed)?;
    let (client, welcome) =
        super::place::connect_while(&forward, Role::Owner, place.hold, &token, || {
            spec.watch.as_ref().is_none_or(Watch::wanted)
        })
        .with_context(|| format!("the tab's jar on {} didn't answer", at.host))
        .map_err(failed)?;
    let Msg::Welcome { base, .. } = welcome else {
        return Err(failed(anyhow::anyhow!(
            "expected a welcome, got {welcome:?}"
        )));
    };
    let from = Resume::fresh(0, base, mcp.map(PathBuf::from));
    let mut jarred = super::connect(client, from, &forward, (rows, cols), place.repaint_hold)?;
    jarred.remote = Some(RemoteJar {
        host: at.host.clone(),
        socket,
        instance: ready.instance,
    });
    Ok(jarred)
}

/// Take back the saved `jar` for `spec`'s tab on its host, through `at`
/// while the host's connection stands, by its token and instance: its
/// program untouched, or a detached stand-in saying why it can't be. A host
/// that can't be reached is connected again (`reconnected`) when spyc can,
/// as often as it takes. `None` once the host says its jar has gone.
pub(super) fn back(
    spec: &Spec,
    at: Option<RemotePlace>,
    jar: &RemoteJar,
    size: (u16, u16),
) -> anyhow::Result<Option<Jarred>> {
    let mut at = at;
    let mut tries = 0;
    loop {
        let place = if let Some(place) = at.take() {
            place
        } else {
            let Some(place) = reconnected(spec, &jar.host, &mut tries)? else {
                let fallback = spec.place.socket(&spec.name);
                let why = no_host(&jar.host);
                return Ok(Some(stand_in(&fallback, &jar.saved(), &why, size)));
            };
            beside(spec, place)
        };
        match asked(spec, &place, jar, size)? {
            Asked::Answer(answer) => return Ok(*answer),
            Asked::Unreached(e) => {
                if host(&jar.host).is_none() {
                    let why = format!(
                        "This tab's jar runs on {}, which can't be reached now ({e:#}), so nothing \
                         was taken back or started.\n^a x closes this tab.",
                        jar.host
                    );
                    let forward = place.forward_of(&jar.socket);
                    return Ok(Some(with_record(jar, link::detached(&forward, &why, size))));
                }
                say(
                    spec.watch.as_ref(),
                    &format!(
                        "{} can't be reached ({e:#}): connecting to it again…",
                        jar.host
                    ),
                );
            }
        }
    }
}

/// What one look at a far jar through its host's connection came to.
enum Asked {
    /// The take-back's answer.
    Answer(Box<Option<Jarred>>),
    /// The host can't be reached through its connection: nothing is told.
    Unreached(anyhow::Error),
}

/// `jar`, with its record kept.
fn with_record(jar: &RemoteJar, mut jarred: Jarred) -> Jarred {
    jarred.remote = Some(jar.clone());
    jarred
}

/// Take back `jar` on `at`'s host through its forward, asking the host's
/// lock when the jar doesn't answer.
fn asked(
    spec: &Spec,
    at: &RemotePlace,
    jar: &RemoteJar,
    size: (u16, u16),
) -> anyhow::Result<Asked> {
    prepare(spec, at)?;
    let forward = at.forward_of(&jar.socket);
    let done = |jarred: Jarred| Ok(Asked::Answer(Box::new(Some(with_record(jar, jarred)))));
    if let Err(e) = at.far.forward(&forward, &jar.socket) {
        return Ok(Asked::Unreached(e));
    }
    let watch = spec.watch.as_ref();
    let mut asked: Option<Instant> = None;
    loop {
        if let Some(when) = asked {
            std::thread::sleep(take::LET_GO_POLL.saturating_sub(when.elapsed()));
        }
        anyhow::ensure!(
            watch.is_none_or(Watch::wanted),
            "the tab closed while its jar was taken back"
        );
        asked = Some(Instant::now());
        let instance = match super::place::describe(&forward) {
            Ok(fields) => fields
                .into_iter()
                .find(|(k, _)| k == "instance")
                .map(|(_, v)| v),
            Err(e) => {
                if let Some(met) = spyc_jar::client::met_in(&e) {
                    return done(take::met_tab(&forward, met, size));
                }
                match at.far.probe(&at.binary, &at.jar_sha256, &jar.socket) {
                    Ok(Probe::Held) => {
                        say(
                            watch,
                            &format!(
                                "Its jar on {} hasn't answered ({e:#}). It still runs, and this tab is taken back once it does.",
                                at.host
                            ),
                        );
                        continue;
                    }
                    Ok(Probe::Free) => return Ok(Asked::Answer(Box::new(None))),
                    Ok(Probe::None) => {
                        let why = format!(
                            "Can't tell whether this tab's jar on {} at {} still runs, so its \
                             program wasn't started again.\n^a x closes this tab.",
                            at.host, jar.socket
                        );
                        return done(link::detached(&forward, &why, size));
                    }
                    Err(e) => return Ok(Asked::Unreached(e)),
                }
            }
        };
        if instance.as_deref() != Some(jar.instance.as_str()) {
            let why = format!(
                "The jar at {} on {} is another jar (instance {}, not this tab's {}), so nothing \
                 was taken back or started.\n^a x closes this tab.",
                jar.socket,
                at.host,
                instance.as_deref().unwrap_or("unnamed"),
                jar.instance
            );
            return done(link::detached(&forward, &why, size));
        }
        // No pid: the jar's peer here is ssh, and its own pids are another
        // host's.
        let mcp = super::mcp_back::reach(at).map(PathBuf::from);
        match take::try_once(&spec.place, &forward, size, spec.replay_from, None, mcp) {
            Try::Taken(jarred) => return done(*jarred),
            Try::NoToken => return done(take::no_token(&forward, spec, size)),
            Try::Untrusted(why) => return done(take::untrusted_tab(&forward, &why, size)),
            Try::Refused(why) => return done(take::refused_tab(&forward, &why, size)),
            Try::Met(met) => return done(take::met_tab(&forward, met, size)),
            Try::Owned => {
                // By the owner's own word, never by a pid: the one the jar
                // gives for an owner over a forward is the far sshd's.
                if let Some(Holder::Other(pid)) = take::holder_far(&forward) {
                    let why = take::owned_elsewhere(pid);
                    return done(link::detached(&forward, &why, size));
                }
            }
            Try::Silent(why) => say(
                watch,
                &format!(
                    "Its jar on {} hasn't answered ({why}). It still runs, and this tab is taken back once it does.",
                    at.host
                ),
            ),
        }
    }
}

/// Say `line` on the starting tab's screen.
fn say(watch: Option<&Watch>, line: &str) {
    if let Some(w) = watch {
        w.say(line);
    }
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "remote_ssh_tests.rs"]
pub mod ssh_tests;

#[cfg(test)]
#[path = "remote_live_tests.rs"]
mod live_tests;

#[cfg(test)]
#[path = "remote_live_ssh_tests.rs"]
mod live_ssh_tests;
