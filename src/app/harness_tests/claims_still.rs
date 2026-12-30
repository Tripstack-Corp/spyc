//! A claim that comes or goes never moves the list (#2443): the cell its mark
//! goes in comes and goes only as the user changes what the list shows.

use std::path::PathBuf;

use crossterm::event::{MouseButton, MouseEventKind};

use super::claim_marks::{go, list, list_now, release};
use super::claimed_files::{claims, files, on, settle};
use super::clicks::{click, drawn, drawn_at, mouse};
use super::many_agents::Many;
use crate::app::Effect;
use crate::app::state::Side;
use crate::mcp_cmd::McpCommand;

/// More files than two pages of the list hold.
const FILES: usize = 700;

/// Whose agent claims: the project in view's own, whose lists have the cell
/// from the start, or another's, whose have none until a row is claimed.
const OWN: usize = 0;
const ANOTHERS: usize = 1;

/// Put the user in a new folder of [`FILES`] short names, once an agent of
/// project `whose` runs.
fn many(t: &mut Many, whose: usize) -> PathBuf {
    t.agent(whose);
    let dir = t.home(0).join("many");
    std::fs::create_dir(&dir).unwrap();
    for n in 0..FILES {
        std::fs::write(dir.join(format!("row{n:03}")), "").unwrap();
    }
    go(t, &dir);
    let gutter = if whose == OWN { "   " } else { "  " };
    assert!(list(t)[0].starts_with(&format!("{gutter}row000")));
    dir
}

/// Project `whose`'s agent claims `names` of the folder `many` made.
fn claim(t: &mut Many, whose: usize, names: &[&str]) -> u64 {
    let dir = t.home(0).join("many");
    let paths: Vec<String> = names
        .iter()
        .map(|name| dir.join(name).to_str().unwrap().to_owned())
        .collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    claims(t, whose, 0, &paths)
}

/// The left list with each claim's mark blanked.
fn unmarked(rows: &[String]) -> Vec<String> {
    let blank = |row: &String| row.replace(['=', '#'], " ");
    rows.iter().map(blank).collect()
}

pub(super) fn cursor_to(t: &mut Many, index: usize) {
    t.app.state.cur_mut().cursor.index = index;
}

/// A first claim and its release, with the cursor on each page: no name moves
/// in any frame, and the claim is marked at once where the list has the cell.
/// The status bar names it either way.
#[test]
fn a_claim_that_comes_or_goes_moves_no_name() {
    for whose in [ANOTHERS, OWN] {
        files(|t| {
            many(t, whose);
            for index in [0, 215, 320, 335, FILES - 1] {
                cursor_to(t, index);
                let before = list(t);
                let name = format!("row{index:03}");
                let held = claim(t, whose, &[&name]);
                t.app.settle_claimed_files();
                assert_eq!(list_now(t, Side::Left), before, "{name}: not read yet");
                let marked = list(t);
                assert_eq!(unmarked(&marked), before, "{name} claimed");
                let has_it = marked.iter().any(|row| row.contains(&format!("=  {name}")));
                assert_eq!(has_it, whose == OWN, "{name}");
                assert!(t.app.claimed_field().is_some(), "the bar names it");
                release(t, held);
                t.app.settle_claimed_files();
                assert_eq!(list_now(t, Side::Left), before, "{name} let go");
                assert_eq!(list(t), before);
            }
        });
    }
}

/// Each thing the user does that changes what is shown brings the cell where a
/// row is claimed, and takes it where none is and no agent runs.
#[test]
fn what_the_user_changes_brings_the_cell_and_takes_it() {
    type Change = (&'static str, fn(&mut Many));
    let changes: [Change; 6] = [
        ("a folder", |t| {
            go(t, &t.home(0));
            list(t);
            go(t, &t.home(0).join("many"));
        }),
        ("a page", |t| {
            let next = t.app.state.cur().page.next.0;
            cursor_to(t, next);
        }),
        ("a filter", |t| {
            let shown = t.app.state.cur().temp_filter.is_some();
            let pattern = (!shown).then(|| "row*".to_owned());
            t.app.execute_mcp_command(McpCommand::SetFilter { pattern });
        }),
        ("a sort", |t| {
            let c = t.app.state.cur_mut();
            c.sort_reversed = !c.sort_reversed;
            t.app.state.rebuild_rows();
        }),
        ("a size", |t| {
            let wide = t.app.view.term_size == (120, 30);
            t.app.view.term_size = if wide { (100, 30) } else { (120, 30) };
        }),
        ("another project", |t| {
            let here = t.app.state.active;
            let other = t.ids[1];
            t.app.switch_project(other);
            drawn(&mut t.app);
            t.app.switch_project(here);
        }),
    ];
    for (what, change) in changes {
        files(|t| {
            many(t, ANOTHERS);
            let gutter = |t: &mut Many| list(t)[0].find("row").unwrap();
            // One on each page.
            let names: Vec<String> = (0..FILES)
                .step_by(20)
                .map(|n| format!("row{n:03}"))
                .collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let held = claim(t, ANOTHERS, &names);
            assert_eq!(gutter(t), 2, "{what}: standing still");
            change(t);
            assert_eq!(gutter(t), 3, "{what}");
            assert!(list(t).iter().any(|row| row.contains("=  row")), "{what}");
            release(t, held);
            assert_eq!(gutter(t), 3, "{what}: standing still, released");
            change(t);
            if what == "a page" {
                // See `a_page_turned_goes_the_way_it_was_turned`.
                cursor_to(t, 0);
            }
            assert_eq!(gutter(t), 2, "{what}, released");
        });
    }
}

/// The list read again, as a change on the disk has it, is not the user's
/// doing: the cell stays as it was, though the pages are cut anew.
#[test]
fn a_list_read_again_keeps_the_cell_it_had() {
    files(|t| {
        let dir = many(t, ANOTHERS);
        let before = list(t);
        let held = claim(t, ANOTHERS, &["row000"]);
        t.app.state.rebuild_rows();
        assert_eq!(list(t), before, "claimed");
        cursor_to(t, 500);
        release(t, held);
        list(t);
        let top = t.app.state.cur().cursor.view_top;
        let held = claim(t, ANOTHERS, &["row000", "row499"]);
        // A long name, which cuts the first page short.
        std::fs::write(dir.join("a".repeat(80)), "").unwrap();
        t.app.state.refresh_listing();
        let first = list(t).remove(0);
        assert_ne!(t.app.state.cur().cursor.view_top, top, "premise");
        assert_eq!(first.find("row"), Some(2), "another cut");
        cursor_to(t, 0);
        t.app.view.term_size = (100, 30);
        let marked = list(t);
        let marks = |rows: &[String]| rows.concat().matches("=  row000").count();
        assert_eq!(marks(&marked), 1, "premise");
        release(t, held);
        t.app.state.rebuild_rows();
        assert_eq!(list(t), unmarked(&marked), "released");
    });
}

/// A page holds more names once the cell goes. A step down that would then show
/// the same page again keeps the cell.
#[test]
fn a_page_turned_goes_the_way_it_was_turned() {
    files(|t| {
        let dir = many(t, ANOTHERS);
        let held = claim(t, ANOTHERS, &["row000"]);
        go(t, &t.home(0));
        list(t);
        go(t, &dir);
        assert!(list(t)[0].starts_with("=  row000"), "premise");
        release(t, held);
        list(t);
        let next = t.app.state.cur().page.next.0;
        cursor_to(t, next);
        assert!(list(t)[0].starts_with(&format!("   row{next:03}")));
        cursor_to(t, 0);
        assert!(list(t)[0].starts_with("  row000"), "back up it goes");
    });
}

/// A folder entered with a claim on it has the cell from the first frame, before
/// what is claimed there is known, so its names don't move as that lands.
#[test]
fn a_claimed_folder_has_the_cell_from_the_first_frame() {
    files(|t| {
        t.agent(ANOTHERS);
        let src = t.home(0).join("src");
        go(t, &t.home(0));
        // Off the folder, whose place would be known.
        on(t, "top.md");
        list(t);
        claims(t, ANOTHERS, 0, &[src.join("a.rs").to_str().unwrap()]);
        settle(t);
        go(t, &src);
        assert_eq!(list_now(t, Side::Left), ["   a.rs", "   b.rs"]);
        assert_eq!(list(t), ["=  a.rs", "   b.rs"]);
    });
}

/// An agent done with one of two files claims the other alone and lets its
/// first claim go: no name moves in any frame.
#[test]
fn a_claim_renewed_with_less_moves_no_name() {
    for whose in [ANOTHERS, OWN] {
        files(|t| {
            let dir = many(t, whose);
            for index in [0, 320] {
                let first = claim(t, whose, &["row001", "row000"]);
                settle(t);
                go(t, &t.home(0));
                list(t);
                go(t, &dir);
                cursor_to(t, index);
                let before = unmarked(&list(t));
                let second = claim(t, whose, &["row000"]);
                release(t, first);
                t.app.settle_claimed_files();
                assert_eq!(unmarked(&list_now(t, Side::Left)), before, "at once");
                assert_eq!(unmarked(&list(t)), before);
                release(t, second);
            }
        });
    }
}

/// A click goes to the name clicked and copies nothing, though a first claim
/// lands before the button is let go: the name stays under the pointer.
#[test]
fn a_click_is_on_its_own_name_as_a_claim_lands() {
    let _lock = crate::mouse_test_lock();
    crate::set_mouse_capture_for_test(true);
    for whose in [ANOTHERS, OWN] {
        files(|t| {
            many(t, whose);
            for name in ["row114", "row200"] {
                let at = drawn_at(&mut t.app, name);
                mouse(&mut t.app, MouseEventKind::Down(MouseButton::Left), at);
                let held = claim(t, whose, &["row000"]);
                list(t);
                assert_eq!(drawn_at(&mut t.app, name), at, "under the pointer");
                let up = mouse(&mut t.app, MouseEventKind::Up(MouseButton::Left), at);
                let copied = up.iter().find_map(|effect| match effect {
                    Effect::CopyToClipboard { text, .. } => Some(text.as_str()),
                    _ => None,
                });
                assert_eq!(copied, None);
                let c = t.app.state.cur();
                assert_eq!(c.rows[c.cursor.index].display, name);
                release(t, held);
                list(t);
                t.app.view.last_list_click = None;
                click(&mut t.app, at);
                let c = t.app.state.cur();
                assert_eq!(c.rows[c.cursor.index].display, name, "let go");
                t.app.view.last_list_click = None;
            }
        });
    }
    crate::set_mouse_capture_for_test(false);
}
