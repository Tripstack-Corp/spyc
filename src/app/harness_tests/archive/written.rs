//! What `:archive write` leaves pending, in a mount watched as the running
//! loop's are: nothing the write carried, and every edit it didn't, whenever
//! that edit was saved.

use super::*;
use crate::app::archive_ops::MaterializeThen;
use crate::app::file_ops::PagerDest;

/// `pkg.zip` mounted the way the running loop mounts one, with a wake sender
/// so that its staging folder is watched, and the column inside it.
fn watched_zip(test: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        let (wake, _woken) = std::sync::mpsc::channel();
        app.runtime.pane_wake_tx = Some(wake);
        let fx = app.request_mount(&archive, false);
        settle(&mut app, fx);
        assert!(
            app.runtime.staging_watches.contains_key(&archive),
            "the mount isn't watched"
        );
        test(&mut app, &archive);
    });
}

/// `member` handed to an editor: the path the editor gets.
fn to_editor(app: &mut App, member: &Path) -> PathBuf {
    let mut fx = app.open_member(member, MaterializeThen::Edit { in_pane: false });
    if let Some(at) = fx.iter().position(|e| matches!(e, Effect::Archive(_)))
        && let Effect::Archive(op) = fx.remove(at)
    {
        app.file_archive_outcome(run_archive_op(op));
        fx.extend(app.apply_archive_outcomes().1);
    }
    fx.iter()
        .find_map(|e| match e {
            Effect::ForegroundExec { args, .. } => args.last().map(PathBuf::from),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no editor: {:?}", app.flash_text()))
}

/// Extract `member` as reading it does, and return its staged copy.
fn staged_copy(app: &mut App, archive: &Path, member: &str) -> PathBuf {
    let at = archive.join(member);
    let fx = app.open_member(
        &at,
        MaterializeThen::OpenPager(PagerDest::Overlay { scroll: None }),
    );
    settle(app, fx);
    let staged = app.state.mounts.get(archive).unwrap().bytes_at(&at);
    let staged = staged.expect("a member");
    assert!(staged.exists(), "{member} was never extracted");
    staged
}

/// Check for changes, as each wake of the loop does, until one is noticed.
fn noticed(app: &mut App) {
    let mut patience = crate::patience::Patience::new("the wait for an edit to be noticed");
    while !app.settle_archive_edits() {
        patience.tick(|| "the edit was never noticed".to_string());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// `README.md` edited in spyc's editor, and the edit noticed.
fn edit_the_readme(app: &mut App, archive: &Path, text: &str) -> PathBuf {
    let copy = to_editor(app, &archive.join("README.md"));
    std::fs::write(&copy, text).unwrap();
    noticed(app);
    copy
}

fn remove(app: &mut App, member: PathBuf) {
    settle(
        app,
        vec![Effect::Graveyard(
            crate::app::graveyard_ops::GraveyardOp::Archive {
                paths: vec![member],
            },
        )],
    );
}

/// `:archive write` planned, and not yet run: its op.
fn planned_write(app: &mut App) -> Vec<Effect> {
    let write = app.cmd_archive("write");
    assert!(
        write
            .iter()
            .any(|e| matches!(e, Effect::Archive(ArchiveOp::Write { .. }))),
        "nothing to write: {write:?}, {:?}",
        app.flash_text()
    );
    write
}

/// `:archive write`, landed and the archive read again.
fn write_back(app: &mut App) {
    let write = planned_write(app);
    settle(app, write);
}

fn badge(app: &App, archive: &Path) -> String {
    let mount = app.state.mounts.get(archive).expect("mounted");
    mount.journal.counts().badge()
}

/// What the archive on disk holds for `member`.
fn held(archive: &Path, member: &str) -> String {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
    let mut body = String::new();
    std::io::Read::read_to_string(&mut zip.by_name(member).unwrap(), &mut body).unwrap();
    body
}

/// What the mount gives a reader of `member`'s staged copy.
fn staged(app: &App, archive: &Path, member: &str) -> Option<String> {
    let mount = app.state.mounts.get(archive).expect("mounted");
    std::fs::read_to_string(mount.bytes_at(&archive.join(member))?).ok()
}

/// Nothing is pending, by the badge, by a check for changes, and by what a
/// quit asks.
fn assert_clean(app: &mut App, archive: &Path) {
    let told = app.flash_text().map(ToString::to_string);
    assert_eq!(badge(app, archive), "", "still pending: {told:?}");
    app.scan_archive_edits();
    assert_eq!(app.dirty_mounts(), [] as [PathBuf; 0], "{told:?}");
}

// ── what the write carried ───────────────────────────────────────────────────

/// #2520: an edit spyc noticed, then wrote, came back as pending after that
/// write and after every one that followed.
#[test]
fn an_edited_member_is_clean_after_one_write() {
    watched_zip(|app, archive| {
        edit_the_readme(app, archive, "# edited\n");
        assert_eq!(badge(app, archive), "~1");
        write_back(app);
        assert_eq!(held(archive, "README.md"), "# edited\n");
        assert_clean(app, archive);
        assert!(
            app.cmd_archive("write").is_empty(),
            "a second write has something to write"
        );
    });
}

/// A member edited and renamed is written under its new name, and isn't
/// pending under either.
#[test]
fn an_edited_and_renamed_member_is_clean_after_one_write() {
    watched_zip(|app, archive| {
        edit_the_readme(app, archive, "# edited\n");
        let mount = app.state.mounts.get_mut(archive).unwrap();
        mount.journal.rename("README.md", "READ.md");
        write_back(app);
        assert_eq!(held(archive, "READ.md"), "# edited\n");
        assert_clean(app, archive);
    });
}

/// A member edited and then removed is gone: the write doesn't bring its
/// edit back as a file to add.
#[test]
fn an_edited_and_removed_member_stays_removed_after_the_write() {
    watched_zip(|app, archive| {
        edit_the_readme(app, archive, "# edited\n");
        remove(app, archive.join("README.md"));
        write_back(app);
        assert!(!member_names(archive).contains(&"README.md".to_string()));
        assert_clean(app, archive);
    });
}

/// A file copied in over a member never read, whose bytes spyc recorded
/// nothing about, is written and clean.
#[test]
fn a_file_copied_over_a_member_is_clean_after_one_write() {
    watched_zip(|app, archive| {
        let outside = archive.with_file_name("README.md");
        std::fs::write(&outside, "# from outside\n").unwrap();
        settle(
            app,
            vec![Effect::FileOp(crate::app::file_ops::FileOp::Copy {
                paths: vec![outside],
                dest: archive.to_path_buf(),
            })],
        );
        assert_eq!(badge(app, archive), "~1", "{:?}", app.flash_text());
        write_back(app);
        assert_eq!(held(archive, "README.md"), "# from outside\n");
        assert_clean(app, archive);
    });
}

// ── what the write did not carry ─────────────────────────────────────────────

/// An edit saved while the write runs is pending after it, even one of the
/// same size and modification time as the edit the write carried.
#[test]
fn an_edit_saved_while_an_earlier_edit_is_written_stays_pending() {
    for same_stat in [false, true] {
        watched_zip(|app, archive| {
            edit_the_readme(app, archive, "# the first edit\n");
            let copy = staged_copy(app, archive, "README.md");
            let before = std::fs::metadata(&copy).unwrap().modified().unwrap();
            let write = planned_write(app);
            let mut write = write.into_iter();
            let Some(Effect::Archive(op)) = write.next() else {
                panic!("no write");
            };
            let written = run_archive_op(op);
            std::fs::write(&copy, "# the later edit\n").unwrap();
            if same_stat {
                let file = std::fs::File::options().write(true).open(&copy).unwrap();
                file.set_modified(before).unwrap();
            }
            app.file_archive_outcome(written);
            let (_, reread) = app.apply_archive_outcomes();
            settle(app, reread);
            assert_eq!(held(archive, "README.md"), "# the first edit\n");
            assert_eq!(badge(app, archive), "~1", "same stat: {same_stat}");
            assert_eq!(
                staged(app, archive, "README.md").as_deref(),
                Some("# the later edit\n"),
                "same stat: {same_stat}"
            );
            assert!(
                app.flash_text().is_some_and(|f| f.contains("README.md")),
                "{:?}",
                app.flash_text()
            );
            write_back(app);
            assert_eq!(held(archive, "README.md"), "# the later edit\n");
            assert_clean(app, archive);
        });
    }
}

/// The same with no editor in it, as an agent saves: the later edit has the
/// size and time of the one the write carried, and only its bytes tell.
#[test]
fn an_agents_edit_like_the_one_being_written_stays_pending() {
    watched_zip(|app, archive| {
        let copy = staged_copy(app, archive, "README.md");
        std::fs::write(&copy, "# the first edit\n").unwrap();
        noticed(app);
        let before = std::fs::metadata(&copy).unwrap().modified().unwrap();
        for effect in planned_write(app) {
            if let Effect::Archive(op) = effect {
                app.file_archive_outcome(run_archive_op(op));
            }
        }
        std::fs::write(&copy, "# the later edit\n").unwrap();
        let file = std::fs::File::options().write(true).open(&copy).unwrap();
        file.set_modified(before).unwrap();
        let (_, reread) = app.apply_archive_outcomes();
        settle(app, reread);
        assert_eq!(held(archive, "README.md"), "# the first edit\n");
        assert_eq!(badge(app, archive), "~1", "{:?}", app.flash_text());
        assert_eq!(
            staged(app, archive, "README.md").as_deref(),
            Some("# the later edit\n")
        );
    });
}

/// A file brought in and edited again while the write runs: the archive got
/// the first bytes, and the later ones are pending.
#[test]
fn an_edit_to_an_added_file_while_it_is_written_stays_pending() {
    watched_zip(|app, archive| {
        let outside = archive.with_file_name("brought.txt");
        std::fs::write(&outside, "brought\n").unwrap();
        settle(
            app,
            vec![Effect::FileOp(crate::app::file_ops::FileOp::Copy {
                paths: vec![outside],
                dest: archive.to_path_buf(),
            })],
        );
        assert_eq!(badge(app, archive), "+1", "{:?}", app.flash_text());
        let copy = staged_copy(app, archive, "brought.txt");
        let write = planned_write(app);
        for effect in write {
            if let Effect::Archive(op) = effect {
                app.file_archive_outcome(run_archive_op(op));
            }
        }
        std::fs::write(&copy, "brought, then edited\n").unwrap();
        let (_, reread) = app.apply_archive_outcomes();
        settle(app, reread);
        assert_eq!(held(archive, "brought.txt"), "brought\n");
        assert_eq!(badge(app, archive), "~1", "{:?}", app.flash_text());
        assert_eq!(
            staged(app, archive, "brought.txt").as_deref(),
            Some("brought, then edited\n")
        );
    });
}

/// An editor still open when the archive was written saves again: that edit
/// is pending too, whether or not it had saved before the write.
#[test]
fn an_editor_left_open_across_a_write_saves_a_pending_edit() {
    for saved_before in [true, false] {
        watched_zip(|app, archive| {
            let copy = if saved_before {
                edit_the_readme(app, archive, "# edited\n")
            } else {
                to_editor(app, &archive.join("README.md"))
            };
            remove(app, archive.join("src/main.rs"));
            write_back(app);
            assert_clean(app, archive);
            std::fs::write(&copy, "# saved after the write\n").unwrap();
            noticed(app);
            assert_eq!(badge(app, archive), "~1", "saved before: {saved_before}");
            write_back(app);
            assert_eq!(held(archive, "README.md"), "# saved after the write\n");
            assert_clean(app, archive);
        });
    }
}

/// An editor still open when the archive was written that saves the bytes the
/// archive has leaves nothing pending.
#[test]
fn an_editor_left_open_across_a_write_that_saves_no_change_leaves_nothing_pending() {
    for saved_before in [true, false] {
        watched_zip(|app, archive| {
            let copy = if saved_before {
                edit_the_readme(app, archive, "# edited\n")
            } else {
                to_editor(app, &archive.join("README.md"))
            };
            remove(app, archive.join("src/main.rs"));
            write_back(app);
            let had = std::fs::read(&copy).unwrap();
            let file = std::fs::File::options().write(true).open(&copy).unwrap();
            file.set_modified(std::time::SystemTime::UNIX_EPOCH)
                .unwrap();
            assert_eq!(std::fs::read(&copy).unwrap(), had);
            app.settle_archive_edits();
            assert_clean(app, archive);
        });
    }
}

/// The same, the member renamed by that write: the save goes to the member
/// under its new name.
#[test]
fn an_editor_left_open_across_a_renaming_write_saves_to_the_new_name() {
    watched_zip(|app, archive| {
        let copy = to_editor(app, &archive.join("README.md"));
        let mount = app.state.mounts.get_mut(archive).unwrap();
        mount.journal.rename("README.md", "READ.md");
        write_back(app);
        std::fs::write(&copy, "# saved after the write\n").unwrap();
        noticed(app);
        assert_eq!(badge(app, archive), "~1");
        assert_eq!(
            staged(app, archive, "READ.md").as_deref(),
            Some("# saved after the write\n")
        );
    });
}

/// An editor that saves while the archive is read again after a write, when
/// its mount is gone for the moment, keeps its copy, and the save is pending
/// once the archive is back. Another archive is mounted, so the check for
/// changes that each wake does looks at the copies meanwhile.
#[test]
fn an_edit_saved_while_a_write_is_read_back_is_kept() {
    watched_zip(|app, archive| {
        let other = archive.with_file_name("other.zip");
        build_zip(&other);
        let fx = app.request_mount(&other, false);
        settle(app, fx);
        app.state.chdir(archive).unwrap();
        let copy = edit_the_readme(app, archive, "# edited\n");
        for effect in planned_write(app) {
            if let Effect::Archive(op) = effect {
                app.file_archive_outcome(run_archive_op(op));
            }
        }
        let (_, reread) = app.apply_archive_outcomes();
        assert!(
            app.state.mounts.get(archive).is_none(),
            "the re-read already landed"
        );
        std::fs::write(&copy, "# saved in between\n").unwrap();
        app.settle_archive_edits();
        assert!(copy.exists(), "the open editor's copy is gone");
        settle(app, reread);
        app.settle_archive_edits();
        assert_eq!(badge(app, archive), "~1");
        assert_eq!(
            staged(app, archive, "README.md").as_deref(),
            Some("# saved in between\n")
        );
    });
}

/// An editor still open when the edits were discarded saves again: that is a
/// new edit, and pending.
#[test]
fn an_editor_left_open_across_a_discard_saves_a_pending_edit() {
    watched_zip(|app, archive| {
        let copy = edit_the_readme(app, archive, "# edited\n");
        let _ = app.cmd_archive("discard");
        assert_clean(app, archive);
        std::fs::write(&copy, "# saved after the discard\n").unwrap();
        noticed(app);
        assert_eq!(badge(app, archive), "~1");
    });
}

/// #2526: `e` on a member whose edit was discarded opens the member as the
/// archive has it, not the copy with the discarded text in it.
#[test]
fn an_edit_after_a_discard_starts_from_the_archives_text() {
    watched_zip(|app, archive| {
        edit_the_readme(app, archive, "# discarded\n");
        let _ = app.cmd_archive("discard");
        let copy = to_editor(app, &archive.join("README.md"));
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "# pkg\n");
        std::fs::write(&copy, "# edited anew\n").unwrap();
        noticed(app);
        write_back(app);
        assert_eq!(held(archive, "README.md"), "# edited anew\n");
        assert_clean(app, archive);
    });
}

/// The same after an agent changed the extracted copy since the last `e`: the
/// editor gets the agent's text, not the copy from before it.
#[test]
fn an_edit_after_an_agents_starts_from_the_agents_text() {
    watched_zip(|app, archive| {
        edit_the_readme(app, archive, "# the user's\n");
        let extracted = staged_copy(app, archive, "README.md");
        std::fs::write(&extracted, "# the agent's\n").unwrap();
        let copy = to_editor(app, &archive.join("README.md"));
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "# the agent's\n");
    });
}

/// A member still open in an editor that opens again, as with `V` and then
/// `e`, is the one file in both, with what the first saved a moment ago.
#[test]
fn a_member_open_in_an_editor_opens_again_as_the_same_file() {
    watched_zip(|app, archive| {
        let first = to_editor(app, &archive.join("README.md"));
        std::fs::write(&first, "# saved a moment ago\n").unwrap();
        let second = to_editor(app, &archive.join("README.md"));
        assert_eq!(first, second);
    });
}
