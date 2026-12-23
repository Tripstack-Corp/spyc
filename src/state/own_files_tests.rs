//! A state file that is a link, or another user's, reads as an absent one, for
//! every file spyc keeps one of. It is left as it is until spyc's own next
//! write puts the user's file in its place.

use std::path::{Path, PathBuf};

use super::sessions::AgentKind;
use super::*;
use crate::fs::private::{as_uid, was_said};

/// One of spyc's state files: where it is under a state root, a write of it,
/// and what a read of it gives.
struct StateFile {
    path: fn(&Path) -> PathBuf,
    save: fn(),
    load: fn() -> String,
}

const DIR: &str = "/w/proj";
const RC: &str = "/w/proj/.spycrc.toml";

const FILES: &[StateFile] = &[
    StateFile {
        path: |root| root.join("tab_consent.json"),
        save: || tab_consent::set_consent(Path::new(RC), &[], true),
        load: || format!("{:?}", tab_consent::consent_for(Path::new(RC), &[])),
    },
    StateFile {
        path: |root| root.join("wiring.json"),
        save: || wiring_consent::set(AgentKind::Claude, Some(true)),
        load: || format!("{:?}", wiring_consent::answer(AgentKind::Claude)),
    },
    StateFile {
        path: |root| root.join("skill_prompt.json"),
        save: || skill_prompt::decline("fingerprint"),
        load: || format!("{:?}", skill_prompt::declined("fingerprint")),
    },
    StateFile {
        path: |root| root.join("marks.toml"),
        save: || {
            let mut marks = Marks::load();
            let dir = PathBuf::from(DIR);
            marks.set('a', Mark { dir, focus: None });
            marks.save().unwrap();
        },
        load: || format!("{:?}", Marks::load().get('a')),
    },
    StateFile {
        path: |_| Harpoon::disk_path(Path::new(DIR)).unwrap(),
        save: || {
            let mut harpoon = Harpoon::load(Path::new(DIR));
            harpoon.append(PathBuf::from("/w/proj/a.rs"));
            harpoon.save().unwrap();
        },
        load: || format!("{:?}", Harpoon::load(Path::new(DIR)).slots),
    },
    StateFile {
        path: |root| root.join("history"),
        save: || History::load().push("make check"),
        load: || format!("{:?}", History::load().entries()),
    },
    StateFile {
        path: |root| root.join("learned.json"),
        save: || {
            let mut learned = Learned::load();
            learned.record("goto_first", 3);
            learned.save().unwrap();
        },
        load: || format!("{:?}", Learned::load()),
    },
    StateFile {
        path: |root| root.join("frecency.json"),
        save: || Frecency::load().record(Path::new(DIR)),
        load: || format!("{:?}", Frecency::load().search("proj")),
    },
    StateFile {
        path: |root| root.join("pager_positions.json"),
        save: || pager_positions::PagerPositions::load().record(Path::new(RC), 7),
        load: || {
            let positions = pager_positions::PagerPositions::load();
            format!("{:?}", positions.get(Path::new(RC)))
        },
    },
];

/// Run `test` on each file in a state root of its own, saved by this user,
/// with its path and what a read gives when the file is absent.
fn for_each_saved(test: impl Fn(&StateFile, &Path, &str)) {
    for file in FILES {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let path = (file.path)(tmp.path());
            let absent = (file.load)();
            (file.save)();
            assert!(path.is_file(), "{} is what the save wrote", path.display());
            assert_ne!((file.load)(), absent, "{}: one's own", path.display());
            assert!(!was_said(&path), "nothing to say of one's own");
            test(file, &path, &absent);
            assert!(was_said(&path), "{} wasn't named", path.display());
            (file.save)();
            assert_ne!(
                (file.load)(),
                absent,
                "{}: spyc's own next write is read again",
                path.display()
            );
        });
    }
}

#[test]
fn another_users_state_file_reads_as_absent_and_is_left_alone() {
    let someone_else = rustix::process::getuid().as_raw() + 1;
    for_each_saved(|file, path, absent| {
        let before = std::fs::read(path).unwrap();
        let read = as_uid(someone_else, || (file.load)());
        assert_eq!(read, absent, "{} was read", path.display());
        assert_eq!(std::fs::read(path).unwrap(), before, "left as it was");
    });
}

#[test]
fn a_state_file_that_is_a_link_reads_as_absent_and_is_not_written_through() {
    for_each_saved(|file, path, absent| {
        let elsewhere = path.with_file_name("elsewhere");
        std::fs::rename(path, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, path).unwrap();
        let before = std::fs::read(&elsewhere).unwrap();
        assert_eq!((file.load)(), absent, "{} was followed", path.display());
        assert!(path.is_symlink(), "left as it was");
        (file.save)();
        assert_eq!(std::fs::read(&elsewhere).unwrap(), before);
    });
}
