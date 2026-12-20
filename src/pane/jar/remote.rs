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

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Context;
use spyc_jar::proto::{Msg, Role};

use super::link::{self, Watch};
use super::place::RemotePlace;
use super::take::{self, Holder, Try};
use super::{Jarred, ReplayGate, Resume, Spec, offsets, tokens};
use crate::state::sessions::SavedRemote;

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
/// connection to it, and the saved jar a restore takes back.
#[derive(Debug, Clone, Default)]
pub struct Remote {
    pub place: Option<RemotePlace>,
    pub saved: Option<SavedRemote>,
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
    /// Start a jar with the far `spyc-jar` at `binary`, `input` on its
    /// standard input, and read its one line.
    fn start(&self, binary: &str, input: &[u8]) -> anyhow::Result<Ready>;
    /// Forward `local` here to `socket` there; an existing forward is kept.
    fn forward(&self, local: &Path, socket: &str) -> anyhow::Result<()>;
    /// What the far jar's lock at `socket` says.
    fn probe(&self, binary: &str, socket: &str) -> anyhow::Result<Probe>;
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
fn word(path: &str) -> anyhow::Result<&str> {
    anyhow::ensure!(!path.is_empty(), "an empty far path");
    crate::remote::word(path).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(path)
}

impl Far for Link {
    fn start(&self, binary: &str, input: &[u8]) -> anyhow::Result<Ready> {
        let out = self.run(
            &format!("exec \"{}\" --wire 1 --detach --env", word(binary)?),
            input,
        )?;
        parse_ready(out.lines().next().unwrap_or_default())
    }

    fn forward(&self, local: &Path, socket: &str) -> anyhow::Result<()> {
        let mut command = self.command();
        command
            .args(["-O", "forward", "-L"])
            .arg(format!("{}:{}", local.display(), word(socket)?));
        self.ran(command, std::process::Stdio::null(), "a forward", 0)
            .map(drop)
    }

    fn probe(&self, binary: &str, socket: &str) -> anyhow::Result<Probe> {
        let out = self.run(
            &format!("exec \"{}\" probe \"{}\"", word(binary)?, word(socket)?),
            b"",
        )?;
        parse_probe(&out)
    }
}

/// Start `spec`'s tab's jar on `at`'s host, or take back the saved one its
/// record names. A saved record whose host spyc has no connection to, or
/// one that isn't whole, starts nothing anywhere: the tab is left detached
/// saying why (SPYC-TRAP `jar-or-nothing`).
pub(super) fn spawn(
    spec: &Spec,
    remote: &Remote,
    argv: &[String],
    cwd: &Path,
    size: (u16, u16),
    env: &[(String, String)],
) -> anyhow::Result<Jarred> {
    let fallback = spec.place.socket(&spec.name);
    if let Some(saved) = &remote.saved {
        let Some(jar) = RemoteJar::from_saved(saved) else {
            return Ok(stand_in(&fallback, saved, &unreadable(), size));
        };
        let Some(at) = &remote.place else {
            return Ok(stand_in(&fallback, saved, &no_host(&jar.host), size));
        };
        if let Some(jarred) = back(spec, at, &jar, size)? {
            return Ok(jarred);
        }
    }
    let Some(at) = &remote.place else {
        anyhow::bail!("a remote tab's start named no host");
    };
    start(spec, at, argv, cwd, size, env)
}

/// `spec` restoring `saved`, a remote tab's: its jar is looked for on its
/// host, never at a local socket.
pub(super) fn restoring(mut spec: Spec, saved: &crate::state::sessions::SavedTab) -> Spec {
    let place = spec.remote.take().and_then(|r| r.place).or_else(|| {
        saved
            .remote
            .as_ref()
            .and_then(|r| connected(&r.host, &spec.place))
    });
    spec.remote = Some(Box::new(Remote {
        place,
        saved: saved.remote.clone(),
    }));
    spec
}

/// Host `host`'s place while spyc's connection to it stands
/// (`crate::remote::ssh::hosts`), its forwards beside `place`'s jars.
pub fn connected(host: &str, place: &super::Place) -> Option<RemotePlace> {
    let (link, ready) = crate::remote::ssh::hosts().connected(host)?;
    Some(RemotePlace {
        host: host.to_string(),
        far: std::sync::Arc::new(link),
        binary: ready.jar,
        sockets: ready.sockets,
        forwards: super::place::forwards_dir(&place.dirs),
    })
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
    cwd: &Path,
    (rows, cols): (u16, u16),
    env: &[(String, String)],
) -> anyhow::Result<Jarred> {
    let place = &spec.place;
    at.prepare()
        .context("no place here for the remote tab's forward")?;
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
        cwd: Some(cwd.to_path_buf()),
        rows,
        cols,
        hold: Some(place.hold),
        exit_linger: spec.exit_linger,
        argv: argv.to_vec(),
    }
    .encode();
    let env: Vec<(OsString, OsString)> = env
        .iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
    input.extend(spyc_jar::cli::Start::env_bytes(&env));
    let ready = at
        .far
        .start(&at.binary, &input)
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
    let from = Resume {
        pid: 0,
        replay: base,
        offsets: offsets::Offsets::new(base),
        gate: ReplayGate::open(),
    };
    let mut jarred = super::connect(client, from, &forward, (rows, cols), place.repaint_hold)?;
    jarred.remote = Some(RemoteJar {
        host: at.host.clone(),
        socket,
        instance: ready.instance,
    });
    Ok(jarred)
}

/// Take back the saved `jar` on `at`'s host for `spec`'s tab, by its token
/// and instance: its program untouched, or a detached stand-in saying why
/// it can't be. `None` once the host says its jar has gone.
pub(super) fn back(
    spec: &Spec,
    at: &RemotePlace,
    jar: &RemoteJar,
    size: (u16, u16),
) -> anyhow::Result<Option<Jarred>> {
    at.prepare()
        .context("no place here for the remote tab's forward")?;
    let forward = at.forward_of(&jar.socket);
    let with_record = |mut jarred: Jarred| {
        jarred.remote = Some(jar.clone());
        jarred
    };
    if let Err(e) = at.far.forward(&forward, &jar.socket) {
        let why = format!(
            "This tab's jar runs on {}, which can't be reached now ({e:#}), so nothing was \
             taken back or started.\n^a x closes this tab.",
            at.host
        );
        return Ok(Some(with_record(link::detached(&forward, &why, size))));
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
                    return Ok(Some(with_record(take::met_tab(&forward, met, size))));
                }
                match at.far.probe(&at.binary, &jar.socket) {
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
                    Ok(Probe::Free) => return Ok(None),
                    Ok(Probe::None) | Err(_) => {
                        let why = format!(
                            "Can't tell whether this tab's jar on {} at {} still runs, so its \
                             program wasn't started again.\n^a x closes this tab.",
                            at.host, jar.socket
                        );
                        return Ok(Some(with_record(link::detached(&forward, &why, size))));
                    }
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
            return Ok(Some(with_record(link::detached(&forward, &why, size))));
        }
        // No pid: the jar's peer here is ssh, and its own pids are another
        // host's.
        match take::try_once(&spec.place, &forward, size, spec.replay_from, None) {
            Try::Taken(jarred) => return Ok(Some(with_record(*jarred))),
            Try::NoToken => return Ok(Some(with_record(take::no_token(&forward, spec, size)))),
            Try::Untrusted(why) => {
                return Ok(Some(with_record(take::untrusted_tab(&forward, &why, size))));
            }
            Try::Refused(why) => {
                return Ok(Some(with_record(take::refused_tab(&forward, &why, size))));
            }
            Try::Met(met) => return Ok(Some(with_record(take::met_tab(&forward, met, size)))),
            Try::Owned => {
                if let Some(Holder::Other(pid)) = take::holder(&forward) {
                    let why = take::owned_elsewhere(pid);
                    return Ok(Some(with_record(link::detached(&forward, &why, size))));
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
mod ssh_tests;
