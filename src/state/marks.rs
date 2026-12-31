//! Named-directory marks, vi-style (`ma`, `'a`).
//!
//! A mark remembers:
//!   - The directory that was current when the mark was set.
//!   - Optionally the file the cursor was on, so jumping back lands on
//!     the same entry rather than the top of the listing.
//!
//! A mark on another host holds the folder as a column does
//! (`crate::remote::far_path`): the host's name and the path there, under a place
//! that is no folder here. A spyc that knows no such mark reads and writes it as
//! any other, and finds nothing at it.
//!
//! Persisted to `$XDG_STATE_HOME/spyc/marks.toml` (or
//! `$HOME/.local/state/spyc/marks.toml`) so marks survive restarts.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mark {
    pub dir: PathBuf,
    #[serde(default)]
    pub focus: Option<PathBuf>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Marks {
    // TOML only supports string keys, so we store single-char names as
    // one-char strings. The public API stays typed as `char`.
    #[serde(default)]
    pub entries: BTreeMap<String, Mark>,
}

impl Marks {
    pub fn get(&self, letter: char) -> Option<&Mark> {
        self.entries.get(&letter.to_string())
    }

    pub fn set(&mut self, letter: char, mark: Mark) {
        self.entries.insert(letter.to_string(), mark);
    }

    /// Where the marks file lives on disk (may return None on exotic
    /// systems with no $HOME or $XDG_STATE_HOME).
    pub fn disk_path() -> Option<PathBuf> {
        state_dir().map(|d| d.join("marks.toml"))
    }

    /// Best-effort load. Missing or malformed files silently yield empty.
    pub fn load() -> Self {
        let Some(path) = Self::disk_path() else {
            return Self::default();
        };
        let Ok(text) = crate::state::private::read_to_string(&path) else {
            return Self::default();
        };
        toml::from_str(&text).unwrap_or_default()
    }

    /// Serialize and write the marks file. Creates the parent directory if
    /// needed, then writes atomically (temp file + rename) so a crash mid-write
    /// can't truncate the existing marks file to nothing. Nor does a path that
    /// isn't text, which the file can't hold: that is an error.
    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::disk_path() else {
            return Ok(());
        };
        let text = toml::to_string(self).map_err(std::io::Error::other)?;
        crate::state::private::write(&path, text.as_bytes())
    }
}

fn state_dir() -> Option<PathBuf> {
    crate::state::state_root()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn roundtrip_toml() {
        let mut m = Marks::default();
        m.set(
            'a',
            Mark {
                dir: PathBuf::from("/tmp/x"),
                focus: Some(PathBuf::from("/tmp/x/foo.rs")),
            },
        );
        m.set(
            'b',
            Mark {
                dir: PathBuf::from("/tmp/y"),
                focus: None,
            },
        );
        let text = toml::to_string(&m).unwrap();
        let parsed: Marks = toml::from_str(&text).unwrap();
        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(parsed.get('a').unwrap().dir, PathBuf::from("/tmp/x"));
        assert_eq!(
            parsed.get('a').unwrap().focus.as_deref(),
            Some(std::path::Path::new("/tmp/x/foo.rs"))
        );
        assert!(parsed.get('b').unwrap().focus.is_none());
    }

    /// Marks that can't be written leave the file as it is.
    #[test]
    fn a_save_that_cant_be_written_empties_nothing() {
        use std::os::unix::ffi::OsStringExt as _;
        let tmp = tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mark = |dir: PathBuf| Mark { dir, focus: None };
            let mut m = Marks::default();
            m.set('a', mark("/tmp/x".into()));
            m.save().unwrap();
            let odd = std::ffi::OsString::from_vec(b"/tmp/caf\xe9".to_vec());
            m.set('b', mark(odd.into()));
            assert!(m.save().is_err());
            assert!(Marks::load().get('a').is_some());
        });
    }

    #[test]
    fn load_returns_empty_on_missing_file() {
        // Point state_root at an empty tempdir; no file there yet.
        let tmp = tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let m = Marks::load();
            assert!(m.entries.is_empty());
        });
    }
}
