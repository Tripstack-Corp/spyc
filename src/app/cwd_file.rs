//! `--cwd-file` (#63): a quit writes the directory the file list shows, for a
//! shell wrapper to `cd` into once spyc has exited.
//!
//! The write runs where [`App::request_quit`] confirms a quit, beside the
//! session save, so every normal quit writes it and nothing else does. The
//! file holds the path alone, with no newline, and is replaced by a rename, so
//! a wrapper never reads half a path. The wrapper reads it at once, so it
//! isn't synced to disk.

use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;

use super::App;

/// How the exit summary's note of a cwd file not written starts.
pub(super) const NOT_WRITTEN: &str = "cwd not written to";

impl App {
    /// Where a confirmed quit writes the browsed directory: `--cwd-file`, else
    /// `$SPYC_CWD_FILE`, as `spyc::run` resolved it.
    pub fn set_cwd_file(&mut self, path: Option<PathBuf>) {
        self.runtime.cwd_file = path;
    }

    /// In spyc's own jar the file is the attached terminal's, whose shell waits for
    /// it, not that of the terminal the session started in. A client that doesn't
    /// say, an older one, leaves it as it was.
    pub(super) fn follow_cwd_file(&mut self) {
        let own_jar = self.runtime.own_jar.as_ref();
        if let Some(file) = own_jar.and_then(crate::pane::jar::session::OwnJar::cwd_file) {
            self.runtime.cwd_file = (!file.as_os_str().is_empty()).then_some(file);
        }
    }

    /// Write the focused column's directory, in the project in view, to the
    /// cwd file if there is one; inside an archive, the directory holding it.
    /// A failure joins the exit summary; the quit goes ahead.
    pub(super) fn write_cwd_file(&mut self) {
        let Some(target) = self.runtime.cwd_file.as_deref() else {
            return;
        };
        let dir = self.state.cur_real_dir();
        let Err(e) = crate::fs::write_atomic_unsynced(target, dir.as_os_str().as_bytes()) else {
            return;
        };
        let note = format!(
            "{NOT_WRITTEN} {} ({e:#})",
            crate::paths::display_tilde(target)
        );
        self.exit_summary = Some(match self.exit_summary.take() {
            Some(summary) => format!("{summary} · {note}"),
            None => note,
        });
    }
}
