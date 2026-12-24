//! An extracted copy saved at a path spyc gave out earlier and keeps no record
//! of now: the archive was written and read again since, the member was
//! discarded, or the save came as spyc extracted it. Each such save is
//! pending, or kept as spyc ends (#2591, #2575, #2546).

use super::replaced::{NAMES, entered, opened};
use super::*;
use crate::app::archive_ops::MaterializeThen;
use crate::app::file_ops::PagerDest;

pub(super) const SAVED: &str = "saved by an agent\n";
const AGAIN: &str = "and saved again\n";

/// Save `text` at `at` as an agent does: over the file, or as another file
/// moved over it.
pub(super) fn save(at: &Path, text: &str, by_rename: bool) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    if by_rename {
        let new = at.with_file_name("being-saved.tmp");
        std::fs::write(&new, text).unwrap();
        std::fs::rename(new, at).unwrap();
    } else {
        std::fs::write(at, text).unwrap();
    }
}

/// The archive `name` is entered, `b.txt` read and `a.txt` changed, and
/// `before` done to its mount; it is written and read again, its staging
/// folder watched then if `watched`. `check` gets the path `b.txt` was
/// extracted to before that.
fn after_a_write(
    name: &str,
    watched: bool,
    before: impl FnOnce(&mut App, &Path),
    check: impl FnOnce(&mut App, &Path, &Path),
) {
    entered(name, false, |app, archive, _| {
        let b = opened(app, archive, "b.txt");
        assert!(b.exists(), "premise: {name}'s b.txt was extracted");
        let a = opened(app, archive, "a.txt");
        std::fs::write(a, "changed by an agent\n").unwrap();
        app.scan_archive_edits();
        before(app, archive);
        let (wake, _woken) = std::sync::mpsc::channel();
        if watched {
            app.runtime.pane_wake_tx = Some(wake);
        }
        write_back(app);
        assert_eq!(badge(app, archive), "", "premise: {name} was written");
        let watches = &app.runtime.staging_watches;
        assert_eq!(watches.contains_key(archive), watched, "premise: {name}");
        check(app, archive, &b);
    });
}

pub(super) fn write_back(app: &mut App) {
    let write = app.cmd_archive("write");
    assert!(
        !write.is_empty(),
        "nothing to write: {:?}",
        app.flash_text()
    );
    settle(app, write);
}

pub(super) fn badge(app: &App, archive: &Path) -> String {
    let mount = app.state.mounts.get(archive).expect("mounted");
    mount.journal.counts().badge()
}

/// Check for changes as each wake of the loop does. A watch may name a save a
/// moment after it.
pub(super) fn noticed(app: &mut App, archive: &Path, how: &str) {
    let mut patience = crate::patience::Patience::new("the wait for a save to be noticed");
    while !app.settle_archive_edits() {
        assert!(
            app.runtime.staging_watches.contains_key(archive),
            "{how}: the save isn't noticed"
        );
        patience.tick(|| format!("{how}: the save was never noticed"));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// [`save`] in a folder spyc has just made, until it is noticed: the watch is on
/// a new folder only a moment after that is there.
pub(super) fn save_in_a_new_folder(app: &mut App, archive: &Path, at: &Path, how: &str) {
    let mut patience = crate::patience::Patience::new("the watch on a new folder");
    loop {
        save(at, SAVED, false);
        for _ in 0..10 {
            if app.settle_archive_edits() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            app.runtime.staging_watches.contains_key(archive),
            "{how}: the save isn't noticed"
        );
        patience.tick(|| format!("{how}: no save was noticed"));
    }
}

/// What a reader of `member` gets.
pub(super) fn text(app: &App, archive: &Path, member: &str) -> String {
    let mount = app.state.mounts.get(archive).expect("mounted");
    let at = mount.bytes_at(&archive.join(member)).expect("a member");
    std::fs::read_to_string(&at).unwrap_or_else(|e| format!("{}: {e}", at.display()))
}

fn each_way(check: impl Fn(&str, bool, &str)) {
    for name in NAMES {
        for watched in [false, true] {
            check(name, watched, &format!("{name}, watched {watched}"));
        }
    }
}

const NOTHING: fn(&mut App, &Path) = |_, _| {};

#[test]
fn a_member_open_but_unchanged_at_a_write_is_pending_when_it_is_saved_later() {
    each_way(|name, watched, how| {
        for by_rename in [false, true] {
            after_a_write(name, watched, NOTHING, |app, archive, b| {
                save(b, SAVED, by_rename);
                noticed(app, archive, how);
                assert_eq!(badge(app, archive), "~1", "{how}");
                assert_eq!(text(app, archive, "b.txt"), SAVED, "{how}");
            });
        }
    });
}

/// Another write between, that the member had no part in.
#[test]
fn a_member_read_two_writes_ago_is_pending_when_it_is_saved() {
    each_way(|name, watched, how| {
        after_a_write(name, watched, NOTHING, |app, archive, b| {
            let c = opened(app, archive, "c.txt");
            std::fs::write(c, "changed too\n").unwrap();
            noticed(app, archive, how);
            write_back(app);
            save(b, SAVED, false);
            noticed(app, archive, how);
            assert_eq!(text(app, archive, "b.txt"), SAVED, "{how}");
        });
    });
}

/// The next write takes the save, and nothing is pending after it.
#[test]
fn a_member_saved_after_a_write_is_written_by_the_next() {
    each_way(|name, watched, how| {
        after_a_write(name, watched, NOTHING, |app, archive, b| {
            save(b, SAVED, false);
            noticed(app, archive, how);
            write_back(app);
            assert_eq!(badge(app, archive), "", "{how}");
            let _ = opened(app, archive, "b.txt");
            assert_eq!(text(app, archive, "b.txt"), SAVED, "{how}");
        });
    });
}

/// A program that knows the member by its path from before the write saves it
/// there, twice: the last save is the member's, under its new name.
#[test]
fn a_member_renamed_by_a_write_is_pending_when_it_is_saved_at_its_old_path() {
    let rename: fn(&mut App, &Path) = |app, archive| {
        let mount = app.state.mounts.get_mut(archive).unwrap();
        mount.journal.rename("b.txt", "z.txt");
    };
    each_way(|name, watched, how| {
        after_a_write(name, watched, rename, |app, archive, b| {
            for saved in [SAVED, AGAIN] {
                save(b, saved, false);
                noticed(app, archive, how);
                assert_eq!(badge(app, archive), "~1", "{how}");
                assert_eq!(text(app, archive, "z.txt"), saved, "{how}");
            }
            let _ = app.cmd_archive("discard");
            app.scan_archive_edits();
            assert_eq!(badge(app, archive), "", "{how}: the discard is undone");
        });
    });
}

/// Renamed again by a second write: a program that knows its first path still
/// saves the same member.
#[test]
fn a_member_renamed_by_two_writes_is_pending_when_it_is_saved_at_its_first_path() {
    let to_z: fn(&mut App, &Path) = |app, archive| {
        let mount = app.state.mounts.get_mut(archive).unwrap();
        mount.journal.rename("b.txt", "z.txt");
    };
    each_way(|name, watched, how| {
        after_a_write(name, watched, to_z, |app, archive, b| {
            let mount = app.state.mounts.get_mut(archive).unwrap();
            mount.journal.rename("z.txt", "y.txt");
            write_back(app);
            save(b, SAVED, false);
            noticed(app, archive, how);
            assert_eq!(badge(app, archive), "~1", "{how}");
            assert_eq!(text(app, archive, "y.txt"), SAVED, "{how}");
        });
    });
}

/// Saved at the path a write before took from it, once the next write has
/// planned what it takes.
#[test]
fn a_member_saved_at_its_old_path_while_a_later_write_runs_is_pending() {
    let rename: fn(&mut App, &Path) = |app, archive| {
        let mount = app.state.mounts.get_mut(archive).unwrap();
        mount.journal.rename("b.txt", "z.txt");
    };
    each_way(|name, watched, how| {
        after_a_write(name, watched, rename, |app, archive, b| {
            let c = opened(app, archive, "c.txt");
            save(&c, "changed too\n", false);
            noticed(app, archive, how);
            let write = app.cmd_archive("write");
            save(b, SAVED, false);
            settle(app, write);
            assert_eq!(badge(app, archive), "~1", "{how}: {:?}", app.flash_text());
            assert_eq!(text(app, archive, "z.txt"), SAVED, "{how}");
        });
    });
}

/// A file copied over a member that was never extracted is the first copy of it
/// there is, and an agent can know that one's path too.
#[test]
fn a_member_copied_over_is_pending_when_it_is_saved_after_the_write() {
    each_way(|name, watched, how| {
        for renamed in [false, true] {
            let copied = |app: &mut App, archive: &Path| {
                let new = archive.with_file_name("c.txt");
                std::fs::write(&new, "copied in\n").unwrap();
                let op = crate::app::file_ops::FileOp::Copy {
                    paths: vec![new],
                    dest: archive.to_path_buf(),
                };
                settle(app, vec![Effect::FileOp(op)]);
                let mount = app.state.mounts.get_mut(archive).unwrap();
                if renamed {
                    mount.journal.rename("c.txt", "k.txt");
                }
            };
            let now = if renamed { "k.txt" } else { "c.txt" };
            after_a_write(name, watched, copied, |app, archive, b| {
                save(&b.with_file_name("c.txt"), SAVED, false);
                noticed(app, archive, how);
                assert_eq!(badge(app, archive), "~1", "{how}, renamed {renamed}");
                assert_eq!(text(app, archive, now), SAVED, "{how}, renamed {renamed}");
            });
        }
    });
}

/// `R` on a member an agent still has open, and it saves it before the write:
/// that is a file to add once the member is gone, and spyc says so. What was
/// saved before the `R` goes with the member.
#[test]
fn a_member_saved_between_its_removal_and_the_write_is_a_file_to_add() {
    each_way(|name, watched, how| {
        for after in [false, true] {
            after_a_write(name, watched, NOTHING, |app, archive, _| {
                let b = opened(app, archive, "b.txt");
                if !after {
                    save(&b, SAVED, false);
                    if watched {
                        noticed(app, archive, how);
                    }
                }
                let paths = vec![archive.join("b.txt")];
                let op = crate::app::graveyard_ops::GraveyardOp::Archive { paths };
                settle(app, vec![Effect::Graveyard(op)]);
                if after {
                    save(&b, SAVED, false);
                    noticed(app, archive, how);
                }
                write_back(app);
                let said = app.flash_text().unwrap_or_default().to_string();
                if after {
                    assert_eq!(badge(app, archive), "+1", "{how}: {said}");
                    assert_eq!(text(app, archive, "b.txt"), SAVED, "{how}");
                    assert!(said.contains("b.txt"), "{how}: nothing said: {said}");
                } else {
                    assert_eq!(badge(app, archive), "", "{how}: {said}");
                }
            });
        }
    });
}

/// `R` takes a file out that was brought in, and an agent that had it open
/// saves it again.
#[test]
fn a_file_brought_in_and_taken_out_is_a_file_to_add_when_it_is_saved_again() {
    each_way(|name, watched, how| {
        after_a_write(name, watched, NOTHING, |app, archive, b| {
            let new = archive.with_file_name("new.txt");
            std::fs::write(&new, "brought in\n").unwrap();
            let op = crate::app::file_ops::FileOp::Copy {
                paths: vec![new],
                dest: archive.to_path_buf(),
            };
            settle(app, vec![Effect::FileOp(op)]);
            let paths = vec![archive.join("new.txt")];
            let op = crate::app::graveyard_ops::GraveyardOp::Archive { paths };
            settle(app, vec![Effect::Graveyard(op)]);
            app.scan_archive_edits();
            assert_eq!(badge(app, archive), "", "premise: {how}");
            save(&b.with_file_name("new.txt"), SAVED, false);
            noticed(app, archive, how);
            assert_eq!(badge(app, archive), "+1", "{how}");
            assert_eq!(text(app, archive, "new.txt"), SAVED, "{how}");
        });
    });
}

/// The archive file itself isn't deleted or moved away with a save in it that
/// no check has come to yet.
#[test]
fn an_archive_with_a_save_not_yet_noticed_isnt_deleted_or_moved() {
    use crate::app::file_ops::FileOp;
    for name in NAMES {
        for deleted in [true, false] {
            entered(name, false, |app, archive, _| {
                let b = opened(app, archive, "b.txt");
                save(&b, SAVED, false);
                let paths = vec![archive.to_path_buf()];
                let effect = if deleted {
                    Effect::Graveyard(crate::app::graveyard_ops::GraveyardOp::Archive { paths })
                } else {
                    let dest = archive.with_file_name("elsewhere");
                    Effect::FileOp(FileOp::Move { paths, dest })
                };
                settle(app, vec![effect]);
                let said = app.flash_text().unwrap_or_default().to_string();
                assert!(archive.exists(), "{name}, deleted {deleted}: {said}");
                assert!(said.contains("unwritten changes"), "{name}: {said}");
                assert_eq!(badge(app, archive), "~1", "{name}");
            });
        }
    }
}

#[test]
fn a_member_removed_by_a_write_is_a_file_to_add_when_it_is_saved_again() {
    let remove: fn(&mut App, &Path) = |app, archive| {
        let mount = app.state.mounts.get_mut(archive).unwrap();
        mount.journal.delete("b.txt");
    };
    each_way(|name, watched, how| {
        after_a_write(name, watched, remove, |app, archive, b| {
            save(b, SAVED, false);
            noticed(app, archive, how);
            assert_eq!(badge(app, archive), "+1", "{how}");
            assert_eq!(text(app, archive, "b.txt"), SAVED, "{how}");
        });
    });
}

/// spyc ends before it has looked at the save: it is kept, and named.
#[test]
fn a_member_saved_after_a_write_as_spyc_ends_is_kept() {
    each_way(|name, watched, how| {
        after_a_write(name, watched, NOTHING, |app, archive, b| {
            app.quit_command();
            assert!(app.state.should_quit, "premise: it quits at once");
            save(b, SAVED, false);
            app.run_teardown();
            let archives = archive.with_file_name("state").join("archives");
            let mut kept = std::fs::read_dir(archives)
                .unwrap()
                .map(|e| e.unwrap().path());
            let folder = kept
                .next()
                .unwrap_or_else(|| panic!("{how}: nothing is kept"));
            let copy = std::fs::read_to_string(folder.join("files/b.txt"));
            assert_eq!(copy.unwrap(), SAVED, "{how}");
            let list = std::fs::read_to_string(folder.join("changes.txt")).unwrap();
            assert!(list.contains("changed b.txt\n"), "{how}: {list}");
        });
    });
}

/// #2546, 1: an agent goes on saving a member whose changes were discarded.
#[test]
fn a_member_saved_again_after_a_discard_is_pending() {
    each_way(|name, watched, how| {
        after_a_write(name, watched, NOTHING, |app, archive, _| {
            let b = opened(app, archive, "b.txt");
            save(&b, SAVED, false);
            noticed(app, archive, how);
            let _ = app.cmd_archive("discard");
            app.scan_archive_edits();
            assert_eq!(badge(app, archive), "", "premise: {how}");
            save(&b, AGAIN, false);
            noticed(app, archive, how);
            assert_eq!(badge(app, archive), "~1", "{how}");
            assert_eq!(text(app, archive, "b.txt"), AGAIN, "{how}");
        });
    });
}

// ── as spyc extracts a member (#2575) ────────────────────────────────────────

/// The extraction that opening `b.txt` asks for, not yet run.
fn extraction(app: &mut App, archive: &Path) -> ArchiveOp {
    let then = MaterializeThen::OpenPager(PagerDest::Overlay { scroll: None });
    let fx = app.open_member(&archive.join("b.txt"), then);
    let op = fx.into_iter().find_map(|e| match e {
        Effect::Archive(op) => Some(op),
        _ => None,
    });
    op.expect("an extraction")
}

fn land(app: &mut App, outcome: ArchiveOutcome) {
    app.file_archive_outcome(outcome);
    let _ = app.apply_archive_outcomes();
}

fn extracted_to(app: &App, archive: &Path) -> PathBuf {
    let mount = app.state.mounts.get(archive).expect("mounted");
    mount.bytes_at(&archive.join("b.txt")).unwrap()
}

/// A save after the member is extracted and before the loop hears so.
#[test]
fn a_member_saved_before_its_extraction_lands_is_pending() {
    for name in ["pkg.zip", "pkg.tar"] {
        entered(name, false, |app, archive, _| {
            let op = extraction(app, archive);
            let landed = run_archive_op(op);
            save(&extracted_to(app, archive), SAVED, false);
            land(app, landed);
            app.settle_archive_edits();
            assert_eq!(badge(app, archive), "~1", "{name}: taken for spyc's own");
            assert_eq!(text(app, archive, "b.txt"), SAVED, "{name}");
        });
    }
}

/// A save before spyc puts the member there isn't overwritten.
#[test]
fn a_member_saved_before_it_is_extracted_is_pending() {
    for name in ["pkg.zip", "pkg.tar"] {
        entered(name, false, |app, archive, _| {
            let op = extraction(app, archive);
            save(&extracted_to(app, archive), SAVED, false);
            let landed = run_archive_op(op);
            land(app, landed);
            app.settle_archive_edits();
            assert_eq!(badge(app, archive), "~1", "{name}: taken for spyc's own");
            assert_eq!(text(app, archive, "b.txt"), SAVED, "{name}");
        });
    }
}

/// The member is read from the archive, and saved in the moment before spyc
/// puts that in place.
#[test]
fn a_save_in_the_moment_a_member_is_put_in_place_stays() {
    for name in ["pkg.zip", "pkg.tar"] {
        entered(name, false, |app, archive, _| {
            let op = extraction(app, archive);
            let at = extracted_to(app, archive);
            crate::archive::read::once_unpacked(move || save(&at, SAVED, false));
            let landed = run_archive_op(op);
            land(app, landed);
            app.settle_archive_edits();
            assert_eq!(text(app, archive, "b.txt"), SAVED, "{name}: overwritten");
            assert_eq!(badge(app, archive), "~1", "{name}: taken for spyc's own");
        });
    }
}

/// Asked for twice before either lands, in either order, it is no edit.
#[test]
fn a_member_extracted_twice_at_once_is_no_edit() {
    for first_lands_first in [true, false] {
        entered("pkg.zip", false, |app, archive, _| {
            let both = [extraction(app, archive), extraction(app, archive)];
            let mut both = both.map(run_archive_op);
            if !first_lands_first {
                both.reverse();
            }
            for outcome in both {
                land(app, outcome);
                app.settle_archive_edits();
                assert_eq!(badge(app, archive), "", "{first_lands_first}");
            }
            save(&extracted_to(app, archive), SAVED, false);
            app.settle_archive_edits();
            assert_eq!(badge(app, archive), "~1", "{first_lands_first}");
        });
    }
}

/// Two extractions of one member are asked for at once, and an agent saves it
/// once the first has landed: the second doesn't make the save spyc's own.
#[test]
fn a_member_saved_between_two_extractions_of_it_is_pending() {
    entered("pkg.zip", false, |app, archive, _| {
        let (one, two) = (extraction(app, archive), extraction(app, archive));
        let landed = run_archive_op(one);
        land(app, landed);
        save(&extracted_to(app, archive), SAVED, false);
        let landed = run_archive_op(two);
        land(app, landed);
        app.settle_archive_edits();
        assert_eq!(badge(app, archive), "~1");
    });
}
