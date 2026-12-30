//! What is typed and changed while a folder opens off the loop (#60), widely swept.

use super::meanwhile::{lists, opens, read_now, refresh_until};
use super::*;
use crate::app::Mode;
use crate::app::Wake;
use crate::app::graveyard_ops::GraveyardOutcome;
use crate::app::inventory_ops::{InventoryOp, YankSource, run_inventory_op};
use crate::app::state::{Side, ZoomTarget};

/// Everything a run of keys can change, with the test's own root taken out.
#[derive(Debug, PartialEq)]
struct State {
    dir: String,
    view: String,
    row: String,
    picks: Vec<String>,
    inventory: Vec<String>,
    on_disk: Vec<String>,
    asked: Option<Vec<String>>,
    prompt: Option<String>,
    said: String,
    focused: String,
    filter: Option<String>,
    sort: String,
    pager_at: Option<usize>,
}

fn names<'a>(paths: impl Iterator<Item = &'a PathBuf>) -> Vec<String> {
    let mut names: Vec<_> = paths
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// `^` before a letter is Ctrl; `↓↑⇣⇡` are the page keys and the arrows.
fn type_keys(on: &mut Loop, keys: &str, mut after: impl FnMut(&mut Loop)) {
    let mut chars = keys.chars();
    while let Some(c) = chars.next() {
        // As each pass of the loop does before it waits for a key.
        on.app.snapshot_pane_routing();
        match c {
            '^' => on.ctrl(chars.next().unwrap()),
            '\n' => on.press(KeyCode::Enter),
            '↓' => on.press(KeyCode::PageDown),
            '↑' => on.press(KeyCode::PageUp),
            '⇣' => on.press(KeyCode::Down),
            '⇡' => on.press(KeyCode::Up),
            '⎋' => on.press(KeyCode::Esc),
            c => on.press(KeyCode::Char(c)),
        }
        after(on);
    }
}

/// Give each file in `dir` a time of its own, by its name. Files made close
/// together may share one, as a file system's clock can tick slowly, and which
/// do differs from run to run: sorted by time, two runs would then differ.
fn date_by_name(dir: &Path) {
    let files = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
    let mut files: Vec<_> = files.filter(|path| path.is_file()).collect();
    files.sort();
    let mut time = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    for path in files {
        time += Duration::from_secs(1);
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_times(std::fs::FileTimes::new().set_modified(time))
            .unwrap();
    }
}

/// Until all that the keys started has landed: folders, and what goes into the
/// inventory, out of it or to the graveyard.
fn land_what_was_started(on: &mut Loop) {
    loop {
        let runtime = &mut on.app.runtime;
        if on.app.state.a_folder_is_opening() {
            on.land();
        } else if runtime.inventory_results.awaited() > 0 {
            runtime.inventory_results.wait_for_one();
            on.pass();
        } else if runtime.graveyard.results.awaited() > 0 {
            runtime.graveyard.results.wait_for_one();
            on.pass();
        } else {
            break;
        }
    }
    drawn(&mut on.app);
}

fn state_after(set_up: fn(&mut Loop), keys: &str, ahead: bool) -> State {
    let mut found = None;
    with_loop(|on| {
        for n in 0..300 {
            let long = "x".repeat(n % 7);
            std::fs::write(on.sub.join(format!("file-{n:03}{long}.txt")), "").unwrap();
        }
        std::fs::create_dir(on.sub.join("0deep")).unwrap();
        std::fs::write(on.sub.join("0deep/a.txt"), "a\n").unwrap();
        std::fs::write(on.sub.join("0deep/b.txt"), "b\n").unwrap();
        std::fs::write(on.sub.join("file-000.txt"), "line\n".repeat(500)).unwrap();
        date_by_name(&on.sub);
        set_up(on);
        on.app.snapshot_pane_routing();
        drawn(&mut on.app);
        if ahead {
            // Every key is in before the first folder lands.
            let sub = on.sub.clone();
            let slow = ReadWatch::holding(&sub);
            on.keys("\n");
            type_keys(on, keys, |on| {
                drawn(&mut on.app);
            });
            slow.let_go();
            land_what_was_started(on);
        } else {
            on.keys("\n");
            land_what_was_started(on);
            type_keys(on, keys, land_what_was_started);
        }
        if keys.contains('M') {
            on.land();
        }
        land_what_was_started(on);
        drawn(&mut on.app);
        let root = on.here.parent().unwrap().display().to_string();
        let sub = std::fs::read_dir(&on.sub).unwrap();
        let on_disk: Vec<_> = sub.map(|e| e.unwrap().path()).collect();
        let col = on.app.state.cur();
        let rows = &col.rows;
        found = Some(State {
            dir: col.listing.dir.display().to_string().replace(&root, ""),
            view: format!("{:?}", col.view),
            row: rows
                .get(col.cursor.index)
                .map_or_default(|r| r.display.clone()),
            picks: names(col.picks.iter()),
            inventory: names(on.app.state.inventory.items().map(|i| &i.orig_path)),
            on_disk: names(on_disk.iter()),
            asked: on.asked_to_delete().map(|files| names(files.iter())),
            prompt: match &on.app.state.mode {
                Mode::Prompting(p) => Some(format!("{}{}", p.prefix, p.buffer)),
                Mode::Normal => None,
            }
            .map(|p| p.replace(&root, "")),
            said: on.said().replace(&root, ""),
            focused: format!("{:?}", on.app.state.focused_side()),
            filter: col.temp_filter.clone(),
            sort: format!("{:?} {}", col.sort_order, col.sort_reversed),
            pager_at: on.app.view.project().pager.as_ref().map(|p| p.scroll),
        });
    });
    found.unwrap()
}

const KEYS: &[&str] = &[
    "5jdd",
    "3l2jdd",
    "GGdd",
    "gglGkdd",
    "^f^fdd",
    "^f^bdd",
    "⇣ldd",
    "↓↓↑jdd",
    "l↓hdd",
    "tjtkdd",
    "tjtlGt]pdd",
    "t↓t[pR",
    "3dd",
    "↓3ddy",
    "↓ddyjdd",
    "tjjtR",
    "ddnjdd",
    "tjtyy",
    "↓yy",
    "jyy0p",
    "Gtyyup",
    "↓jyyuGp",
    "Tfile-00*\nR",
    "^TR",
    "/file-2\nnndd",
    "=file-1*\n↓dd",
    "S↓dd",
    "SS↓jdd",
    "\njdd",
    "\n↓dd",
    "\nu↓dd",
    "uGdd",
    "uu",
    "u\n↓dd",
    "j\nG↑qjdd",
    "j\n↓⇣",
    "jD↓",
    "+new\n↓dd",
    "+new\ndd",
    "Mz\n",
    ".",
    "iqi",
    "j.jj",
    ":cd 0deep\njdd",
    ":cd ..\nGdd",
    ":nonsense\n↓dd",
    "xjdd",
    "L↓",
];

fn sweep(set_up: fn(&mut Loop)) {
    let mut differ = Vec::new();
    for keys in KEYS {
        let after = state_after(set_up, keys, false);
        let ahead = state_after(set_up, keys, true);
        if after != ahead {
            differ.push(format!("{keys:?}\n  after {after:?}\n  ahead {ahead:?}"));
        }
    }
    assert!(
        differ.is_empty(),
        "{} differ:\n{}",
        differ.len(),
        differ.join("\n")
    );
}

#[test]
fn sweep_one_column() {
    sweep(|_| ());
}

pub(super) fn split(on: &mut Loop, side: Side, pct: u16) {
    let (here, sub) = (on.here.clone(), on.sub.clone());
    on.app.open_second_commander_at(&here);
    let vsplit = on.app.state.active_project_mut().vsplit.as_mut().unwrap();
    (vsplit.width_pct, vsplit.focus) = (pct, side);
    assert_eq!(on.app.state.focused_side(), side, "premise");
    on.on(&sub);
}

#[test]
fn sweep_narrow_left() {
    sweep(|on| split(on, Side::Left, 25));
}

#[test]
fn sweep_narrow_right() {
    sweep(|on| split(on, Side::Right, 75));
}

#[test]
fn sweep_over_a_pane() {
    sweep(|on| {
        let here = on.here.clone();
        assert!(on.app.open_landed_tab_in("cat", &here), "premise: a tab");
        on.app.set_pane_focus(false);
        on.app.state.active_project_mut().pane.zoom = ZoomTarget::None;
    });
}

/// The file is still listed as the removal runs, so `j` and `dd` wait for its end,
/// however it ends, and `Esc` drops them.
#[test]
fn keys_after_a_removal_wait_for_its_end() {
    for gives_up in [false, true] {
        with_loop(|on| {
            for name in ["a.txt", "b.txt", "c.txt"] {
                std::fs::write(on.sub.join(name), "").unwrap();
            }
            // One more removal, which ends when the test says so.
            let results = &on.app.runtime.graveyard.results;
            let other = results.sender_awaited(on.app.loop_waker(Wake::Graveyard));
            on.keys("\n");
            on.keys("ddyjdd");
            on.land();
            on.app.runtime.graveyard.results.wait_for_one();
            on.pass();
            on.pass();
            assert_eq!(on.asked_to_delete(), None, "{:?}", on.said());
            if gives_up {
                on.press(KeyCode::Esc);
            }
            let failed = GraveyardOutcome::Failed("R: no".to_owned());
            assert!(other.send((on.app.state.active, failed)).is_ok());
            land_what_was_started(on);
            assert_eq!(on.asked_to_delete().is_some(), !gives_up, "{:?}", on.said());
            if gives_up {
                on.keys("dd");
                assert!(on.asked_to_delete().is_some(), "the list takes keys again");
            }
        });
    }
}

/// `p` pressed while a yank still copies puts what it brings, where `p` was
/// pressed.
#[test]
fn a_put_pressed_before_the_yank_has_landed_puts_what_it_yanks() {
    with_loop(|on| {
        let results = &on.app.runtime.inventory_results;
        let yank = results.sender_awaited(on.app.loop_waker(Wake::Inventory));
        on.keys("p");
        let said = on.said().to_owned();
        assert!(!said.contains("empty"), "{said:?}");

        on.on(&on.sub.clone());
        on.keys("\n");
        on.land();
        assert_eq!(on.dir(), on.sub, "premise: the user went on");
        let done = run_inventory_op(InventoryOp::Yank {
            sources: vec![YankSource::plain(on.other().join("o.txt"))],
        });
        assert!(yank.send((on.app.state.active, done)).is_ok());
        on.pass();
        land_what_was_started(on);
        assert!(on.here.join("o.txt").is_file(), "{:?}", on.said());
        assert!(!on.sub.join("o.txt").exists());
        assert_eq!(on.app.state.inventory.items().count(), 0);

        // With nothing on its way, it says so at once.
        on.keys("p");
        assert_eq!(on.said(), "inventory is empty");
    });
}

/// `change` a folder that no watch covers, a parent's or a sibling's, after it
/// was read and before it lands. No event says so, since the watch moves there
/// only once it has landed.
fn changed_unwatched(change: fn(&Path), wanted: fn(&Loop) -> bool) {
    with_loop(|on| {
        let start = on.ctx.last_refresh;
        let other = on.here.parent().unwrap().join("other");
        let op = on.app.ask_for_folder(opens(other.clone())).unwrap();
        let (number, read) = read_now(op);
        change(&other);
        let then = on.app.land_folder(number, read);
        on.run(then);
        assert_eq!(on.dir(), other, "premise");
        refresh_until(on, start, 0..12, |_| false);
        assert!(wanted(on), "{:?}", on.app.state.cur().listing);
    });
}

#[test]
fn a_file_made_in_an_unwatched_folder_as_it_opens_is_listed() {
    changed_unwatched(
        |dir| std::fs::write(dir.join("late.txt"), "").unwrap(),
        |on| lists(on, "late.txt"),
    );
}

#[test]
fn a_file_deleted_in_an_unwatched_folder_as_it_opens_is_not_listed() {
    changed_unwatched(
        |dir| std::fs::remove_file(dir.join("o.txt")).unwrap(),
        |on| !lists(on, "o.txt"),
    );
}

#[test]
fn a_file_renamed_in_an_unwatched_folder_as_it_opens_is_listed_by_its_new_name() {
    changed_unwatched(
        |dir| std::fs::rename(dir.join("o.txt"), dir.join("new.txt")).unwrap(),
        |on| lists(on, "new.txt"),
    );
}

/// Two projects each open a folder with a `dd` for it; the keys of each reach
/// only its own, in whichever order they land.
#[test]
fn two_projects_opening_at_once_keep_their_own() {
    for y_first in [false, true] {
        with_loop(|on| {
            let other = on.here.parent().unwrap().join("other");
            let deep = other.join("0deep");
            std::fs::create_dir(&deep).unwrap();
            std::fs::write(deep.join("x.txt"), "").unwrap();
            let x = on.app.state.active;
            let y = on.app.add_test_project(&other);
            let (slow_x, slow_y) = (ReadWatch::holding(&on.sub), ReadWatch::holding(&deep));
            on.keys("\ndd");
            on.app.make_active(y);
            on.app.state.refresh_listing();
            on.on(&deep);
            on.keys("\n");
            assert_eq!(on.asked_to_delete(), None);
            if y_first {
                slow_y.let_go();
                on.land();
                assert_eq!(on.dir(), deep);
                slow_x.let_go();
                on.land();
            } else {
                slow_x.let_go();
                on.land();
                assert_eq!(on.dir(), other, "x's landed in y");
                slow_y.let_go();
                on.land();
            }
            assert_eq!(on.dir(), deep);
            assert_eq!(on.asked_to_delete(), None);
            on.keys("dd");
            assert_eq!(on.asked_to_delete(), Some(&[deep.join("x.txt")][..]));
            on.keys("n");
            on.app.make_active(x);
            on.pass();
            assert_eq!(on.dir(), on.sub);
            assert_eq!(on.asked_to_delete(), None);
        });
    }
}

/// An open that never ends: `:q` and `^d` wait for it, and work after `Esc`.
#[test]
fn esc_then_quit_or_detach_leaves_an_open_that_never_ends() {
    for keys in [":q\n", "^d"] {
        with_loop(|on| {
            let _slow = ReadWatch::holding(&on.sub);
            on.keys("\n");
            type_keys(on, keys, |_| ());
            let leaving = on.app.state.should_quit || on.app.runtime.detach_pending;
            assert!(!leaving, "held");
            on.press(KeyCode::Esc);
            type_keys(on, keys, |_| ());
            let leaving = on.app.state.should_quit
                || on.app.runtime.detach_pending
                || on.said().contains("detach");
            assert!(leaving, "{keys:?}: {:?}", on.said());
        });
    }
}

/// `Enter` on a link to a file, then the other column: the file stays closed,
/// and the user is told, as one who went to the pane is.
#[cfg(unix)]
#[test]
fn a_link_left_for_the_other_column_says_it_was_not_opened() {
    with_loop(|on| {
        on_a_link_to_a_file(on);
        let here = on.here.clone();
        on.app.open_second_commander_at(&here);
        on.ctrl('a');
        on.keys("a");
        assert_eq!(on.app.state.focused_side(), Side::Left, "premise");
        on.on(&here.join("1file"));
        on.app.view.focus_chord_completed = None;
        on.keys("\n");
        on.ctrl('a');
        on.keys("b");
        assert_eq!(on.app.state.focused_side(), Side::Right, "premise");
        on.land();
        assert!(on.app.view.project().pager.is_none(), "premise");
        assert!(on.said().contains("1file"), "{:?}", on.said());
    });
}

/// The folder being left is removed, by an agent say, while another opens. The
/// other still opens: the user asked for it.
#[test]
fn a_folder_still_opens_when_the_one_being_left_is_removed() {
    with_loop(|on| {
        let start = on.ctx.last_refresh;
        let sub = on.sub.clone();
        on.keys("\n");
        on.land();
        assert_eq!(on.dir(), sub, "premise");
        let other = on.here.parent().unwrap().join("other");
        let slow = ReadWatch::holding(&other);
        on.keys(&format!(":cd {}\n", other.display()));
        slow.until_held();
        std::fs::remove_dir_all(&sub).unwrap();
        on.ctx
            .fs_pending
            .push(notify::Event::new(notify::EventKind::Any).add_path(sub));
        refresh_until(on, start, 0..6, |_| false);
        slow.let_go();
        while on.app.state.a_folder_is_opening() {
            on.land();
        }
        assert_eq!(on.dir(), other);
    });
}

/// `Esc` gives up the folder it is typed at. What `spyc -c` still has to run
/// waits for a folder of another project, and stays.
#[test]
fn esc_in_another_project_leaves_the_startup_commands() {
    with_loop(|on| {
        let other = on.here.parent().unwrap().join("other");
        let deep = other.join("0deep");
        std::fs::create_dir(&deep).unwrap();
        let y = on.app.add_test_project(&other);
        let (_slow_x, _slow_y) = (ReadWatch::holding(&on.sub), ReadWatch::holding(&deep));
        let commands = ["cd sub", "sort mtime"].map(ToString::to_string);
        on.app.queue_startup_commands(commands.to_vec());
        on.pass();
        on.app.make_active(y);
        on.app.state.refresh_listing();
        on.on(&deep);
        on.keys("\n");
        on.press(KeyCode::Esc);
        assert_eq!(
            on.app.state.startup_commands,
            ["sort mtime"],
            "{}",
            on.said()
        );
    });
}
