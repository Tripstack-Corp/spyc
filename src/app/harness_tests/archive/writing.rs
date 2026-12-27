//! Writing changes back into the container, from inside the mount or from
//! the directory it sits in.

use super::*;

// ── writing back ─────────────────────────────────────────────────────────

/// The whole delete-then-write story: `R` marks a member, the archive on disk is
/// untouched until `:archive write`, and afterwards the member is gone.
#[test]
fn deleting_a_member_then_writing_removes_it_from_the_archive() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &tmp.path().join("staging"));
        let before = std::fs::read(&archive).unwrap();

        // Mark `README.md` (the row after `src/`) for removal.
        app.apply(&Action::Down(1)).unwrap();
        let fx = app.apply(&Action::RemovePrompt(None)).unwrap();
        // The remove prompt confirms first; answer it.
        let fx = if fx.is_empty() {
            app.handle_remove_confirm_key(crossterm::event::KeyEvent::new(
                KeyCode::Char('y'),
                KeyModifiers::empty(),
            ))
        } else {
            fx
        };
        settle(&mut app, fx);

        assert_eq!(
            std::fs::read(&archive).unwrap(),
            before,
            "nothing is written until asked"
        );
        assert!(
            !app.state
                .cur()
                .rows
                .iter()
                .any(|r| r.display.contains("README")),
            "but the row is gone from the listing"
        );
        assert!(app.mount_is_dirty(&archive), "and the mount reads as dirty");

        let fx = app.cmd_archive("write");
        settle(&mut app, fx);

        assert_eq!(member_names(&archive), ["src/deep/mod.rs", "src/main.rs"]);
        assert!(!app.mount_is_dirty(&archive), "clean again after the write");
    });
}

/// Discarding throws the pending change away and leaves the archive alone.
#[test]
fn discarding_pending_changes_restores_the_listing() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &tmp.path().join("staging"));
        let before = std::fs::read(&archive).unwrap();

        if let Some(mount) = app.state.mounts.get_mut(&archive) {
            mount.journal.delete("README.md");
        }
        app.state.refresh_listing();
        assert!(app.mount_is_dirty(&archive));

        let fx = app.cmd_archive("discard");
        settle(&mut app, fx);

        assert!(!app.mount_is_dirty(&archive), "the change is gone");
        assert_eq!(std::fs::read(&archive).unwrap(), before);
        assert!(
            app.state
                .cur()
                .rows
                .iter()
                .any(|r| r.display.contains("README")),
            "and the member is back in the listing"
        );
    });
}

/// Unmounting an archive with unwritten changes asks before dropping them.
#[test]
fn unmounting_a_changed_archive_offers_to_write_it_first() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let _cwd = CwdGuard;
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &tmp.path().join("staging"));
        if let Some(mount) = app.state.mounts.get_mut(&archive) {
            mount.journal.delete("README.md");
        }

        let fx = app.cmd_archive("unmount");
        assert!(
            fx.is_empty(),
            "nothing happens until the question is answered"
        );
        assert!(
            matches!(app.state.mode, Mode::Prompting(_)),
            "the prompt is up"
        );
        assert!(app.state.mounts.contains(&archive), "still mounted");
    });
}

/// Declining that offer drops the mount and the changes deliberately.
#[test]
fn declining_the_write_unmounts_and_discards() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let _cwd = CwdGuard;
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let mut app = App::test_app(dir.clone());
        mount_inline(&mut app, &archive, &tmp.path().join("staging"));
        if let Some(mount) = app.state.mounts.get_mut(&archive) {
            mount.journal.delete("README.md");
        }
        let before = std::fs::read(&archive).unwrap();

        app.cmd_archive("unmount");
        let asked = std::mem::replace(&mut app.state.mode, Mode::Normal);
        let Mode::Prompting(crate::app::Prompt {
            kind: crate::app::PromptKind::ArchiveWriteConfirm { named, .. },
            ..
        }) = asked
        else {
            panic!("premise: it asks");
        };
        let fx = app.finish_archive_write_confirm(&archive, &named, false);
        settle(&mut app, fx);

        assert!(!app.state.mounts.contains(&archive), "the mount is gone");
        assert_eq!(
            std::fs::read(&archive).unwrap(),
            before,
            "and so is the change"
        );
        assert_eq!(app.state.cur().listing.dir, dir);
    });
}

/// **An archive that genuinely earns read-only gets it, end to end.**
///
/// The sibling test below hand-writes the demotion into the mount, so it proves
/// the refusal honours a `ReadOnly` capability but not that anything ever *sets*
/// one. Here the archive earns it: a `..` member is skipped on the way in, and a
/// repack that silently dropped it would hand the user a lossy archive with no
/// warning. The reason string is asserted as the one `assess` produces, and the
/// status bar's `ro` marker with it — a capability nothing surfaces is one the
/// user can't act on.
#[test]
fn an_archive_with_a_skipped_member_mounts_read_only_and_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        {
            let file = std::fs::File::create(&archive).unwrap();
            let mut w = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
            w.start_file("README.md", opts).unwrap();
            w.write_all(b"# pkg\n").unwrap();
            // Rejected by `index::normalize` on the way in — the member exists in
            // the container and cannot exist in the mount.
            w.start_file("../escape.txt", opts).unwrap();
            w.write_all(b"nope\n").unwrap();
            w.finish().unwrap();
        }
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &tmp.path().join("staging"));

        let mount = app.state.mounts.get(&archive).expect("mounted");
        assert!(
            !mount.capability.is_writable(),
            "a skipped member must demote the mount, got {:?}",
            mount.capability
        );
        match &mount.capability {
            crate::archive::Capability::ReadOnly(why) => assert!(
                why.contains("unsafe paths"),
                "the reason has to be the one assess derived: {why}"
            ),
            crate::archive::Capability::ReadWrite => panic!("expected ReadOnly, got ReadWrite"),
        }

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 24)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert!(
            rendered.contains("zip ro"),
            "the status bar has to show the mount is read-only"
        );

        // And the demotion is load-bearing: the write is refused.
        if let Some(mount) = app.state.mounts.get_mut(&archive) {
            mount.journal.delete("README.md");
        }
        let before = std::fs::read(&archive).unwrap();
        assert!(app.cmd_archive("write").is_empty(), "no write is attempted");
        assert_eq!(std::fs::read(&archive).unwrap(), before);
    });
}

/// A read-only archive refuses the write rather than producing a lossy one.
#[test]
fn a_read_only_mount_refuses_to_be_written() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().to_path_buf();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &tmp.path().join("staging"));
        if let Some(mount) = app.state.mounts.get_mut(&archive) {
            mount.journal.delete("README.md");
            mount.capability =
                crate::archive::Capability::ReadOnly("2 duplicate member name(s)".to_string());
        }
        let before = std::fs::read(&archive).unwrap();

        let fx = app.cmd_archive("write");
        assert!(fx.is_empty(), "no write is attempted");
        let flash = app.flash_text().unwrap_or_default();
        assert!(flash.contains("read-only"), "{flash}");
        assert_eq!(std::fs::read(&archive).unwrap(), before);
    });
}

/// Quitting with pending changes says so on the first tap, where the existing
/// double-tap confirm already gives the user somewhere to stop.
#[test]
fn quitting_with_unwritten_changes_warns_first() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().to_path_buf();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &tmp.path().join("staging"));
        if let Some(mount) = app.state.mounts.get_mut(&archive) {
            mount.journal.delete("README.md");
        }

        app.request_quit();

        assert!(!app.state.should_quit, "the first tap does not quit");
        let flash = app.flash_text().unwrap_or_default();
        assert!(flash.contains("unwritten changes"), "{flash}");
    });
}

/// #1846: in a plain spyc, `^d`'s handover drops unwritten archive changes
/// as a quit does (a saved session carries no mount), so their quit warning
/// names no `^d`, whether the handover would go ahead or be refused; in a
/// jar of its own, `^d` only frees the terminal and spyc keeps them, so it
/// names `^d`.
#[test]
fn the_quit_warning_for_unwritten_changes_names_ctrl_d_only_in_spycs_own_jar() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().to_path_buf();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &tmp.path().join("staging"));
        if let Some(mount) = app.state.mounts.get_mut(&archive) {
            mount.journal.delete("README.md");
        }
        let warned = |app: &mut App, name: Option<&str>| {
            app.state.session_name = name.map(String::from);
            app.state.quit_pending = None;
            app.request_quit();
            app.flash_text().unwrap_or_default().to_string()
        };
        let flash = warned(&mut app, Some("ANISE"));
        assert!(
            flash.contains("unwritten changes") && !flash.contains("^d"),
            "a handover would drop them: {flash}"
        );
        let flash = warned(&mut app, None);
        assert!(
            flash.contains("unwritten changes") && !flash.contains("^d"),
            "{flash}"
        );
        app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
            "ANISE",
            tmp.path().join("ANISE.sock"),
        ));
        let flash = warned(&mut app, Some("ANISE"));
        assert!(
            flash.contains("unwritten changes") && flash.contains("^d detaches"),
            "{flash}"
        );
    });
}

/// Putting an inventory item into a mount stages its bytes and records the
/// addition, so the write-back carries the yanked file's contents in.
#[test]
fn putting_an_inventory_item_into_an_archive_adds_it() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().to_path_buf();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let source = dir.join("brought.txt");
        std::fs::write(&source, b"from the inventory").unwrap();
        let mut app = App::test_app(dir);

        // Yank a real file first, then mount and put it inside.
        settle(
            &mut app,
            vec![Effect::Inventory(
                crate::app::inventory_ops::InventoryOp::Yank {
                    sources: vec![source]
                        .into_iter()
                        .map(crate::app::inventory_ops::YankSource::plain)
                        .collect(),
                },
            )],
        );
        mount_inline(&mut app, &archive, &tmp.path().join("staging"));
        let ids: Vec<String> = app.state.inventory.items().map(|i| i.id.clone()).collect();

        settle(
            &mut app,
            vec![Effect::Inventory(
                crate::app::inventory_ops::InventoryOp::Put {
                    dest_dir: archive.clone(),
                    ids,
                },
            )],
        );
        let fx = app.cmd_archive("write");
        settle(&mut app, fx);

        assert!(
            member_names(&archive).contains(&"brought.txt".to_string()),
            "{:?}",
            member_names(&archive)
        );
    });
}

/// Renaming a member inside an archive moves no bytes — it's an index edit — and
/// the write-back emits it under the new name.
#[test]
fn renaming_a_member_then_writing_moves_it() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().to_path_buf();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        let staging = tmp.path().join("staging");
        mount_inline(&mut app, &archive, &staging);

        settle(
            &mut app,
            vec![Effect::FileOp(crate::app::file_ops::FileOp::RenameEach {
                pairs: vec![(archive.join("README.md"), archive.join("READ-ME.md"))],
                is_move: true,
            })],
        );
        assert!(app.mount_is_dirty(&archive), "the rename is pending");
        assert!(
            !staging.exists()
                || std::fs::read_dir(&staging).map_or(0, std::iter::Iterator::count) == 0,
            "and nothing was extracted to do it"
        );

        let fx = app.cmd_archive("write");
        settle(&mut app, fx);

        let names = member_names(&archive);
        assert!(names.contains(&"READ-ME.md".to_string()), "{names:?}");
        assert!(!names.contains(&"README.md".to_string()), "{names:?}");
    });
}

/// Editing a member extracts it first and points the editor at that copy — the
/// row's own path has no bytes behind it.
#[test]
fn editing_a_member_opens_the_extracted_copy() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        let staging = tmp.path().join("staging");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &staging);
        app.apply(&Action::Down(1)).unwrap();

        let fx = app.apply(&Action::EnterOrEdit).unwrap();
        assert!(
            fx.iter().any(|e| matches!(
                e,
                Effect::Archive(crate::app::archive_ops::ArchiveOp::Materialize { .. })
            )),
            "the member is extracted first: {fx:?}"
        );

        // Run the extraction; the follow-up is the editor spawn.
        let mut spawned: Vec<Effect> = Vec::new();
        for effect in fx {
            let Effect::Archive(op) = effect else {
                continue;
            };
            let outcome = run_archive_op(op);
            app.file_archive_outcome(outcome);
        }
        let (_, follow) = app.apply_archive_outcomes();
        spawned.extend(follow);

        let target = spawned.iter().find_map(|e| match e {
            Effect::ForegroundExec { args, .. } => args.last().cloned(),
            _ => None,
        });
        let target = target.expect("an editor");
        assert_eq!(
            std::fs::read(&target).ok(),
            std::fs::read(staging.join("README.md")).ok(),
            "the editor opens a copy of the extracted bytes, not the member path"
        );
    });
}

/// `e` on a member hands the editor a copy in a private folder under the
/// state root that spyc holds, not the staged copy itself. What the editor
/// saves there is put back in the staged copy, and is a pending edit.
#[test]
fn an_editor_is_handed_a_private_copy_and_its_save_is_put_back() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        let staging = tmp.path().join("staging");
        build_zip(&archive);
        let mut app = App::test_app(dir.clone());
        mount_inline(&mut app, &archive, &staging);
        app.apply(&Action::Down(1)).unwrap();
        let fx = app.apply(&Action::EnterOrEdit).unwrap();
        for effect in fx {
            if let Effect::Archive(op) = effect {
                app.file_archive_outcome(run_archive_op(op));
            }
        }
        let (_, follow) = app.apply_archive_outcomes();
        let target = follow
            .iter()
            .find_map(|e| match e {
                Effect::ForegroundExec { args, .. } => args.last().map(std::path::PathBuf::from),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no editor: {:?}", app.flash_text()));
        let staged = staging.join("README.md");

        let copy = std::fs::canonicalize(&target).unwrap();
        assert!(
            copy.starts_with(dir.join("edits")) && copy != std::fs::canonicalize(&staged).unwrap(),
            "the editor is handed a copy in the state root's edits folder: {}",
            target.display()
        );
        assert_eq!(
            std::fs::read(&target).unwrap(),
            std::fs::read(&staged).unwrap(),
            "holding the member's bytes"
        );
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(
                &std::fs::metadata(&target).unwrap().permissions()
            ) & 0o777,
            0o600,
            "the copy is the user's alone, whatever the umask"
        );
        std::fs::write(&target, b"saved by the editor").unwrap();
        app.settle_archive_edits();
        assert_eq!(
            std::fs::read(&staged).unwrap(),
            b"saved by the editor",
            "the save is put back in the staged copy"
        );
        assert!(
            app.state
                .mounts
                .get(&archive)
                .unwrap()
                .journal
                .is_replaced("README.md"),
            "and is a pending edit"
        );
    });
}

/// The editor's copy sits in a folder under TMPDIR. When that folder is
/// swapped after the editor got it, as anyone who can write in a TMPDIR
/// without the sticky bit can do, what is in its place is never put back in
/// the staged copy: only the file spyc made is.
#[test]
fn a_copy_folder_swapped_since_the_editor_got_it_is_never_put_back() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        let staging = tmp.path().join("staging");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &staging);
        app.apply(&Action::Down(1)).unwrap();
        let fx = app.apply(&Action::EnterOrEdit).unwrap();
        for effect in fx {
            if let Effect::Archive(op) = effect {
                app.file_archive_outcome(run_archive_op(op));
            }
        }
        let (_, follow) = app.apply_archive_outcomes();
        let target = follow
            .iter()
            .find_map(|e| match e {
                Effect::ForegroundExec { args, .. } => args.last().map(std::path::PathBuf::from),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no editor: {:?}", app.flash_text()));
        let staged = staging.join("README.md");
        let before = std::fs::read(&staged).unwrap();
        let folder = target.parent().unwrap().to_path_buf();
        let gone = folder.with_extension("gone");
        std::fs::rename(&folder, &gone).unwrap();
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(&target, b"PLANTED IN A SWAPPED FOLDER").unwrap();
        app.settle_archive_edits();
        let after = std::fs::read(&staged).unwrap();
        let _ = std::fs::remove_dir_all(&gone);
        assert_eq!(
            String::from_utf8_lossy(&after),
            String::from_utf8_lossy(&before),
            "a file in a folder swapped in for the copy's folder was put back"
        );
    });
}

/// `README.md` handed to an editor in `app`: the path the editor gets.
fn readme_to_editor(app: &mut App) -> std::path::PathBuf {
    app.apply(&Action::Down(1)).unwrap();
    let fx = app.apply(&Action::EnterOrEdit).unwrap();
    for effect in fx {
        if let Effect::Archive(op) = effect {
            app.file_archive_outcome(run_archive_op(op));
        }
    }
    let (_, follow) = app.apply_archive_outcomes();
    follow
        .iter()
        .find_map(|e| match e {
            Effect::ForegroundExec { args, .. } => args.last().map(std::path::PathBuf::from),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no editor: {:?}", app.flash_text()))
}

/// A save in the copy's own folder, held since the editor got it, is what is
/// put back, even after that folder moved and another took its path: spyc
/// reads the copy through the held folder, never by its path.
#[test]
fn a_save_is_read_through_the_held_folder_not_its_path() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        let staging = tmp.path().join("staging");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &staging);
        let target = readme_to_editor(&mut app);
        let folder = target.parent().unwrap().to_path_buf();
        let moved = folder.with_extension("moved");
        std::fs::rename(&folder, &moved).unwrap();
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(&target, b"PLANTED AT THE COPY'S PATH").unwrap();
        std::fs::write(moved.join("README.md"), b"saved in the held folder").unwrap();
        app.settle_archive_edits();
        assert_eq!(
            String::from_utf8_lossy(&std::fs::read(staging.join("README.md")).unwrap()),
            "saved in the held folder",
            "the copy was read by its path, not through its held folder"
        );
    });
}

/// A FIFO planted as the editor's copy is refused and said, never read: the
/// check for changes doesn't wait on it, and the staged copy keeps its bytes.
#[test]
fn a_fifo_in_the_copys_place_is_never_put_back() {
    use crate::fork_lock::Fork as _;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        let staging = tmp.path().join("staging");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &staging);
        let target = readme_to_editor(&mut app);
        let staged = staging.join("README.md");
        let before = std::fs::read(&staged).unwrap();
        std::fs::remove_file(&target).unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&target)
                .fork_status()
                .unwrap()
                .success()
        );
        app.settle_archive_edits();
        assert_eq!(
            String::from_utf8_lossy(&std::fs::read(&staged).unwrap()),
            String::from_utf8_lossy(&before),
            "a FIFO in the copy's place was put back"
        );
        let said = format!("{:?}", app.flash_text());
        assert!(
            said.contains("isn't a plain file"),
            "the refusal is said: {said}"
        );
    });
}

/// A link planted as the editor's copy, to another file of the user's, is
/// never read: neither a symbolic link nor a second name for that file.
#[test]
fn a_link_in_the_copys_place_is_never_put_back() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        let staging = tmp.path().join("staging");
        build_zip(&archive);
        let mut app = App::test_app(dir.clone());
        mount_inline(&mut app, &archive, &staging);
        let target = readme_to_editor(&mut app);
        let staged = staging.join("README.md");
        let before = std::fs::read(&staged).unwrap();
        let elsewhere = dir.join("elsewhere.txt");
        std::fs::write(&elsewhere, b"ANOTHER FILE OF THE USER'S").unwrap();
        for hard in [false, true] {
            std::fs::remove_file(&target).unwrap();
            if hard {
                std::fs::hard_link(&elsewhere, &target).unwrap();
            } else {
                std::os::unix::fs::symlink(&elsewhere, &target).unwrap();
            }
            app.settle_archive_edits();
            let how = if hard {
                "a second name for another file"
            } else {
                "a symbolic link"
            };
            assert_eq!(
                String::from_utf8_lossy(&std::fs::read(&staged).unwrap()),
                String::from_utf8_lossy(&before),
                "{how} in the copy's place was put back"
            );
        }
    });
}

/// A copy grown past what spyc reads back (`MAX_READ_BACK`) is refused and
/// said, never read into memory, and the staged copy keeps its bytes.
#[test]
fn a_copy_past_the_read_back_limit_is_never_put_back() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        let staging = tmp.path().join("staging");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &staging);
        let target = readme_to_editor(&mut app);
        let staged = staging.join("README.md");
        let before = std::fs::read(&staged).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&target)
            .unwrap()
            .set_len(crate::state::private::MAX_READ_BACK + 1)
            .unwrap();
        app.settle_archive_edits();
        assert_eq!(
            String::from_utf8_lossy(&std::fs::read(&staged).unwrap()),
            String::from_utf8_lossy(&before),
            "a copy past the limit was put back"
        );
        let said = format!("{:?}", app.flash_text());
        assert!(said.contains("past the"), "the refusal is said: {said}");
    });
}

/// An edit spyc never performed is still noticed: the staged file no longer
/// matches what spyc wrote when it extracted it.
#[test]
fn an_external_edit_makes_the_mount_dirty_and_is_written_back() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().to_path_buf();
        let archive = dir.join("pkg.zip");
        let staging = tmp.path().join("staging");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &staging);

        // Extract a member the way a read would, then edit it behind spyc's back.
        let entry = app
            .state
            .mounts
            .get(&archive)
            .unwrap()
            .index
            .get("README.md")
            .unwrap()
            .clone();
        let mut from =
            crate::archive::read::print::Origin::of(&app.state.mounts.get(&archive).unwrap().index);
        let real = crate::archive::read::materialize(&mut from, &entry, &staging).unwrap();
        app.state.mounts.get_mut(&archive).unwrap().staged.insert(
            "README.md".to_string(),
            crate::archive::journal::StagedStat {
                size: std::fs::metadata(&real).unwrap().len(),
                mtime: std::fs::metadata(&real).unwrap().modified().unwrap(),
                is_dir: false,
            },
        );
        assert!(
            !app.mount_is_dirty(&archive),
            "clean right after extraction"
        );

        std::fs::write(&real, b"edited outside spyc").unwrap();
        assert!(
            app.mount_is_dirty(&archive),
            "the changed staged copy is what makes it dirty"
        );

        let fx = app.cmd_archive("write");
        settle(&mut app, fx);

        // Read the member back out of the rewritten archive.
        let after =
            crate::archive::read::index_seekable(&archive, crate::archive::ArchiveFormat::Zip, 100)
                .unwrap();
        let entry = after.index.get("README.md").unwrap();
        let check = tmp.path().join("check");
        let mut from = crate::archive::read::print::Origin::of(&after.index);
        let real = crate::archive::read::materialize(&mut from, entry, &check).unwrap();
        assert_eq!(std::fs::read(real).unwrap(), b"edited outside spyc");
    });
}

// ── writing without being inside the archive ──────────────────────────────

/// Delete a member, then climb out, leaving the cursor on the archive.
fn dirty_then_climb_out(app: &mut App, dir: &Path) {
    app.apply(&Action::Down(1)).unwrap();
    let fx = app.apply(&Action::RemovePrompt(None)).unwrap();
    let fx = if fx.is_empty() {
        app.handle_remove_confirm_key(crossterm::event::KeyEvent::new(
            KeyCode::Char('y'),
            KeyModifiers::empty(),
        ))
    } else {
        fx
    };
    settle(app, fx);
    let fx = app.apply(&Action::Climb).unwrap();
    apply_effects(app, fx);
    assert_eq!(app.state.cur().listing.dir, dir, "outside the archive");
}

/// The dead end the container marker created: you can see `demo.zip` holds
/// unwritten changes from the directory it lives in, and `:archive write` there
/// did nothing because it resolved the archive from the cwd. The cursor is on the
/// row that told you, so that's what it means.
#[test]
fn writing_from_outside_uses_the_archive_under_the_cursor() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let _cwd = CwdGuard;
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let mut app = App::test_app(dir.clone());
        mount_inline(&mut app, &archive, &tmp.path().join("staging"));
        dirty_then_climb_out(&mut app, &dir);

        // Climbing out leaves the cursor on the archive it came from.
        let cursor = app
            .state
            .cur()
            .rows
            .get(app.state.cur().cursor.index)
            .map(|r| r.path.clone());
        assert_eq!(
            cursor.as_deref(),
            Some(archive.as_path()),
            "cursor is on it"
        );

        let fx = app.cmd_archive("write");
        settle(&mut app, fx);

        assert_eq!(
            member_names(&archive),
            ["src/deep/mod.rs", "src/main.rs"],
            "the delete was applied to the archive on disk"
        );
        assert!(!app.mount_is_dirty(&archive), "and nothing is pending");
    });
}

/// Cursor elsewhere: one archive has changes, so there's nothing to guess at.
#[test]
fn writing_from_outside_falls_back_to_the_only_dirty_archive() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let _cwd = CwdGuard;
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        std::fs::write(dir.join("aaa.txt"), b"not an archive\n").unwrap();
        let mut app = App::test_app(dir.clone());
        mount_inline(&mut app, &archive, &tmp.path().join("staging"));
        dirty_then_climb_out(&mut app, &dir);

        // Move the cursor off the archive entirely.
        app.state.cur_mut().cursor.index = 0;
        let cursor = app
            .state
            .cur()
            .rows
            .first()
            .map(|r| r.path.clone())
            .unwrap();
        assert_ne!(cursor, archive, "cursor is not on the archive");

        let fx = app.cmd_archive("write");
        settle(&mut app, fx);
        assert!(!app.mount_is_dirty(&archive), "written anyway");
    });
}

/// With changes in each of `names` (paths under `dir`) and the cursor on none
/// of them, what `:archive <verb>` leaves on the message row, `cols` wide.
fn asked_outside(dir: &Path, names: &[&str], verb: &str, cols: u16) -> String {
    let _cwd = CwdGuard;
    let mut app = App::test_app(dir.to_path_buf());
    std::fs::write(dir.join("aaa.txt"), b"x\n").unwrap();
    for (i, name) in names.iter().enumerate() {
        let archive = dir.join(name);
        let parent = archive.parent().unwrap();
        std::fs::create_dir_all(parent).unwrap();
        build_zip(&archive);
        mount_inline(&mut app, &archive, &dir.join(format!("staging-{i}")));
        dirty_then_climb_out(&mut app, parent);
    }
    app.state
        .change_dir(dir, Some(&dir.join("aaa.txt")), None, "chdir");
    assert_eq!(app.dirty_mounts().len(), names.len(), "all have changes");

    app.handle_resize(cols, 24);
    let fx = app.cmd_archive(verb);
    settle(&mut app, fx);
    assert_eq!(app.dirty_mounts().len(), names.len(), "none was touched");

    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(cols, 24)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let buffer = terminal.backend().buffer();
    let row = (0..24)
        .map(|y| {
            (0..cols)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .find(|row| row.contains("put the cursor on"))
        .unwrap_or_else(|| panic!("no way on: {:?}", app.flash_text()))
        .trim_end()
        .to_owned();
    assert_eq!(
        app.flash_text(),
        Some(row.as_str()),
        "all of it is on the row"
    );
    row
}

/// [`asked_outside`], in a directory of its own.
fn says_outside(names: &[&str], verb: &str, cols: u16) -> String {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        asked_outside(&dir, names, verb, cols)
    })
}

/// Several dirty and the cursor on none of them: it names them, and the way on,
/// rather than pick one.
#[test]
fn writing_from_outside_refuses_to_guess_between_two() {
    let two = ["one.zip", "two.zip"];
    assert_eq!(
        says_outside(&two, "write", 80),
        "put the cursor on one to write: one.zip, two.zip"
    );
    assert_eq!(
        says_outside(&two, "discard", 80),
        "put the cursor on one to discard: one.zip, two.zip"
    );
}

/// Two of one name are told apart by as much of their paths as it takes, and
/// another keeps its bare name.
#[test]
fn archives_of_one_name_are_told_apart_by_their_folders() {
    assert_eq!(
        says_outside(&["a/pkg.zip", "b/pkg.zip", "one.zip"], "write", 80),
        "put the cursor on one to write: a/pkg.zip, b/pkg.zip, one.zip"
    );
    assert_eq!(
        says_outside(&["a/out/pkg.zip", "b/out/pkg.zip"], "write", 80),
        "put the cursor on one to write: a/out/pkg.zip, b/out/pkg.zip"
    );
}

/// More than the row holds are counted, with where the rest are listed; a wider
/// row holds more.
#[test]
fn more_archives_than_fit_are_counted() {
    let names: Vec<String> = (1..=8).map(|n| format!("part-{n:02}.zip")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    assert_eq!(
        says_outside(&names, "write", 80),
        "put the cursor on one: part-01.zip, part-02.zip and 6 more (:archive list)"
    );
    assert_eq!(
        says_outside(&names[..5], "discard", 120),
        "put the cursor on one to discard: \
         part-01.zip, part-02.zip, part-03.zip, part-04.zip, part-05.zip"
    );
}

/// A name too long for the row by itself is cut in its middle, so the count and
/// `:archive list` still show.
#[test]
fn a_long_archive_name_leaves_room_for_the_way_on() {
    let long = format!("{}-final.zip", "quarterly-report".repeat(6));
    let said = says_outside(&[&long, "two.zip"], "write", 80);
    assert!(
        said.starts_with("put the cursor on one: quarterly"),
        "{said}"
    );
    assert!(
        said.ends_with("-final.zip and 1 more (:archive list)"),
        "{said}"
    );
}

#[test]
fn writing_with_nothing_pending_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let _cwd = CwdGuard;
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = App::test_app(dir);

        let fx = app.cmd_archive("write");
        settle(&mut app, fx);
        let flash = app.state.flash.as_ref().map(|f| f.text.clone());
        assert_eq!(flash.as_deref(), Some("archive: nothing to write"));
    });
}

/// `:archive discard` has to drop the staged copies too, not just the journal.
///
/// Clearing the journal alone left an edited copy on disk for the next scan to
/// re-record — so the badge came back and the "discarded" edit was still pending.
#[test]
fn discarding_an_edit_drops_the_staged_copy_too() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &tmp.path().join("staging"));

        // Read a member (staging it), then change that copy behind spyc's back.
        app.apply(&Action::Down(1)).unwrap();
        let fx = app.apply(&Action::Take).unwrap();
        settle(&mut app, fx);
        let staged = {
            let mount = app.state.mounts.get(&archive).unwrap();
            mount.staging_path(mount.index.get("README.md").unwrap())
        };
        std::fs::write(&staged, b"# edited\n").unwrap();
        assert!(app.settle_archive_edits(), "noticed as pending");
        assert_eq!(
            app.state
                .mounts
                .get(&archive)
                .unwrap()
                .journal
                .counts()
                .badge(),
            "~1"
        );

        let fx = app.cmd_archive("discard");
        settle(&mut app, fx);

        assert!(!staged.exists(), "the edited copy is gone");
        assert!(
            !app.mount_is_dirty(&archive),
            "and nothing is pending any more"
        );
        assert!(
            !app.settle_archive_edits(),
            "including on the next scan — this is where it used to come back"
        );

        // Reading it again gets the archive's own bytes.
        let fx = app.apply(&Action::Take).unwrap();
        settle(&mut app, fx);
        let item = app
            .state
            .inventory
            .items()
            .find(|i| i.filename == "README.md")
            .unwrap();
        assert_eq!(
            app.state.inventory.read_content(&item.id).as_deref(),
            Some(b"# pkg\n".as_slice()),
            "the archive's version, not the discarded edit"
        );
    });
}

/// An added member's staged bytes go too — nothing brought in survives a discard.
#[test]
fn discarding_an_added_member_removes_its_staged_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let brought = dir.join("extra.txt");
        std::fs::write(&brought, b"brought in\n").unwrap();
        let mut app = App::test_app(dir);
        mount_inline(&mut app, &archive, &tmp.path().join("staging"));

        // Copy a real file into the mount, which records an Add and stages bytes.
        let fx = app.screen_archive_effect(Effect::FileOp(crate::app::file_ops::FileOp::Copy {
            paths: vec![brought],
            dest: archive.clone(),
        }));
        settle(&mut app, fx.into_iter().collect());
        let staged = app
            .state
            .mounts
            .get(&archive)
            .unwrap()
            .staging_root
            .join("extra.txt");
        assert!(staged.exists(), "the brought-in bytes are staged");

        let fx = app.cmd_archive("discard");
        settle(&mut app, fx);

        assert!(!staged.exists(), "and discarded with the change");
        assert!(!app.mount_is_dirty(&archive));
        assert!(
            !app.state
                .cur()
                .rows
                .iter()
                .any(|r| r.display.starts_with("extra.txt")),
            "the row is gone too"
        );
    });
}
