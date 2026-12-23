//! The trim a save runs leaves alone a session file this build can't read: one
//! a newer spyc saved, or one that doesn't parse. Neither counts towards the
//! [`MAX_SESSIONS`] it keeps.

use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use super::*;

/// A session a newer spyc saved: a detached session with two running tabs,
/// each in a jar, as that spyc wrote it, with its paths made up.
const NEWER: &str = include_str!("../../../tests/fixtures/session-newer-spyc.json");

const BASE: u64 = 1_700_000_000;

fn sessions(root: &Path) -> PathBuf {
    root.join("sessions")
}

fn set_written(path: &Path, secs: u64) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .expect("the session file opens")
        .set_modified(UNIX_EPOCH + Duration::from_secs(secs))
        .expect("its write time is set");
}

/// Write `text` as session `id`, last written at `secs`.
fn put(root: &Path, id: u64, text: &str, secs: u64) -> PathBuf {
    let dir = sessions(root);
    std::fs::create_dir_all(&dir).expect("the sessions dir");
    let path = dir.join(format!("{id}.json"));
    std::fs::write(&path, text).expect("written");
    set_written(&path, secs);
    path
}

/// The newer spyc's session with its id changed to `id`, as its other saves.
fn newer_with_id(id: u64) -> String {
    let mut value: serde_json::Value = serde_json::from_str(NEWER).expect("the fixture is JSON");
    value["id"] = serde_json::json!(id);
    serde_json::to_string_pretty(&value).expect("serializes")
}

/// This build's save of session `id`, last written at `secs`.
fn save_at(root: &Path, id: u64, secs: u64) {
    let session = Manifest::one_project(id, secs, &format!("S{id}"), "/w/proj", Vec::new());
    save_session(&session).expect("saved");
    set_written(&sessions(root).join(format!("{id}.json")), secs);
}

fn ids_on_disk(root: &Path) -> Vec<u64> {
    let mut ids: Vec<u64> = std::fs::read_dir(sessions(root))
        .expect("the sessions dir")
        .filter_map(Result::ok)
        .filter_map(|e| e.path().file_stem()?.to_str()?.parse().ok())
        .collect();
    ids.sort_unstable();
    ids
}

/// The run this comes from: a newer spyc's detached session, then 20 newer
/// saves of that spyc, then one save of this build. The first file is the
/// oldest of 22, and this build can read only its own.
#[test]
fn a_newer_spycs_session_survives_the_trim_byte_for_byte() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        assert!(
            parse_manifest(serde_json::from_str(NEWER).expect("JSON")).is_none(),
            "premise: this build can't read the newer spyc's session"
        );
        let detached = put(tmp.path(), 1, NEWER, BASE);
        let full = MAX_SESSIONS as u64;
        for id in 2..=full + 1 {
            put(tmp.path(), id, &newer_with_id(id), BASE + id);
        }
        save_at(tmp.path(), 100, BASE + 1_000);

        assert_eq!(
            std::fs::read_to_string(&detached).ok().as_deref(),
            Some(NEWER),
            "the newer spyc's detached session was deleted or changed"
        );
        let mut all: Vec<u64> = (1..=full + 1).collect();
        all.push(100);
        assert_eq!(ids_on_disk(tmp.path()), all, "no file was deleted");
    });
}

/// A file that doesn't parse, and a newer spyc's, are both left, and neither
/// counts: past 20 of this build's saves, the trim removes its oldest.
#[test]
fn unreadable_sessions_survive_and_the_trim_still_removes_the_oldest_readable_past_20() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        let broken_text = "{\"version\": 2, \"id\": 2, \"projects\": [";
        let newer = put(tmp.path(), 1, NEWER, BASE);
        let broken = put(tmp.path(), 2, broken_text, BASE + 1);
        let full = MAX_SESSIONS as u64;
        for id in 10..=10 + full {
            save_at(tmp.path(), id, BASE + id);
        }

        assert_eq!(
            std::fs::read_to_string(&newer).ok().as_deref(),
            Some(NEWER),
            "the newer spyc's session was deleted or changed"
        );
        assert_eq!(
            std::fs::read_to_string(&broken).ok().as_deref(),
            Some(broken_text),
            "the file that doesn't parse was deleted or changed"
        );
        let mut kept: Vec<u64> = vec![1, 2];
        kept.extend(11..=10 + full);
        assert_eq!(
            ids_on_disk(tmp.path()),
            kept,
            "the oldest of this build's 21 saves, and only it, is removed"
        );
    });
}
