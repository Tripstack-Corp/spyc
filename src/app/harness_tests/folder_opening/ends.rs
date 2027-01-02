//! How an opening ends when the user or an agent has moved on since it began,
//! and what is saved while one is under way (#60).

use super::jumps::{land_all, navigate, open_b, serve};
use super::*;
use crate::app::state::{Focus, Side};
use crate::mcp_cmd::McpResponse;
use crate::state::sessions::{SavedColumn, SavedVsplit};

/// `b` in `sub`, which has a pick, and the user in it.
fn b_in_sub(on: &mut Loop) {
    let sub = on.sub.clone();
    open_b(on, &sub);
    land_all(on);
    assert_eq!(on.dir(), sub, "premise: `b` is open");
    on.app.state.cur_mut().picks.insert(&sub.join("later.txt"));
}

fn focus_a(on: &mut Loop) {
    on.ctrl('a');
    on.keys("a");
    assert_eq!(on.app.state.focused_side(), Side::Left, "premise");
}

/// The user goes to `a` while `b` opens. It fails, and they stay there: the
/// `b` that comes back had the keyboard once, but not now.
#[test]
fn a_failed_b_leaves_the_user_in_the_column_they_went_to() {
    with_loop(|on| {
        b_in_sub(on);
        let other = on.other();
        let slow = ReadWatch::holding(&other);
        open_b(on, &other);
        slow.until_held();
        focus_a(on);
        slow.fail();
        land_all(on);
        assert_eq!(on.app.state.col(Side::Right).listing.dir, on.sub);
        assert_eq!(on.app.state.focused_side(), Side::Left);
        assert_eq!(on.dir(), on.here);
    });
}

/// A session saved while `b` opens keeps what `b` is opened over, since that is
/// what a folder that never answers leaves. Once it is open, it is saved.
#[test]
fn a_save_while_b_opens_keeps_what_it_covers() {
    with_loop(|on| {
        b_in_sub(on);
        let (sub, other) = (on.sub.clone(), on.other());
        let slow = ReadWatch::holding(&other);
        open_b(on, &other);
        slow.until_held();
        let saved = on.app.saved_vsplit().expect("a split");
        assert_eq!(saved.right_cwd.as_ref(), Some(&sub));
        let picks = saved.right_column.map(|column| column.picks);
        assert_eq!(picks, Some(vec![sub.join("later.txt")]));

        let opening = on.app.session_fingerprint();
        slow.let_go();
        land_all(on);
        assert_ne!(on.app.session_fingerprint(), opening, "it isn't saved");
        let saved = on.app.saved_vsplit().expect("a split");
        assert_eq!(saved.right_cwd, Some(other));
    });
    with_loop(|on| {
        let z = on.here.join("z.txt");
        on.on(&z);
        on.ctrl('s');
        on.keys("|");
        on.land();
        assert!(on.app.view.project().right_pager.is_some(), "premise");
        let other = on.other();
        let slow = ReadWatch::holding(&other);
        open_b(on, &other);
        slow.until_held();
        let saved = on.app.saved_vsplit().expect("a split");
        assert_eq!((saved.preview_path, saved.right_cwd), (Some(z), None));
    });
}

/// A project whose folder the user gave up shows nothing. One worker reads it
/// again, taking no key from the user and however many refreshes come, and it
/// is listed once it answers. A path in it that the pane printed opens it.
#[test]
fn a_folder_given_up_before_it_was_read_is_listed_by_a_refresh() {
    for by_refresh in [true, false] {
        with_loop(|on| {
            let start = on.ctx.last_refresh;
            let other = on.other();
            let slow = ReadWatch::holding(&other);
            on.app.open_project_now(&other);
            slow.until_held();
            on.press(KeyCode::Esc);
            assert!(!on.app.state.a_folder_is_opening(), "premise");
            assert_eq!(on.dir(), other, "premise");
            if by_refresh {
                on.settle();
                let again = || slow.reads() == 2;
                crate::patience::until("another read", Duration::from_millis(1), again);
                on.app.state.refresh_listing();
                super::meanwhile::refresh_until(on, start, 0..6, |_| false);
                assert!(!on.app.state.a_folder_is_opening(), "`Esc` is undone");
                assert_eq!(slow.reads(), 2, "one at a time");
                slow.let_go();
                while on.app.state.cur().rows.is_empty() {
                    on.land();
                }
            } else {
                slow.let_go();
                let lines = vec!["see o.txt".to_owned()];
                on.app.goto_file_navigate(lines, other.clone(), false);
                land_all(on);
            }
            assert_eq!(on.app.state.cur().rows.len(), 1);
            assert_eq!(slow.reads_on_this_thread(), 0);
        });
    }
}

/// A mistyped path, asked for by an agent or by a script while a new project's
/// own folder is slow, doesn't leave that project blank.
#[test]
fn a_bad_path_in_a_new_project_leaves_its_folder_to_be_listed() {
    for scripts in [false, true] {
        with_loop(|on| {
            let start = on.ctx.last_refresh;
            let other = on.other();
            let slow = ReadWatch::holding(&other);
            on.app.open_project_now(&other);
            slow.until_held();
            let nowhere = other.join("nowhere");
            if scripts {
                on.app.navigate(&nowhere.display().to_string(), "lua");
                land_all(on);
            } else {
                let answer = serve(on, navigate(&nowhere), None);
                assert!(matches!(answer.try_recv(), Ok(McpResponse::Error { .. })));
            }
            assert!(on.app.state.cur().rows.is_empty(), "premise");
            slow.let_go();
            let listed = |on: &Loop| !on.app.state.cur().rows.is_empty();
            super::meanwhile::refresh_until(on, start, 0..60, listed);
            assert_eq!(on.app.state.cur().rows.len(), 1);
        });
    }
}

/// An agent that removed a tree waits for the columns that were in it, not for
/// one on a disk that never answers, nor for a project that has closed.
#[test]
fn a_removal_is_answered_whatever_another_column_is_waiting_for() {
    // The folder never found, relative to the root, the tree removed, and
    // whether the project closes.
    for (stuck, tree, closes) in [
        ("here/sub", "here/0dir", false),
        ("other", "here/sub", false),
        ("here/sub", "here/sub", true),
    ] {
        with_loop(|on| {
            b_in_sub(on);
            let other = on.other();
            let root = on.here.parent().unwrap().to_path_buf();
            let project = on.app.state.active;
            let look = (Side::Right, root.join(stuck));
            on.app.runtime.project_mut().gone_looks.push(look);
            let (reply, answer) = std::sync::mpsc::channel();
            let response = McpResponse::Ok {
                message: "removed".into(),
            };
            on.app.answer_once_home(root.join(tree), response, reply);
            if closes {
                let y = on.app.add_test_project(&other);
                on.app.make_active(y);
                on.app.remove_test_project(project);
            }
            on.settle();
            assert!(answer.try_recv().is_ok(), "{stuck}, {tree}");
        });
    }
}

/// An agent's mistyped path, in the column a session is still putting back,
/// doesn't cost the user that column.
#[test]
fn a_bad_path_in_a_column_being_restored_leaves_it_restoring() {
    for in_its_list in [false, true] {
        with_loop(|on| {
            let other = on.other();
            let saved = SavedVsplit {
                width_pct: 42,
                full_height: false,
                focus_right: true,
                preview_path: None,
                right_cwd: Some(other.clone()),
                right_column: Some(SavedColumn {
                    filter: Some("*.txt".into()),
                    ..SavedColumn::default()
                }),
            };
            let slow = ReadWatch::holding(&other);
            // As a restore puts it before the split.
            on.app.state.active_project_mut().focus = Focus::Pane;
            on.app.restore_vsplit(&saved, true);
            slow.until_held();
            if in_its_list {
                on.app.state.active_project_mut().focus = Focus::FileList;
            }
            let answer = serve(on, navigate(&other.join("nowhere")), None);
            on.land();
            assert!(matches!(answer.try_recv(), Ok(McpResponse::Error { .. })));
            assert_eq!(on.app.state.pane_focused(), !in_its_list);
            let still = on.app.saved_vsplit().expect("a split");
            assert_eq!(still.right_cwd, saved.right_cwd);
            assert_eq!(still.right_column, saved.right_column);
            slow.let_go();
            land_all(on);
            let shape = on.app.state.active_project().vsplit.expect("a split");
            assert_eq!((shape.width_pct, shape.focus), (42, Side::Right));
            let b = on.app.state.get_col(Side::Right).expect("a `b`");
            assert_eq!((b.listing.dir.clone(), b.rows.len()), (other, 1));
            assert_eq!(b.temp_filter.as_deref(), Some("*.txt"));
        });
    }
}

/// `gf` that fails gives the pane its keys back only from the list they were
/// taken to.
#[test]
fn a_failed_jump_from_the_pane_leaves_a_user_who_went_to_the_other_column() {
    with_loop(|on| {
        b_in_sub(on);
        focus_a(on);
        let (here, other) = (on.here.clone(), on.other());
        assert!(on.app.open_landed_tab_in("cat", &here), "premise: a tab");
        on.app.state.active_project_mut().focus = Focus::Pane;
        let slow = ReadWatch::holding(&other);
        let lines = vec!["see ../other/o.txt".to_owned()];
        on.app.goto_file_navigate(lines, here, false);
        slow.until_held();
        on.app
            .state
            .active_project_mut()
            .vsplit
            .as_mut()
            .unwrap()
            .focus = Side::Right;
        slow.fail();
        land_all(on);
        assert!(!on.app.state.pane_focused());
        assert_eq!(on.app.state.focused_side(), Side::Right);
    });
}

/// The user comes to an agent's project while it opens a folder, so they are
/// told that it failed.
#[test]
fn a_user_who_has_come_to_the_project_is_told_its_folder_failed() {
    with_loop(|on| {
        let other = on.other();
        let deep = other.join("0deep");
        std::fs::create_dir(&deep).unwrap();
        let y = on.app.add_test_project(&other);
        on.app.state.flash_info("the user's");
        let slow = ReadWatch::holding(&deep);
        let _answer = serve(on, navigate(&deep), Some(y));
        slow.until_held();
        on.app.make_active(y);
        slow.fail();
        land_all(on);
        assert!(on.said().contains("couldn't go there"), "{:?}", on.said());
    });
}

/// What a landing puts back was not watched meanwhile, so it is read again.
#[test]
fn a_b_that_comes_back_is_read_again() {
    with_loop(|on| {
        b_in_sub(on);
        let other = on.other();
        let slow = ReadWatch::holding(&other);
        open_b(on, &other);
        slow.until_held();
        on.app.state.folders.relist = false;
        on.press(KeyCode::Esc);
        assert_eq!(on.dir(), on.sub, "premise");
        assert!(on.app.state.folders.relist);
    });
}
