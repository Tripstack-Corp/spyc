#![allow(clippy::wildcard_imports)]
use super::*;
use crate::app::effect::matchers::EffectSliceExt;

#[test]
fn apply_down_moves_cursor() {
    let mut s = state_with_rows(&["a", "b", "c"]);
    assert!(matches!(s.apply(&Action::Down(1)), ApplyResult::Handled));
    assert_eq!(s.active_project().left.cursor.index, 1);
}

#[test]
fn apply_up_wraps() {
    let mut s = state_with_rows(&["a", "b", "c"]);
    assert!(matches!(s.apply(&Action::Up(1)), ApplyResult::Handled));
    assert_eq!(s.active_project().left.cursor.index, 2);
}

#[test]
fn apply_down_with_count() {
    let mut s = state_with_rows(&["a", "b", "c", "d", "e"]);
    s.apply(&Action::Down(3));
    assert_eq!(s.active_project().left.cursor.index, 3);
}

#[test]
fn apply_page_down() {
    let mut s = state_with_rows(&["a", "b", "c", "d", "e", "f"]);
    s.active_project_mut().left.grid_dims = GridDims {
        cols: 1,
        rows_per_col: 3,
    };
    s.active_project_mut().left.page = crate::ui::list_view::PageSpan {
        start: 0,
        prev: None,
        next: (3, 3),
    };
    s.apply(&Action::PageDown);
    assert_eq!(s.active_project().left.cursor.index, 3);
}

#[test]
fn apply_goto_first() {
    let mut s = state_with_rows(&["a", "b", "c"]);
    s.active_project_mut().left.cursor.index = 2;
    s.apply(&Action::GotoFirst);
    assert_eq!(s.active_project().left.cursor.index, 0);
}

#[test]
fn apply_goto_last() {
    let mut s = state_with_rows(&["a", "b", "c"]);
    s.apply(&Action::GotoLast);
    assert_eq!(s.active_project().left.cursor.index, 2);
}

#[test]
fn apply_left_right_columns() {
    let mut s = state_with_rows(&["a", "b", "c", "d", "e", "f"]);
    s.active_project_mut().left.grid_dims = GridDims {
        cols: 2,
        rows_per_col: 3,
    };
    s.apply(&Action::Right(1));
    assert_eq!(s.active_project().left.cursor.index, 3);
    s.apply(&Action::Left(1));
    assert_eq!(s.active_project().left.cursor.index, 0);
}

#[test]
fn apply_toggle_pick() {
    let mut s = state_with_rows(&["a.txt", "b.txt"]);
    s.apply(&Action::TogglePick);
    assert!(
        s.active_project()
            .left
            .picks
            .contains(Path::new("/tmp/test/a.txt"))
    );
}

#[test]
fn apply_pick_toggle_all() {
    let mut s = state_with_rows(&["a", "b", "c"]);
    s.apply(&Action::PickToggleAll);
    assert_eq!(s.active_project().left.picks.len(), 3);
    s.apply(&Action::PickToggleAll);
    assert!(s.active_project().left.picks.is_empty());
}

#[test]
fn apply_take_adds_to_inventory() {
    use crate::app::effect::matchers::EffectSliceExt;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut s = state_with_real_files(tmp.path(), &["a.txt"]);
        let ApplyResult::Post(fx) = s.apply(&Action::Take) else {
            panic!("expected Post");
        };
        let inv = fx.inventory().expect("one Inventory effect");
        assert!(matches!(
            inv,
            crate::app::inventory_ops::InventoryOp::Yank { .. }
        ));
    });
}

#[test]
fn apply_drop_removes_from_inventory() {
    use crate::app::effect::matchers::EffectSliceExt;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut s = state_with_real_files(tmp.path(), &["a.txt"]);
        s.inventory.yank(&tmp.path().join("a.txt")).unwrap();
        s.toggle_inventory_view();
        let ApplyResult::Post(fx) = s.apply(&Action::Drop) else {
            panic!("expected Post");
        };
        let inv = fx.inventory().expect("one Inventory effect");
        assert!(matches!(
            inv,
            crate::app::inventory_ops::InventoryOp::Remove { .. }
        ));
    });
}

#[test]
fn apply_toggle_inventory_view() {
    let mut s = test_state();
    s.apply(&Action::ToggleInventoryView);
    assert_eq!(s.active_project().left.view, View::Inventory);
    s.apply(&Action::ToggleInventoryView);
    assert_eq!(s.active_project().left.view, View::Dir);
}

#[test]
fn apply_empty_inventory() {
    use crate::app::effect::matchers::EffectSliceExt;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut s = state_with_real_files(tmp.path(), &["a.txt"]);
        let ApplyResult::Post(fx) = s.apply(&Action::EmptyInventory) else {
            panic!("expected Post");
        };
        let inv = fx.inventory().expect("one Inventory effect");
        assert!(matches!(inv, crate::app::inventory_ops::InventoryOp::Clear));
    });
}

#[test]
fn apply_toggle_mask() {
    let mut s = test_state();
    let was_enabled = s.active_project().left.masks.mask1.enabled;
    s.apply(&Action::ToggleMask(1));
    assert_ne!(s.active_project().left.masks.mask1.enabled, was_enabled);
}

#[test]
fn apply_search_next_finds_match() {
    let mut s = state_with_rows(&["alpha", "beta", "gamma"]);
    s.last_search = Some("g".to_string());
    s.apply(&Action::SearchNext);
    assert_eq!(s.active_project().left.cursor.index, 2);
}

#[test]
fn apply_search_prev_finds_match() {
    // Only `alpha` contains `lph`, so the backward sweep from
    // gamma → beta → alpha lands unambiguously on idx 0 under
    // substring matching too.
    let mut s = state_with_rows(&["alpha", "beta", "gamma"]);
    s.active_project_mut().left.cursor.index = 2;
    s.last_search = Some("lph".to_string());
    s.apply(&Action::SearchPrev);
    assert_eq!(s.active_project().left.cursor.index, 0);
}

#[test]
fn apply_start_shell_returns_spawn() {
    let mut s = test_state();
    let result = s.apply(&Action::StartShell);
    assert!(matches!(
        result,
        ApplyResult::Post(ref e) if matches!(e.as_slice(), [Effect::ForegroundExec { .. }])
    ));
}

#[test]
fn start_shell_hands_off_as_a_subshell() {
    let mut s = test_state();
    let result = s.apply(&Action::StartShell);
    assert!(
        matches!(
            result,
            ApplyResult::Post(ref e) if matches!(
                e.as_slice(),
                [Effect::ForegroundExec { subshell: true, pause_after: false, .. }]
            )
        ),
        "`$` must hand off as the marked subshell, with no pause after it"
    );
}

#[test]
fn apply_prompt_actions_set_mode() {
    let mut s = test_state();
    s.apply(&Action::SearchPrompt);
    assert!(matches!(s.mode, Mode::Prompting(_)));

    s.mode = Mode::Normal;
    s.apply(&Action::ShellCapturedPrompt);
    assert!(matches!(s.mode, Mode::Prompting(_)));

    s.mode = Mode::Normal;
    s.apply(&Action::CommandPrompt);
    assert!(matches!(s.mode, Mode::Prompting(_)));

    s.mode = Mode::Normal;
    s.apply(&Action::JumpPrompt);
    assert!(matches!(s.mode, Mode::Prompting(_)));

    s.mode = Mode::Normal;
    s.apply(&Action::LimitPrompt);
    assert!(matches!(s.mode, Mode::Prompting(_)));

    s.mode = Mode::Normal;
    s.apply(&Action::SetEnvPrompt);
    assert!(matches!(s.mode, Mode::Prompting(_)));
}

#[test]
fn apply_set_mark() {
    let mut s = state_with_rows(&["file.txt"]);
    s.apply(&Action::SetMark('a'));
    assert!(s.marks.get('a').is_some());
}

/// `marks.toml` holds text alone. A folder whose path isn't text is refused, and
/// an entry whose name isn't is left out, rather than the file written empty.
#[test]
fn a_name_that_isnt_text_costs_no_other_mark() {
    use std::os::unix::ffi::OsStrExt as _;
    let odd = |dir: &str| Path::new(dir).join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
    let root = tempfile::tempdir().unwrap();
    crate::state::with_state_root(root.path(), || {
        let mut s = state_with_rows(&["file.txt"]);
        s.apply(&Action::SetMark('a'));

        s.cur_mut().rows[0].path = odd("/tmp/test");
        s.apply(&Action::SetMark('b'));
        let kept = crate::state::Marks::load();
        assert!(kept.get('a').is_some(), "the file was emptied");
        let b = kept.get('b').expect("the folder is marked");
        assert_eq!((b.dir.as_path(), &b.focus), (Path::new("/tmp/test"), &None));

        s.cur_mut().listing.dir = odd("/tmp");
        s.apply(&Action::SetMark('c'));
        let said = &s.flash.as_ref().unwrap().text;
        assert!(said.contains("can't mark"), "{said}");
        assert!(s.marks.get('c').is_none());
        assert_eq!(crate::state::Marks::load().entries.len(), 2);
    });
}

#[test]
fn apply_date_flashes() {
    let mut s = test_state();
    s.apply(&Action::Date);
    assert!(s.flash.is_some());
    assert!(s.flash.as_ref().unwrap().text.contains("UTC"));
}

#[test]
fn apply_version_flashes() {
    let mut s = test_state();
    s.apply(&Action::Version);
    let flash = s.flash.as_ref().unwrap();
    assert!(flash.text.contains("spyc"));
}

#[test]
fn apply_noop_does_nothing() {
    let mut s = test_state();
    let result = s.apply(&Action::Noop);
    assert!(matches!(result, ApplyResult::Handled));
}

#[test]
fn apply_macro_record_reserved_flashes_hint() {
    let mut s = test_state();
    let result = s.apply(&Action::MacroRecordReserved);
    assert!(matches!(result, ApplyResult::Handled));
    let flash = s.flash.as_ref().unwrap();
    assert!(
        flash.text.contains("kept for recording macros"),
        "got: {}",
        flash.text
    );
    assert!(flash.text.contains('Q'), "should hint at Q: {}", flash.text);
}

#[test]
fn apply_long_list_emits_off_thread_file_op() {
    use crate::app::Effect;
    use crate::app::file_ops::FileOp;
    let mut s = state_with_rows(&["a.txt"]);
    let result = s.apply(&Action::LongList);
    // Pure dispatcher: the `symlink_metadata` + owner/group IO is handed to an
    // off-thread `FileOp::LongList` (the worker opens the pager on completion),
    // not run inline as an `OpenPager`.
    let ApplyResult::Post(fx) = result else {
        panic!("expected Post(FileOp::LongList), got {result:?}");
    };
    assert!(
        matches!(fx.as_slice(), [Effect::FileOp(FileOp::LongList { .. })]),
        "got {fx:?}"
    );
}

/// `L` on one directory opens the tree of sizes beneath it; on a file, a link
/// to a directory or several entries, the long-listing table.
#[test]
fn long_list_on_one_directory_opens_its_tree() {
    use crate::app::Effect;
    use crate::app::file_ops::FileOp;
    let mut s = state_with_rows(&["src", "link", "a.txt"]);
    s.active_project_mut().left.rows[0].kind = EntryKind::Dir;
    s.active_project_mut().left.rows[1].kind = EntryKind::Symlink;
    let effect = |s: &mut AppState| {
        let ApplyResult::Post(fx) = s.apply(&Action::LongList) else {
            panic!("L posts its work");
        };
        fx
    };
    let fx = effect(&mut s);
    assert!(
        matches!(fx.as_slice(), [Effect::OpenDiskTree { root }] if root == Path::new("/tmp/test/src")),
        "{fx:?}"
    );
    for at in [1, 2] {
        s.active_project_mut().left.cursor.index = at;
        let fx = effect(&mut s);
        assert!(
            matches!(fx.as_slice(), [Effect::FileOp(FileOp::LongList { .. })]),
            "row {at}: {fx:?}"
        );
    }
    s.active_project_mut().left.cursor.index = 0;
    s.active_project_mut()
        .left
        .picks
        .insert(Path::new("/tmp/test/src"));
    s.active_project_mut()
        .left
        .picks
        .insert(Path::new("/tmp/test/a.txt"));
    let fx = effect(&mut s);
    assert!(
        matches!(fx.as_slice(), [Effect::FileOp(FileOp::LongList { paths, .. })] if paths.len() == 2),
        "{fx:?}"
    );
}

/// Inside an archive mount a directory is a member, with nothing on disk to
/// walk: `L` keeps the long-listing table, which extracts first.
#[test]
fn long_list_inside_an_archive_mount_keeps_the_table() {
    use crate::app::Effect;
    use crate::app::file_ops::FileOp;
    use crate::archive::ArchiveFormat;
    use crate::archive::index::{Draft, IndexBuilder, Locator};
    use crate::archive::journal::StagedStats;
    use crate::archive::mount::ArchiveMount;
    use crate::archive::scan::Capability;

    let mut b = IndexBuilder::new(100);
    b.push("d/a.txt", Draft::file(1, Locator::Zip { index: 0 }));
    let (index, _) = b.finish(PathBuf::from("/tmp/pkg.zip"), ArchiveFormat::Zip, 10);
    let mut s = test_state();
    s.mounts.insert(
        ArchiveMount {
            index,
            journal: crate::archive::Journal::default(),
            staged: StagedStats::new(),
            capability: Capability::ReadWrite,
            warnings: Vec::new(),
            staging_root: PathBuf::from("/tmp/staging"),
            last_used: 0,
            depth: 0,
            editing: Vec::new(),
            given: crate::archive::mount::GivenOut::new(),
        },
        &[],
    );
    s.active_project_mut().left.listing.dir = PathBuf::from("/tmp/pkg.zip");
    s.active_project_mut().left.rows = vec![RowData {
        path: PathBuf::from("/tmp/pkg.zip/d"),
        display: "d".to_string(),
        kind: EntryKind::Dir,
        deleted: false,
        away: false,
        entry_id: None,
    }];
    let ApplyResult::Post(fx) = s.apply(&Action::LongList) else {
        panic!("L posts its work");
    };
    assert!(
        matches!(fx.as_slice(), [Effect::FileOp(FileOp::LongList { .. })]),
        "{fx:?}"
    );
}

#[test]
fn apply_file_type_emits_off_thread_file_op() {
    use crate::app::Effect;
    use crate::app::file_ops::FileOp;
    let mut s = state_with_rows(&["a.txt"]);
    let result = s.apply(&Action::FileType);
    // Classification IO (symlink_metadata + magic read) now runs off-thread; the
    // worker flashes (single) or opens a pager (multi). `apply` stays pure — no
    // flash here, just the emitted effect.
    let ApplyResult::Post(fx) = result else {
        panic!("expected Post(FileOp::FileType), got {result:?}");
    };
    assert!(
        matches!(fx.as_slice(), [Effect::FileOp(FileOp::FileType { .. })]),
        "got {fx:?}"
    );
    assert!(
        s.flash.is_none(),
        "flash happens on the outcome, not in apply"
    );
}

#[test]
fn apply_pane_actions_not_handled() {
    let mut s = test_state();
    assert!(matches!(
        s.apply(&Action::TogglePane),
        ApplyResult::NotHandled
    ));
    assert!(matches!(
        s.apply(&Action::PaneFocusDown),
        ApplyResult::NotHandled
    ));
    assert!(matches!(s.apply(&Action::Help), ApplyResult::NotHandled));
    assert!(matches!(s.apply(&Action::Redraw), ApplyResult::NotHandled));
    assert!(matches!(
        s.apply(&Action::ColorToggle),
        ApplyResult::NotHandled
    ));
}

#[test]
fn apply_worktree_new_sets_prompt_or_errors() {
    let mut s = test_state();
    // No git info → error
    s.apply(&Action::WorktreeNew);
    assert!(matches!(s.flash.as_ref().unwrap().kind, FlashKind::Error));

    // With git info → prompt
    s.flash = None;
    s.active_project_mut().left.git.info = Some("main".to_string());
    s.apply(&Action::WorktreeNew);
    assert!(matches!(s.mode, Mode::Prompting(_)));
}

#[test]
fn apply_jump_prev_dir() {
    let mut s = test_state();
    // No prev dir → error
    s.apply(&Action::JumpPrevDir);
    assert!(matches!(s.flash.as_ref().unwrap().kind, FlashKind::Error));
}

// ── ChangeDir effect emission ─────────────────────────────────
// The pure-Model `apply()` Action arms emit a deferred
// `Effect::ChangeDir` instead of calling `chdir` inline; `run_effects`
// runs the IO. These tests pin the emitted effect's fields byte-for-byte
// (no `chdir` is called, so the parallel-runner CWD race is avoided —
// the suite is deliberately `chdir`-free).

#[test]
fn apply_jump_start_dir_emits_change_dir() {
    let mut s = test_state(); // start_dir = /tmp/test
    let ApplyResult::Post(fx) = s.apply(&Action::JumpStartDir) else {
        panic!("expected Post");
    };
    let cd = fx.change_dir().expect("one ChangeDir effect");
    assert_eq!(cd.path(), Path::new("/tmp/test"));
    assert!(cd.focus().is_none());
    assert!(cd.on_ok().is_none());
    assert_eq!(cd.err_prefix(), "couldn't jump to the start folder");
}

#[test]
fn apply_jump_prev_dir_emits_change_dir_when_set() {
    let mut s = test_state();
    s.active_project_mut().prev_dir = Some(PathBuf::from("/tmp/prev"));
    let ApplyResult::Post(fx) = s.apply(&Action::JumpPrevDir) else {
        panic!("expected Post");
    };
    let cd = fx.change_dir().expect("one ChangeDir effect");
    assert_eq!(cd.path(), Path::new("/tmp/prev"));
    assert_eq!(cd.err_prefix(), "couldn't jump back");
}

#[test]
fn apply_jump_project_home_emits_change_dir_when_set() {
    let mut s = test_state();
    s.active_project_mut().home = Some(PathBuf::from("/tmp/proj"));
    let ApplyResult::Post(fx) = s.apply(&Action::Project(crate::keymap::ProjectAction::JumpHome))
    else {
        panic!("expected Post");
    };
    let cd = fx.change_dir().expect("one ChangeDir effect");
    assert_eq!(cd.path(), Path::new("/tmp/proj"));
    assert_eq!(cd.err_prefix(), "couldn't jump to the project home");
}

#[test]
fn apply_jump_project_home_unset_flashes_no_effect() {
    let mut s = test_state(); // project_home = None
    assert!(matches!(
        s.apply(&Action::Project(crate::keymap::ProjectAction::JumpHome)),
        ApplyResult::Handled
    ));
    assert!(matches!(s.flash.as_ref().unwrap().kind, FlashKind::Error));
}

#[test]
fn apply_jump_mark_emits_change_dir_with_focus_and_flash() {
    let mut s = test_state();
    s.marks.set(
        'a',
        Mark {
            dir: PathBuf::from("/tmp/marked"),
            focus: Some(PathBuf::from("/tmp/marked/file.rs")),
        },
    );
    let ApplyResult::Post(fx) = s.apply(&Action::JumpMark('a')) else {
        panic!("expected Post");
    };
    let cd = fx.change_dir().expect("one ChangeDir effect");
    assert_eq!(cd.path(), Path::new("/tmp/marked"));
    assert_eq!(cd.focus(), Some(Path::new("/tmp/marked/file.rs")));
    assert_eq!(cd.on_ok(), Some("jumped to mark 'a'"));
    assert_eq!(cd.err_prefix(), "couldn't jump there");
}

#[test]
fn apply_jump_mark_unset_flashes_no_effect() {
    let mut s = test_state(); // no marks
    match s.apply(&Action::JumpMark('z')) {
        ApplyResult::Post(fx) => assert!(fx.is_empty(), "unset mark emits no effect"),
        other => panic!("expected empty Post, got {other:?}"),
    }
    assert!(matches!(s.flash.as_ref().unwrap().kind, FlashKind::Error));
}

#[test]
fn apply_climb_emits_change_dir_to_parent_focusing_old_dir() {
    let mut s = test_state(); // listing.dir = /tmp/test
    let ApplyResult::Post(fx) = s.apply(&Action::Climb) else {
        panic!("expected Post");
    };
    let cd = fx.change_dir().expect("one ChangeDir effect");
    assert_eq!(cd.path(), Path::new("/tmp"));
    // Focus by the just-left dir's path — the parent's row for that child
    // has `r.path == /tmp/test`, so this lands on the same row the former
    // by-display-name match did.
    assert_eq!(cd.focus(), Some(Path::new("/tmp/test")));
    assert!(cd.on_ok().is_none());
    assert_eq!(cd.err_prefix(), "chdir");
}

#[test]
fn apply_home_emits_change_dir() {
    let mut s = test_state();
    let result = s.apply(&Action::Home);
    // `Home` reads $HOME at dispatch; guard so the test is deterministic
    // regardless of the runner's environment (CI always has it set).
    if std::env::var_os("HOME").is_some() {
        let ApplyResult::Post(fx) = result else {
            panic!("expected Post");
        };
        let cd = fx.change_dir().expect("one ChangeDir effect");
        assert!(cd.focus().is_none());
        assert!(cd.on_ok().is_none());
        assert_eq!(cd.err_prefix(), "chdir");
    } else {
        assert!(matches!(result, ApplyResult::Handled));
    }
}

#[test]
fn apply_clamps_cursor_after_action() {
    let mut s = state_with_rows(&["a", "b"]);
    s.active_project_mut().left.cursor.index = 10; // out of bounds
    s.apply(&Action::Noop); // any handled action should clamp
    assert_eq!(s.active_project().left.cursor.index, 1); // clamped to last valid
}

// ── COMMAND_TABLE registry sanity ─────────────────────────────
// (`command_table_is_sorted_and_unique` lives with the table in
// `command_table.rs`; this test stays here because it exercises
// `AppState::dispatch_command`'s routing.)
