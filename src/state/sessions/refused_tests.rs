//! A session file that is a link, or another user's, is one spyc doesn't read:
//! `spyc -r` doesn't list it, the start-up check doesn't delete it, and the
//! trim a save runs neither deletes it nor counts it.

use std::path::{Path, PathBuf};

use super::*;
use crate::fs::private::as_uid;

fn sessions(root: &Path) -> PathBuf {
    root.join("sessions")
}

/// This build's save of session `id`.
fn save(id: u64) {
    let session = Manifest::one_project(id, id, &format!("S{id}"), "/w/proj", Vec::new());
    save_session(&session).expect("saved");
}

/// A crafted session, readable as this build's, outside the sessions folder,
/// and a link to it as session `id`.
fn plant_link(root: &Path, id: u64) -> PathBuf {
    let crafted = root.join("crafted.json");
    let session = Manifest::one_project(id, id, "PLANTED", "/", Vec::new());
    std::fs::write(&crafted, serde_json::to_string(&session).unwrap()).unwrap();
    std::fs::create_dir_all(sessions(root)).unwrap();
    let link = sessions(root).join(format!("{id}.json"));
    std::os::unix::fs::symlink(&crafted, &link).unwrap();
    link
}

fn names(manifests: &[Manifest]) -> Vec<String> {
    manifests.iter().map(|m| m.name.clone()).collect()
}

#[test]
fn a_session_file_that_is_a_link_is_not_listed() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        save(2);
        plant_link(tmp.path(), 1);
        assert_eq!(
            names(&load_manifests()),
            ["S2"],
            "only this user's own file"
        );
    });
}

#[test]
fn another_users_session_file_is_not_listed_and_the_start_up_check_keeps_it() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        save(1);
        let broken = sessions(tmp.path()).join("2.json");
        std::fs::write(&broken, "{ not json").unwrap();
        let someone_else = rustix::process::getuid().as_raw() + 1;

        as_uid(someone_else, || {
            assert!(
                load_manifests().is_empty(),
                "no file of another user's is listed"
            );
            crate::state::health::check(tmp.path());
        });
        assert!(
            broken.exists(),
            "the start-up check left another user's file alone"
        );
        assert_eq!(names(&load_manifests()), ["S1"]);
    });
}

#[test]
fn the_trim_neither_deletes_nor_counts_a_session_file_that_is_a_link() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let link = plant_link(tmp.path(), 1);
        for id in 2..=(MAX_SESSIONS as u64 + 2) {
            save(id);
        }
        assert!(link.symlink_metadata().is_ok(), "the link is still there");
        let own = std::fs::read_dir(sessions(tmp.path()))
            .unwrap()
            .filter(|e| !e.as_ref().unwrap().file_type().unwrap().is_symlink())
            .count();
        assert_eq!(own, MAX_SESSIONS, "the trim kept its own {MAX_SESSIONS}");
    });
}
