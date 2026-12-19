//! The bootstrap of a remote host. This build has none.

use std::path::PathBuf;

use super::ssh::{Hosts, Ssh};
use super::{Failure, Target};

/// This build's binaries for a target, and the build its `spyc-jar` says
/// it is.
#[derive(Debug, Clone)]
pub struct Sources {
    pub jar: PathBuf,
    pub spyc: PathBuf,
    pub build: (String, String),
}

/// A host readied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub target: Target,
    pub runtime: String,
    pub state: String,
    pub entry: String,
    pub pushed: bool,
}

/// This build connects to no remote host.
pub fn connect(
    _hosts: &Hosts,
    _ssh: &Ssh,
    _name: &str,
    _alias: &str,
    _sources: &(dyn Fn(Target) -> Result<Sources, Failure> + Sync),
) -> Result<Ready, Failure> {
    Err(Failure::CantConnect(
        "this build doesn't connect to remote hosts".into(),
    ))
}
