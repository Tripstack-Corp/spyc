//! The bootstrap of a remote host, through its master (`super::ssh`): what
//! the far side is, where its directories are, whether its store holds this
//! build, and the push of it when not.
//!
//! A host is ready with its `spyc-jar`: `spyc` follows (`super::behind`).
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
//!    (`sha256sum`, `shasum -a 256` or `openssl`), or the one that isn't is
//!    replaced unrun. Then `spyc-jar build-info` must say the target's build.
//! 3. When it doesn't, the directories are made this user's alone to write,
//!    and `spyc-jar` goes as the local store writes one: a temporary name,
//!    its size checked, `0555`, a wait until it is on the disk
//!    ([`ON_DISK`]), a rename, which replaces a link or another user's file
//!    in its place; a trap takes the temporary file away on any failure, a cut link's included, unless the far shell is
//!    killed outright. Then step 2 again must say the build.
//!
//! Each script is one line holding no `'`, `\\`, `!` or newline, so the far
//! side's login shell, whichever it is, hands it to `/bin/sh` whole; a far
//! path it puts in one holds only characters no shell reads ([`word`]),
//! and is quoted there all the same. What that shell prints before the
//! script runs is no part of its answer ([`Master::run_far`]).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use crate::pane::jar::steps::Doing;
use crate::pane::jar::{far_name, place};

use super::behind;
use super::ssh::{Hosts, Master, Ran, Ssh};
use super::standing::Connecting;
use super::{Failure, Source, Target};

/// This build's binaries for a target, and the build its `spyc-jar` says
/// it is (`build-info`'s two lines).
#[derive(Debug)]
pub struct Sources {
    pub jar: Source,
    pub spyc: Source,
    pub build: (String, String),
}

/// What tells this build's two files for a target, and what its `spyc-jar`
/// says it is.
#[derive(Debug, Clone)]
struct Build {
    jar_sha256: String,
    spyc_sha256: String,
    says: (String, String),
}

/// This build for each target it was readied on. An install puts another spyc where
/// this one runs from, and its files can't be read then: a host that has them
/// already is still known by these, for its tabs to be taken back.
#[derive(Default)]
pub(super) struct Builds(Mutex<HashMap<Target, Build>>);

impl Builds {
    /// What `sources` are, kept for `target`; as kept before when they can't be
    /// had.
    fn of(&self, target: Target, sources: Result<&Sources, &Failure>) -> Result<Build, Failure> {
        let kept = || self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let sources = match sources {
            Ok(sources) => sources,
            Err(e) => return kept().get(&target).cloned().ok_or_else(|| e.clone()),
        };
        let build = Build {
            jar_sha256: sources.jar.sha256()?,
            spyc_sha256: sources.spyc.sha256()?,
            says: sources.build.clone(),
        };
        kept().insert(target, build.clone());
        Ok(build)
    }
}

/// A host readied.
///
/// Its target, its directories, the store entry this build runs from there
/// and its `spyc-jar`, the far jars' sockets directory, and whether spyc put
/// the build there just now. Every path but the home is a [`word`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub target: Target,
    pub runtime: String,
    pub state: String,
    pub entry: String,
    pub jar: String,
    /// The SHA-256 `jar` must have to be run.
    pub jar_sha256: String,
    /// The SHA-256 of the `spyc` beside it.
    pub spyc_sha256: String,
    pub sockets: String,
    /// The far user's home, as its `$HOME` says it: empty when unset, and,
    /// as no script names it, no [`word`].
    pub home: String,
    /// What tells this boot of this machine from any other, six hex digits:
    /// the start of every jar's name there (`pane::jar::remote`).
    pub here: String,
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
    let mut noted = Connecting::new(hosts, name);
    let went = until_uncut(hosts, name, || {
        connect_noted(hosts, ssh, name, alias, sources)
    });
    noted.failed = went.as_ref().err().cloned();
    went
}

/// What `connects` comes to, done again each time that a disconnect cuts it short
/// which the user has taken back since.
pub(super) fn until_uncut(
    hosts: &Hosts,
    name: &str,
    mut connects: impl FnMut() -> Result<Ready, Failure>,
) -> Result<Ready, Failure> {
    loop {
        let cuts = hosts.cuts(name);
        let went = connects();
        // Whatever a disconnect cut short says no more of the host.
        if hosts.is_cut_off(name) {
            return Err(Failure::CutOff);
        }
        // The user has asked for the host again since that disconnect, and was told
        // that this connect is under way.
        let cut_short = hosts.cuts(name) != cuts || matches!(went, Err(Failure::CutOff));
        // One that was made may be the connection that the disconnect ended.
        if !cut_short {
            return went;
        }
    }
}

fn connect_noted(
    hosts: &Hosts,
    ssh: &Ssh,
    name: &str,
    alias: &str,
    sources: &(dyn Fn(Target) -> Result<Sources, Failure> + Sync),
) -> Result<Ready, Failure> {
    let master = hosts.master(ssh, name, alias)?;
    hosts.logged_in(name);
    let Some((turn, waited)) = master.turn_to_ready() else {
        return Err(super::given_up::unwanted());
    };
    if waited && let Some((_, ready)) = hosts.connected(name).filter(|(link, _)| master.has(link)) {
        return Ok(ready);
    }
    let awaited = hosts.while_awaited(name);
    let readied = ready_host(&master, ssh, sources, &hosts.builds);
    drop(awaited);
    if matches!(readied, Err(Failure::Lost { .. })) && !master.alive() {
        hosts.forget_master(name, &master);
    }
    if let Ok(ready) = &readied
        && !hosts.note_ready(name, master.link(ssh), ready.clone())
        && hosts.goes_elsewhere(name, alias)
    {
        return Err(Failure::Other(format!(
            "{name} changed address while connecting"
        )));
    }
    drop(turn);
    readied
}

/// Ready the host through `master`: the bootstrap, then the push when its
/// store lacks this build.
fn ready_host(
    master: &Arc<Master>,
    ssh: &Ssh,
    sources: &(dyn Fn(Target) -> Result<Sources, Failure> + Sync),
    builds: &Builds,
) -> Result<Ready, Failure> {
    let far = probe(master, ssh)?;
    let target = Target::from_uname(&far.uname).ok_or_else(|| Failure::NoBuild {
        uname: far.uname.clone(),
    })?;
    let reads = master
        .steps
        .begin("reading this build's programs here", None);
    let sources = sources(target);
    let build = builds.of(target, sources.as_ref())?;
    reads.done_here();
    let jar_sha256 = build.jar_sha256;
    let store = format!("{}/jar-bin", far.state);
    let wanted = Wanted {
        state: far.state.clone(),
        entry: format!(
            "{store}/{}",
            crate::pane::jar::store::entry_name(&jar_sha256)
        ),
        store,
        jar_sha256,
        spyc_sha256: build.spyc_sha256,
    };
    let entry = wanted.entry.clone();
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
        jar_sha256: wanted.jar_sha256.clone(),
        spyc_sha256: wanted.spyc_sha256.clone(),
        sockets: far.sockets.clone(),
        home: far.home.clone(),
        here: far.here.clone(),
        pushed,
    };
    let looked = found(master, ssh, &wanted, "looking for spyc's build")?;
    let there = looked.says() == Some(&build.says);
    if there && matches!(looked, Found::Build(_)) {
        master.behind.is_there();
        return Ok(readied(false));
    }
    let sources = match sources {
        Ok(sources) => sources,
        // A tab needs no more than the jar.
        Err(why) if there => {
            master.behind.never(why.to_string());
            return Ok(readied(false));
        }
        Err(why) => return Err(why),
    };
    // Anything else there, this build's files that don't run included, is
    // replaced: `found` has refused a store spyc can't trust.
    if !there {
        push(master, ssh, &wanted, "spyc-jar", &sources.jar)?;
    }
    let follows = match looked {
        Found::Build(_) => Ok(None),
        _ => behind::begin(master, ssh, &wanted, &sources.spyc),
    };
    let checked = || check(master, ssh, &wanted, &sources.build);
    // A host with room for one session has none for a copy beside a tab's start, so
    // `spyc` goes first there.
    match (follows, checked()) {
        (Ok(None), checked) => checked?,
        (Ok(Some(copy)), Ok(())) => {
            behind::follow(Arc::clone(master), ssh.clone(), copy, sources.spyc);
        }
        (Ok(Some(copy)), Err(Failure::Ended { .. } | Failure::Lost { .. })) if master.alive() => {
            if let Err(why) = behind::first(master, ssh, copy, &sources.spyc) {
                master.behind.never(why.to_string());
                // The one session may be taken until what hung there has ended.
                if matches!(why, Failure::NoAnswer { .. }) {
                    return Err(why);
                }
            }
            once_more(checked)?;
        }
        (Ok(Some(_)), Err(why)) => return Err(why),
        (Err(_), _) => {
            push(master, ssh, &wanted, "spyc", &sources.spyc)?;
            once_more(checked)?;
            master.behind.is_there();
        }
    }
    Ok(readied(true))
}

/// What `asks` comes to, asked once more where the host refused it a session.
///
/// It follows spyc's own use of a host's one session, which that host may not have let go
/// of yet as the `ssh` here ends. A refused script never ran, and the words are the same
/// for a session that something else holds: a second refusal stands.
fn once_more(asks: impl Fn() -> Result<(), Failure>) -> Result<(), Failure> {
    match asks() {
        Err(Failure::Ended { said, .. }) if super::said::refused_a_session(&said) => asks(),
        went => went,
    }
}

/// Whether the host holds `build` now, as it says itself.
fn check(
    master: &Master,
    ssh: &Ssh,
    wanted: &Wanted,
    build: &(String, String),
) -> Result<(), Failure> {
    let entry = wanted.entry.clone();
    match found(master, ssh, wanted, "checking spyc's build")? {
        Found::Build(says) | Found::JarAlone(says) if says == *build => Ok(()),
        Found::Build((commit, built)) | Found::JarAlone((commit, built)) => {
            Err(Failure::NotThisBuild {
                entry,
                said: format!("{commit} {built}"),
            })
        }
        Found::CantRun(said) => Err(Failure::CantRun { entry, said }),
        Found::Untrusted => Err(Failure::NotThisBuild {
            entry,
            said: "its files aren't the ones spyc sent".into(),
        }),
        Found::Absent | Found::NoHash => Err(Failure::Other(format!(
            "{entry} wasn't there after the push"
        ))),
    }
}

/// Where this build goes on the far side: spyc's state directory, its store
/// and the entry, and the SHA-256 each of the entry's two files must have.
#[derive(Clone)]
pub(super) struct Wanted {
    pub(super) state: String,
    pub(super) store: String,
    pub(super) entry: String,
    pub(super) jar_sha256: String,
    pub(super) spyc_sha256: String,
}

/// The start of each script of a connect, and of the copy behind it: has what hangs there end once nobody reads
/// what the script says, as its connect was given up: `sshd` ends no command then.
///
/// A process beside the script writes an empty line to its standard output each second,
/// which [`heard`] leaves out. `sshd` closes that output once the `ssh` here has gone,
/// though not the standard error while the connection stands. The write then fails, and
/// the process ends the script's process group: asked first, and killed once the script's
/// shell has ended or 30 s have passed. A host may be slow to clean up after the script.
/// That is `sshd`'s own for the command, whether or not the script's shell leads it. It
/// holds the output of `ssh` open, so `dn`, which the script runs at its `EXIT`, ends it;
/// a shell killed outright leaves it a second at most.
// SPYC-TRAP(far-script-ends-with-its-link): without it a hung program stays on the host
// for each connect that was given up.
pub(super) const ENDS_WITH_ITS_LINK: &str = "wd() { sh -c \"echo $\"PPID; exec >/dev/null </dev/null; \
    trap \"\" PIPE TERM; while sleep 1 3>&-; do kill -0 $$ || exit; \
    echo >&3 || { kill -TERM -$$ || kill -TERM 0; i=0; \
    while sleep 1; i=$((i+1)); test $i -lt 30 && kill -0 $$; do :; done; \
    kill -KILL $$; kill -KILL -$$ || kill -KILL 0; exit; }; \
    done; }; { wp=$(wd &); } 3>&1 2>/dev/null; dn() { kill -KILL $wp 2>/dev/null; }; trap dn EXIT; ";

/// What a script of a connect said, `out`, without [`ENDS_WITH_ITS_LINK`]'s empty lines.
/// None of its own answers has one.
pub(super) fn heard(out: &str) -> String {
    out.split_inclusive('\n').filter(|l| *l != "\n").collect()
}

/// Run `script`, which starts with [`ENDS_WITH_ITS_LINK`], through `master`.
fn run_beating(
    master: &Master,
    ssh: &Ssh,
    script: &str,
    input: Option<std::fs::File>,
    step: &'static str,
) -> Result<Ran, Failure> {
    let ran = master.run_far(ssh, script, input, step)?;
    let out = heard(&ran.out);
    Ok(Ran { out, ..ran })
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
    printf \"state=%s\" \"$XDG_STATE_HOME\"; echo; printf \"home=%s\" \"$HOME\"; echo; \
    printf \"boot=%s\" \"$(bt)\"; echo";

/// [`PROBE`], and what it calls to name the boot (`far_jar::WHERE`).
fn probe_script() -> String {
    format!("{ENDS_WITH_ITS_LINK}{}{PROBE}", super::far_jar::WHERE)
}

/// What the far side is: its `uname -sm` and spyc's directories there.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Far {
    uname: String,
    runtime: String,
    sockets: String,
    state: String,
    home: String,
    here: String,
}

impl Far {
    /// [`PROBE`]'s answer read, each of its seven lines once. Only the line
    /// break ends a line: `str::lines` would also drop a carriage return
    /// before it, which may be the end of a far variable.
    fn parse(said: &str) -> Result<Self, Failure> {
        let keys = ["uname", "uid", "runtime", "tmpdir", "state", "home", "boot"];
        let mut values: [Option<&str>; 7] = [None; 7];
        for line in said.strip_suffix('\n').unwrap_or(said).split('\n') {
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
            Some(boot),
        ] = values
        else {
            return Err(odd(said));
        };
        let uid: u32 = uid.trim().parse().map_err(|_| odd(said))?;
        let set = |v: &str| (!v.is_empty()).then(|| std::ffi::OsString::from(v));
        let dirs = place::socket_dirs(set(runtime), set(tmpdir), uid);
        let shown =
            |p: Option<&PathBuf>| p.map(|p| p.display().to_string()).ok_or_else(|| odd(said));
        let (runtime, sockets) = (shown(dirs.first())?, shown(dirs.last())?);
        let state = if !state.is_empty() {
            format!("{state}/spyc")
        } else if !home.is_empty() {
            format!("{home}/.local/state/spyc")
        } else {
            return Err(Failure::Other(
                "neither $HOME nor $XDG_STATE_HOME is set there".into(),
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
            here: place::short_name(&format!("{boot} {uid} {state}"))[..far_name::HERE_DIGITS]
                .to_string(),
            state,
            home: home.to_string(),
        })
    }
}

fn odd(said: &str) -> Failure {
    Failure::Other(format!("unexpected answer from the host: {said:?}"))
}

/// The variables [`PROBE`] reads spyc's directories from.
const FAR_VARIABLES: [&str; 4] = ["XDG_RUNTIME_DIR", "TMPDIR", "XDG_STATE_HOME", "HOME"];

/// Ask the far side what it is ([`PROBE`]), and read its answer.
fn probe(master: &Master, ssh: &Ssh) -> Result<Far, Failure> {
    let step = "asking what it is";
    let asked = master.steps.begin(step, Some(ssh.waits.answer));
    let ran = run_beating(master, ssh, &probe_script(), None, step)?;
    asked.answered();
    match ran.code {
        Some(0) => Far::parse(&ran.out).inspect(|far| asked.found(&*far.uname)),
        Some(8) => Err(line_break(&ran.out)),
        _ => Err(Failure::Other(format!(
            "can't tell what system the host runs ({})",
            super::said::why_ended(&ran.err)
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
            "${var} on the host has a line break, so spyc can't use it in a command"
        )),
        None => odd(said),
    }
}

/// A far path that needs no quoting in any shell.
///
/// Refused otherwise, naming the character it holds that isn't plain
/// (`plain`): a control character, or one that isn't seen, by its code point,
/// so none reaches the terminal raw. spyc's scripts quote every path anyway.
pub fn word(path: &str) -> Result<(), Failure> {
    let Some(c) = path.chars().find(|c| !plain(*c)) else {
        return Ok(());
    };
    let named = if c.is_control() {
        format!("U+{:04X}, a control character,", u32::from(c))
    } else if hidden(c) {
        format!("U+{:04X}, a character that isn't seen,", u32::from(c))
    } else if c == char::REPLACEMENT_CHARACTER {
        "bytes that aren't UTF-8,".to_string()
    } else {
        format!("{c:?},")
    };
    // `Debug` leaves a Hangul filler as it is; `seen` doesn't.
    let path = spyc_jar::clean::seen(&format!("{path:?}"));
    Err(Failure::Other(format!(
        "{path} on the host has {named} so spyc can't use it in a command"
    )))
}

/// Whether `c` may be in a far path spyc names: an ASCII letter or digit,
/// one of `/ . _ - + , : @ =`, or a non-ASCII character that isn't a
/// control character (C1, U+0080 to U+009F), one that isn't seen ([`hidden`])
/// or U+FFFD.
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
        !unshown(c)
    }
}

/// Whether a path holding `c` can't be shown as itself: a control character,
/// a [`hidden`] one or U+FFFD, where spyc's reading met bytes that weren't
/// UTF-8.
pub(super) const fn unshown(c: char) -> bool {
    c.is_control() || hidden(c) || c == char::REPLACEMENT_CHARACTER
}

/// Whether `c` is drawn as nothing, changes how the text around it is drawn
/// or breaks its line: a path holding one reads as another path.
const fn hidden(c: char) -> bool {
    spyc_jar::clean::unseen(c) || spyc_jar::clean::separator(c)
}

/// What an entry on the far side holds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    /// No `spyc-jar`.
    Absent,
    /// One that isn't this build's (by its SHA-256), is a link, isn't this
    /// user's or others can write, or the entry or a directory
    /// above it up to spyc's state directory is one others can write: never
    /// run, and replaced.
    Untrusted,
    /// The far side has no `sha256sum`, `shasum` or `openssl` that works, to check
    /// the files with.
    NoHash,
    /// Both this build's, and `spyc-jar build-info` said this.
    Build((String, String)),
    /// A `spyc-jar` that is, which said this, with no `spyc` beside it that is.
    JarAlone((String, String)),
    /// `spyc-jar` is this build's, and its `build-info` failed, saying this.
    CantRun(String),
}

impl Found {
    /// What the `spyc-jar` there, this build's, says that it is.
    const fn says(&self) -> Option<&(String, String)> {
        match self {
            Self::Build(says) | Self::JarAlone(says) => Some(says),
            _ => None,
        }
    }
}

/// The far side's `ck`, given one of spyc's directories: when it exists,
/// one that is a link or isn't this user's (`$u`) ends the script with
/// status 7, its last line saying why, and one others can write sets `x`.
/// The rules of the local store (`pane::jar::store`), read from `ls -ldn`. A
/// second argument is the name it says, for a directory given as `.`.
pub(super) const CHECK_DIR: &str = "ck() { ck_n=\"${2:-$1}\"; test -L \"$1\" && { echo \"$ck_n is a link\"; exit 7; }; \
    test -e \"$1\" || return 0; set -- \"$1\" $(ls -ldn \"$1\"); \
    test \"$4\" = \"$u\" || { echo \"$ck_n is not yours\"; exit 7; }; \
    case \"$2\" in ?????w*|????????w*) x=lax;; esac; }";

/// The far side's `fk`, given a file of an entry: one that is a link,
/// isn't this user's or others can write sets `x`.
pub(super) const CHECK_FILE: &str = "fk() { test -L \"$1\" && { x=lax; return 0; }; \
    set -- \"$1\" $(ls -ldn \"$1\"); test \"$4\" = \"$u\" || x=lax; \
    case \"$2\" in ?????w*|????????w*) x=lax;; esac; }";

/// The far side's SHA-256 program, `$H`: `sha256sum`, else macOS's
/// `shasum -a 256`, else `openssl`, whose `-r` prints the hash first as they
/// do. Each is tried on a line whose sum is known, as one may be there and not
/// work (`shasum` is a Perl script); with none that does the script says `nohash`.
const HASHER: &str = "hs() { for H in sha256sum \"shasum -a 256\" \"openssl dgst -sha256 -r\"; do \
    case \"$(echo abc | $H 2>/dev/null)\" in \
    edeaaff3f1774ad2888673770c6d64097e391bc362d7d6fb34982ddf0efd18cb*) return 0;; esac; \
    done; return 1; }; hs || { echo nohash; exit 0; }";

/// The script asking what the entry spyc wants holds. Nothing in it runs
/// until the directories and `spyc-jar` pass the local store's rules and
/// that hashes as this build's. A `spyc` that isn't there, or doesn't, is said
/// first (`nospyc`).
fn found_script(wanted: &Wanted) -> String {
    let Wanted {
        state,
        store,
        entry,
        jar_sha256,
        spyc_sha256,
    } = wanted;
    format!(
        "{ENDS_WITH_ITS_LINK}u=$(id -u) || exit 3; x=; {HASHER}; {CHECK_DIR}; {CHECK_FILE}; \
         ck \"{state}\"; ck \"{store}\"; ck \"{entry}\"; e=\"{entry}\"; \
         test -d \"$e\" && cd \"$e\" || {{ echo absent; exit 0; }}; ck . \"$e\"; \
         {{ test -e ./spyc-jar || test -L ./spyc-jar; }} || {{ echo absent; exit 0; }}; \
         fk ./spyc-jar; test -z \"$x\" || {{ echo untrusted; exit 0; }}; \
         set -- $($H ./spyc-jar) -; test \"$1\" = {jar_sha256} || {{ echo untrusted; exit 0; }}; \
         {{ test -e ./spyc && fk ./spyc && test -z \"$x\" && set -- $($H ./spyc) - \
         && test \"$1\" = {spyc_sha256}; }} || echo nospyc; \
         ./spyc-jar build-info 2>&1; echo \"rc=$?\""
    )
}

/// The start of a script that puts a file in the entry spyc wants, which is there:
/// `$e`, once its directories pass the local store's rules.
pub(super) fn entry_checked(wanted: &Wanted) -> String {
    let Wanted {
        state,
        store,
        entry,
        ..
    } = wanted;
    format!(
        "umask 077; u=$(id -u) || exit 3; x=; {HASHER}; {CHECK_DIR}; \
         s=\"{state}\"; r=\"{store}\"; e=\"{entry}\"; ck \"$s\"; ck \"$r\"; ck \"$e\"; \
         test -z \"$x\" || {{ echo \"others can write $e\"; exit 7; }}; \
         test -d \"$e\" || {{ echo \"$e has gone\"; exit 7; }}"
    )
}

/// The start of a script that runs the far `spyc-jar` at `jar` from inside
/// its directory, as `./$j`.
///
/// It goes on only once that directory and the file pass the local store's
/// rules and the file hashes as `sha256`, so what was checked is what runs,
/// whatever happens meanwhile to a directory above it. Otherwise it says
/// `failed <why>` and runs nothing. [`CHECK_DIR`]'s `ck` and `$u` are left for
/// the rest of the script.
// SPYC-TRAP(far-build-run-where-checked): a far jar is started and asked
// from inside its checked directory, never by its path.
pub(super) fn in_its_entry(jar: &str, sha256: &str) -> Result<String, Failure> {
    word(jar)?;
    let Some((dir, name)) = jar
        .rsplit_once('/')
        .filter(|(dir, name)| !dir.is_empty() && !name.is_empty())
    else {
        return Err(Failure::Other(format!(
            "bad path for spyc-jar on the host: {jar:?}"
        )));
    };
    if sha256.is_empty() || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(Failure::Other(format!(
            "no checksum for spyc-jar on the host ({jar})"
        )));
    }
    Ok(format!(
        "u=$(id -u) || exit 3; x=; {HASHER}; {CHECK_DIR}; {CHECK_FILE}; \
         d=\"{dir}\"; j=\"{name}\"; ck \"$d\"; \
         test -d \"$d\" && cd \"$d\" || {{ echo \"failed {jar} is not there\"; exit 0; }}; \
         ck . \"$d\"; fk \"./$j\"; \
         test -z \"$x\" || {{ echo \"failed others could have written {jar}\"; exit 0; }}; \
         set -- $($H \"./$j\") -; \
         test \"$1\" = {sha256} || {{ echo \"failed {jar} is not this build\"; exit 0; }};"
    ))
}

/// [`found_script`]'s answer read.
fn parse_found(said: &str) -> Found {
    if let Some(rest) = said.strip_prefix("nospyc\n") {
        return match parse_found(rest) {
            Found::Build(says) => Found::JarAlone(says),
            found => found,
        };
    }
    let lines: Vec<&str> = said.lines().collect();
    match lines.first().copied() {
        Some("absent") => return Found::Absent,
        Some("untrusted") => return Found::Untrusted,
        Some("nohash") => return Found::NoHash,
        _ => {}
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
    let build = wanted.entry.rsplit('/').next().unwrap_or_default();
    let looks = (master.steps).begin(format!("{step} {build}"), Some(ssh.waits.answer));
    let ran = run_beating(master, ssh, &found_script(wanted), None, step)?;
    looks.answered();
    read_found(&ran, &wanted.entry).inspect(|found| {
        looks.found(match found {
            Found::Build(_) => "there",
            Found::JarAlone(_) => "there, but for spyc itself",
            Found::Absent => "not there",
            Found::Untrusted | Found::NoHash | Found::CantRun(_) => "can't be used",
        });
    })
}

/// [`found_script`]'s answer about `entry`, by its status: 7 is a
/// directory spyc won't use, whatever the far side's words, its last line
/// saying why; 0 is what the entry holds ([`parse_found`]); any other is a
/// far side that couldn't look.
fn read_found(ran: &Ran, entry: &str) -> Result<Found, Failure> {
    match ran.code {
        Some(7) => Err(Failure::Untrusted(super::ssh::last_line(&ran.out))),
        Some(0) => match parse_found(&ran.out) {
            Found::NoHash => Err(Failure::Other(
                "can't check spyc's programs there: the host has no sha256sum, shasum or openssl \
                 that works"
                    .into(),
            )),
            found => Ok(found),
        },
        _ => Err(Failure::Other(format!(
            "the far side couldn't look in {entry} ({})",
            super::said::why_ended(&ran.err)
        ))),
    }
}

/// The sweep of `$e`: a temporary file of the user's (`$u`) more than an hour
/// old, which a push killed outright left, goes; a newer one may be a push
/// running now.
///
/// It asks nothing of `find` that POSIX doesn't have, which is no age in
/// minutes: `$q` is made with a time an hour ago, and a file it is newer than
/// goes. The hour is `date`'s in a zone an hour behind the one `touch` reads
/// it in. A `$q` another push sweeps meanwhile only ends this sweep.
const SWEEP: &str = "{ TZ=AAA0 touch -t \"$(TZ=AAA1 date +%Y%m%d%H%M.%S)\" \"$q\" && \
    for f in \"$e\"/.incoming.*; do \
    test -n \"$(find \"$f\" -type f -user \"$u\")\" && test -n \"$(find \"$q\" -newer \"$f\")\" \
    && rm -f \"$f\"; done; rm -f \"$q\"; } 2>/dev/null";

/// The sweep of the store `$r`, in whose entry `$e` a build goes that wasn't there:
/// the part of `spyc` that a copy of another build left (`super::behind`), once nothing
/// has written to it for a day, as that build may never be sent again.
///
/// A folder is an entry by its name and the `spyc-jar` in it, and no link. The copy's
/// own lock is held meanwhile (`$b`, which the script's clean-up lets go of), so a part
/// that another spyc goes on with stays; and so does one whose lock a killed script left.
const PARTS: &str = "for f in \"$r\"/*-????????????/.spyc.part; do d=\"${f%/*}\"; \
    test \"$d\" = \"$e\" || test -L \"$d\" || { test -f \"$d/spyc-jar\" && test -f \"$f\" \
    && mkdir \"$d/.spyc.sends\" && b=\"$d/.spyc.sends\" && { test -n \"$(find \"$f\" -type f -user \"$u\" -mtime +0)\" \
    && rm -f \"$f\"; rmdir \"$b\"; b=; }; }; done 2>/dev/null";

/// Has `$t`, written, on the disk before the rename that names it: a host that loses its
/// power just after could else have that name on an empty file, or half of one.
///
/// It waits for that file alone where the far `sync` takes one, as GNU's, busybox's and
/// FreeBSD's do. One that refuses it is run plain, for all the host's disks, and one that
/// takes no notice of it, as macOS's, does that by itself.
pub(super) const ON_DISK: &str = "sync \"$t\" 2>/dev/null || sync";

/// The script placing `name` in the entry spyc wants from its standard
/// input, `size` bytes. spyc's directories pass [`CHECK_DIR`] before and
/// after they are made, and are made this user's alone to write. What a
/// killed push left is swept ([`SWEEP`]), and what a copy of another build did
/// ([`PARTS`]). A temporary file that
/// can't be made is a store that can't be written: `true` makes it, as a
/// failed redirection of a special built-in such as `:` ends the shell.
///
/// Its clean-up is an `EXIT` trap, which only bash runs when a signal ends
/// it, so a trapped signal exits: without that, writing the answer to a cut
/// link (`SIGPIPE`) ends dash, busybox's ash and zsh with the file left.
fn push_script(wanted: &Wanted, name: &str, size: u64) -> String {
    let Wanted {
        state,
        store,
        entry,
        ..
    } = wanted;
    let marker = spyc_jar::store::MARKER;
    format!(
        "{ENDS_WITH_ITS_LINK}umask 077; u=$(id -u) || exit 3; x=; {CHECK_DIR}; \
         s=\"{state}\"; r=\"{store}\"; e=\"{entry}\"; ck \"$s\"; ck \"$r\"; ck \"$e\"; \
         mkdir -p \"$e\" || exit 4; ck \"$s\"; ck \"$r\"; ck \"$e\"; chmod go-w \"$s\" \"$r\" \"$e\" || exit 4; \
         test -e \"$r/{marker}\" || true > \"$r/{marker}\" || exit 4; \
         t=\"$e/.incoming.$$\"; q=\"$t.hour\"; b=; \
         cl() {{ rm -f \"$t\" \"$q\"; test -z \"$b\" || rmdir \"$b\" 2>/dev/null; dn; }}; \
         trap cl EXIT; trap \"exit 1\" HUP INT PIPE TERM; {SWEEP}; {PARTS}; \
         true > \"$t\" || exit 4; cat > \"$t\" || exit 5; \
         n=$(wc -c < \"$t\"); test $((n+0)) -eq {size} || {{ echo $((n+0)); exit 6; }}; chmod 555 \"$t\" || exit 4; \
         {ON_DISK}; mv -f \"$t\" \"$e/{name}\" || exit 4; trap dn EXIT; echo placed"
    )
}

/// The step that sends `name`, of `size` bytes: they are counted as `ssh` reads
/// them, before it compresses what it sends.
pub(super) fn sending(name: &str, size: u64) -> String {
    format!(
        "sending {name}, {:.1} MB before compression",
        size as f64 / 1e6
    )
}

/// Place `source` in the entry spyc wants as `name`.
fn push(
    master: &Master,
    ssh: &Ssh,
    wanted: &Wanted,
    name: &str,
    source: &Source,
) -> Result<(), Failure> {
    let (file, size) = source.whole()?;
    // `ssh` reads the same open file, so this one stands where that has read to.
    let copy =
        (file.try_clone()).map(|reads| (master.steps).begin_copy(sending(name, size), reads, size));
    let ran = run_beating(
        master,
        ssh,
        &push_script(wanted, name, size),
        Some(file),
        "sending spyc's build",
    )?;
    read_push(&ran, name, size, &wanted.store)?;
    copy.into_iter().for_each(Doing::done);
    Ok(())
}

/// [`push_script`]'s answer, by its status: 4 and 5 are a store that can't
/// be written, 5 while the file went (a full disk), the far side's last line
/// saying why; 6 is a file that came short, its size said; 7 is a directory
/// spyc won't use.
fn read_push(ran: &Ran, name: &str, size: u64, store: &str) -> Result<(), Failure> {
    let out = super::ssh::last_line(&ran.out);
    let err = super::said::why_ended(&ran.err);
    match ran.code {
        Some(0) if out == "placed" => Ok(()),
        Some(4 | 5) => Err(Failure::CantWrite {
            dir: store.to_string(),
            said: if err.is_empty() {
                format!("{name} wasn't written whole")
            } else {
                err
            },
        }),
        Some(6) => Err(Failure::Other(match out.parse::<u64>() {
            Ok(came) => format!("only {came} of {name}'s {size} bytes arrived: connect again"),
            Err(_) => format!("{name} didn't arrive whole: connect again"),
        })),
        Some(7) => Err(Failure::Untrusted(out)),
        _ => Err(Failure::Other(if err.is_empty() {
            format!("the far side didn't place {name}")
        } else {
            format!("the far side didn't place {name}: {err}")
        })),
    }
}

#[cfg(test)]
#[path = "bootstrap_tests.rs"]
mod tests;
