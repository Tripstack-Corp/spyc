//! Two files on their way at once, a table's `m` and the split's, and what is
//! left where one ends (#2837).

use super::files::{land_file, pager, split, z};
use super::jumps::{land_all_and_split, open_b};
use super::*;
use crate::app::state::Side;
use crate::app::vsplit::opening_vsplit;

/// `name`, a table of one record, open in the pager.
fn table(on: &mut Loop, name: &str) -> PathBuf {
    let csv = on.here.join(name);
    std::fs::write(&csv, "id,name\n1,Ann\n2,Bob\n").unwrap();
    on.app.state.refresh_listing();
    on.on(&csv);
    on.keys("\n");
    land_file(on);
    assert!(is_table(on), "premise: a table");
    csv
}

fn is_table(on: &Loop) -> bool {
    pager(on).expect("a pager").table.is_some()
}

fn said_in_the_pager(on: &Loop) -> &str {
    pager(on).expect("a pager").flash.as_deref().unwrap_or("")
}

/// Have the table say that its file is slow to be read.
fn have_it_said(on: &mut Loop) {
    let now = on.ctx.last_refresh;
    assert!(!on.app.settle_folder_notice(now, &mut on.ctx));
    let due = on.ctx.scheduler.next().expect("a wake for the notice");
    assert!(on.app.settle_folder_notice(due, &mut on.ctx));
    assert!(said_in_the_pager(on).starts_with("reading (Esc gives up)"));
}

/// `m` twice is the table again, however slow its text is.
#[test]
fn m_typed_twice_leaves_the_table() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&table(on, "a.csv"));
        on.keys("m");
        slow.until_held();
        on.keys("m");
        slow.let_go();
        on.land();
        assert!(is_table(on));
    });
}

/// `m` in a table that was closed meanwhile is nothing to the next one.
#[test]
fn a_table_closed_as_it_turns_leaves_the_next_one_its_keys() {
    with_loop(|on| {
        let a = table(on, "a.csv");
        let slow = ReadWatch::holding(&a);
        on.keys("m");
        slow.until_held();
        on.keys("q");
        table(on, "b.csv");
        on.keys("m");
        crate::patience::until("the other table's text", Duration::from_millis(5), || {
            on.pass();
            !is_table(on)
        });
        on.press(KeyCode::Esc);
        assert!(pager(on).is_none(), "`Esc` closes it");
        slow.let_go();
        on.land();
    });
}

/// The notice comes back after a key, as `Esc` still gives the file up.
#[test]
fn a_table_says_that_it_waits_after_a_key_too() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&table(on, "a.csv"));
        on.keys("m");
        slow.until_held();
        have_it_said(on);
        on.keys("j");
        assert!(said_in_the_pager(on).starts_with("reading (Esc gives up)"));
        on.press(KeyCode::Esc);
        assert!(said_in_the_pager(on).starts_with("cancelled opening"));
        on.keys("j");
        assert_eq!(said_in_the_pager(on), "");
        slow.let_go();
        on.land();
    });
}

/// Why a table couldn't turn is said in it, where the notice was.
#[test]
fn a_table_whose_file_goes_as_it_turns_says_so() {
    with_loop(|on| {
        let csv = table(on, "a.csv");
        let slow = ReadWatch::holding(&csv);
        on.keys("m");
        slow.until_held();
        have_it_said(on);
        std::fs::remove_file(&csv).unwrap();
        slow.let_go();
        on.land();
        assert!(is_table(on));
        let said = said_in_the_pager(on);
        assert!(
            said.contains("a.csv") && !said.starts_with("reading"),
            "{said}"
        );
    });
}

/// `m` in a table leaves the split its file, which was asked for before.
#[test]
fn a_table_that_turns_leaves_the_split_its_file() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&z(on));
        split(on);
        slow.until_held();
        table(on, "a.csv");
        on.keys("m");
        crate::patience::until("the text", Duration::from_millis(5), || {
            on.pass();
            !is_table(on)
        });
        slow.let_go();
        on.land();
        let preview = on.app.view.project().right_pager.as_ref();
        assert_eq!(preview.expect("the split's file").title, "z.txt");
    });
}

/// The split's own keys, typed before it is there, are for it: its height, its
/// width and, once it has the keyboard, what is typed next.
#[test]
fn keys_typed_for_the_split_before_it_is_there_are_its() {
    with_loop(|on| {
        std::fs::write(z(on), "a line\n".repeat(400)).unwrap();
        let here = on.here.clone();
        assert!(on.app.open_landed_tab_in("cat", &here), "premise: a tab");
        on.app.set_pane_focus(false);
        let pane = on.app.state.active_project().pane.pane_height_pct;
        let opens = opening_vsplit(on.app.state.active_project().config.layout.vsplit_mode);
        let slow = ReadWatch::holding(&z(on));
        split(on);
        slow.until_held();
        let at = on.app.state.cur().cursor.index;
        for key in ["f", "+", "l"] {
            on.ctrl('a');
            on.keys(key);
        }
        on.keys("G");
        slow.let_go();
        on.land();
        on.settle();
        let project = on.app.state.active_project();
        let split = project.vsplit.expect("the split");
        assert_eq!(split.mode, opens.mode.flipped(), "its height");
        assert_eq!(split.width_pct, opens.width_pct + 5, "its width");
        assert_eq!(project.pane.pane_height_pct, pane, "the pane's height");
        assert_eq!(split.focus, Side::Right);
        let preview = on.app.view.project().right_pager.as_ref();
        assert!(preview.expect("a preview").scroll > 300, "`G` is its");
        assert_eq!(on.app.state.cur().cursor.index, at, "the list's cursor");
    });
}

/// A split given up as it was to have the keys gives them back where they were.
#[test]
fn a_split_given_up_leaves_the_pane_its_keys() {
    with_loop(|on| {
        let here = on.here.clone();
        assert!(on.app.open_landed_tab_in("cat", &here), "premise: a tab");
        on.app.set_pane_focus(false);
        let slow = ReadWatch::holding(&z(on));
        split(on);
        slow.until_held();
        on.app.set_pane_focus(true);
        on.app.snapshot_pane_routing();
        on.ctrl('a');
        on.keys("l");
        assert!(!on.app.state.pane_focused(), "premise: the split's keys");
        on.press(KeyCode::Esc);
        assert!(on.app.state.pane_focused());
        slow.let_go();
        on.land();
        assert!(on.app.state.active_project().vsplit.is_none());
    });
}

/// A session's split that had the keys has those typed as its file comes.
#[test]
fn keys_typed_as_a_restored_split_comes_are_its() {
    with_loop(|on| {
        let file = z(on);
        std::fs::write(&file, "a line\n".repeat(400)).unwrap();
        let mut shape = opening_vsplit(on.app.state.active_project().config.layout.vsplit_mode);
        shape.focus = Side::Right;
        let slow = ReadWatch::holding(&file);
        on.app.restore_preview(&file, shape);
        slow.until_held();
        let at = on.app.state.cur().cursor.index;
        on.keys("G");
        slow.let_go();
        on.land();
        on.settle();
        assert_eq!(on.app.state.cur().cursor.index, at, "the list's cursor");
        let preview = on.app.view.project().right_pager.as_ref();
        assert!(preview.expect("a preview").scroll > 300);
    });
}

/// A `b` that didn't open gives the column back to the restored split under it:
/// with its file if that came meanwhile, else closed, not blank.
#[test]
fn a_restored_split_under_a_b_given_up_has_its_file_or_closes() {
    for comes in [true, false] {
        with_loop(|on| {
            let slow = ReadWatch::holding(&z(on));
            split(on);
            slow.let_go();
            on.land();
            drop(slow);
            let shape = on.app.state.active_project().vsplit.expect("a split");
            on.app.view.project_mut().right_pager = None;
            let file = z(on);
            let slow = ReadWatch::holding(&file);
            on.app.restore_preview(&file, shape);
            slow.until_held();
            let sub = on.sub.clone();
            let folder = ReadWatch::holding(&sub);
            open_b(on, &sub);
            folder.until_held();
            if comes {
                slow.let_go();
            } else {
                slow.fail();
            }
            crate::patience::until("the split's file", Duration::from_millis(5), || {
                on.pass();
                on.app.view.project().beside.is_none()
            });
            on.press(KeyCode::Esc);
            folder.let_go();
            on.land();
            let project = on.app.view.project();
            let shown = project.right_pager.as_ref().map(|view| &*view.title);
            assert_eq!(shown, comes.then_some("z.txt"));
            assert_eq!(on.app.state.active_project().vsplit.is_some(), comes);
        });
    }
}

/// What was typed as an image came was for the image: `q` doesn't quit spyc.
#[test]
fn keys_typed_as_an_image_comes_are_not_the_lists() {
    with_loop(|on| {
        let png = super::super::project_landings::write_png(&on.here);
        on.app.state.refresh_listing();
        let slow = ReadWatch::holding(&png);
        on.on(&png);
        let at = on.app.state.cur().cursor.index;
        assert!(at > 0, "premise: a row above it");
        on.keys("\n");
        slow.until_held();
        on.keys("k");
        slow.let_go();
        crate::patience::until("the look", Duration::from_millis(1), || {
            on.app
                .runtime
                .file_results
                .any(|(_, outcome)| !outcome.changes_nothing())
        });
        let (_, effects) = on.app.apply_file_outcomes();
        assert!(matches!(&effects[..], [Effect::OpenImage(_)]));
        on.settle();
        assert_eq!(on.app.state.cur().cursor.index, at, "`k` moved the list");
        assert!(on.app.state.folders.typed_ahead.is_none());
    });
}

/// `^s r` while a preview is on its way leaves the one closed before it kept:
/// the one that comes would open over it.
#[test]
fn a_preview_on_its_way_keeps_the_closed_one_for_later() {
    let shown = |on: &Loop| {
        let view = on.app.view.project().right_pager.as_ref();
        view.map(|view| view.title.clone())
    };
    with_loop(|on| {
        split(on);
        land_all_and_split(on);
        assert_eq!(shown(on).as_deref(), Some("z.txt"), "premise: a preview");
        split(on);
        assert_eq!(shown(on), None, "premise: closed");

        let other = on.here.join("other.txt");
        std::fs::write(&other, "the other\n").unwrap();
        on.app.state.refresh_listing();
        let slow = ReadWatch::holding(&other);
        on.on(&other);
        on.ctrl('s');
        on.keys("|");
        slow.until_held();
        on.ctrl('s');
        on.keys("r");
        assert_eq!(on.app.flash_text(), Some("a preview is on its way already"));
        assert_eq!(shown(on), None);
        on.press(KeyCode::Esc);
        slow.let_go();
        on.pass();

        on.ctrl('s');
        on.keys("r");
        assert_eq!(shown(on).as_deref(), Some("z.txt"));
    });
}
