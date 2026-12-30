//! What a user meets seldom as folders open off the loop, each a small loss
//! when it goes wrong (#60): a history out of order, a preview that comes back
//! uninvited, a file that shows late or a folder that never opens.

use super::jumps::{land_all, navigate, open_b, serve};
use super::meanwhile::{lists, refresh_until};
use super::ninth::worktree;
use super::*;
use crate::app::file_ops::FileOutcome;
use crate::app::state::Side;

/// Wait for `reads` folder reads to have ended, without taking them. The look
/// an `Esc` starts isn't one.
fn until_read(on: &mut Loop, reads: usize) {
    let landed = &mut on.app.runtime.file_results;
    crate::patience::until("the reads", Duration::from_millis(1), || {
        let count = std::cell::Cell::new(0);
        landed.any(|(_, outcome)| {
            let read = matches!(
                outcome,
                FileOutcome::FolderOpened { .. } | FileOutcome::Relisted { .. }
            );
            count.set(count.get() + usize::from(read));
            false
        });
        count.get() >= reads
    });
}

/// A path chosen from `J`'s history goes back to its top, one in a mounted
/// archive too, which opens with no read.
#[test]
fn a_jump_into_a_mounted_archive_goes_back_to_the_top_of_the_history() {
    use super::super::archive::{build_zip, mount_inline};
    with_loop(|on| {
        let archive = on.here.join("pkg.zip");
        build_zip(&archive);
        let staging = on.here.parent().unwrap().join("staging");
        mount_inline(&mut on.app, &archive, &staging);
        let inside = archive.join("src").display().to_string();
        on.app.state.jump_history.push(&inside);
        on.app.state.jump_history.push("/elsewhere");
        on.keys("J");
        on.press(KeyCode::Esc);
        on.keys(" ");
        assert!(on.app.view.pending_jump_history.is_some(), "premise");
        on.app.snapshot_pane_routing();
        on.keys("j\n");
        assert_eq!(on.dir(), archive.join("src"), "premise");
        let newest = on.app.state.jump_history.entries().last().cloned();
        assert_eq!(newest, Some(inside));
    });
}

/// The user's folder has landed under a `^a`, so what they typed for it waits,
/// and an agent's opens in the same column. A key typed now follows theirs.
#[test]
fn a_key_typed_behind_a_chord_is_not_the_agents_folders() {
    with_loop(|on| {
        let other = on.other();
        on.keys("\nd");
        on.ctrl('a');
        on.land();
        assert_eq!(on.dir(), on.sub, "premise");
        let slow = ReadWatch::holding(&other);
        serve(on, navigate(&other), None);
        slow.until_held();
        assert!(on.app.state.folders.typed_ahead.is_some(), "premise");
        on.app.state.resolver.cancel();
        on.keys("d");
        let inner = on.sub.join("inner.txt");
        assert_eq!(on.asked_to_delete(), Some(&[inner][..]));
    });
}

/// The user asks for a `b` of their own over one an agent is opening. Theirs
/// owes them no preview, so closing it leaves one column.
#[test]
fn a_users_b_over_an_agents_brings_no_preview_back() {
    with_loop(|on| {
        let (sub, other, z) = (on.sub.clone(), on.other(), on.here.join("z.txt"));
        on.on(&z);
        on.ctrl('s');
        on.keys("|");
        on.land();
        assert!(on.app.view.project().right_pager.is_some(), "premise");
        let slow = ReadWatch::holding(&other);
        serve(on, worktree(&other), None);
        slow.until_held();
        open_b(on, &sub);
        land_all(on);
        assert_eq!(on.dir(), sub, "premise");
        on.ctrl('s');
        on.keys("x");
        assert!(on.app.state.get_col(Side::Right).is_none(), "premise");
        assert!(on.app.view.project().right_pager.is_none());
    });
}

/// The `b` that comes back when another doesn't open is a folder that wasn't
/// watched meanwhile: it is looked at again once it is.
#[test]
fn a_b_that_comes_back_lists_what_changed_before_it_was_watched_again() {
    with_loop(|on| {
        let (sub, other) = (on.sub.clone(), on.other());
        super::gap::settled(&sub);
        open_b(on, &sub);
        land_all(on);
        super::gap::with_a_watcher(on);
        let start = on.ctx.last_refresh;
        super::ninth::all_watched(on);
        refresh_until(on, start, 0..5, |_| false);
        let _slow = ReadWatch::holding(&other);
        open_b(on, &other);
        on.app.sync_watch(&mut on.ctx);
        on.press(KeyCode::Esc);
        assert_eq!(on.dir(), sub, "premise");
        on.app.sync_watch(&mut on.ctx);
        // The refresh its return asks for comes and goes.
        refresh_until(on, start, 5..10, |_| false);
        std::fs::write(sub.join("0late.txt"), "").unwrap();
        super::ninth::all_watched(on);
        refresh_until(on, start, 10..16, |on| lists(on, "0late"));
        assert!(lists(on, "0late"));
    });
}

/// `^L`'s read is out as a refresh lists a newer file: the older read isn't to
/// take the file off the list again.
#[test]
fn an_older_reread_does_not_undo_a_newer_listing() {
    with_loop(|on| {
        on.ctrl('l');
        until_read(on, 1);
        std::fs::write(on.here.join("0late.txt"), "").unwrap();
        on.app.state.refresh_listing();
        assert!(lists(on, "0late"), "premise");
        on.pass();
        assert!(lists(on, "0late"));
    });
}

/// A second `^L` while the first's read is out reads again after it.
#[test]
fn ctrl_l_twice_lists_what_came_between() {
    with_loop(|on| {
        on.ctrl('l');
        until_read(on, 1);
        std::fs::write(on.here.join("0late.txt"), "").unwrap();
        on.ctrl('l');
        for _ in 0..40 {
            on.pass();
            if lists(on, "0late") {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(lists(on, "0late"));
    });
}

/// A folder given up four times is tried again: what those reads found is
/// taken, and what has changed since is looked for.
#[test]
fn a_folder_opened_from_an_old_read_lists_what_came_since() {
    with_loop(|on| {
        let start = on.ctx.last_refresh;
        for n in 1..=4 {
            on.keys("\n");
            until_read(on, n);
            on.press(KeyCode::Esc);
        }
        std::fs::write(on.sub.join("0late.txt"), "").unwrap();
        let reads = ReadWatch::counting(&on.sub);
        on.keys("\n");
        assert_eq!(reads.reads(), 0, "premise: no read of its own");
        on.pass();
        assert_eq!(on.dir(), on.sub, "premise");
        refresh_until(on, start, 0..6, |on| lists(on, "0late"));
        assert!(lists(on, "0late"));
    });
}

/// The reads given up in one project serve that project alone: another opens
/// the same folder with a read of its own.
#[test]
fn a_folder_given_up_in_one_project_opens_in_another() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        for _ in 0..4 {
            on.keys("\n");
            on.press(KeyCode::Esc);
        }
        let (here, sub) = (on.here.clone(), on.sub.clone());
        let y = on.app.add_test_project(&here);
        on.app.make_active(y);
        on.app.state.refresh_listing();
        on.on(&sub);
        on.keys("\n");
        slow.let_go();
        for _ in 0..80 {
            on.pass();
            if on.dir() == sub {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(on.dir(), sub);
    });
}
