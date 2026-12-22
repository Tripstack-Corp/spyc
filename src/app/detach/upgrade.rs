//! What `:upgrade` goes by: the binary spyc started from and whether a
//! newer one is installed there, `spyc/upgrade`'s answer, and the arguments
//! an upgrade in place runs the new binary with. The upgrade itself is a
//! handover, in [`super`].

use super::super::App;
use super::{HANDED_OVER_BY, HANDED_OVER_SESSION};

/// The binary spyc runs from, as it was when spyc started: an install puts a
/// new file at the path, with another inode or a later modification time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryStamp {
    pub(super) path: std::path::PathBuf,
    inode: u64,
    modified: Option<std::time::SystemTime>,
}

impl BinaryStamp {
    /// The file at `path` now.
    pub fn of(path: &std::path::Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            path: path.to_path_buf(),
            inode: meta.ino(),
            modified: meta.modified().ok(),
        })
    }

    /// The binary spyc runs from, now.
    pub fn installed() -> Option<Self> {
        crate::paths::installed_spyc()
            .ok()
            .and_then(|p| Self::of(&p))
    }

    /// Whether `now` is another file than this one: a new install.
    pub fn replaced_by(&self, now: &Self) -> bool {
        self.inode != now.inode || self.modified != now.modified
    }
}

/// `:upgrade`: hand the session to the spyc installed since this one started.
pub(in crate::app) const fn cmd_upgrade(app: &mut App, _args: &str) -> Vec<super::super::Effect> {
    app.runtime.upgrade_pending = true;
    Vec::new()
}

impl App {
    /// `spyc/upgrade`, from `spyc attach`: answered before anything starts
    /// (H7), `{"upgrading": true}` with the upgrade under way, or why it
    /// won't be, which `spyc attach` says and attaches at once.
    pub(in crate::app) fn accept_upgrade(&mut self) -> crate::mcp_cmd::McpResponse {
        use crate::mcp_cmd::McpResponse;
        // A question would go unanswered: no terminal need be attached.
        let refused = self
            .upgrade_refusal()
            .or_else(|| self.unwritten_archives());
        if let Some(why) = refused {
            let said = format!("upgrade: {why}");
            self.state
                .note_event(&format!("refused spyc/upgrade: {why}"));
            self.state.flash_error(said.clone());
            return McpResponse::Error { message: said };
        }
        self.runtime.upgrade_pending = true;
        McpResponse::Ok {
            message: serde_json::json!({ "upgrading": true }).to_string(),
        }
    }

    /// Why `:upgrade` can't start now, as [`Self::upgrade`] would find: no
    /// newer spyc installed, or, outside a session jar of its own, a tab or
    /// task outside a jar, a tab whose jar is still starting, or a session
    /// with no name.
    fn upgrade_refusal(&self) -> Option<String> {
        let (newer, now) = self.newer_install();
        if !newer {
            let at = now.map_or_else(String::new, |n| format!(" at {}", n.path.display()));
            return Some(format!("no newer spyc is installed{at}"));
        }
        if self.state.session_name.is_none() {
            return Some("the session has no name".into());
        }
        if self.runtime.own_jar.is_none()
            && let Some(what) = self.unjarred()
        {
            return Some(what.said(" and would end with spyc", "; try again in a moment"));
        }
        None
    }

    /// Note the binary spyc runs from, at its start, and publish its path and
    /// how the socket thread tells whether a newer one is installed there
    /// since: it answers `spyc/behind` itself, so a loop that waits on a
    /// foreground child still answers it (#1991, B5).
    pub(in crate::app) fn note_started_from(&mut self) {
        let started = BinaryStamp::installed();
        let published = started.clone();
        let runs_from = started.as_ref().map(|s| s.path.clone());
        crate::mcp::publish_behind(runs_from, move || newer_than(published.as_ref()).0);
        self.runtime.started_from = started;
    }

    /// Whether a spyc newer than this one is installed where it runs from, and
    /// the file there now: `:upgrade`'s test, and what `spyc attach` asks.
    pub(in crate::app) fn newer_install(&self) -> (bool, Option<BinaryStamp>) {
        newer_than(self.runtime.started_from.as_ref())
    }
}

/// Whether a spyc other than `started`, the binary spyc ran from at its start,
/// is installed there now, and the file there now: `:upgrade`'s test, and
/// what `spyc attach` asks (`mcp::publish_behind`).
fn newer_than(started: Option<&BinaryStamp>) -> (bool, Option<BinaryStamp>) {
    let now = BinaryStamp::installed();
    let newer = match (started, &now) {
        (Some(then), Some(now)) => then.replaced_by(now),
        _ => false,
    };
    (newer, now)
}

/// The arguments an `:upgrade` in place runs the new binary with: this
/// spyc's, less the pid of the spyc it took the session from, which is no
/// longer holding anything (and whose number may be another's by now), and
/// the id of the save it restored: the upgrade restores the one it makes.
pub(super) fn upgrade_args(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Vec<std::ffi::OsString> {
    let handed = [HANDED_OVER_BY, HANDED_OVER_SESSION];
    let mut out = Vec::new();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        if handed.iter().any(|flag| text == *flag) {
            args.next();
        } else if !handed
            .iter()
            .any(|flag| text.starts_with(&format!("{flag}=")))
        {
            out.push(arg);
        }
    }
    out
}
