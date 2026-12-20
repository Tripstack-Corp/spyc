//! spyc's side of a remote host (#2182).
//!
//! It keeps one ssh connection to each host, a `ControlMaster` every helper command runs through
//! ([`ssh`]), and the bootstrap through it ([`bootstrap`]): the far side's
//! target and directories, the store entry this build needs there, and the
//! push of this build's `spyc-jar` and `spyc` when it isn't there. Where
//! this build keeps the binaries of the other targets is [`binaries`]'s.
//!
//! spyc never reads ssh's configuration or keys: a host is an alias handed
//! to `ssh` as given, and the connection never asks for anything
//! (`BatchMode`), so a host is reached with keys or an agent alone.
//!
//! All of it blocks, so all of it runs on a worker off the loop
//! (`app::remote_host`); nothing here touches the Model.

pub mod binaries;
pub mod bootstrap;
pub(crate) mod far_list;
pub mod ssh;
pub mod target;

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

pub use bootstrap::{Ready, Sources, connect, word};
pub use ssh::{Alive, ForwardRequest, ForwardSpec, HELPER_OPTIONS, Hosts, Link, Ssh};
pub use target::Target;

/// Where this build's binaries for a target are, for a push.
pub type SourcesOf = Arc<dyn Fn(Target) -> Result<Sources, Failure> + Send + Sync>;

/// How spyc connects a host: `ssh` as it runs it, and where this build's
/// binaries for the host's target are.
#[derive(Clone)]
pub struct Via {
    pub ssh: Ssh,
    pub sources: SourcesOf,
}

impl Via {
    /// spyc's own: `ssh` as the user runs it, and the binaries this spyc
    /// carries ([`binaries::for_target`]).
    pub fn system() -> Self {
        Self {
            ssh: Ssh::system(Ssh::this_users_control_dir()),
            sources: Arc::new(binaries::for_target),
        }
    }

    /// Connect host `name` at `alias` and ready it ([`connect`]). A host
    /// readied is kept in `hosts` with how it was connected, so a remote tab
    /// that loses it can connect it again ([`Hosts::reconnect`]).
    ///
    /// Named apart from every other `connect`: the handover guard reads a
    /// call through a type it doesn't know (`UnixStream::connect`) as a
    /// method of that name, and this one reaches a host's connect.
    pub fn connect_host(
        self,
        hosts: &'static Hosts,
        name: &str,
        alias: &str,
    ) -> Result<Ready, Failure> {
        let again = self.connector(hosts, name, alias);
        let readied = again();
        if readied.is_ok() {
            hosts.note_again(name, again);
        }
        readied
    }

    /// Keep host `name` at `alias` in `hosts` as one spyc may connect when
    /// a remote tab needs it (`[[pane.tab]] host`, `:tab @`, a restored
    /// tab), unless `hosts` knows it already.
    pub fn offer(self, hosts: &'static Hosts, name: &str, alias: &str) {
        if !hosts.knows(name) {
            hosts.note_again(name, self.connector(hosts, name, alias));
        }
    }

    /// The connect [`Hosts::reconnect`] makes again; its name is no local's
    /// (`again`), which the handover guard would read as a call of it.
    fn connector(self, hosts: &'static Hosts, name: &str, alias: &str) -> ssh::Again {
        let (host, at) = (name.to_string(), alias.to_string());
        Arc::new(move || bootstrap::connect(hosts, &self.ssh, &host, &at, &*self.sources))
    }
}

/// Why a host couldn't be readied, as the user is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The connection couldn't be made: what `ssh` said last.
    CantConnect(String),
    /// The connection went while spyc was doing `step`.
    Lost { step: &'static str, said: String },
    /// The far side runs `uname`, a target spyc ships no build for.
    NoBuild { uname: String },
    /// This spyc carries no build for the far side's target.
    NotCarried { target: Target, looked: PathBuf },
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

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CantConnect(said) => write!(f, "can't connect: {said}"),
            Self::Lost { step, said } if said.is_empty() => {
                write!(f, "the connection was lost while {step}")
            }
            Self::Lost { step, said } => {
                write!(f, "the connection was lost while {step}: {said}")
            }
            Self::NoBuild { uname } => {
                write!(f, "it runs {uname}, and spyc has no build for it")
            }
            Self::NotCarried { target, looked } => write!(
                f,
                "this spyc carries no build for {target} (looked in {})",
                looked.display()
            ),
            Self::CantWrite { dir, said } => {
                write!(f, "can't write spyc's store ({dir}): {said}")
            }
            Self::Untrusted(why) => write!(f, "spyc won't use its store there: {why}"),
            Self::CantRun { entry, said } => write!(
                f,
                "spyc's build in {entry} can't run there ({said}): is it mounted noexec?"
            ),
            Self::NotThisBuild { entry, said } => {
                write!(f, "{entry} says it is another build ({said})")
            }
            Self::Other(said) => f.write_str(said),
        }
    }
}
