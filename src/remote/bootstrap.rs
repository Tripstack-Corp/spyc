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
//!    `spyc-jar` and `spyc`. Nothing there runs until it passes the local
//!    store's rules: spyc's state directory, the store and the entry are
//!    refused when one is a link or isn't the far user's own; and both
//!    files must be the user's own, not links and not writable by others,
//!    in directories others can't write, and of this build's SHA-256
//!    (`sha256sum`, or `shasum -a 256` on macOS), or they are replaced
//!    unrun. Then `spyc-jar build-info` must say the target's build. The
//!    check and the run are from inside the entry, never by its path, and
//!    a remote tab's start runs its jar the same way ([`run_checked`]).
//! 3. When it doesn't, the directories are made this user's alone to write,
//!    and each file goes as the local store writes one: a temporary name,
//!    its size checked, `0555`, `sync`, a rename, which replaces a link
//!    or another user's file in its place; a trap takes the temporary file
//!    away on any failure, a cut link's included. Then step 2 again must
//!    say the build.
//!
//! Each script is one line holding no `'`, `\\`, `!` or newline, so the far
//! side's login shell, whichever it is, hands it to `/bin/sh` whole; a far
//! path it puts in one holds only characters no shell reads ([`word`]),
//! and is quoted there all the same.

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
/// Its target, its directories, the store entry this build runs from there,
/// its `spyc-jar` and that file's SHA-256, the far jars' sockets directory,
/// and whether spyc put the build there just now. Every path is a [`word`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub target: Target,
    pub runtime: String,
    pub state: String,
    pub entry: String,
    pub jar: String,
    pub jar_sha256: String,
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
    let far = probe(master, ssh)?;
    let target = Target::from_uname(&far.uname).ok_or_else(|| Failure::NoBuild {
        uname: far.uname.clone(),
    })?;
    let sources = sources(target)?;
    let sha256 = |path: &Path| {
        crate::pane::jar::store::file_sha256(path).map_err(|e| Failure::Other(format!("{e:#}")))
    };
    let jar_sha256 = sha256(&sources.jar)?;
    let store = format!("{}/jar-bin", far.state);
    let wanted = Wanted {
        state: far.state.clone(),
        entry: format!(
            "{store}/{}",
            crate::pane::jar::store::entry_name(&jar_sha256)
        ),
        store,
        jar_sha256,
        spyc_sha256: sha256(&sources.spyc)?,
    };
    let entry = wanted.entry.clone();
    let jar = format!("{entry}/{JAR}");
    for path in [&entry, &far.runtime, &far.sockets] {
        word(path)?;
    }
    let readied = |pushed| Ready {
        target,
        runtime: far.runtime.clone(),
        state: far.state.clone(),
        entry: entry.clone(),
        jar: jar.clone(),
        jar_sha256: wanted.jar_sha256.clone(),
        sockets: far.sockets.clone(),
        pushed,
    };
    // Anything else there, this build's files that don't run included, is
    // replaced: `found` has refused a store spyc can't trust.
    if found(master, ssh, &wanted, "looking for spyc's build")?
        == Found::Build(sources.build.clone())
    {
        return Ok(readied(false));
    }
    push(master, ssh, &wanted, "spyc-jar", &sources.jar)?;
    push(master, ssh, &wanted, "spyc", &sources.spyc)?;
    match found(master, ssh, &wanted, "checking spyc's build")? {
        Found::Build(build) if build == sources.build => Ok(readied(true)),
        Found::Build((commit, built)) => Err(Failure::NotThisBuild {
            entry,
            said: format!("{commit} {built}"),
        }),
        Found::CantRun(said) => Err(Failure::CantRun { entry, said }),
        Found::Untrusted => Err(Failure::NotThisBuild {
            entry,
            said: "its files aren't the ones spyc sent".into(),
        }),
        Found::Absent | Found::NoHash | Found::Refused(_) => Err(Failure::Other(format!(
            "{entry} wasn't there after the push"
        ))),
    }
}

/// Where this build goes on the far side: spyc's state directory, its store
/// and the entry, and the SHA-256 each of the entry's two files must have.
struct Wanted {
    state: String,
    store: String,
    entry: String,
    jar_sha256: String,
    spyc_sha256: String,
}

/// What the far side is, asked: one line of each answer. A variable spyc's
/// directories come from that holds a line break would make the answer
/// ambiguous, so the far side names it (`newline=<name>`) and stops with
/// status 8 first; `$n` is a line break, made without writing one.
const PROBE: &str = "n=$(echo; echo x); n=${n%x}; \
    lb() { case \"$2\" in *\"$n\"*) echo \"newline=$1\"; exit 8;; esac; }; \
    lb XDG_RUNTIME_DIR \"$XDG_RUNTIME_DIR\"; lb TMPDIR \"$TMPDIR\"; \
    lb XDG_STATE_HOME \"$XDG_STATE_HOME\"; lb HOME \"$HOME\"; \
    u=$(uname -sm) || exit 3; i=$(id -u) || exit 3; \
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

/// The variables [`PROBE`] reads spyc's directories from.
const FAR_VARIABLES: [&str; 4] = ["XDG_RUNTIME_DIR", "TMPDIR", "XDG_STATE_HOME", "HOME"];

/// Ask the far side what it is ([`PROBE`]), and read its answer.
fn probe(master: &Master, ssh: &Ssh) -> Result<Far, Failure> {
    let ran = master.run(ssh, PROBE, None, "asking what it is")?;
    match ran.code {
        Some(0) => Far::parse(&ran.out),
        Some(8) => Err(line_break(&ran.out)),
        _ => Err(Failure::Other(format!(
            "the far side didn't say what it is ({})",
            super::ssh::last_line(&ran.err)
        ))),
    }
}

/// [`PROBE`]'s answer when a far variable holds a line break: that
/// variable named, never the answer itself.
fn line_break(said: &str) -> Failure {
    let var = said
        .trim()
        .strip_prefix("newline=")
        .and_then(|v| FAR_VARIABLES.into_iter().find(|n| *n == v));
    match var {
        Some(var) => Failure::Other(format!(
            "the far side's ${var} holds a line break, which spyc won't put in a command"
        )),
        None => odd(said),
    }
}

/// A far path that needs no quoting in any shell.
///
/// Refused otherwise, naming the character it holds that isn't plain
/// (`plain`): a control character by its code point, so none reaches the
/// terminal raw. spyc's scripts quote every path anyway.
pub fn word(path: &str) -> Result<(), Failure> {
    // SPYC-TRAP(remote-path-word): every far path in a far script or typed at a far program passes here first.
    let Some(c) = path.chars().find(|c| !plain(*c)) else {
        return Ok(());
    };
    let named = if c.is_control() {
        format!("U+{:04X}, a control character,", u32::from(c))
    } else if c == char::REPLACEMENT_CHARACTER {
        "bytes that aren't UTF-8,".to_string()
    } else {
        format!("{c:?},")
    };
    Err(Failure::Other(format!(
        "the far side's {path:?} holds {named} which spyc won't put in a command"
    )))
}

/// Whether `c` may be in a far path spyc names: an ASCII letter or digit,
/// one of `/ . _ - + , : @ =`, or a non-ASCII character that isn't a
/// control character (C1, U+0080 to U+009F) or U+FFFD.
///
/// In UTF-8 no byte of a non-ASCII character is an ASCII byte, so no shell
/// reads part of one. Under a GBK, Big5 or Shift-JIS far locale a byte at
/// or above `0x80` can take the next byte as its second: no quote is in
/// any of their ranges for that byte, and the ASCII characters a shell
/// reads that are (`\`, `` ` `` and `|`) are refused here, so the
/// closing quote spyc's scripts add can't be swallowed. U+FFFD is where
/// spyc's reading of the far side's answer met bytes that weren't UTF-8,
/// so the path holding it isn't the far side's.
fn plain(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric() || "/._-+,:@=".contains(c)
    } else {
        !c.is_control() && c != char::REPLACEMENT_CHARACTER
    }
}

/// What an entry on the far side holds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    /// Not both binaries.
    Absent,
    /// Both, but not both this build's (by their SHA-256), or one is a link,
    /// isn't this user's or others can write it, or the entry or a directory
    /// above it up to spyc's state directory is one others can write: never
    /// run, and replaced.
    Untrusted,
    /// spyc's state directory, its store or the entry is a link or isn't
    /// this user's: why. Nothing in it is run or written.
    Refused(String),
    /// The far side has no `sha256sum` or `shasum` to check the files with.
    NoHash,
    /// Both this build's, and `spyc-jar build-info` said this.
    Build((String, String)),
    /// Both this build's, and `spyc-jar build-info` failed, saying this.
    CantRun(String),
}

/// The far side's `ck`, given one of spyc's directories and, for `.`, the
/// name it says it by: when it exists, one that is a link or isn't this
/// user's (`$u`) ends the script with `refuse <why>` and status 7, and one
/// others can write sets `x`. The rules of the local store
/// (`pane::jar::store`), read from `ls -ldn`.
const CHECK_DIR: &str = "ck() { n=\"${2:-$1}\"; test -L \"$1\" && { echo \"refuse $n is a link\"; exit 7; }; \
    test -e \"$1\" || return 0; set -- \"$1\" $(ls -ldn \"$1\"); \
    test \"$4\" = \"$u\" || { echo \"refuse $n is not yours\"; exit 7; }; \
    case \"$2\" in ?????w*|????????w*) x=lax;; esac; }";

/// The name of the far store's `spyc-jar` in its entry.
const JAR: &str = "spyc-jar";

/// The far side's `fk`, given a file of an entry: one that is a link,
/// isn't this user's or others can write sets `x`.
const CHECK_FILE: &str = "fk() { test -L \"$1\" && { x=lax; return 0; }; \
    set -- \"$1\" $(ls -ldn \"$1\"); test \"$4\" = \"$u\" || x=lax; \
    case \"$2\" in ?????w*|????????w*) x=lax;; esac; }";

/// The far side's SHA-256 program, `$H`: `sha256sum`, else macOS's
/// `shasum -a 256`; with neither the script says `nohash`.
const HASHER: &str = "if command -v sha256sum >/dev/null 2>&1; then H=sha256sum; \
    elif command -v shasum >/dev/null 2>&1; then H=\"shasum -a 256\"; \
    else echo nohash; exit 0; fi";

/// The script asking what the entry spyc wants holds. Nothing in it runs
/// until the directories and both files pass the local store's rules and
/// both files hash as this build's. It checks and runs them from inside the
/// entry (`cd`): a directory above it swapped after the check changes
/// nothing it reads or runs.
// SPYC-TRAP(far-build-run-where-checked): a far build is checked and run from inside its entry, never by its path.
fn found_script(wanted: &Wanted) -> String {
    let Wanted {
        state,
        store,
        entry,
        jar_sha256,
        spyc_sha256,
    } = wanted;
    format!(
        "u=$(id -u) || exit 3; x=; {HASHER}; {CHECK_DIR}; {CHECK_FILE}; \
         ck \"{state}\"; ck \"{store}\"; ck \"{entry}\"; e=\"{entry}\"; \
         test -d \"$e\" && cd \"$e\" || {{ echo absent; exit 0; }}; ck . \"$e\"; \
         {{ test -e ./{JAR} || test -L ./{JAR}; }} \
         && {{ test -e ./spyc || test -L ./spyc; }} || {{ echo absent; exit 0; }}; \
         fk ./{JAR}; fk ./spyc; test -z \"$x\" || {{ echo untrusted; exit 0; }}; \
         set -- $($H ./{JAR}) -; a=$1; set -- $($H ./spyc) -; \
         test \"$a\" = {jar_sha256} && test \"$1\" = {spyc_sha256} || {{ echo untrusted; exit 0; }}; \
         ./{JAR} build-info 2>&1; echo \"rc=$?\""
    )
}

/// The script that runs the far `spyc-jar` at `jar` from inside its directory.
///
/// It runs it with `args` (script text, its far paths quoted) once that
/// directory and the file pass the local store's rules and the file hashes
/// as `sha256`: what is checked is what runs, whatever happens meanwhile to
/// a directory above it. Otherwise it says `failed <why>` and runs nothing.
/// Its first word names the jar, as a failed run's message does.
pub fn run_checked(jar: &str, sha256: &str, args: &str) -> Result<String, Failure> {
    word(jar)?;
    let Some((dir, name)) = jar
        .rsplit_once('/')
        .filter(|(dir, name)| !dir.is_empty() && !name.is_empty())
    else {
        return Err(Failure::Other(format!(
            "the far spyc-jar {jar:?} isn't a file in a directory"
        )));
    };
    if sha256.is_empty() || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(Failure::Other(format!(
            "no SHA-256 to check the far spyc-jar {jar} with"
        )));
    }
    Ok(format!(
        ": \"{jar}\" && u=$(id -u) || exit 3; x=; {HASHER}; {CHECK_DIR}; {CHECK_FILE}; \
         d=\"{dir}\"; ck \"$d\"; \
         test -d \"$d\" && cd \"$d\" || {{ echo \"failed {jar} is not there\"; exit 0; }}; \
         ck . \"$d\"; fk \"./{name}\"; \
         test -z \"$x\" || {{ echo \"failed others could have written {jar}\"; exit 0; }}; \
         set -- $($H \"./{name}\") -; \
         test \"$1\" = {sha256} || {{ echo \"failed {jar} is not this build\"; exit 0; }}; \
         exec \"./{name}\" {args}"
    ))
}

/// [`found_script`]'s answer read.
fn parse_found(said: &str) -> Found {
    let lines: Vec<&str> = said.lines().collect();
    match lines.first().copied() {
        Some("absent") => return Found::Absent,
        Some("untrusted") => return Found::Untrusted,
        Some("nohash") => return Found::NoHash,
        _ => {}
    }
    if let Some(why) = lines.last().and_then(|l| l.strip_prefix("refuse ")) {
        return Found::Refused(why.to_string());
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

/// What the entry spyc wants holds; an error for a store spyc won't use
/// or a far side that can't hash.
fn found(
    master: &Master,
    ssh: &Ssh,
    wanted: &Wanted,
    step: &'static str,
) -> Result<Found, Failure> {
    let ran = master.run(ssh, &found_script(wanted), None, step)?;
    match (ran.code, parse_found(&ran.out)) {
        (Some(7), Found::Refused(why)) => Err(Failure::Untrusted(why)),
        (Some(0), Found::NoHash) => Err(Failure::Other(
            "the far side has neither sha256sum nor shasum, so spyc can't check its build there"
                .into(),
        )),
        (Some(0), found) => Ok(found),
        _ => Err(Failure::Other(format!(
            "the far side couldn't look in {} ({})",
            wanted.entry,
            super::ssh::last_line(&ran.err)
        ))),
    }
}

/// The script placing `name` in the entry spyc wants from its standard
/// input, `size` bytes. spyc's directories pass [`CHECK_DIR`] before and
/// after they are made, and are made this user's alone to write. A
/// temporary file of the user's an hour old, which a cut-off push left, is
/// swept; a newer one may be a push running now. A temporary file that
/// can't be made is a store that can't be written: `true` makes it, as a
/// failed redirection of a special built-in such as `:` ends the shell.
fn push_script(wanted: &Wanted, name: &str, size: u64) -> String {
    let Wanted {
        state,
        store,
        entry,
        ..
    } = wanted;
    let marker = spyc_jar::store::MARKER;
    format!(
        "umask 077; u=$(id -u) || exit 3; x=; {CHECK_DIR}; \
         s=\"{state}\"; r=\"{store}\"; e=\"{entry}\"; ck \"$s\"; ck \"$r\"; ck \"$e\"; \
         mkdir -p \"$e\" || exit 4; ck \"$s\"; ck \"$r\"; ck \"$e\"; chmod go-w \"$s\" \"$r\" \"$e\" || exit 4; \
         test -e \"$r/{marker}\" || true > \"$r/{marker}\" || exit 4; \
         find \"$e\" -name \".incoming.*\" -type f -user \"$u\" -mmin +60 -exec rm -f {{}} + 2>/dev/null; \
         t=\"$e/.incoming.$$\"; cl() {{ rm -f \"$t\"; }}; trap cl EXIT; \
         true > \"$t\" || exit 4; cat > \"$t\" || exit 5; \
         n=$(wc -c < \"$t\"); test $((n+0)) -eq {size} || exit 6; chmod 555 \"$t\" || exit 4; \
         sync; mv -f \"$t\" \"$e/{name}\" || exit 4; trap - EXIT; echo placed"
    )
}

/// Place `source` in the entry spyc wants as `name`.
fn push(
    master: &Master,
    ssh: &Ssh,
    wanted: &Wanted,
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
        &push_script(wanted, name, size),
        Some(file),
        "sending spyc's build",
    )?;
    match ran.code {
        Some(0) if ran.out.trim() == "placed" => Ok(()),
        Some(4) => Err(Failure::CantWrite {
            dir: wanted.store.clone(),
            said: super::ssh::last_line(&ran.err),
        }),
        Some(7) => {
            let said = super::ssh::last_line(&ran.out);
            Err(Failure::Untrusted(
                said.strip_prefix("refuse ").unwrap_or(&said).to_string(),
            ))
        }
        code => Err(Failure::Other(format!(
            "the far side didn't take {name} whole ({code:?}: {})",
            super::ssh::last_line(&ran.err)
        ))),
    }
}

#[cfg(test)]
#[path = "bootstrap_tests.rs"]
mod tests;
