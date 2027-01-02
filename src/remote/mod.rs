//! spyc's side of a remote host (#2182).
//!
//! It keeps one ssh connection to each host, a `ControlMaster` every helper command runs through
//! ([`ssh`]), and the bootstrap through it ([`bootstrap`]): the far side's
//! target and directories, the store entry this build needs there, and the
//! push of this build's `spyc-jar` when it isn't there, `spyc` behind it
//! ([`behind`]). A tab's jar
//! there is started, and asked after, by [`far_jar`], and an image pasted into
//! the tab is put there by [`images`]. A host that is away is
//! tried again for all its tabs at once ([`away`]). How each host stands, and
//! the user's own end of its connection, are [`standing`]'s; where one that isn't
//! connected is, [`address`]'s, and an `ssh` asked something alone, [`alone`]'s. The directory there for the
//! sockets its agents reach spyc by is kept by [`tools_dir`]. Where
//! this build keeps the binaries of the other targets is [`binaries`]'s. What a
//! file there holds is [`files`]', what a folder there does [`far_list`]'s and
//! what is below one [`far_find`]'s.
//! What `L` and the file type show of files there is [`far_tell`]'s.
//!
//! spyc connects by nothing it reads in ssh's configuration, and never reads its
//! keys: a host is an alias handed
//! to `ssh` as given, and the connection never asks for anything
//! (`BatchMode`), nor does a jump host's `ssh`, which has no terminal to ask
//! on ([`own_session`]), so a host is reached with keys or an agent alone.
//!
//! All of it blocks, so all of it runs on a worker off the loop
//! (`app::remote_host`); nothing here touches the Model.

pub mod address;
pub mod alone;
mod away;
mod behind;
pub mod binaries;
pub mod bootstrap;
mod control;
pub mod far_find;
pub mod far_jar;
pub mod far_list;
pub mod far_path;
mod far_script;
#[cfg(test)]
#[path = "far_shells_tests.rs"]
mod far_shells;
pub mod far_tell;
pub mod files;
pub mod first_folder;
pub mod given_up;
pub mod images;
mod lost;
mod may_know;
mod moved;
pub mod own_session;
pub mod programs;
mod said;
pub mod ssh;
pub mod ssh_names;
mod standing;
pub mod target;
mod tools_dir;

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

pub use away::Telling;
pub use behind::Part;
pub use binaries::Source;
pub use bootstrap::{Ready, Sources, connect, word};
pub use given_up::Waits;
pub use said::{SPYCS_WORDS, gave_up_words};
pub use ssh::{Alive, ForwardRequest, ForwardSpec, HELPER_OPTIONS, Hosts, Link, Ssh};
pub use standing::{Busy, Standing};
pub use target::Target;

/// Where this build's binaries for a target are, for a push.
pub type SourcesOf = Arc<dyn Fn(Target) -> Result<Sources, Failure> + Send + Sync>;

/// How spyc connects one host: `ssh` as it runs it, the host's alias, and
/// where this build's binaries for its target are.
#[derive(Clone)]
pub struct Way {
    pub ssh: Ssh,
    pub alias: String,
    pub sources: SourcesOf,
}

impl Way {
    /// spyc's own way to `alias`: `ssh` as the user runs it, asked for
    /// `compression` or not, and the binaries this spyc carries
    /// ([`binaries::for_target`]).
    pub fn system(alias: &str, compression: bool) -> Self {
        Self {
            ssh: Ssh {
                compression,
                ..Ssh::system(Ssh::this_users_control_dir())
            },
            alias: alias.to_string(),
            sources: Arc::new(binaries::for_target),
        }
    }

    /// Connect host `name` this way and ready it ([`connect`]).
    pub fn ready(&self, hosts: &Hosts, name: &str) -> Result<Ready, Failure> {
        connect(hosts, &self.ssh, name, &self.alias, &*self.sources)
    }
}

/// Why a host couldn't be readied, as the user is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The connection couldn't be made: what `ssh` said last.
    CantConnect(String),
    /// The user disconnected it, and hasn't asked for it since.
    CutOff,
    /// Nothing names host `.0`, so there is no way to it.
    Unnamed(String),
    /// The connection went while spyc was doing `step`.
    Lost { step: &'static str, said: String },
    /// The command that did `step` ended before it answered, and the connection
    /// stands. With nothing `said`, the host ended it.
    Ended { step: &'static str, said: String },
    /// The host didn't answer `within` that many seconds while spyc was doing `step`.
    /// What it did is unknown.
    NoAnswer { step: &'static str, within: u64 },
    /// The far side runs `uname`, a target spyc ships no build for.
    NoBuild { uname: String },
    /// This spyc carries no build for the far side's target.
    NotCarried { target: Target, looked: PathBuf },
    /// The programs for the far side's target beside this spyc are another
    /// build's. Nothing is sent.
    OtherBuild { target: Target },
    /// The file at spyc's path `at` isn't the one this spyc runs, or there is
    /// none (`gone`): an install since it started. Nothing is sent.
    Replaced { at: PathBuf, gone: bool },
    /// The far side's store at `dir` can't be written.
    CantWrite { dir: String, said: String },
    /// spyc's directory there is a link or isn't the far user's own: why.
    /// Nothing in it is run or written.
    Untrusted(String),
    /// The build spyc put in `entry` doesn't run there.
    CantRun { entry: String, said: String },
    /// The far side's `entry` says it is another build after the push.
    NotThisBuild { entry: String, said: String },
    /// The far side said something spyc can't use, or this side failed.
    Other(String),
}

/// What `ssh` says last when it would have asked for a password, a passphrase
/// or a host's key and may not (`BatchMode`).
const WOULD_ASK: [&str; 3] = [
    "Permission denied (",
    "Host key verification failed",
    "Too many authentication failures",
];

impl Failure {
    /// Whether `ssh` can't log in without the user: it would ask for
    /// something, or the login waited for a page the user was to open. Told by
    /// its words, as its exit is the same for all; words not known here read as
    /// a host that is away, which is tried again.
    pub fn would_ask(&self) -> bool {
        let Self::CantConnect(said) = self else {
            return false;
        };
        WOULD_ASK.iter().any(|asks| said.contains(asks))
            || (said::login_gave_up(said) && said.contains("https://"))
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `ssh`'s words and the far side's are another machine's text.
        let clean = |said: &str| spyc_jar::clean::shown(said, spyc_jar::client::SHOWN_AT_MOST);
        match self {
            Self::CantConnect(said) => write!(f, "can't connect: {}", clean(said)),
            Self::CutOff => f.write_str("you disconnected it"),
            Self::Unnamed(host) => write!(f, "spyc knows no host named {}", clean(host)),
            Self::Ended { step, said } if said.is_empty() => {
                write!(f, "the host ended spyc's command while {step}")
            }
            Self::Ended { step, said } => {
                write!(f, "spyc's command failed while {step}: {}", clean(said))
            }
            Self::Lost { step, said } if said.is_empty() => {
                write!(f, "the connection was lost while {step}")
            }
            Self::Lost { step, said } => {
                write!(f, "the connection was lost while {step}: {}", clean(said))
            }
            Self::NoAnswer { step, within } => {
                write!(f, "the host didn't answer within {within} s while {step}")
            }
            Self::NoBuild { uname } => {
                write!(f, "it runs {}, and spyc has no build for it", clean(uname))
            }
            Self::NotCarried { target, looked } => write!(
                f,
                "this spyc has no build for {target} (looked in {}): if apt installed spyc, \
                 add the package spyc-targets; if not, install spyc with Homebrew or from a \
                 release archive (INSTALL.md)",
                looked.display()
            ),
            Self::OtherBuild { target } => write!(
                f,
                "the programs for {target} beside this spyc are of another build: \
                 install spyc again (INSTALL.md)"
            ),
            Self::Replaced { at, gone } => write!(
                f,
                "restart spyc, then connect again: {} {}",
                if *gone {
                    "since it started, nothing is at"
                } else {
                    "since it started, another build is at"
                },
                at.display()
            ),
            Self::CantWrite { dir, said } => {
                write!(f, "can't write spyc's store ({dir}): {}", clean(said))
            }
            Self::Untrusted(why) => {
                write!(f, "spyc won't use its store there: {}", clean(why))
            }
            Self::CantRun { entry, said } => write!(
                f,
                "spyc's build in {entry} can't run there ({}): is it mounted noexec?",
                clean(said)
            ),
            Self::NotThisBuild { entry, said } => {
                write!(f, "{entry} says it is another build ({})", clean(said))
            }
            Self::Other(said) => f.write_str(&clean(said)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `ssh` or the far side said reaches the user cleaned and cut, in
    /// every failure that shows it.
    #[test]
    fn a_failure_shows_another_machines_words_cleaned() {
        let said = format!("\x1b[2Jno\u{202e} way\u{7} {}", "x".repeat(4096));
        let entry = "/e".to_string();
        for failure in [
            Failure::CantConnect(said.clone()),
            Failure::Lost {
                step: "looking",
                said: said.clone(),
            },
            Failure::Ended {
                step: "looking",
                said: said.clone(),
            },
            Failure::NoBuild {
                uname: said.clone(),
            },
            Failure::CantWrite {
                dir: entry.clone(),
                said: said.clone(),
            },
            Failure::Untrusted(said.clone()),
            Failure::CantRun {
                entry: entry.clone(),
                said: said.clone(),
            },
            Failure::NotThisBuild {
                entry,
                said: said.clone(),
            },
            Failure::Other(said),
        ] {
            let shown = failure.to_string();
            assert!(
                !shown
                    .chars()
                    .any(|c| c.is_control() || spyc_jar::clean::unseen(c)),
                "{shown:?}"
            );
            assert!(shown.contains(r"\u{202e} way"), "{shown:?}");
            assert!(shown.contains("more chars)"), "not cut: {shown:?}");
        }
    }

    /// A spyc without the host's programs says how to get them, for each way
    /// spyc is installed.
    #[test]
    fn a_spyc_that_carries_no_build_says_what_to_install() {
        let failure = Failure::NotCarried {
            target: Target::LinuxX86_64,
            looked: "/opt/lib/spyc/targets/x".into(),
        };
        let said = failure.to_string();
        assert!(said.contains("(looked in /opt/lib/spyc/targets/x): "));
        for way in ["apt", "spyc-targets", "Homebrew", "a release archive"] {
            assert!(said.contains(way), "no {way}: {said}");
        }
        assert!(said.ends_with("(INSTALL.md)"), "{said}");
    }
}
