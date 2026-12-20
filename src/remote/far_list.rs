//! A directory on a remote host, listed by spyc's own build there (#2182).
//!
//! A column that browses a host asks the host's `spyc --far-list <dir>`,
//! which reads the directory as a local column does ([`Listing::read`]) and
//! prints it as one JSON object; this build reads it back ([`parse`]). Both
//! halves are this build's: spyc runs only its own build on a host, so the
//! form is never another version's.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use crate::fs::{EntryKind, Listing};

/// The flag the far spyc lists a directory with.
pub const FLAG: &str = "--far-list";

/// One entry of a far directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FarEntry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    /// Seconds since the epoch.
    pub mtime: u64,
}

impl FarEntry {
    pub fn modified(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(self.mtime)
    }
}

/// A far directory: its path there, with links and `..` resolved, and its
/// entries, `truncated` past [`crate::fs::listing::MAX_ENTRIES`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FarListing {
    pub dir: String,
    pub truncated: bool,
    pub entries: Vec<FarEntry>,
}

#[derive(Serialize, Deserialize)]
struct Wire {
    dir: String,
    truncated: bool,
    entries: Vec<WireEntry>,
}

#[derive(Serialize, Deserialize)]
struct WireEntry {
    n: String,
    k: char,
    s: u64,
    m: u64,
}

const fn kind_char(kind: EntryKind) -> char {
    match kind {
        EntryKind::Dir => 'd',
        EntryKind::Executable => 'x',
        EntryKind::File => 'f',
        EntryKind::Symlink => 'l',
        EntryKind::Other => 'o',
    }
}

const fn char_kind(c: char) -> EntryKind {
    match c {
        'd' => EntryKind::Dir,
        'x' => EntryKind::Executable,
        'f' => EntryKind::File,
        'l' => EntryKind::Symlink,
        _ => EntryKind::Other,
    }
}

/// `spyc --far-list DIR`: print DIR's listing. A relative DIR is under the
/// cwd, which is the far home when ssh runs it.
pub fn print(dir: &Path) -> anyhow::Result<()> {
    use std::io::Write as _;
    let json = listing_json(dir)?;
    let mut out = std::io::stdout().lock();
    out.write_all(json.as_bytes()).context("write the listing")?;
    out.flush().context("write the listing")
}

/// DIR's listing as [`parse`] reads it.
pub fn listing_json(dir: &Path) -> anyhow::Result<String> {
    let dir = std::fs::canonicalize(dir).with_context(|| format!("resolving {}", dir.display()))?;
    let listing = Listing::read(&dir)?;
    let wire = Wire {
        dir: dir.to_string_lossy().into_owned(),
        truncated: listing.truncated,
        entries: listing
            .entries
            .iter()
            .map(|e| WireEntry {
                n: e.name.clone(),
                k: kind_char(e.kind),
                s: e.size,
                m: e.mtime.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
            })
            .collect(),
    };
    serde_json::to_string(&wire).context("the listing as JSON")
}

/// What the far `spyc --far-list` printed.
pub fn parse(out: &[u8]) -> anyhow::Result<FarListing> {
    let wire: Wire = serde_json::from_slice(out).context("the far listing")?;
    Ok(FarListing {
        dir: wire.dir,
        truncated: wire.truncated,
        entries: wire
            .entries
            .into_iter()
            .map(|e| FarEntry {
                name: e.n,
                kind: char_kind(e.k),
                size: e.s,
                mtime: e.m,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listing_reads_back_as_the_far_side_printed_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"twelve bytes").unwrap();
        std::fs::write(dir.path().join(".hidden"), b"").unwrap();
        let got = parse(listing_json(dir.path()).unwrap().as_bytes()).unwrap();
        let canonical = std::fs::canonicalize(dir.path()).unwrap();
        assert_eq!(got.dir, canonical.to_string_lossy());
        assert!(!got.truncated);
        let names: Vec<(&str, EntryKind)> =
            got.entries.iter().map(|e| (e.name.as_str(), e.kind)).collect();
        assert!(names.contains(&("src", EntryKind::Dir)), "{names:?}");
        assert!(names.contains(&(".hidden", EntryKind::File)), "{names:?}");
        let notes = got.entries.iter().find(|e| e.name == "notes.txt").unwrap();
        assert_eq!(notes.size, 12);
        assert!(notes.mtime > 0);
    }

    #[test]
    fn a_directory_that_isnt_there_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let err = listing_json(&dir.path().join("gone")).unwrap_err();
        assert!(format!("{err:#}").contains("gone"), "{err:#}");
    }

    #[test]
    fn what_isnt_a_listing_is_refused() {
        assert!(parse(b"bash: spyc: command not found").is_err());
    }
}
