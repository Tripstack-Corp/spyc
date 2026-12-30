//! `^s r` opens a second list closed with `^s x` again as it was (#2838), its
//! folder on a worker like any other. A list and a preview share one slot: the
//! later one closed.

use super::jumps::{land_all_and_split as land_all, open_b, open_in_b, serve};
use super::*;
use crate::app::state::{Side, VSplit, VsplitMode};

mod checks;

const CLOSED: &str = "second list closed (^s r opens it again)";
const PREVIEW_OPEN: &str = "a preview is open already";
const NOTHING: &str = "nothing to open again";

/// All that a user could tell a second list by.
#[derive(Debug, PartialEq)]
struct Look {
    dir: PathBuf,
    rows: Vec<String>,
    on: Option<PathBuf>,
    filter: Option<String>,
    sort: (crate::fs::listing::SortMode, bool),
    masks: String,
    picks: Vec<PathBuf>,
    split: Option<VSplit>,
    keys_in_it: bool,
}

fn look(on: &Loop) -> Look {
    let col = on.app.state.get_col(Side::Right).expect("b is open");
    let row = col.rows.get(col.cursor.index);
    Look {
        dir: col.listing.dir.clone(),
        rows: col.rows.iter().map(|row| row.display.clone()).collect(),
        on: row.map(|row| row.path.clone()),
        filter: col.temp_filter.clone(),
        sort: (col.sort_order, col.sort_reversed),
        masks: format!("{:?}", col.masks),
        picks: col.picks.sorted(),
        split: on.app.state.active_project().vsplit,
        keys_in_it: on.app.column_focused(Side::Right),
    }
}

/// Press each word: `^s` is a chord with Ctrl, and the rest is typed.
fn press(on: &mut Loop, words: &str) {
    for word in words.split(' ') {
        match word.strip_prefix('^') {
            Some(key) => on.ctrl(key.chars().next().unwrap()),
            None => on.keys(word),
        }
        // `^a a` lets a second key follow it for a while.
        on.app.view.focus_chord_completed = None;
    }
}

/// [`press`], with every folder it asks for open.
fn press_and_land(on: &mut Loop, words: &str) {
    press(on, words);
    land_all(on);
}

fn has_b(on: &Loop) -> bool {
    on.app.state.has_col(Side::Right)
}

fn preview(on: &Loop) -> Option<PathBuf> {
    let view = on.app.view.project().right_pager.as_ref()?;
    view.source_path.clone()
}

fn is_closed(on: &Loop) -> bool {
    !has_b(on) && preview(on).is_none() && on.app.state.active_project().vsplit.is_none()
}

/// A window wide enough for two columns, and `root/list` with files of several
/// sizes, one of them hidden and one a build's.
fn with_list(test: impl FnOnce(&mut Loop, &Path)) {
    with_loop(|on| {
        on.app.view.term_size = (140, 40);
        let list = on.here.parent().unwrap().join("list");
        std::fs::create_dir(&list).unwrap();
        let files = ["a.txt", "b.txt", "c.md", "d.txt", "e.txt", ".f.txt", "g.o"];
        for (size, name) in files.into_iter().enumerate() {
            std::fs::write(list.join(name), "x".repeat(size + 1)).unwrap();
        }
        test(on, &list);
    });
}

/// Open `list` in `b` and make it unlike a fresh one: hidden files shown, by
/// size backwards, filtered, two picked, the cursor down, wider and full-height.
fn make_it_ones_own(on: &mut Loop, list: &Path) {
    open_b(on, list);
    land_all(on);
    press(on, "a S");
    on.keys(":sort reverse\n=*.txt\n");
    for name in ["b.txt", "e.txt"] {
        on.on(&list.join(name));
        press(on, "t");
    }
    on.on(&list.join("d.txt"));
    press(on, "^a + ^a + ^s f");
    let look = look(on);
    let names: Vec<&str> = look.rows.iter().map(String::as_str).collect();
    assert_eq!(names, ["a.txt", "b.txt", "d.txt", "e.txt", ".f.txt"]);
    assert_eq!(look.picks, [list.join("b.txt"), list.join("e.txt")]);
    let split = look.split.unwrap();
    assert_eq!(split.mode, VsplitMode::FullHeight, "premise");
    assert!(split.width_pct > 50, "premise: {split:?}");
}

#[test]
fn a_closed_list_opens_again_as_it_was() {
    for user in [Side::Right, Side::Left] {
        with_list(|on, list| {
            make_it_ones_own(on, list);
            if user == Side::Left {
                press(on, "^a a");
            }
            let before = look(on);
            assert_eq!(before.keys_in_it, user == Side::Right, "premise");
            for round in 0..3 {
                press(on, "^s x");
                assert!(is_closed(on), "{user:?} {round}");
                assert_eq!(on.said(), CLOSED, "{user:?} {round}");
                press_and_land(on, "^s r");
                assert!(has_b(on), "{user:?} {round}: {}", on.said());
                assert_eq!(look(on), before, "{user:?} {round}");
            }
        });
    }
}

/// The folder may be slow: nothing on the loop reads it, and a key typed for the
/// list waits for it.
#[test]
fn its_folder_opens_in_the_background() {
    with_list(|on, list| {
        make_it_ones_own(on, list);
        press(on, "^s x");
        let slow = ReadWatch::holding(list);
        press(on, "^s r");
        assert!(has_b(on), "{}", on.said());
        slow.until_held();
        press(on, "j t");
        slow.let_go();
        land_all(on);
        assert_eq!(slow.reads_on_this_thread(), 0);
        // Under `d.txt` is `e.txt`, which was picked.
        assert_eq!(look(on).picks, [list.join("b.txt")]);
    });
}

/// With the keyboard in `a` as it was closed, `a` keeps it while `b` opens.
#[test]
fn a_list_closed_from_a_takes_no_keys_from_it() {
    with_list(|on, list| {
        make_it_ones_own(on, list);
        press(on, "^a a ^s x");
        let slow = ReadWatch::holding(list);
        press(on, "^s r");
        assert!(has_b(on), "{}", on.said());
        slow.until_held();
        on.on(&on.here.join("z.txt"));
        press(on, "t");
        let picked = on.app.state.col(Side::Left).picks.sorted();
        assert_eq!(picked, [on.here.join("z.txt")], "a's own key");
        slow.let_go();
        land_all(on);
        assert_eq!(on.app.state.focused_side(), Side::Left);
    });
}

/// Only what is still in the folder is picked. With its file gone, the cursor is
/// at the top.
#[test]
fn files_gone_meanwhile_are_not_picked() {
    with_list(|on, list| {
        make_it_ones_own(on, list);
        press(on, "^s x");
        std::fs::remove_file(list.join("b.txt")).unwrap();
        std::fs::remove_file(list.join("d.txt")).unwrap();
        press_and_land(on, "^s r");
        let now = look(on);
        assert_eq!(now.rows, ["a.txt", "e.txt", ".f.txt"]);
        assert_eq!(now.picks, [list.join("e.txt")]);
        assert_eq!(now.on, Some(list.join("a.txt")));
    });
}

/// Open a preview of `z.txt` in column `a`'s folder.
fn open_preview(on: &mut Loop) -> PathBuf {
    let file = on.here.join("z.txt");
    on.on(&file);
    press_and_land(on, "^s |");
    assert_eq!(preview(on).as_ref(), Some(&file), "premise");
    file
}

#[test]
fn the_later_one_closed_opens() {
    with_list(|on, list| {
        // A preview, then a list.
        open_preview(on);
        press(on, "^s |");
        open_b(on, list);
        land_all(on);
        press(on, "^s x");
        press_and_land(on, "^s r");
        assert!(has_b(on), "the list was closed last: {}", on.said());
        assert_eq!(preview(on), None);

        // That list, then a preview.
        press(on, "^s x");
        let file = open_preview(on);
        press(on, "^s |");
        assert!(is_closed(on));
        press_and_land(on, "^s r");
        assert_eq!(preview(on), Some(file), "the preview was closed last");
        assert!(!has_b(on));
    });
}

/// `^s n` over a preview closes that first, and the list later.
#[test]
fn a_list_opened_over_a_preview_is_the_later_one() {
    with_list(|on, list| {
        open_preview(on);
        open_b(on, list);
        land_all(on);
        press(on, "^s x");
        assert!(is_closed(on));
        assert_eq!(on.said(), CLOSED);
        press_and_land(on, "^s r");
        assert!(has_b(on), "{}", on.said());
        assert_eq!(look(on).dir, list);
        assert_eq!(preview(on), None, "it isn't brought back as well");
    });
}

/// A list an agent opened over a preview gives that back as it closes, as ever.
/// `^s r` then has nothing to do.
#[test]
fn a_preview_an_agents_list_displaced_still_comes_back_by_itself() {
    with_list(|on, list| {
        let file = open_preview(on);
        let _answer = serve(on, open_in_b(list), None);
        land_all(on);
        assert!(has_b(on), "premise: {}", on.said());
        press(on, "^s x");
        assert_eq!(preview(on).as_ref(), Some(&file));
        assert_eq!(on.said(), "second commander closed — preview restored");
        press_and_land(on, "^s r");
        assert_eq!(on.said(), PREVIEW_OPEN);
        assert_eq!(preview(on).as_ref(), Some(&file), "nothing changed");
        assert!(!has_b(on), "nothing changed");
        // That preview is now the later one closed.
        press(on, "^a a");
        on.on(&file);
        press(on, "^s |");
        assert!(is_closed(on));
        press_and_land(on, "^s r");
        assert_eq!(preview(on), Some(file));
    });
}

#[test]
fn an_agents_list_that_the_user_closed_opens_again() {
    with_list(|on, list| {
        let _answer = serve(on, open_in_b(list), None);
        land_all(on);
        press(on, "^s x");
        assert_eq!(on.said(), CLOSED);
        press_and_land(on, "^s r");
        assert!(has_b(on), "{}", on.said());
        assert_eq!(look(on).dir, list);
    });
}

#[test]
fn nothing_changes_where_there_is_nothing_to_open() {
    with_list(|on, list| {
        press(on, "^s r");
        assert_eq!(on.said(), NOTHING);
        assert!(is_closed(on));
        open_b(on, list);
        land_all(on);
        let before = look(on);
        press_and_land(on, "^s r");
        assert_eq!(on.said(), "right column has a commander (^s x to close)");
        assert_eq!(look(on), before);
    });
}

/// As `spyc -r` does for a column: a folder that has gone leaves no split, and
/// spyc says so. `^s r` tries again, so one that is back opens.
#[test]
fn a_folder_that_has_gone_leaves_no_split_and_is_tried_again() {
    with_list(|on, list| {
        make_it_ones_own(on, list);
        let before = look(on);
        press(on, "^s x");
        let aside = list.with_file_name("aside");
        std::fs::rename(list, &aside).unwrap();
        for _ in 0..2 {
            press_and_land(on, "^s r");
            assert!(is_closed(on));
            let said = on.said();
            assert!(said.starts_with("column b was not reopened"), "{said}");
            assert!(said.ends_with("is not a folder"), "{said}");
            assert_eq!(on.dir(), on.here, "a stays where it is");
        }
        std::fs::rename(&aside, list).unwrap();
        press_and_land(on, "^s r");
        assert!(has_b(on), "{}", on.said());
        assert_eq!(look(on), before);
    });
}

/// One that was in an archive opens beside it, with the cursor on it, as
/// `spyc -r` does. It keeps its sort, but has none of the picks or the filter.
#[test]
fn a_list_that_was_in_an_archive_opens_beside_it() {
    with_list(|on, list| {
        let zip = list.join("pkg.zip");
        super::super::archive::build_zip(&zip);
        open_b(on, list);
        land_all(on);
        on.on(&zip);
        press(on, "\n");
        crate::patience::until("the archive to open", Duration::from_millis(1), || {
            on.pass();
            on.dir().starts_with(&zip)
        });
        press(on, "S =README\n t");
        press(on, "^s x");
        press_and_land(on, "^s r");
        assert!(has_b(on), "{}", on.said());
        let said = "b was inside pkg.zip — reopened beside it";
        assert_eq!(on.said(), said);
        let now = look(on);
        assert_eq!(now.dir, list);
        assert_eq!(now.on, Some(zip));
        assert_eq!((now.filter, now.picks), (None, Vec::new()));
        assert_eq!(now.sort.0, crate::fs::listing::SortMode::Size);
    });
}

/// `Esc` gives it up, and so does `^s x` from `a`. Either way it waits for the
/// next `^s r`, all of it.
#[test]
fn a_list_given_up_as_it_opens_is_kept() {
    for (from, give_up) in [(Side::Right, "Esc"), (Side::Left, "^s x")] {
        with_list(|on, list| {
            make_it_ones_own(on, list);
            if from == Side::Left {
                press(on, "^a a");
            }
            let before = look(on);
            press(on, "^s x");
            let slow = ReadWatch::holding(list);
            press(on, "^s r");
            assert!(has_b(on), "{}", on.said());
            slow.until_held();
            if give_up == "Esc" {
                on.press(KeyCode::Esc);
            } else {
                press(on, give_up);
                assert_eq!(on.said(), CLOSED);
            }
            assert!(is_closed(on), "{give_up}");
            slow.let_go();
            press_and_land(on, "^s r");
            assert!(has_b(on), "{give_up}: {}", on.said());
            assert_eq!(look(on), before, "{give_up}");
        });
    }
}

/// A list that never opened showed nothing. Closed from `a`, it leaves what it
/// covered as the one closed last.
#[test]
fn a_list_closed_before_it_opened_leaves_what_it_covered() {
    with_list(|on, list| {
        let file = open_preview(on);
        let slow = ReadWatch::holding(list);
        open_b(on, list);
        slow.until_held();
        press(on, "^a a ^s x");
        assert!(is_closed(on));
        assert_eq!(on.said(), "second list closed");
        press(on, "^s r");
        assert_eq!(preview(on), Some(file), "a preview");
    });
    with_list(|on, list| {
        make_it_ones_own(on, list);
        let before = look(on);
        let other = on.other();
        let slow = ReadWatch::holding(&other);
        press(on, "^a a");
        open_b(on, &other);
        slow.until_held();
        press(on, "^a a ^s x");
        assert_eq!(on.said(), CLOSED);
        press_and_land(on, "^s r");
        assert!(has_b(on), "{}", on.said());
        let now = look(on);
        assert_eq!((now.dir, now.picks), (before.dir, before.picks), "a list");
    });
}

/// `^s n` pressed as it opens is for another folder. The list waits on, and is
/// still the one closed last if that one is given up.
#[test]
fn another_list_asked_for_as_it_opens_takes_its_place() {
    with_list(|on, list| {
        make_it_ones_own(on, list);
        let before = look(on);
        press(on, "^s x");
        let (slow, other) = (ReadWatch::holding(list), on.other());
        let slow_too = ReadWatch::holding(&other);
        press(on, "^s r ^a a");
        assert!(has_b(on), "{}", on.said());
        slow.until_held();
        open_b(on, &other);
        slow_too.until_held();
        on.press(KeyCode::Esc);
        assert!(is_closed(on));
        slow.let_go();
        press_and_land(on, "^s r");
        assert!(has_b(on), "{}", on.said());
        assert_eq!(look(on), before);
    });
}

/// A pager open in it isn't brought back, nor does it stay behind.
#[test]
fn a_pager_open_in_it_does_not_come_back() {
    with_list(|on, list| {
        open_b(on, list);
        land_all(on);
        on.on(&list.join("a.txt"));
        press_and_land(on, "D");
        assert!(on.app.view.project().pager_right.is_some(), "premise");
        press(on, "^a a ^s x");
        press_and_land(on, "^s r");
        assert!(has_b(on), "{}", on.said());
        assert!(on.app.view.project().pager_right.is_none());
        assert_eq!(look(on).on, Some(list.join("a.txt")));
    });
}

/// Too narrow for two columns, the list shows once there is room, and `a`, which
/// does show, has the keyboard.
#[test]
fn in_a_narrow_window_a_keeps_the_keyboard() {
    with_list(|on, list| {
        open_b(on, list);
        land_all(on);
        press(on, "^s x");
        on.app.handle_resize(38, 24);
        press_and_land(on, "^s r");
        assert!(has_b(on), "{}", on.said());
        assert_eq!(on.app.state.focused_side(), Side::Left);
    });
}

#[test]
fn each_project_has_its_own() {
    with_list(|on, list| {
        let first = on.app.state.active;
        make_it_ones_own(on, list);
        let before = look(on);
        press(on, "^s x");
        let other = on.other();
        let second = on.app.add_test_project(&other);
        on.app.switch_project(second);
        press(on, "^s r");
        assert_eq!(on.said(), NOTHING);
        on.app.switch_project(first);
        press_and_land(on, "^s r");
        assert!(has_b(on), "{}", on.said());
        assert_eq!(look(on), before);
    });
}

/// It isn't in a saved session: a restore opens no split, and has none to open.
#[test]
fn a_closed_list_is_not_saved() {
    with_list(|on, list| {
        make_it_ones_own(on, list);
        press(on, "^s x");
        let saved = on.app.build_manifest();
        assert!(saved.projects[0].vsplit.is_none());
        let text = serde_json::to_string(&saved).unwrap();
        assert!(!text.contains("d.txt"), "{text}");
    });
}

/// An agent's list over a preview, and a `^s n` over both that hasn't opened:
/// closed from `a`, it is the agent's list that closes, so the preview is back.
#[test]
fn a_displaced_preview_comes_back_from_under_a_list_that_never_opened() {
    with_list(|on, list| {
        let file = open_preview(on);
        let _answer = serve(on, open_in_b(list), None);
        land_all(on);
        assert!(has_b(on), "premise: {}", on.said());
        let other = on.other();
        let slow = ReadWatch::holding(&other);
        open_b(on, &other);
        slow.until_held();
        press(on, "^a a ^s x");
        assert!(!has_b(on));
        assert_eq!(preview(on), Some(file), "{}", on.said());
        assert_eq!(on.said(), "second commander closed — preview restored");
    });
}

/// The keyboard was in `a` as it closed, though `b` had it as the `^s n` over it
/// was pressed.
#[test]
fn a_covered_list_closed_from_a_leaves_the_keyboard_there() {
    with_list(|on, list| {
        make_it_ones_own(on, list);
        let before = look(on);
        let other = on.other();
        let slow = ReadWatch::holding(&other);
        open_b(on, &other);
        slow.until_held();
        press(on, "^a a ^s x");
        press_and_land(on, "^s r");
        assert!(has_b(on), "{}", on.said());
        let focus = Side::Left;
        let split = before.split.map(|split| VSplit { focus, ..split });
        let keys_in_it = false;
        let before = Look {
            split,
            keys_in_it,
            ..before
        };
        assert_eq!(look(on), before);
    });
}

/// A session's list closed before it opened, with a `^s n` over it or not, has
/// the shape it was saved with.
#[test]
fn a_sessions_list_closed_before_it_opened_is_as_it_was_saved() {
    for replaced in [false, true] {
        with_list(|on, list| {
            make_it_ones_own(on, list);
            let before = look(on);
            let saved = on.app.build_manifest().projects[0].vsplit.clone().unwrap();
            press(on, "^s x");
            let (slow, other) = (ReadWatch::holding(list), on.other());
            let slow_too = ReadWatch::holding(&other);
            on.app.restore_vsplit(&saved, false);
            slow.until_held();
            press(on, "^a a");
            if replaced {
                open_b(on, &other);
                slow_too.until_held();
            }
            press(on, "^a a ^s x");
            assert_eq!(on.said(), CLOSED);
            slow.let_go();
            press_and_land(on, "^s r");
            assert!(has_b(on), "{}", on.said());
            let now = look(on);
            let (split, was) = (now.split.unwrap(), before.split.unwrap());
            assert_eq!(split.width_pct, was.width_pct, "replaced: {replaced}");
            assert_eq!(split.mode, was.mode, "replaced: {replaced}");
            assert_eq!(split.focus, Side::Left, "replaced: {replaced}");
            assert_eq!((now.dir, now.picks), (before.dir, before.picks));
        });
    }
}

/// Asked for again and again while its disk doesn't answer, it has the few reads
/// that any folder has, and leaves the rest to the others.
#[test]
fn a_dead_disk_does_not_use_up_the_reads() {
    with_list(|on, list| {
        open_b(on, list);
        land_all(on);
        press(on, "^s x");
        let slow = ReadWatch::holding(list);
        for _ in 0..8 {
            press(on, "^s r");
            assert!(has_b(on), "{}", on.said());
            on.press(KeyCode::Esc);
        }
        assert_eq!(on.app.runtime.listing_refresh.out.len(), 4);
        press(on, "^s r");
        slow.let_go();
        land_all(on);
        assert_eq!(look(on).dir, list, "it takes what one of them finds");
    });
}

/// What each mask hides is the configuration's, as it is by then. Whether each
/// is on is the list's own.
#[test]
fn masks_configured_meanwhile_hold() {
    with_list(|on, list| {
        open_b(on, list);
        land_all(on);
        press(on, "a ^s x");
        let config = &mut on.app.state.active_project_mut().config;
        config.ignore_masks = vec![crate::config::IgnoreMask {
            group: 2,
            patterns: vec!["c.*".into()],
            enabled: true,
        }];
        press_and_land(on, "^s r");
        let rows = look(on).rows;
        assert!(rows.contains(&"g.o".into()), "no longer hidden: {rows:?}");
        assert!(!rows.contains(&"c.md".into()), "hidden now: {rows:?}");
        assert!(rows.contains(&".f.txt".into()), "`a` is off: {rows:?}");
    });
}

/// A try that fails in a narrow window forgets nothing.
#[test]
fn a_failed_try_in_a_narrow_window_keeps_the_side_with_the_keyboard() {
    with_list(|on, list| {
        make_it_ones_own(on, list);
        let before = look(on);
        press(on, "^s x");
        let aside = list.with_file_name("aside");
        std::fs::rename(list, &aside).unwrap();
        on.app.handle_resize(38, 24);
        press_and_land(on, "^s r");
        assert!(is_closed(on));
        std::fs::rename(&aside, list).unwrap();
        on.app.handle_resize(140, 40);
        press_and_land(on, "^s r");
        assert!(has_b(on), "{}", on.said());
        assert_eq!(look(on), before);
    });
}
