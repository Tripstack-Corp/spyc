//! Opening a project on a disk that is slow to answer, or never does: `Space
//! n`, and a closed one in `Space j` (#60). The watches hold each look for the
//! project's folder too, so one made on the loop's thread panics.

use super::jumps::land_all;
use super::*;
use crate::app::state::SwitcherRow;
use crate::app::state::{Focus, Side};

/// `Space n`, then `dir` in its prompt, then Enter.
fn space_n(on: &mut Loop, dir: &Path) {
    on.keys(" n");
    type_into_prompt(on, dir);
}

/// `dir` in the prompt that is up, in place of what it offers, then Enter.
fn type_into_prompt(on: &mut Loop, dir: &Path) {
    let Mode::Prompting(prompt) = &mut on.app.state.mode else {
        panic!("no prompt: {:?}", on.said());
    };
    prompt.buffer = dir.display().to_string();
    let typed = prompt.buffer.clone();
    if let Some(editor) = prompt.editor.as_mut() {
        editor.set_content(&typed);
    }
    on.press(KeyCode::Enter);
}

/// A project at `root/other` was opened and closed; reopen it as `Space j` does.
fn reopen_other(on: &mut Loop) {
    let closed = on.app.state.closed_projects[0].clone();
    on.app.state.pending_projects = Some(vec![SwitcherRow::Closed(Box::new(closed))]);
    on.app.switch_to_pending_project(0);
    on.settle();
}

fn with_other_closed(test: impl FnOnce(&mut Loop)) {
    with_loop(|on| {
        let other = on.other();
        let first = on.app.state.active;
        space_n(on, &other);
        land_all(on);
        assert_eq!(on.dir(), other, "premise: it opened: {:?}", on.said());
        let id = on.app.state.active;
        on.app.switch_project(first);
        on.app.remove_test_project(id);
        assert_eq!(open(on), 1, "premise: it closed");
        test(on);
    });
}

/// How many projects are open.
fn open(on: &Loop) -> usize {
    on.app.state.open_projects().count()
}

/// Both ways to a project: by its path, and a closed one by its row.
fn each_way(test: impl Fn(&mut Loop, fn(&mut Loop))) {
    with_loop(|on| {
        test(on, |on| {
            let other = on.other();
            space_n(on, &other);
        });
    });
    with_other_closed(|on| test(on, reopen_other));
}

/// The loop goes on while the project's disk doesn't answer, and says what it
/// waits for. `Esc` gives it up: nothing is open, then or once it answers, and
/// no key typed for it is run.
#[test]
fn a_project_that_never_answers_is_given_up_with_nothing_open() {
    each_way(|on, ask| {
        let closed = on.app.state.closed_projects.len();
        let slow = ReadWatch::holding_looks(&on.other());
        ask(on);
        assert_eq!(open(on), 1, "opened before its disk answered");
        assert_eq!(on.dir(), on.here);
        assert!(on.app.state.a_folder_is_opening());
        on.keys("dd");
        assert_eq!(on.asked_to_delete(), None, "in the project being left");

        on.press(KeyCode::Esc);
        assert!(
            on.said().contains("gave up opening project"),
            "{}",
            on.said()
        );
        slow.let_go();
        on.land();
        assert_eq!(open(on), 1);
        assert_eq!(on.dir(), on.here);
        assert_eq!(on.asked_to_delete(), None);
        assert_eq!(on.app.state.closed_projects.len(), closed);
        assert_eq!(slow.reads_on_this_thread(), 0);
    });
}

/// `dd` typed after the way to a project asks about a file of the project's.
#[test]
fn keys_typed_for_a_slow_project_are_for_its_list() {
    each_way(|on, ask| {
        let file = on.other().join("o.txt");
        let slow = ReadWatch::holding_looks(&on.other());
        ask(on);
        on.keys("dd");
        assert_eq!(on.asked_to_delete(), None, "in the project being left");
        slow.let_go();
        land_all(on);
        on.settle();
        assert_eq!(open(on), 2, "{:?}", on.said());
        assert_eq!(on.dir(), on.other());
        assert_eq!(on.asked_to_delete(), Some(&[file][..]));
    });
}

/// A user who has gone elsewhere by then stays there, with the project unopened
/// and said to be.
#[test]
fn a_user_who_left_the_list_is_not_taken_to_a_late_project() {
    each_way(|on, ask| {
        let sub = on.sub.clone();
        let mut b = crate::app::navigate::OpenB::new(sub, "open");
        b.want.on_ok = None;
        on.app.open_b(b);
        land_all(on);
        on.ctrl('a');
        on.keys("a");
        assert_eq!(on.app.state.focused_side(), Side::Left, "premise");
        let slow = ReadWatch::holding_looks(&on.other());
        ask(on);
        on.keys("dd");
        on.ctrl('a');
        on.keys("b");
        assert_eq!(on.app.state.focused_side(), Side::Right, "premise");
        slow.let_go();
        land_all(on);
        assert_eq!(open(on), 1);
        assert_eq!(on.dir(), on.sub);
        assert_eq!(on.asked_to_delete(), None);
        assert!(on.said().contains("not opened"), "{}", on.said());
    });
}

/// Asked for from the pane, the keys go to the list as they wait, and back to
/// the pane if the project is given up. The project left keeps its pane's focus.
#[test]
fn a_project_asked_for_from_the_pane_gives_the_keys_back() {
    for gives_up in [true, false] {
        with_loop(|on| {
            let (here, other, first) = (on.here.clone(), on.other(), on.app.state.active);
            on.app.open_tab_in_project(first, &here);
            on.app.state.set_focus_pane_or_list(true);
            let slow = ReadWatch::holding_looks(&other);
            on.ctrl('a');
            space_n(on, &other);
            assert_eq!(open(on), 1, "opened before its disk answered");
            assert_eq!(on.app.state.active_project().focus, Focus::FileList);
            if gives_up {
                on.press(KeyCode::Esc);
            }
            slow.let_go();
            land_all(on);
            assert_eq!(open(on), if gives_up { 1 } else { 2 }, "{}", on.said());
            let left = on.app.state.project(first).unwrap();
            assert_eq!(left.focus, Focus::Pane);
        });
    }
}

/// A path that is no directory opens nothing, says why, and takes with it the
/// keys typed for it.
#[test]
fn a_project_that_is_no_directory_takes_its_keys_with_it() {
    for (name, why) in [("nowhere", "No such file"), ("o.txt", "is not a directory")] {
        with_loop(|on| {
            let path = on.other().join(name);
            space_n(on, &path);
            assert_eq!(on.app.flash_text(), None, "it was looked at on the loop");
            on.keys("dd");
            land_all(on);
            assert!(on.said().starts_with("project: "), "{}", on.said());
            assert!(on.said().contains(why), "{}", on.said());
            assert_eq!((open(on), on.asked_to_delete()), (1, None));
        });
    }
}

/// A folder the user opens keeps the keys typed for it: a project asked for
/// from elsewhere meanwhile is refused.
#[test]
fn a_project_does_not_take_the_place_of_a_folder_that_opens() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\ndd");
        let other = on.other();
        on.app.open_project_typed(&other.display().to_string());
        assert!(
            on.said().contains("a folder is still opening"),
            "{}",
            on.said()
        );
        slow.let_go();
        land_all(on);
        assert_eq!((open(on), on.dir()), (1, &*on.sub));
        assert_eq!(on.asked_to_delete(), Some(&[on.sub.join("inner.txt")][..]));
    });
}
