//! The one ssh connection spyc keeps to each remote host. This build makes
//! none.

use std::ffi::OsString;
use std::path::PathBuf;

/// How the master notices a dead link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Alive {
    pub interval_secs: u32,
    pub count: u32,
}

/// How spyc runs `ssh`.
#[derive(Debug, Clone)]
pub struct Ssh {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, Option<OsString>)>,
    pub control_dir: PathBuf,
    pub alive: Alive,
}

/// Every host's master this spyc has made: none.
#[derive(Default)]
pub struct Hosts;

impl Hosts {
    /// End every master: there are none.
    pub fn end_all(&self) {}
}
