//! What a question or a prompt on screen acts on once an agent's folder has
//! landed under it, whose folder and keys are whose, and which folders are read
//! again (#60).

use super::gap::{settled, with_a_watcher};
use super::jumps::{land_all, navigate, open_b, serve};
use super::meanwhile::refresh_until;
use super::*;
use crate::app::Mode;
use crate::app::graveyard_ops::GraveyardOp;
use crate::app::state::Side;
use crate::app::watch::WatchNote;
use crate::git::test_support::run_git;
use crate::mcp_cmd::{McpCommand, McpResponse};

pub(super) fn worktree(path: &Path) -> McpCommand {
    let path = path.display().to_string();
    McpCommand::OpenWorktree { path }
}

/// `root/wa` and `root/wb`, clean worktrees of one repository.
pub(super) fn two_worktrees(root: &Path) -> [PathBuf; 2] {
    let repo = root.join("repo");
    std::fs::create_dir(&repo).unwrap();
    run_git(&repo, &["init", "-q", "--initial-branch=main"]);
    std::fs::write(repo.join("a.txt"), "text\n").unwrap();
    run_git(&repo, &["add", "-A"]);
    run_git(&repo, &["commit", "-q", "-m", "first"]);
    ["wa", "wb"].map(|name| {
        let tree = root.join(name);
        let at = tree.display().to_string();
        run_git(&repo, &["worktree", "add", "-q", "-b", name, &at]);
        tree
    })
}

/// `W d` names the worktree it asks about. `y` removes that one or none,
/// whatever an agent has opened since.
#[test]
fn the_worktree_removed_is_the_one_the_question_named() {
    for command in [navigate, worktree] {
        with_loop(|on| {
            let [wa, wb] = two_worktrees(on.here.parent().unwrap());
            on.keys(&format!(":cd {}\n", wa.display()));
            land_all(on);
            let slow = ReadWatch::holding(&wb);
            serve(on, command(&wb), None);
            slow.until_held();
            on.keys("Wd");
            let Mode::Prompting(asks) = &on.app.state.mode else {
                panic!("a question: {:?}", on.said());
            };
            assert!(asks.prefix.contains("/wa?"), "premise: {}", asks.prefix);
            slow.let_go();
            land_all(on);
            on.keys("y\n");
            assert!(wb.exists(), "wb, which nobody named, went: {}", on.said());
        });
    }
}

/// The file `M` was pressed on is the one that moves, or none does.
#[test]
fn a_file_moved_is_the_one_the_prompt_was_opened_on() {
    for command in [navigate, worktree] {
        with_loop(|on| {
            let (other, z) = (on.other(), on.here.join("z.txt"));
            on.on(&z);
            let slow = ReadWatch::holding(&other);
            serve(on, command(&other), None);
            slow.until_held();
            on.keys("M");
            slow.let_go();
            land_all(on);
            let to = on.here.parent().unwrap().join("moved.txt");
            on.keys(&format!("{}\n", to.display()));
            crate::patience::until("the move", Duration::from_millis(5), || {
                on.pass();
                to.exists() || on.said().contains("nothing")
            });
            assert!(other.join("o.txt").exists(), "{}", on.said());
        });
    }
}

/// `y` to a delete asked before an agent's folder landed is of the file asked
/// about.
#[test]
fn a_yes_after_an_agents_folder_lands_is_for_the_file_asked_about() {
    for command in [navigate, worktree] {
        with_loop(|on| {
            let (other, z) = (on.other(), on.here.join("z.txt"));
            on.on(&z);
            on.keys("dd");
            serve(on, command(&other), None);
            land_all(on);
            assert_eq!(on.dir(), other, "premise");
            let yes = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::empty());
            let effects = on.app.handle_remove_confirm_key(yes);
            assert!(
                matches!(&effects[..], [Effect::Graveyard(GraveyardOp::Archive { paths })]
                    if *paths == [z.clone()]),
            );
        });
    }
}

/// The user's `Enter` in `a` with `dd` after it, as an agent opens `b`: the
/// keys are for the folder they were typed for, whichever lands first.
#[test]
fn keys_for_the_users_folder_outlast_an_agents_b() {
    for agents_first in [false, true] {
        with_loop(|on| {
            let other = on.other();
            let (agents, theirs) = (ReadWatch::holding(&other), ReadWatch::holding(&on.sub));
            serve(on, worktree(&other), None);
            agents.until_held();
            on.keys("\ndd");
            theirs.until_held();
            let order = if agents_first {
                [&agents, &theirs]
            } else {
                [&theirs, &agents]
            };
            for slow in order {
                slow.let_go();
                on.land();
            }
            land_all(on);
            assert_eq!(on.app.state.col(Side::Left).listing.dir, on.sub, "premise");
            assert_eq!(
                on.asked_to_delete(),
                Some(&[on.sub.join("inner.txt")][..]),
                "the agent's first: {agents_first}, {:?}",
                on.said()
            );
        });
    }
}

/// A `d` typed at `b`'s rows, then `Esc` in the empty `b` an agent opens over
/// them, and again: the rows come back without the half-typed chord.
#[test]
fn esc_in_an_agents_b_ends_the_chord_too() {
    with_loop(|on| {
        let (sub, other) = (on.sub.clone(), on.other());
        open_b(on, &sub);
        land_all(on);
        on.keys("d");
        let slow = ReadWatch::holding(&other);
        serve(on, worktree(&other), None);
        slow.until_held();
        on.press(KeyCode::Esc);
        assert_eq!(on.dir(), other, "the chord alone");
        on.press(KeyCode::Esc);
        assert_eq!(on.dir(), sub, "premise: given up");
        on.keys("d");
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// While the user's folder never answers an agent is refused each time, and is
/// served once the user has given it up.
#[test]
fn an_agent_is_served_once_a_dead_folder_is_given_up() {
    for command in [navigate, worktree] {
        with_loop(|on| {
            let other = on.other();
            let slow = ReadWatch::holding(&on.sub);
            on.keys("\n");
            slow.until_held();
            for _ in 0..3 {
                let answer = serve(on, command(&other), None).try_recv();
                assert!(matches!(answer, Ok(McpResponse::Error { .. })));
            }
            on.press(KeyCode::Esc);
            let answer = serve(on, command(&other), None);
            land_all(on);
            assert_eq!(on.dir(), other);
            assert!(matches!(answer.try_recv(), Ok(McpResponse::Ok { .. })));
        });
    }
}

/// An agent that goes through the files of a folder that never answers leaves
/// the user able to open one that does.
#[test]
fn an_agent_on_a_dead_disk_leaves_the_user_their_folders() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        for n in 0..40 {
            let file = on.sub.join(format!("f{n:02}.txt"));
            std::fs::write(&file, "").unwrap();
            serve(on, navigate(&file), None);
            slow.until_held();
        }
        let other = on.other();
        on.keys(":cd ../other\n");
        land_all(on);
        assert_eq!(on.dir(), other, "{:?}", on.said());
    });
}

/// The watcher says it listens to every column in view.
pub(super) fn all_watched(on: &mut Loop) {
    let state = &on.app.state;
    let sides = state.active_sides();
    let listed = sides
        .map(|side| state.col(side).listing.dir.clone())
        .collect();
    let number = on.app.runtime.listing_refresh.watch_asked;
    let note = WatchNote::Listening { number, listed };
    on.app.runtime.watch_notes.land(note);
    on.pass();
}

fn names(on: &Loop, side: Side) -> Vec<String> {
    let rows = on.app.state.col(side).rows.iter();
    rows.map(|row| row.display.clone()).collect()
}

/// Where `other` is opened.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    A,
    B,
    /// In `b`, with the user back in `a` before it is watched.
    BesideTheUser,
    AnotherProject,
}

/// Open `other` in `place`, with a watcher that hasn't said it listens there.
fn open_other(on: &mut Loop, place: Place) -> Side {
    let other = on.other();
    match place {
        Place::A => on.keys(":cd ../other\n"),
        Place::B | Place::BesideTheUser => open_b(on, &other),
        Place::AnotherProject => {
            let y = on.app.add_test_project(&other);
            on.app.switch_project(y);
        }
    }
    land_all(on);
    if place == Place::BesideTheUser {
        on.app
            .state
            .active_project_mut()
            .vsplit
            .as_mut()
            .unwrap()
            .focus = Side::Left;
    }
    on.app.sync_watch(&mut on.ctx);
    match place {
        Place::A | Place::AnotherProject => Side::Left,
        Place::B | Place::BesideTheUser => Side::Right,
    }
}

const PLACES: [Place; 4] = [
    Place::A,
    Place::B,
    Place::BesideTheUser,
    Place::AnotherProject,
];

/// A file made, removed or renamed after the folder was read and before it is
/// watched shows, wherever the folder is.
#[test]
fn each_change_before_the_watch_shows_in_each_place() {
    type Change = (fn(&Path), &'static str);
    let changes: [Change; 3] = [
        (
            |dir| std::fs::write(dir.join("new.txt"), "").unwrap(),
            "new.txt o.txt",
        ),
        (|dir| std::fs::remove_file(dir.join("o.txt")).unwrap(), ""),
        (
            |dir| std::fs::rename(dir.join("o.txt"), dir.join("new.txt")).unwrap(),
            "new.txt",
        ),
    ];
    for place in PLACES {
        for (change, wanted) in changes {
            with_loop(|on| {
                let other = on.other();
                settled(&other);
                with_a_watcher(on);
                let start = on.ctx.last_refresh;
                let side = open_other(on, place);
                refresh_until(on, start, 0..5, |_| false);
                assert_eq!(names(on, side).join(" "), "o.txt", "premise");
                change(&other);
                all_watched(on);
                refresh_until(on, start, 5..12, |_| false);
                assert_eq!(names(on, side).join(" "), wanted, "{place:?}");
            });
        }
    }
}

/// A folder that stood still is read once as it opens, wherever it is.
#[test]
fn a_folder_that_stood_still_is_read_once_in_each_place() {
    for place in PLACES {
        with_loop(|on| {
            let other = on.other();
            settled(&other);
            with_a_watcher(on);
            let start = on.ctx.last_refresh;
            // Another project's list is its own from before.
            let before = usize::from(place == Place::AnotherProject);
            let reads = ReadWatch::counting(&other);
            open_other(on, place);
            refresh_until(on, start, 0..5, |_| false);
            all_watched(on);
            refresh_until(on, start, 5..12, |_| false);
            assert_eq!(reads.reads(), 1 + before, "{place:?}");
        });
    }
}

/// The watcher's word on a folder arrives after the column has left it. Back in
/// that folder, before the watcher has caught up, a file is made there.
#[test]
fn a_late_word_on_a_folder_left_does_not_stand_for_its_next_watch() {
    with_loop(|on| {
        let (other, root) = (on.other(), on.here.parent().unwrap().to_path_buf());
        settled(&other);
        settled(&root);
        with_a_watcher(on);
        let start = on.ctx.last_refresh;
        for keys in [":cd ../other\n", "u"] {
            on.keys(keys);
            land_all(on);
            refresh_until(on, start, 0..1, |_| false);
            on.app.sync_watch(&mut on.ctx);
        }
        assert_eq!(on.dir(), root, "premise");
        // The first was asked for the folder it started in.
        let listens = |on: &mut Loop, number: u64, dir: &Path| {
            let listed = vec![dir.to_path_buf()];
            let note = WatchNote::Listening { number, listed };
            on.app.runtime.watch_notes.land(note);
            on.pass();
        };
        listens(on, 2, &other);
        on.keys(&format!(":cd {}\n", other.display()));
        land_all(on);
        refresh_until(on, start, 1..6, |_| false);
        on.app.sync_watch(&mut on.ctx);

        std::fs::write(other.join("0late.txt"), "").unwrap();
        assert_eq!(on.app.runtime.listing_refresh.watch_asked, 4, "premise");
        listens(on, 3, &root);
        listens(on, 4, &other);
        refresh_until(on, start, 6..15, |_| false);
        let names = names(on, Side::Left);
        assert!(names.contains(&"0late.txt".to_owned()), "{names:?}");
    });
}
