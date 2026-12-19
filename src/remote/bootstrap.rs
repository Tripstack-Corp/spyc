//! The bootstrap of a remote host, through its master (`super::ssh`): what
//! the far side is, where its directories are, whether its store holds this
//! build, and the push of it when not.
//!
//! 1. One round trip asks `uname -sm`, `id -u` and the variables spyc's
//!    directories come from. The far runtime directory follows the local
//!    rule (`pane::jar::place::socket_dirs`); the far state directory is
//!    `$XDG_STATE_HOME/spyc`, else `$HOME/.local/state/spyc`, an empty
//!    value counting as unset.
//! 2. The entry this build needs is the one the local store would name for
//!    the target's `spyc-jar` (`<state>/jar-bin/<version>-<hash>`), holding
//!    `spyc-jar` and `spyc`; its `spyc-jar build-info` must say the
//!    target's build.
//! 3. When it doesn't, each file goes as the local store writes one: a
//!    temporary name, its size checked, `0555`, `sync`, a rename; a trap
//!    takes the temporary file away on any failure, a cut link's included.
//!    Then step 2 again must say the build.
//!
//! Each script is one line holding no `'`, `\\`, `!` or newline, so the far
//! side's login shell, whichever it is, hands it to `/bin/sh` whole; a far
//! path it puts in one holds none of the characters a shell would read
//! ([`word`]).

use std::path::{Path, PathBuf};

use super::ssh::{Hosts, Master, Ssh};
use super::{Failure, Target};

/// This build's binaries for a target, and the build its `spyc-jar` says
/// it is (`build-info`'s two lines).
#[derive(Debug, Clone)]
pub struct Sources {
    pub jar: PathBuf,
    pub spyc: PathBuf,
    pub build: (String, String),
}

/// A host readied.
///
/// Its target, its directories, the store entry this build runs from there
/// and its `spyc-jar`, the far jars' sockets directory, and whether spyc put
/// the build there just now. Every path is a [`word`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub target: Target,
    pub runtime: String,
    pub state: String,
    pub entry: String,
    pub jar: String,
    pub sockets: String,
    pub pushed: bool,
}

/// Connect to host `name` at `alias` and ready it.
///
/// Through its master (one made when there is none): the bootstrap, then
/// the push when its store lacks this build. `sources` says where this
/// build's binaries for a target are.
pub fn connect(
    hosts: &Hosts,
    ssh: &Ssh,
    name: &str,
    alias: &str,
    sources: &(dyn Fn(Target) -> Result<Sources, Failure> + Sync),
) -> Result<Ready, Failure> {
    let master = hosts.master(ssh, name, alias)?;
    let readied = ready(&master, ssh, sources);
    if matches!(readied, Err(Failure::Lost { .. })) && !master.alive() {
        hosts.forget(name, &master);
    }
    if let Ok(ready) = &readied {
        hosts.note_ready(name, master.link(ssh), ready.clone());
    }
    readied
}

fn ready(
    master: &Master,
    ssh: &Ssh,
    sources: &(dyn Fn(Target) -> Result<Sources, Failure> + Sync),
) -> Result<Ready, Failure> {
    let ran = master.run(ssh, PROBE, None, "asking what it is")?;
    if ran.code != Some(0) {
        return Err(Failure::Other(format!(
            "the far side didn't say what it is ({})",
            super::ssh::last_line(&ran.err)
        )));
    }
    let far = Far::parse(&ran.out)?;
    let target = Target::from_uname(&far.uname).ok_or_else(|| Failure::NoBuild {
        uname: far.uname.clone(),
    })?;
    let sources = sources(target)?;
    let hash = crate::pane::jar::store::file_sha256(&sources.jar)
        .map_err(|e| Failure::Other(format!("{e:#}")))?;
    let store = format!("{}/jar-bin", far.state);
    let entry = format!("{store}/{}", crate::pane::jar::store::entry_name(&hash));
    let jar = format!("{entry}/spyc-jar");
    for path in [&entry, &far.runtime, &far.sockets] {
        word(path)?;
    }
    let readied = |pushed| Ready {
        target,
        runtime: far.runtime.clone(),
        state: far.state.clone(),
        entry: entry.clone(),
        jar: jar.clone(),
        sockets: far.sockets.clone(),
        pushed,
    };
    if found(master, ssh, &entry, "looking for spyc's build")?
        == Found::Build(sources.build.clone())
    {
        return Ok(readied(false));
    }
    push(master, ssh, &store, &entry, "spyc-jar", &sources.jar)?;
    push(master, ssh, &store, &entry, "spyc", &sources.spyc)?;
    match found(master, ssh, &entry, "checking spyc's build")? {
        Found::Build(build) if build == sources.build => Ok(readied(true)),
        Found::Build((commit, built)) => Err(Failure::NotThisBuild {
            entry,
            said: format!("{commit} {built}"),
        }),
        Found::CantRun(said) => Err(Failure::CantRun { entry, said }),
        Found::Absent => Err(Failure::Other(format!(
            "{entry} wasn't there after the push"
        ))),
    }
}

/// The far side's answers to [`PROBE`].
const PROBE: &str = "u=$(uname -sm) || exit 3; i=$(id -u) || exit 3; \
    printf \"uname=%s\" \"$u\"; echo; printf \"uid=%s\" \"$i\"; echo; \
    printf \"runtime=%s\" \"$XDG_RUNTIME_DIR\"; echo; printf \"tmpdir=%s\" \"$TMPDIR\"; echo; \
    printf \"state=%s\" \"$XDG_STATE_HOME\"; echo; printf \"home=%s\" \"$HOME\"; echo";

/// What the far side is: its `uname -sm` and spyc's directories there.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Far {
    uname: String,
    runtime: String,
    sockets: String,
    state: String,
}

impl Far {
    /// [`PROBE`]'s answer read, each of its six lines once.
    fn parse(said: &str) -> Result<Self, Failure> {
        let keys = ["uname", "uid", "runtime", "tmpdir", "state", "home"];
        let mut values: [Option<&str>; 6] = [None; 6];
        for line in said.lines() {
            let (key, value) = line.split_once('=').ok_or_else(|| odd(said))?;
            let at = keys
                .iter()
                .position(|k| *k == key)
                .ok_or_else(|| odd(said))?;
            if values[at].replace(value).is_some() {
                return Err(odd(said));
            }
        }
        let [
            Some(uname),
            Some(uid),
            Some(runtime),
            Some(tmpdir),
            Some(state),
            Some(home),
        ] = values
        else {
            return Err(odd(said));
        };
        let uid: u32 = uid.trim().parse().map_err(|_| odd(said))?;
        let set = |v: &str| (!v.is_empty()).then(|| std::ffi::OsString::from(v));
        let dirs = crate::pane::jar::place::socket_dirs(set(runtime), set(tmpdir), uid);
        let shown =
            |p: Option<&PathBuf>| p.map(|p| p.display().to_string()).ok_or_else(|| odd(said));
        let (runtime, sockets) = (shown(dirs.first())?, shown(dirs.last())?);
        let state = if !state.is_empty() {
            format!("{state}/spyc")
        } else if !home.is_empty() {
            format!("{home}/.local/state/spyc")
        } else {
            return Err(Failure::Other(
                "the far side has no $HOME and no $XDG_STATE_HOME".into(),
            ));
        };
        for dir in [&runtime, &state] {
            if !dir.starts_with('/') {
                return Err(Failure::Other(format!(
                    "the far side's {dir} isn't absolute"
                )));
            }
        }
        Ok(Self {
            uname: uname.trim().to_string(),
            runtime,
            sockets,
            state,
        })
    }
}

fn odd(said: &str) -> Failure {
    Failure::Other(format!("the far side said what spyc didn't ask: {said:?}"))
}

/// A far path spyc puts in a script unquoted: refused when it holds a
/// character a shell would read (a quote, `$`, a backquote, a backslash,
/// `!`), white space or a control character.
pub fn word(path: &str) -> Result<(), Failure> {
    match path
        .chars()
        .find(|c| c.is_whitespace() || c.is_control() || "'\"\\$`!".contains(*c))
    {
        Some(c) => Err(Failure::Other(format!(
            "the far side's {path:?} holds {c:?}, which spyc won't put in a command"
        ))),
        None => Ok(()),
    }
}

/// What an entry on the far side holds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    /// Not both binaries.
    Absent,
    /// Both, and `spyc-jar build-info` said this.
    Build((String, String)),
    /// Both, and `spyc-jar build-info` failed, saying this.
    CantRun(String),
}

/// The script asking what `entry` holds.
fn found_script(entry: &str) -> String {
    format!(
        "e=\"{entry}\"; test -f \"$e/spyc-jar\" && test -f \"$e/spyc\" || {{ echo absent; exit 0; }}; \
         \"$e/spyc-jar\" build-info 2>&1; echo \"rc=$?\""
    )
}

/// [`found_script`]'s answer read.
fn parse_found(said: &str) -> Found {
    let lines: Vec<&str> = said.lines().collect();
    if lines.first() == Some(&"absent") {
        return Found::Absent;
    }
    match lines.split_last() {
        Some((last, rest)) if *last == "rc=0" && rest.len() >= 2 => {
            Found::Build((rest[0].to_string(), rest[1].to_string()))
        }
        Some((last, rest)) => {
            let code = last.strip_prefix("rc=").unwrap_or(last);
            let said = super::ssh::last_line(&rest.join("\n"));
            Found::CantRun(if said.is_empty() {
                format!("exit {code}")
            } else {
                format!("{said}, exit {code}")
            })
        }
        None => Found::Absent,
    }
}

fn found(master: &Master, ssh: &Ssh, entry: &str, step: &'static str) -> Result<Found, Failure> {
    let ran = master.run(ssh, &found_script(entry), None, step)?;
    if ran.code != Some(0) {
        return Err(Failure::Other(format!(
            "the far side couldn't look in {entry} ({})",
            super::ssh::last_line(&ran.err)
        )));
    }
    Ok(parse_found(&ran.out))
}

/// The script placing `name` in `entry` of `store` from its standard
/// input, `size` bytes.
fn push_script(store: &str, entry: &str, name: &str, size: u64) -> String {
    let marker = spyc_jar::store::MARKER;
    format!(
        "umask 077; r=\"{store}\"; e=\"{entry}\"; mkdir -p \"$e\" || exit 4; \
         test -e \"$r/{marker}\" || : > \"$r/{marker}\" || exit 4; \
         t=\"$e/.incoming.$$\"; trap \"rm -f $t\" EXIT; cat > \"$t\" || exit 5; \
         s=$(wc -c < \"$t\"); test $((s+0)) -eq {size} || exit 6; chmod 555 \"$t\" || exit 4; \
         sync; mv -f \"$t\" \"$e/{name}\" || exit 4; trap - EXIT; echo placed"
    )
}

/// Place `source` in the far `entry` as `name`.
fn push(
    master: &Master,
    ssh: &Ssh,
    store: &str,
    entry: &str,
    name: &str,
    source: &Path,
) -> Result<(), Failure> {
    let file = std::fs::File::open(source)
        .map_err(|e| Failure::Other(format!("open {}: {e}", source.display())))?;
    let size = file
        .metadata()
        .map_err(|e| Failure::Other(format!("read {}: {e}", source.display())))?
        .len();
    let ran = master.run(
        ssh,
        &push_script(store, entry, name, size),
        Some(file),
        "sending spyc's build",
    )?;
    match ran.code {
        Some(0) if ran.out.trim() == "placed" => Ok(()),
        Some(4) => Err(Failure::CantWrite {
            dir: store.to_string(),
            said: super::ssh::last_line(&ran.err),
        }),
        code => Err(Failure::Other(format!(
            "the far side didn't take {name} whole ({code:?}: {})",
            super::ssh::last_line(&ran.err)
        ))),
    }
}

#[cfg(test)]
#[path = "bootstrap_tests.rs"]
mod tests;
