//! A purge lets the graveyard's copy go only once the trash's is on its disk (#2749). In a
//! trash of the test's own; Linux has `purge_trash`.

use super::*;
use crate::app::graveyard_ops::run_graveyard_op;
use crate::fs::atomic::{Step, fail_a_sync_after, steps_of};
use crate::fs::trash::stand_in;
use crate::state::graveyard::Graveyard;

/// What came of a purge.
struct Purged {
    said: String,
    steps: Vec<Step>,
    /// How many entries the graveyard has.
    stay: usize,
    /// The trash has it.
    in_trash: bool,
    /// One of its syncs was made to fail.
    failed: bool,
}

/// Purge a folder by `keys`, `n` syncs of it going well and the next one not.
fn purged(keys: &str, n: usize) -> Purged {
    let tmp = tempfile::tempdir().unwrap();
    let (folder, trash) = (tmp.path().join("folder"), tmp.path().join("Trash"));
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::fs::write(folder.join("sub/b.txt"), "beta").unwrap();
    std::os::unix::fs::symlink("nowhere", folder.join("link")).unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        Graveyard::write_entry(&folder).unwrap();
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.toggle_graveyard_view();
        let mut effects = Vec::new();
        for c in keys.chars() {
            effects.extend(app.handle_key(key(c)).unwrap());
        }
        let [Effect::Graveyard(_)] = &effects[..] else {
            panic!("{keys}: {effects:?}");
        };
        let Some(Effect::Graveyard(op)) = effects.pop() else {
            unreachable!("matched above");
        };
        let mut done = None;
        fail_a_sync_after(Some(n));
        let steps = steps_of(|| {
            done = Some(stand_in::with(&trash, || run_graveyard_op(op)));
        });
        let failed = fail_a_sync_after(None).is_none();
        app.file_graveyard_outcome(done.unwrap());
        app.apply_graveyard_outcomes();
        let said = app.flash_text().unwrap_or("nothing").to_string();
        let there = std::fs::read_to_string(trash.join("files/folder/sub/b.txt"));
        let in_trash = there.is_ok_and(|text| text == "beta");
        let stay = Graveyard::load().entries.len();
        assert!(in_trash || stay == 1, "{keys}, {n}: it is lost: {said}");
        Purged {
            said,
            steps,
            stay,
            in_trash,
            failed,
        }
    })
}

#[test]
fn a_purge_whose_flush_fails_keeps_the_entry_and_says_so() {
    for keys in ["x", "dd", "Zy"] {
        let mut failures = 0;
        for n in 0.. {
            let done = purged(keys, n);
            let how = format!("{keys}, {n}: {}", done.said);
            if !done.failed {
                assert_eq!(done.stay, 0, "{how}");
                break;
            }
            failures += 1;
            assert_eq!(done.stay, 1, "{how}");
            let why = if done.in_trash {
                "may not be on the disk yet"
            } else {
                "can't be flushed"
            };
            assert!(
                done.said.contains(why),
                "in the trash {}: {how}",
                done.in_trash
            );
        }
        assert!(
            failures >= 2,
            "{keys}: before the trash has it and after: {failures}"
        );
    }
}

/// Its bytes are handed to the disk before it goes to the trash, as what macOS keeps there
/// may be closed to spyc, and the disk is told to keep them once it is there.
#[test]
fn a_purge_flushes_the_disk_once_the_trash_has_it() {
    let Purged {
        said, steps, stay, ..
    } = purged("x", usize::MAX);
    assert_eq!(stay, 0, "{said}");
    let into_the_trash = steps.iter().rposition(|step| *step == Step::Renamed);
    let (before, after) = steps.split_at(into_the_trash.expect("premise: it was moved"));
    assert!(before.contains(&Step::FileSynced), "{steps:?}");
    assert_eq!(after.last(), Some(&Step::DiskSynced), "{steps:?}");
}
