//! Unit tests for `AppState`, split out of `state` thematically.
#![allow(clippy::wildcard_imports)]

use crate::fork_lock::Fork;

use super::*;
use crate::app::effect::matchers::EffectSliceExt;
use crate::app::{FlashKind, PromptKind};
use crate::fs::entry::EntryKind;
use crate::fs::listing::SortMode;
use crate::keymap::Action;
use crate::state::Mark;

mod apply;
mod dispatch;
mod folder;
mod navigation;

/// Build a minimal `AppState` for testing. Uses an empty listing
/// and sensible defaults — no disk I/O, no terminal.
fn test_state() -> AppState {
    AppState::test_default(PathBuf::from("/tmp/test"))
}

#[test]
fn rebuild_rows_synthesizes_struck_ghost_for_deleted_file() {
    use crate::fs::Entry;
    use crate::ui::list_view::{GitChange, GitFileStatus};
    use std::time::SystemTime;

    let mk = |name: &str| Entry {
        path: PathBuf::from("/tmp/test").join(name),
        name: name.to_string(),
        kind: EntryKind::File,
        size: 0,
        mtime: SystemTime::UNIX_EPOCH,
    };
    let mut s = test_state();
    s.active_project_mut().left.view = crate::app::View::Dir;
    s.active_project_mut().left.sort_order = SortMode::Name;
    s.active_project_mut().left.sort_reversed = false;
    // Two files on disk; `mid.txt` is tracked-but-deleted (gone from disk).
    s.active_project_mut().left.listing.entries = vec![mk("aaa.txt"), mk("zzz.txt")];
    s.active_project_mut().left.git.files.insert(
        "mid.txt".to_string(),
        GitFileStatus::unstaged(GitChange::Deleted),
    );
    s.rebuild_rows();

    // The deleted file is synthesized as a row, interleaved by name, and flagged
    // so the view strikes it through.
    let names: Vec<&str> = s
        .active_project()
        .left
        .rows
        .iter()
        .map(|r| r.display.as_str())
        .collect();
    assert_eq!(
        names,
        ["aaa.txt", "mid.txt", "zzz.txt"],
        "ghost interleaves into the name sort"
    );
    let ghost = s
        .active_project()
        .left
        .rows
        .iter()
        .find(|r| r.display == "mid.txt")
        .unwrap();
    assert!(ghost.deleted, "the deleted file is a ghost row");
    assert!(
        s.active_project()
            .left
            .rows
            .iter()
            .filter(|r| r.display != "mid.txt")
            .all(|r| !r.deleted),
        "real on-disk rows are never flagged deleted"
    );
}

/// The watcher-driven refresh — any fs event in the listed dir, e.g. a `touch`
/// creating a file — used to install the freshly-read `Listing` verbatim.
/// `Listing::read` always name-sorts, so the visible order silently reverted to
/// name while `sort_order` (and the status bar reading off it) still said mtime.
#[test]
fn refreshed_listing_keeps_the_columns_sort_order() {
    use crate::fs::{Entry, Listing};
    use std::time::{Duration, SystemTime};

    let dir = PathBuf::from("/tmp/test");
    let mk = |name: &str, mtime_secs: u64| Entry {
        path: dir.join(name),
        name: name.to_string(),
        kind: EntryKind::File,
        size: 0,
        mtime: SystemTime::UNIX_EPOCH + Duration::from_secs(mtime_secs),
    };
    // Name order is a/b/c; mtime order (newest first) is its exact reverse, so
    // the two can't be confused for one another.
    let mut s = test_state();
    s.active_project_mut().left.view = crate::app::View::Dir;
    s.active_project_mut().left.sort_order = SortMode::Mtime;
    s.active_project_mut().left.sort_reversed = false;

    // What the off-thread worker hands back: a name-sorted read of the dir.
    let entries = vec![mk("a.txt", 100), mk("b.txt", 200), mk("c.txt", 300)];
    let mut fresh = Listing {
        dir,
        entries,
        truncated: false,
    };
    fresh.sort(SortMode::Name, false);
    s.apply_refreshed_listing(fresh);

    let names: Vec<&str> = s
        .active_project()
        .left
        .rows
        .iter()
        .map(|r| r.display.as_str())
        .collect();
    assert_eq!(
        names,
        ["c.txt", "b.txt", "a.txt"],
        "a refresh must re-apply sort:mtime (newest first), not keep the read's name order"
    );
    assert_eq!(
        s.active_project().left.sort_order,
        SortMode::Mtime,
        "the sort mode itself was never the thing that changed"
    );
}

/// A column of `names` in `/tmp/test`, each file's mtime its place in `names`,
/// in seconds, as a fresh read hands it back: name-sorted.
fn listing_of(names: &[&str]) -> crate::fs::Listing {
    use std::time::{Duration, SystemTime};
    let dir = PathBuf::from("/tmp/test");
    let entries = names
        .iter()
        .zip(1u64..)
        .map(|(name, secs)| crate::fs::Entry {
            path: dir.join(name),
            name: (*name).to_string(),
            kind: EntryKind::File,
            size: 0,
            mtime: SystemTime::UNIX_EPOCH + Duration::from_secs(secs),
        })
        .collect();
    let mut listing = crate::fs::Listing {
        dir,
        entries,
        truncated: false,
    };
    listing.sort(SortMode::Name, false);
    listing
}

/// The name of the file under the focused column's cursor.
fn cursor_name(s: &AppState) -> String {
    let col = s.cur();
    col.rows[col.cursor.index].display.clone()
}

/// A refresh keeps the cursor on the file it was on (#62): an agent writing a
/// file that sorts above it would otherwise move the highlight onto another
/// file, and `dd` would act on that one. Once its file has gone, the cursor
/// stays on its row, clamped.
#[test]
fn a_refresh_keeps_the_cursor_on_its_file() {
    let mut s = test_state();
    s.active_project_mut().left.view = crate::app::View::Dir;
    s.apply_refreshed_listing(listing_of(&["b.txt", "c.txt"]));
    s.cur_mut().cursor.index = 1;
    assert_eq!(cursor_name(&s), "c.txt");

    s.apply_refreshed_listing(listing_of(&["a.txt", "b.txt", "c.txt"]));
    assert_eq!(cursor_name(&s), "c.txt", "a file above moved the cursor");

    s.apply_refreshed_listing(listing_of(&["a.txt", "b.txt"]));
    assert_eq!(cursor_name(&s), "b.txt", "a gone file's row, clamped");
}

/// A new sort keeps the cursor on the file it was on, wherever the sort puts
/// it (#62).
#[test]
fn a_sort_keeps_the_cursor_on_its_file() {
    let mut s = test_state();
    s.active_project_mut().left.view = crate::app::View::Dir;
    s.apply_refreshed_listing(listing_of(&["a.txt", "b.txt", "c.txt"]));
    s.cur_mut().cursor.index = 0;
    s.cur_mut().sort_order = SortMode::Mtime;
    s.apply_sort();
    assert_eq!(
        cursor_name(&s),
        "a.txt",
        "the sort moved the cursor off its file"
    );
    assert_eq!(s.cur().cursor.index, 2, "mtime puts the oldest last");
}

#[test]
fn rebuild_rows_does_not_ghost_a_deleted_file_still_on_disk() {
    use crate::fs::Entry;
    use crate::ui::list_view::{GitChange, GitFileStatus};
    use std::time::SystemTime;

    let mut s = test_state();
    s.active_project_mut().left.view = crate::app::View::Dir;
    // `staged.txt` is `git rm --cached` (deleted in the index) but still present
    // on disk — it keeps its real row, no ghost duplicate.
    s.active_project_mut().left.listing.entries = vec![Entry {
        path: PathBuf::from("/tmp/test/staged.txt"),
        name: "staged.txt".to_string(),
        kind: EntryKind::File,
        size: 1,
        mtime: SystemTime::UNIX_EPOCH,
    }];
    s.active_project_mut().left.git.files.insert(
        "staged.txt".to_string(),
        GitFileStatus {
            staged: Some(GitChange::Deleted),
            unstaged: None,
            untracked: false,
        },
    );
    s.rebuild_rows();
    assert_eq!(
        s.active_project().left.rows.len(),
        1,
        "no ghost for an on-disk file"
    );
    assert!(
        !s.active_project().left.rows[0].deleted,
        "the real row stays a real row"
    );
}

#[test]
fn pending_ghost_holds_a_just_removed_row_struck_through() {
    use crate::fs::Entry;
    use std::time::SystemTime;

    let mk = |name: &str| Entry {
        path: PathBuf::from("/tmp/test").join(name),
        name: name.to_string(),
        kind: EntryKind::File,
        size: 0,
        mtime: SystemTime::UNIX_EPOCH,
    };
    let mut s = test_state();
    s.active_project_mut().left.view = crate::app::View::Dir;
    s.active_project_mut().left.sort_order = SortMode::Name;
    s.active_project_mut().left.sort_reversed = false;
    // `mid.txt` was just removed (gone from disk) and is held optimistically —
    // the off-thread `git status` hasn't recomputed yet, so it is NOT in
    // git.files. The pending ghost keeps the row visible (struck) so it doesn't
    // momentarily vanish before the async status re-adds it (the `R` "bounce").
    s.active_project_mut().left.listing.entries = vec![mk("aaa.txt"), mk("zzz.txt")];
    s.active_project_mut()
        .left
        .pending_ghosts
        .insert("mid.txt".to_string());
    s.rebuild_rows();

    let names: Vec<&str> = s
        .active_project()
        .left
        .rows
        .iter()
        .map(|r| r.display.as_str())
        .collect();
    assert_eq!(
        names,
        ["aaa.txt", "mid.txt", "zzz.txt"],
        "optimistic ghost interleaves into the name sort like a git ghost"
    );
    let ghost = s
        .active_project()
        .left
        .rows
        .iter()
        .find(|r| r.display == "mid.txt")
        .unwrap();
    assert!(
        ghost.deleted,
        "the just-removed file is held as a struck-through ghost (no vanish)"
    );
}

#[test]
fn pending_ghost_for_a_file_still_on_disk_keeps_its_real_row() {
    use crate::fs::Entry;
    use std::time::SystemTime;

    let mut s = test_state();
    s.active_project_mut().left.view = crate::app::View::Dir;
    // Removal is confirmed but the off-thread unlink hasn't landed yet — the
    // file is still on disk, so it stays a NORMAL row (no premature/duplicate
    // ghost). It only flips to a ghost once the refresh sees it gone.
    s.active_project_mut().left.listing.entries = vec![Entry {
        path: PathBuf::from("/tmp/test/doomed.txt"),
        name: "doomed.txt".to_string(),
        kind: EntryKind::File,
        size: 1,
        mtime: SystemTime::UNIX_EPOCH,
    }];
    s.active_project_mut()
        .left
        .pending_ghosts
        .insert("doomed.txt".to_string());
    s.rebuild_rows();

    assert_eq!(
        s.active_project().left.rows.len(),
        1,
        "no duplicate ghost while the file is still on disk"
    );
    assert!(
        !s.active_project().left.rows[0].deleted,
        "an on-disk row is never struck through, even when pending removal"
    );
}

#[test]
fn chdir_clears_dir_scoped_pending_ghosts() {
    let tmp = tempfile::tempdir().unwrap();
    let a = std::fs::canonicalize(tmp.path()).unwrap();
    let b = a.join("sub");
    std::fs::create_dir(&b).unwrap();

    let mut s = test_state();
    // Drive the RIGHT (non-focused) column.
    let right = Commander::for_dir(&a, &s.active_project().config).unwrap();
    s.active_project_mut().right = Some(right);
    s.active_project_mut()
        .right
        .as_mut()
        .unwrap()
        .pending_ghosts
        .insert("ghost.txt".to_string());
    // The basename was scoped to dir `a`; after a chdir it must NOT carry over
    // and ghost a same-named file in `b` — the new dir's git status governs.
    s.chdir_side(Side::Right, &b).unwrap();
    assert!(
        s.active_project()
            .right
            .as_ref()
            .unwrap()
            .pending_ghosts
            .is_empty(),
        "pending ghosts are dir-scoped and clear on chdir"
    );
}

#[test]
fn reset_orphaned_columns_snaps_a_removed_worktree_column_home() {
    let tmp = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(tmp.path()).unwrap();
    let sub = home.join("wt");
    std::fs::create_dir(&sub).unwrap();

    let mut s = test_state();
    // Left (focused) sits in a real dir; Right sits in the soon-removed worktree.
    let left = Commander::for_dir(&home, &s.active_project().config).unwrap();
    let right = Commander::for_dir(&sub, &s.active_project().config).unwrap();
    s.active_project_mut().left = left;
    s.active_project_mut().right = Some(right);
    s.active_project_mut().home = Some(home.clone());

    // Simulate the worktree removal: Right's dir no longer exists.
    std::fs::remove_dir_all(&sub).unwrap();
    s.reset_orphaned_columns_to_home();

    // Right snapped back to home (non-focused → no process-cwd change); Left
    // (valid + focused) is left untouched.
    assert_eq!(s.active_project().right.as_ref().unwrap().listing.dir, home);
    assert_eq!(s.active_project().left.listing.dir, home);
}

/// A plain `refresh_listing` (the fs-event / poll path) must self-heal a column
/// whose cwd was deleted *externally* — a raw `git worktree remove`, `rm -rf`,
/// or another agent — not just spyc's own `remove_worktree`. This pins the
/// wiring that keeps a pane from being stranded in a deleted worktree.
/// (Deletes the non-focused Right column; the heal logic is identical for
/// either side.)
#[test]
fn refresh_listing_self_heals_a_column_whose_dir_was_deleted() {
    let tmp = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(tmp.path()).unwrap();
    let sub = home.join("wt");
    std::fs::create_dir(&sub).unwrap();

    let mut s = test_state();
    let left = Commander::for_dir(&home, &s.active_project().config).unwrap();
    s.active_project_mut().left = left;
    let right = Commander::for_dir(&sub, &s.active_project().config).unwrap();
    s.active_project_mut().right = Some(right);
    s.active_project_mut().home = Some(home.clone());

    // Remove Right's dir WITHOUT going through spyc (the external-removal case).
    std::fs::remove_dir_all(&sub).unwrap();

    s.refresh_listing();

    assert_eq!(
        s.active_project().right.as_ref().unwrap().listing.dir,
        home,
        "refresh_listing snaps a column off a deleted dir back to PROJECT_HOME"
    );
    assert!(
        s.flash
            .as_ref()
            .is_some_and(|f| f.text.contains("directory not found")),
        "flashes the heal notice, got {:?}",
        s.flash
    );
}

/// A column sent home lists home. The rows are what is drawn and what the keys
/// act on, so the directory alone isn't enough: the column without the
/// keyboard kept the deleted folder's rows. Both ways the loop heals one: a
/// watcher's refresh sends it home and reads off the loop, any other reads
/// here.
#[test]
fn a_column_sent_home_lists_its_new_folder() {
    let heals: [fn(&mut AppState); 2] = [
        AppState::reset_orphaned_columns_to_home,
        AppState::refresh_listing,
    ];
    for (case, heal) in heals.into_iter().enumerate() {
        let tmp = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(tmp.path()).unwrap();
        let sub = home.join("wt");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("gone.txt"), "").unwrap();
        std::fs::write(home.join("kept.txt"), "").unwrap();

        let mut s = test_state();
        let left = Commander::for_dir(&home, &s.active_project().config).unwrap();
        let right = Commander::for_dir(&sub, &s.active_project().config).unwrap();
        s.active_project_mut().left = left;
        s.active_project_mut().right = Some(right);
        s.active_project_mut().home = Some(home.clone());
        s.rebuild_rows_for(Side::Left);
        s.rebuild_rows_for(Side::Right);
        let listed = |s: &AppState, side| -> Vec<PathBuf> {
            s.col(side).rows.iter().map(|r| r.path.clone()).collect()
        };
        assert_eq!(s.focused_side(), Side::Left, "premise");
        assert_eq!(listed(&s, Side::Right), [sub.join("gone.txt")], "premise");
        let drawn = s.col(Side::Right).list_generation;

        std::fs::remove_dir_all(&sub).unwrap();
        heal(&mut s);

        assert_eq!(
            listed(&s, Side::Right),
            [home.join("kept.txt")],
            "case {case}"
        );
        assert_ne!(
            s.col(Side::Right).list_generation,
            drawn,
            "case {case}: its row cache still holds the old rows"
        );
    }
}

/// When PROJECT_HOME is *also* unavailable, the heal must not be a no-op (which
/// would leave the column stranded — the very bug this fixes). It falls back to
/// the orphaned dir's nearest existing ancestor so the column always lands
/// somewhere real. (Non-focused Right column → chdir-free.)
#[test]
fn reset_orphaned_falls_back_to_nearest_ancestor_when_home_is_gone() {
    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let deep = base.join("a").join("b").join("c");
    std::fs::create_dir_all(&deep).unwrap();

    let mut s = test_state();
    let left = Commander::for_dir(&base, &s.active_project().config).unwrap();
    s.active_project_mut().left = left;
    let right = Commander::for_dir(&deep, &s.active_project().config).unwrap();
    s.active_project_mut().right = Some(right);
    // PROJECT_HOME unset → the heal must fall back to an ancestor, not no-op.
    s.active_project_mut().home = None;

    // Remove b/ (and c/ under it), leaving `a` as the nearest existing ancestor.
    std::fs::remove_dir_all(base.join("a").join("b")).unwrap();

    s.reset_orphaned_columns_to_home();

    assert_eq!(
        s.active_project().right.as_ref().unwrap().listing.dir,
        base.join("a"),
        "falls back to the nearest existing ancestor when PROJECT_HOME is gone"
    );
    assert!(
        s.flash
            .as_ref()
            .is_some_and(|f| f.text.contains("moved to")),
        "ancestor landing flashes 'moved to', not 'project home', got {:?}",
        s.flash
    );
}

/// Build a test state with named rows (simulating a directory listing).
fn state_with_rows(names: &[&str]) -> AppState {
    let mut s = test_state();
    s.active_project_mut().left.rows = names
        .iter()
        .map(|n| RowData {
            path: PathBuf::from(format!("/tmp/test/{n}")),
            display: n.to_string(),
            kind: EntryKind::File,
            deleted: false,
            entry_id: None,
        })
        .collect();
    s
}

// ── focus accessor ────────────────────────────────────────────

fn state_with_real_files(tmp: &std::path::Path, names: &[&str]) -> AppState {
    let mut s = test_state();
    for name in names {
        std::fs::write(tmp.join(name), format!("content of {name}")).unwrap();
    }
    s.active_project_mut().left.rows = names
        .iter()
        .map(|n| RowData {
            path: tmp.join(n),
            display: n.to_string(),
            kind: EntryKind::File,
            deleted: false,
            entry_id: None,
        })
        .collect();
    s
}

fn dirty_state(names: &[&str], dirty: &[&str]) -> AppState {
    use crate::ui::list_view::{GitChange, GitFileStatus};
    let mut s = state_with_rows(names);
    for d in dirty {
        s.active_project_mut().left.git.files.insert(
            (*d).to_string(),
            GitFileStatus::unstaged(GitChange::Modified),
        );
    }
    s
}

#[test]
fn apply_result_into_update() {
    assert!(matches!(Update::from(ApplyResult::Handled), Update::Handled(ref fx) if fx.is_empty()));
    assert!(matches!(
        Update::from(ApplyResult::NotHandled),
        Update::Defer
    ));
    // Post carries its effects through unchanged (count preserved). `apply`
    // has no `OpenPager` variant — pager-opening goes via `Effect::FileOp`
    // (off-thread) or the command path's `Update::OpenPager` (tested below).
    let fx = vec![Effect::SetTerminalTitle { title: "x".into() }];
    assert!(matches!(Update::from(ApplyResult::Post(fx)), Update::Handled(ref f) if f.len() == 1));
}

#[test]
fn command_result_into_update() {
    assert!(
        matches!(Update::from(CommandResult::Handled), Update::Handled(ref fx) if fx.is_empty())
    );
    assert!(matches!(
        Update::from(CommandResult::NotHandled),
        Update::Defer
    ));
    assert!(matches!(Update::from(CommandResult::Quit), Update::Quit));
    let fx = vec![Effect::SetTerminalTitle { title: "x".into() }];
    assert!(
        matches!(Update::from(CommandResult::Post(fx)), Update::Handled(ref f) if f.len() == 1)
    );
    // OpenPager{title,lines} normalizes to the `new_plain`-equivalent
    // PagerRequest (columns = 1, no fit-to-content).
    let u = Update::from(CommandResult::OpenPager {
        title: "marks".into(),
        lines: vec!["m1".into(), "m2".into()],
    });
    match u {
        Update::OpenPager(r) => {
            assert_eq!(r.title, "marks");
            assert_eq!(
                r.columns, 1,
                "command-path pager keeps new_plain's 1-column default"
            );
            assert!(!r.fit_to_content);
            assert_eq!(r.lines, vec!["m1".to_string(), "m2".to_string()]);
        }
        _ => panic!("expected OpenPager"),
    }
}

#[test]
fn prompt_result_into_update() {
    assert!(
        matches!(Update::from(PromptResult::Handled), Update::Handled(ref fx) if fx.is_empty())
    );
    assert!(matches!(
        Update::from(PromptResult::NotHandled),
        Update::Defer
    ));
}

#[test]
fn flash_info_sets_message() {
    let mut s = test_state();
    s.flash_info("hello");
    let flash = s.flash.as_ref().unwrap();
    assert_eq!(flash.text, "hello");
    assert!(matches!(flash.kind, FlashKind::Info));
}

#[test]
fn flash_error_sets_message() {
    let mut s = test_state();
    s.flash_error("oops");
    let flash = s.flash.as_ref().unwrap();
    assert_eq!(flash.text, "oops");
    assert!(matches!(flash.kind, FlashKind::Error));
}

#[test]
fn flash_progress_sets_message() {
    let mut s = test_state();
    s.flash_progress("reading pkg.zip…");
    let flash = s.flash.as_ref().unwrap();
    assert_eq!(flash.text, "reading pkg.zip…");
    assert!(matches!(flash.kind, FlashKind::Progress(_)));
}

/// The clear is narrow on purpose: an in-flight message goes when its work
/// finishes, but a real message that landed meanwhile is what the user needs to
/// read, so it stays.
#[test]
fn clearing_progress_leaves_a_real_message_alone() {
    let mut s = test_state();

    s.flash_progress("reading pkg.zip…");
    s.clear_progress_flash();
    assert!(s.flash.is_none(), "an in-flight message goes");

    s.flash_info("1 member(s) differ only by case");
    s.clear_progress_flash();
    assert_eq!(
        s.flash.as_ref().map(|f| f.text.clone()),
        Some("1 member(s) differ only by case".to_string()),
        "a note stays"
    );

    s.flash_error("could not read it");
    s.clear_progress_flash();
    assert_eq!(
        s.flash.as_ref().map(|f| f.text.clone()),
        Some("could not read it".to_string()),
        "an error stays"
    );

    s.flash = None;
    s.clear_progress_flash();
    assert!(s.flash.is_none(), "and clearing nothing is fine");
}

#[test]
fn flash_saved_file_reports_basename_on_success() {
    let mut s = test_state();
    s.flash_saved_file(Ok(std::path::PathBuf::from("/tmp/foo/spyc_pane_x.txt")));
    let flash = s.flash.as_ref().unwrap();
    assert_eq!(flash.text, "saved: spyc_pane_x.txt");
    assert!(matches!(flash.kind, FlashKind::Info));
}

#[test]
fn flash_saved_file_reports_error_text_on_failure() {
    let mut s = test_state();
    s.flash_saved_file(Err(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "denied",
    )));
    let flash = s.flash.as_ref().unwrap();
    assert_eq!(flash.text, "save error: denied");
    assert!(matches!(flash.kind, FlashKind::Info));
}

// ── selection_paths ───────────────────────────────────────────

#[test]
fn selection_returns_cursor_item_when_no_picks() {
    let s = state_with_rows(&["a.txt", "b.txt"]);
    let paths = s.selection_paths();
    assert_eq!(paths.len(), 1);
    assert!(paths[0].ends_with("a.txt"));
}

#[test]
fn selection_returns_picks_when_present() {
    let mut s = state_with_rows(&["a.txt", "b.txt", "c.txt"]);
    s.active_project_mut()
        .left
        .picks
        .toggle(Path::new("/tmp/test/b.txt"));
    s.active_project_mut()
        .left
        .picks
        .toggle(Path::new("/tmp/test/c.txt"));
    let paths = s.selection_paths();
    assert_eq!(paths.len(), 2);
}

#[test]
fn selection_empty_when_no_rows() {
    let s = test_state();
    assert_eq!(s.selection_paths(), [] as [&std::path::Path; 0]);
}

// ── expand_selection_percent ──────────────────────────────────

/// The user's case: `!./%` on a script in the column's directory, where the
/// command runs, executes it instead of `.//abs/path/run.sh`.
#[test]
fn percent_expands_relative_to_the_column_the_command_runs_in() {
    let s = state_with_rows(&["run.sh", "b.txt"]);
    assert_eq!(s.expand_selection_percent("./%").unwrap(), "./run.sh");
}

/// Inside an archive mount a command runs outside it, so a relative `%`
/// would name a file beside the archive; the paths stay absolute.
#[test]
fn percent_stays_absolute_inside_an_archive_mount() {
    use crate::archive::ArchiveFormat;
    use crate::archive::index::{Draft, IndexBuilder, Locator};
    use crate::archive::journal::StagedStats;
    use crate::archive::mount::ArchiveMount;
    use crate::archive::scan::Capability;

    let mut b = IndexBuilder::new(100);
    b.push("a.txt", Draft::file(1, Locator::Zip { index: 0 }));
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
        path: PathBuf::from("/tmp/pkg.zip/a.txt"),
        display: "a.txt".to_string(),
        kind: EntryKind::File,
        deleted: false,
        entry_id: None,
    }];
    assert_eq!(
        s.expand_selection_percent("cat %").unwrap(),
        "cat /tmp/pkg.zip/a.txt"
    );
}

/// `^a s` marks a real directory, never a symlink to one, and finds a pick a
/// filter has hidden from `rows` in the listing instead.
#[test]
fn selection_pane_paths_marks_only_real_directories() {
    use crate::fs::Entry;
    use std::time::SystemTime;

    let mk = |name: &str, kind| Entry {
        path: PathBuf::from("/tmp/test").join(name),
        name: name.to_string(),
        kind,
        size: 0,
        mtime: SystemTime::UNIX_EPOCH,
    };
    let mut s = test_state();
    s.active_project_mut().left.listing.entries = vec![
        mk("dir", EntryKind::Dir),
        mk("link", EntryKind::Symlink),
        mk("f.txt", EntryKind::File),
    ];
    s.rebuild_rows();
    // A filter hides `dir` from the visible rows.
    s.active_project_mut()
        .left
        .rows
        .retain(|r| !r.path.ends_with("dir"));
    assert_eq!(s.active_project().left.rows.len(), 2);
    for name in ["dir", "link", "f.txt"] {
        s.active_project_mut()
            .left
            .picks
            .insert(&PathBuf::from("/tmp/test").join(name));
    }
    let mut got: Vec<(String, bool)> = s
        .selection_pane_paths()
        .into_iter()
        .map(|p| (p.path.display().to_string(), p.is_dir))
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            ("/tmp/test/dir".to_string(), true),
            ("/tmp/test/f.txt".to_string(), false),
            ("/tmp/test/link".to_string(), false),
        ]
    );
}

/// Without picks the cursor row is the selection, and its own kind decides.
#[test]
fn selection_pane_paths_marks_a_directory_under_the_cursor() {
    let mut s = state_with_rows(&["sub", "a.txt"]);
    s.active_project_mut().left.rows[0].kind = EntryKind::Dir;
    let got = s.selection_pane_paths();
    assert_eq!(got.len(), 1);
    assert!(got[0].is_dir, "{got:?}");
}

// ── toggle_pick_cursor ────────────────────────────────────────

#[test]
fn toggle_pick_adds_and_removes() {
    let mut s = state_with_rows(&["a.txt", "b.txt"]);
    s.toggle_pick_cursor();
    assert!(
        s.active_project()
            .left
            .picks
            .contains(Path::new("/tmp/test/a.txt"))
    );
    s.toggle_pick_cursor();
    assert!(
        !s.active_project()
            .left
            .picks
            .contains(Path::new("/tmp/test/a.txt"))
    );
}

#[test]
fn toggle_pick_noop_in_inventory_view() {
    let mut s = state_with_rows(&["a.txt"]);
    s.active_project_mut().left.view = View::Inventory;
    s.toggle_pick_cursor();
    assert!(s.active_project().left.picks.is_empty());
}

// ── toggle_all_picks ──────────────────────────────────────────

#[test]
fn toggle_all_picks_selects_then_clears() {
    let mut s = state_with_rows(&["a", "b", "c"]);
    s.toggle_all_picks();
    assert_eq!(s.active_project().left.picks.len(), 3);
    s.toggle_all_picks();
    assert!(s.active_project().left.picks.is_empty());
}

// ── take / drop / inventory ───────────────────────────────────

#[test]
fn take_cursor_item_to_inventory() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let s = state_with_real_files(tmp.path(), &["a.txt", "b.txt"]);
        let fx = s.take();
        let inv = fx.inventory().expect("one Inventory effect");
        assert!(matches!(
            inv,
            crate::app::inventory_ops::InventoryOp::Yank { .. }
        ));
    });
}

#[test]
fn take_picks_to_inventory() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut s = state_with_real_files(tmp.path(), &["a.txt", "b.txt"]);
        s.active_project_mut()
            .left
            .picks
            .toggle(&tmp.path().join("a.txt"));
        s.active_project_mut()
            .left
            .picks
            .toggle(&tmp.path().join("b.txt"));
        let fx = s.take();
        let inv = fx.inventory().expect("one Inventory effect");
        assert!(matches!(
            inv,
            crate::app::inventory_ops::InventoryOp::Yank { .. }
        ));
    });
}

#[test]
fn drop_removes_from_inventory() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut s = state_with_real_files(tmp.path(), &["a.txt"]);
        s.inventory.yank(&tmp.path().join("a.txt")).unwrap();
        s.toggle_inventory_view();
        let fx = s.drop_cursor();
        let inv = fx.inventory().expect("one Inventory effect");
        assert!(matches!(
            inv,
            crate::app::inventory_ops::InventoryOp::Remove { .. }
        ));
    });
}

// ── toggle_inventory_view ─────────────────────────────────────

#[test]
fn toggle_inventory_switches_view() {
    let mut s = test_state();
    assert_eq!(s.active_project().left.view, View::Dir);
    s.toggle_inventory_view();
    assert_eq!(s.active_project().left.view, View::Inventory);
    s.toggle_inventory_view();
    assert_eq!(s.active_project().left.view, View::Dir);
}

// ── focus_on_path ─────────────────────────────────────────────

#[test]
fn focus_on_path_sets_cursor() {
    let mut s = state_with_rows(&["a", "b", "c"]);
    s.focus_on_path(Path::new("/tmp/test/c"));
    assert_eq!(s.active_project().left.cursor.index, 2);
}

#[test]
fn focus_on_missing_path_is_noop() {
    let mut s = state_with_rows(&["a", "b"]);
    s.active_project_mut().left.cursor.index = 1;
    s.focus_on_path(Path::new("/tmp/test/nope"));
    assert_eq!(s.active_project().left.cursor.index, 1); // unchanged
}

// ── dispatch_command ──────────────────────────────────────────

#[test]
fn climb_from_inventory_exits_to_dir_view_no_effect() {
    let mut s = test_state();
    s.active_project_mut().left.view = View::Inventory;
    let fx = s.climb();
    assert!(fx.is_empty(), "inventory exit emits no effect");
    assert_eq!(s.active_project().left.view, View::Dir);
}

/// End-to-end-ish coverage of the git refresh pipeline. Edit a
/// tracked file → `refresh_listing` surfaces the `M` marker; commit
/// it → the next refresh clears it. Drives the real `refresh_listing`
/// → `git_file_statuses_cached` → `git status --porcelain` path on a
/// throwaway temp repo, so a regression in any of those (or in the
/// raw-cache / mtime-cache / row-rebuild plumbing) shows up here.
/// `git_worker_available` is false, so the sync spawn path runs — no
/// timing dependency, no real fs watcher.
#[test]
fn refresh_listing_picks_up_edit_and_clears_after_commit() {
    // Canonicalize so macOS `/var` → `/private/var` doesn't trip the
    // repo_root match inside the refresh path.
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap_or_else(|_| tmp.path().to_path_buf());

    let run_git = |args: &[&str]| {
        let status = crate::git::test_support::git_command(&root)
            .args(args)
            .fork_status()
            .expect("spawn git");
        assert!(status.success(), "git {args:?} failed");
    };
    run_git(&["init", "-q", "--initial-branch=main"]);
    std::fs::write(root.join("file.txt"), "v1\n").unwrap();
    run_git(&["add", "file.txt"]);
    run_git(&["commit", "-q", "-m", "v1"]);

    let mut s = test_state();
    s.active_project_mut().left.listing.dir = root.clone();
    s.active_project_mut().start_dir = root.clone();
    s.update_repo_root(crate::app::state::Side::Left, &root);
    let git_info = s.compute_git_info_fast(crate::app::state::Side::Left);
    s.active_project_mut().left.git.info = git_info;

    // Clean repo: refresh sees no modifications.
    s.refresh_listing();
    assert!(
        s.active_project().left.git.files.is_empty(),
        "clean repo: no markers (got {:?})",
        s.active_project().left.git.files
    );

    // Working-tree edit → `M file.txt` should surface on next refresh.
    std::fs::write(root.join("file.txt"), "v2\n").unwrap();
    // Bypass the in-state 1 s invalidation throttle so this call
    // re-fetches instead of reusing the cached clean snapshot.
    s.active_project_mut().left.git_cache.last_git_invalidation = None;
    s.refresh_listing();
    assert!(
        s.active_project().left.git.files.contains_key("file.txt"),
        "expected M marker for file.txt after edit; got {:?}",
        s.active_project().left.git.files
    );

    // Commit it → marker should clear (`.git/index` mtime moves, so
    // the mtime-cache invalidates on its own).
    run_git(&["add", "file.txt"]);
    run_git(&["commit", "-q", "-m", "v2"]);
    s.active_project_mut().left.git_cache.last_git_invalidation = None;
    s.refresh_listing();
    assert!(
        !s.active_project().left.git.files.contains_key("file.txt"),
        "expected marker to clear after commit; got {:?}",
        s.active_project().left.git.files
    );
}

/// A working-tree edit whose fs-event lands inside `refresh_listing`'s
/// invalidation throttle must NOT stay stale forever: the throttle defers the
/// re-walk via `pending_worktree_rewalk`, and the next `refresh_git_state`
/// honours it with a forced re-walk even though the `.git/index`/`HEAD` mtimes
/// (the poll's short-circuit key) never moved. Without the flag the poll would
/// short-circuit and the marker would only converge on a chdir.
#[test]
fn throttled_worktree_edit_converges_on_next_poll() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap_or_else(|_| tmp.path().to_path_buf());
    let run_git = |args: &[&str]| {
        let status = crate::git::test_support::git_command(&root)
            .args(args)
            .fork_status()
            .expect("spawn git");
        assert!(status.success(), "git {args:?} failed");
    };
    run_git(&["init", "-q", "--initial-branch=main"]);
    std::fs::write(root.join("file.txt"), "v1\n").unwrap();
    run_git(&["add", "file.txt"]);
    run_git(&["commit", "-q", "-m", "v1"]);

    let mut s = test_state();
    s.active_project_mut().left.listing.dir = root.clone();
    s.active_project_mut().start_dir = root.clone();
    s.update_repo_root(crate::app::state::Side::Left, &root);
    let git_info = s.compute_git_info_fast(crate::app::state::Side::Left);
    s.active_project_mut().left.git.info = git_info;

    // Walk once (clean) to seed git_poll_cache with the current index/HEAD
    // mtimes — this is what the poll short-circuits against.
    s.refresh_git_state();
    assert!(
        s.active_project().left.git.files.is_empty(),
        "clean baseline"
    );

    // Working-tree edit — moves the file's mtime, NOT .git/index/HEAD.
    std::fs::write(root.join("file.txt"), "v2\n").unwrap();

    // Simulate the fs-event landing inside the 1 s throttle window: a recent
    // invalidation means refresh_listing skips the re-walk this round.
    s.active_project_mut().left.git_cache.last_git_invalidation = Some(std::time::Instant::now());
    s.refresh_listing();
    assert!(
        s.active_project().left.git.files.is_empty(),
        "throttled: marker not surfaced yet (got {:?})",
        s.active_project().left.git.files
    );
    assert!(
        s.active_project().left.git_cache.pending_worktree_rewalk,
        "throttle-skip must defer a re-walk"
    );

    // The poll would normally short-circuit (index/HEAD mtimes unchanged), but
    // the pending flag forces the re-walk — the edit converges.
    let changed = s.refresh_git_state();
    assert!(changed, "forced re-walk should report a change");
    assert!(
        s.active_project().left.git.files.contains_key("file.txt"),
        "deferred re-walk must surface the M marker; got {:?}",
        s.active_project().left.git.files
    );
    assert!(
        !s.active_project().left.git_cache.pending_worktree_rewalk,
        "flag cleared after the forced re-walk"
    );

    // And with no pending flag, the poll still short-circuits on unchanged
    // mtimes (the throttle's perf win is intact): a second edit stays hidden
    // until something invalidates.
    std::fs::write(root.join("file.txt"), "v3\n").unwrap();
    let changed2 = s.refresh_git_state();
    assert!(
        !changed2,
        "no pending flag + unchanged index mtime ⇒ poll short-circuits"
    );
}

/// With a background worker wired (`git_worker_available = true`), a
/// cache-miss in the git-status path must NOT spawn `git status` inline.
/// It bumps the generation, enqueues exactly one request into the outbox
/// (`pending_git_requests`), stamps `last_git_request_at`, and returns an
/// empty map for this frame — the real markers arrive later via
/// `git_worker.results`. Locks the outbox contract `flush_git_requests`
/// (and the run loop) depend on.
#[test]
fn git_worker_available_enqueues_request_instead_of_spawning() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap_or_else(|_| tmp.path().to_path_buf());
    let run_git = |args: &[&str]| {
        let status = crate::git::test_support::git_command(&root)
            .args(args)
            .fork_status()
            .expect("spawn git");
        assert!(status.success(), "git {args:?} failed");
    };
    run_git(&["init", "-q", "--initial-branch=main"]);
    std::fs::write(root.join("file.txt"), "v1\n").unwrap();
    run_git(&["add", "file.txt"]);
    run_git(&["commit", "-q", "-m", "v1"]);

    let mut s = test_state();
    s.active_project_mut().left.listing.dir = root.clone();
    s.active_project_mut().start_dir = root.clone();
    s.update_repo_root(crate::app::state::Side::Left, &root); // sets current_repo_root

    // Wire the "worker" and force a clean cache-miss baseline so the
    // asserted call takes the enqueue branch deterministically.
    s.git_worker_available = true;
    s.active_project_mut().left.git_cache.git_status_cache = None;
    s.active_project_mut()
        .left
        .git_cache
        .pending_git_requests
        .clear();
    let gen_before = s.active_project().left.git_cache.git_generation;

    let key = s.compute_git_mtime_key_fast(crate::app::state::Side::Left);
    let map = s.git_file_statuses_cached(crate::app::state::Side::Left, &root, false, key);

    assert!(
        map.is_empty(),
        "no cache yet → the worker path returns an empty map this frame (markers arrive async)"
    );
    assert_eq!(
        s.active_project().left.git_cache.pending_git_requests.len(),
        1,
        "exactly one request enqueued for the run loop to flush"
    );
    let req = &s.active_project().left.git_cache.pending_git_requests[0];
    assert_eq!(
        s.active_project()
            .left
            .git_cache
            .current_repo_root
            .as_deref(),
        Some(req.repo_root.as_path()),
        "request carries the current repo root"
    );
    assert_eq!(
        s.active_project().left.git_cache.git_generation,
        gen_before.wrapping_add(1),
        "generation bumped once"
    );
    assert_eq!(
        req.generation,
        s.active_project().left.git_cache.git_generation,
        "enqueued request stamped with the bumped generation"
    );
    assert_eq!(
        req.project, s.active,
        "enqueued request stamped with the project that asked"
    );
    assert!(
        s.active_project()
            .left
            .git_cache
            .last_git_request_at
            .is_some(),
        "request-sent timestamp stamped for the activity overlay"
    );
}

/// Regression (status-bar flicker): the git poll used to null the status cache
/// before handing the re-walk to the async worker, blanking the dirty star +
/// gutter markers for the ~1 poll the walk took — which reads as a flicker under
/// worktree churn (a running build fires a working-tree event every poll). A
/// forced re-walk with a live worker must ENQUEUE the fresh walk yet keep
/// showing the current (stale-but-same-repo) markers until it lands.
#[test]
fn forced_rewalk_keeps_stale_markers_and_star_instead_of_blanking() {
    use crate::app::state::Side;
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap_or_else(|_| tmp.path().to_path_buf());
    let run_git = |args: &[&str]| {
        let status = crate::git::test_support::git_command(&root)
            .args(args)
            .fork_status()
            .expect("spawn git");
        assert!(status.success(), "git {args:?} failed");
    };
    run_git(&["init", "-q", "--initial-branch=main"]);
    std::fs::write(root.join("file.txt"), "v1\n").unwrap();
    run_git(&["add", "file.txt"]);
    run_git(&["commit", "-q", "-m", "v1"]);

    let mut s = test_state();
    s.active_project_mut().left.listing.dir = root.clone();
    s.update_repo_root(Side::Left, &root);
    s.git_worker_available = true;

    // Seed a populated cache stamped with the CURRENT mtimes, so the reuse check
    // would normally skip the walk — `force` must re-walk anyway. This is exactly
    // the poll's `force_rewalk` case: a working-tree edit moves no
    // `.git/index`/`HEAD` mtime, so only the flag forces a fresh walk.
    let (idx, head) = s
        .compute_git_mtime_key_fast(Side::Left)
        .expect("repo mtimes");
    s.active_project_mut().left.git_cache.git_status_cache =
        Some(crate::app::state::GitStatusCache {
            repo_root: root.clone(),
            index_mtime: idx,
            head_mtime: head,
            entries: vec![crate::git::status::StatusEntry {
                rela_path: "file.txt".to_string(),
                staged: None,
                unstaged: Some(crate::ui::list_view::GitChange::Modified),
                untracked: false,
            }],
        });
    s.active_project_mut()
        .left
        .git_cache
        .pending_git_requests
        .clear();
    let gen_before = s.active_project().left.git_cache.git_generation;

    let map = s.git_file_statuses_cached(Side::Left, &root, true, Some((idx, head)));

    // The markers survive the async window — NOT blanked (the flicker fix).
    assert!(
        map.contains_key("file.txt"),
        "forced re-walk must keep the current markers, not blank them"
    );
    // ...and the fresh walk is still enqueued off-thread.
    assert_eq!(
        s.active_project().left.git_cache.pending_git_requests.len(),
        1,
        "forced re-walk still enqueues the async walk"
    );
    assert_eq!(
        s.active_project().left.git_cache.git_generation,
        gen_before.wrapping_add(1),
        "generation bumped once for the enqueued walk"
    );
    // The dirty star holds steady too — `compute_git_info_fast` reads the
    // retained (non-nulled) cache, so it stays `main*` rather than flipping to
    // `main` for the frame the async walk is in flight.
    assert_eq!(
        s.compute_git_info_fast(Side::Left).as_deref(),
        Some("main*"),
        "the dirty star holds steady across the forced re-walk"
    );
}

/// `tool_root` — the shared root for grep `F` / find / MCP search / harpoon —
/// resolves per column with three fallbacks: the column's own worktree root,
/// then PROJECT_HOME, then its listing dir.
#[test]
fn tool_root_prefers_worktree_then_project_home_then_listing() {
    use crate::app::state::Side;
    let mut s = test_state();
    s.active_project_mut().left.listing.dir = PathBuf::from("/list/a");
    s.active_project_mut().home = None;
    s.active_project_mut().left.git_cache.current_repo_root = None;

    // No repo, no PROJECT_HOME → the listing dir.
    assert_eq!(s.tool_root(Side::Left), PathBuf::from("/list/a"));

    // PROJECT_HOME set, still no repo → PROJECT_HOME.
    s.active_project_mut().home = Some(PathBuf::from("/proj"));
    assert_eq!(s.tool_root(Side::Left), PathBuf::from("/proj"));

    // Inside a repo → the worktree root wins over PROJECT_HOME.
    s.active_project_mut().left.git_cache.current_repo_root = Some(PathBuf::from("/repo/a"));
    assert_eq!(s.tool_root(Side::Left), PathBuf::from("/repo/a"));
}

/// `harpoon_root` deliberately DROPS tool_root's listing-dir fallback: outside a
/// repo with no PROJECT_HOME it returns `None` (harpoon disabled) rather than
/// spawning a per-dir bookmark file. The `None` arm is what distinguishes it
/// from `tool_root` and was previously reached only indirectly — a regression
/// copying tool_root's listing fallback in would compile and pass every test.
#[test]
fn harpoon_root_has_no_listing_fallback_unlike_tool_root() {
    use crate::app::state::Side;
    let mut s = test_state();
    s.active_project_mut().left.listing.dir = PathBuf::from("/list/a");
    s.active_project_mut().home = None;
    s.active_project_mut().left.git_cache.current_repo_root = None;

    // No repo, no PROJECT_HOME → None (NOT the listing dir — the contrast with
    // tool_root, which returns /list/a here).
    assert_eq!(s.harpoon_root(Side::Left), None);
    assert_eq!(s.tool_root(Side::Left), PathBuf::from("/list/a"));

    // PROJECT_HOME set → Some(project_home).
    s.active_project_mut().home = Some(PathBuf::from("/proj"));
    assert_eq!(s.harpoon_root(Side::Left), Some(PathBuf::from("/proj")));

    // Inside a repo → the worktree root wins.
    s.active_project_mut().left.git_cache.current_repo_root = Some(PathBuf::from("/repo/a"));
    assert_eq!(s.harpoon_root(Side::Left), Some(PathBuf::from("/repo/a")));
}

/// `compute_git_info_fast` memoizes the branch string by `HEAD`'s mtime:
/// a matching `(repo_root, mtime)` key reuses the cached value WITHOUT
/// re-opening gix, and a differing key re-resolves. Proven without relying
/// on filesystem mtime granularity by poisoning the cache directly.
#[test]
fn compute_git_info_fast_memoizes_branch_by_head_mtime() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap_or_else(|_| tmp.path().to_path_buf());
    let run_git = |args: &[&str]| {
        let status = crate::git::test_support::git_command(&root)
            .args(args)
            .fork_status()
            .expect("spawn git");
        assert!(status.success(), "git {args:?} failed");
    };
    run_git(&["init", "-q", "--initial-branch=main"]);
    std::fs::write(root.join("file.txt"), "v1\n").unwrap();
    run_git(&["add", "file.txt"]);
    run_git(&["commit", "-q", "-m", "v1"]);

    let mut s = test_state();
    s.active_project_mut().left.listing.dir = root.clone();
    s.active_project_mut().start_dir = root.clone();
    s.update_repo_root(crate::app::state::Side::Left, &root); // sets current_repo_root + current_gitdir

    // First resolve opens gix and seeds the cache.
    assert_eq!(
        s.compute_git_info_fast(crate::app::state::Side::Left)
            .as_deref(),
        Some("main")
    );
    let (cached_root, cached_mtime, _) = s
        .active_project()
        .left
        .git_cache
        .head_branch_cache
        .clone()
        .expect("first resolve seeds the branch cache");
    assert_eq!(cached_root, root);

    // Cache HIT: poison the stored string but keep the (root, mtime) key.
    // A matching key must reuse the poisoned value — proving no gix re-open.
    s.active_project_mut().left.git_cache.head_branch_cache =
        Some((cached_root.clone(), cached_mtime, "POISONED".to_string()));
    assert_eq!(
        s.compute_git_info_fast(crate::app::state::Side::Left)
            .as_deref(),
        Some("POISONED"),
        "matching HEAD mtime must reuse the cached branch without re-resolving"
    );

    // Cache MISS: force the stored mtime stale. A differing key must
    // re-resolve via gix, recover the real branch, and re-cache.
    s.active_project_mut().left.git_cache.head_branch_cache =
        Some((cached_root, std::time::UNIX_EPOCH, "POISONED".to_string()));
    assert_eq!(
        s.compute_git_info_fast(crate::app::state::Side::Left)
            .as_deref(),
        Some("main"),
        "stale HEAD mtime must re-resolve the branch"
    );
    assert_eq!(
        s.active_project()
            .left
            .git_cache
            .head_branch_cache
            .as_ref()
            .map(|(_, _, b)| b.as_str()),
        Some("main"),
        "re-resolve refreshes the cache entry"
    );
}

#[test]
fn compute_git_mtime_key_fast_tracks_branch_ref_updates() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    crate::git::test_support::run_git(root, &["init"]);

    // Initial commit so we have a branch ref
    std::fs::write(root.join("f"), "data").unwrap();
    crate::git::test_support::run_git(root, &["add", "f"]);
    crate::git::test_support::run_git(root, &["commit", "-m", "init"]);

    let mut s = test_state();
    s.active_project_mut().left.listing.dir = root.to_path_buf();
    s.update_repo_root(crate::app::state::Side::Left, root);

    let (_, head_before) = s
        .compute_git_mtime_key_fast(crate::app::state::Side::Left)
        .unwrap();

    // A commit moves the branch ref (`refs/heads/<branch>`) and leaves
    // `.git/HEAD` — the symbolic pointer — untouched, so the key must follow the
    // resolved ref. Advance that ref's mtime directly instead of committing and
    // sleeping out the filesystem's mtime granularity: the requirement is
    // "the resolved ref is what's watched", and an explicit stamp tests it
    // deterministically rather than racing a 1 s-granularity filesystem.
    let head_contents = std::fs::read_to_string(root.join(".git/HEAD")).unwrap();
    let refname = head_contents
        .strip_prefix("ref: ")
        .expect("fresh repo has an attached HEAD")
        .trim();
    let ref_path = root.join(".git").join(refname);
    std::fs::File::options()
        .write(true)
        .open(&ref_path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(30))
        .unwrap();

    let (_, head_after) = s
        .compute_git_mtime_key_fast(crate::app::state::Side::Left)
        .unwrap();

    assert!(
        head_after > head_before,
        "fast poll must resolve the branch ref so commits trigger a re-walk"
    );
}

// ── count_files_in_dir_capped (R blast-radius walk, bounded) ──────
#[test]
fn count_files_capped_counts_under_cap_and_stops_at_cap() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    // 3 files at top + 2 in a subdir = 5 regular files (the dir itself
    // is not counted, matching what `remove_tree` unlinks).
    for i in 0..3 {
        fs::write(root.join(format!("f{i}")), "x").unwrap();
    }
    let sub = root.join("sub");
    fs::create_dir(&sub).unwrap();
    for i in 0..2 {
        fs::write(sub.join(format!("g{i}")), "x").unwrap();
    }

    // Under the cap → exact recursive count.
    assert_eq!(count_files_in_dir_capped(root, 100), 5);
    // Cap reached → walk stops; a return == cap means "at least cap"
    // (the prompt then shows `N+`).
    assert_eq!(count_files_in_dir_capped(root, 3), 3);
    // A zero cap walks nothing.
    assert_eq!(count_files_in_dir_capped(root, 0), 0);
}
