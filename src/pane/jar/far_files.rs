//! A remote agent tab's files on its host (#2182, slice 6): what spyc reads
//! from the far side and what it puts there, all through the host's one ssh
//! connection ([`super::Link`]), never a local path. Not built yet: each
//! call says so.

use std::fmt::Debug;
use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError};

use super::Link;

/// The most of a far file read whole.
pub const MAX_READ_BYTES: u64 = 64 * 1024 * 1024;
/// How much of a far session file a new [`FarTail`] reads before it follows.
pub const MAX_TAIL_BYTES: u64 = 16 * 1024 * 1024;
/// The longest line a [`FarTail`] hands on.
pub const MAX_LINE_BYTES: usize = 256 * 1024;

/// How spyc runs a one-line `sh` script on a host.
pub trait Shell: Send + Sync + Debug {
    /// Run `script` there, `input` on its standard input.
    fn sh(&self, script: &str, input: &[u8], cap: u64) -> anyhow::Result<Vec<u8>>;
    /// The command that runs `script` there.
    fn command(&self, script: &str) -> anyhow::Result<Command>;
}

impl Shell for Link {
    fn sh(&self, _script: &str, _input: &[u8], _cap: u64) -> anyhow::Result<Vec<u8>> {
        anyhow::bail!("far files aren't built")
    }

    fn command(&self, _script: &str) -> anyhow::Result<Command> {
        anyhow::bail!("far files aren't built")
    }
}

static CONNECTED: Mutex<Vec<(String, Arc<dyn Shell>)>> = Mutex::new(Vec::new());

/// How spyc reaches `host` now.
pub fn connected(host: &str) -> Option<Arc<dyn Shell>> {
    CONNECTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(name, _)| name == host)
        .map(|(_, shell)| Arc::clone(shell))
}

/// Put `bytes` in the far xfer directory.
pub fn push(_far: &dyn Shell, _id: &str, _name: &str, _bytes: &[u8]) -> anyhow::Result<String> {
    anyhow::bail!("far files aren't built")
}

/// The far file at `path`.
pub fn read(_far: &dyn Shell, _path: &str, _cap: u64) -> anyhow::Result<Vec<u8>> {
    anyhow::bail!("far files aren't built")
}

/// The far side's homes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Homes {
    pub home: String,
    pub claude: String,
    pub codex: String,
}

impl Homes {
    /// The homes a tab's own environment changes.
    #[must_use]
    pub fn for_tab(self, _env: &[(String, String)]) -> Self {
        self
    }
}

/// What a far `printf` of the homes says.
pub fn parse_homes(_out: &str) -> anyhow::Result<Homes> {
    anyhow::bail!("far files aren't built")
}

/// The far side's homes.
pub fn homes(_far: &dyn Shell) -> anyhow::Result<Homes> {
    anyhow::bail!("far files aren't built")
}

/// The newest far file in `dir` ending `suffix`.
pub fn newest(_far: &dyn Shell, _dir: &str, _suffix: &str) -> anyhow::Result<Option<String>> {
    anyhow::bail!("far files aren't built")
}

/// The far Claude Code transcript of a tab in `cwd`.
pub fn claude_transcript(
    _far: &dyn Shell,
    _claude_home: &str,
    _cwd: &str,
    _session: Option<&str>,
) -> anyhow::Result<Option<String>> {
    anyhow::bail!("far files aren't built")
}

/// `path` as the tab receives it.
pub fn typed_path(path: &str, _bracketed: bool) -> anyhow::Result<Vec<u8>> {
    Ok(path.as_bytes().to_vec())
}

/// How a far follower stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TailState {
    Following,
    Stale(String),
    Ended,
}

/// A far follower.
#[derive(Debug)]
pub struct FarTail;

impl FarTail {
    /// Follow the far file at `path`.
    pub fn follow(
        _far: &dyn Shell,
        _path: &str,
        _line: impl FnMut(&[u8]) + Send + 'static,
        _wake: impl Fn() + Send + 'static,
    ) -> anyhow::Result<Self> {
        anyhow::bail!("far files aren't built")
    }

    /// How it stands.
    pub fn state(&self) -> TailState {
        TailState::Ended
    }

    /// Where in the far file the next byte read comes from.
    pub fn offset(&self) -> u64 {
        0
    }
}

#[cfg(test)]
#[path = "far_files_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "far_files_ssh_tests.rs"]
mod ssh_tests;
