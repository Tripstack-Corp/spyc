//! What a removal that is refused, or that fails for some, leaves picked (#2703, #2776).

use super::jumps::serve;
use super::*;
use crate::mcp_cmd::McpCommand;

fn pick(on: &mut Loop, patterns: &[&str]) {
    let patterns = patterns.iter().map(|&p| p.to_owned()).collect();
    serve(on, McpCommand::PickFiles { patterns }, None);
}

fn picked(on: &Loop) -> Vec<String> {
    let picks = on.app.state.cur().picks.sorted();
    let names = picks.iter().filter_map(|path| path.file_name());
    names.map(|n| n.to_string_lossy().into_owned()).collect()
}

/// `x.txt`, `y.txt` and `z.txt` picked, and `R` asked about them. A file has the
/// graveyard's name, so that nothing can go in and none is removed.
fn asked_of_three(on: &mut Loop) {
    let state = on.here.parent().unwrap().join("state");
    std::fs::write(state.join("graveyard"), "").unwrap();
    for name in ["x.txt", "y.txt"] {
        std::fs::write(on.here.join(name), "").unwrap();
    }
    on.app.state.refresh_listing();
    pick(on, &["?.txt"]);
    assert_eq!(picked(on), ["x.txt", "y.txt", "z.txt"], "premise");
    on.keys("R");
    assert_eq!(on.asked_to_delete().map(<[_]>::len), Some(3), "premise");
}

fn refused(on: &mut Loop) {
    crate::patience::until("the refusal", Duration::from_millis(5), || {
        on.pass();
        on.said().contains("not removed")
    });
}

/// `y.txt` goes by itself meanwhile: there is nothing left of it to pick.
#[test]
fn a_removal_that_fails_picks_again_what_it_left() {
    with_loop(|on| {
        asked_of_three(on);
        std::fs::remove_file(on.here.join("y.txt")).unwrap();
        on.keys("y");
        refused(on);
        assert_eq!(picked(on), ["x.txt", "z.txt"], "{:?}", on.said());
    });
}

/// They are for what the user does next.
#[test]
fn picks_made_as_a_removal_runs_stay_as_they_are() {
    with_loop(|on| {
        asked_of_three(on);
        let yes = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::empty());
        let removal = on.app.handle_input(Event::Key(yes)).unwrap();
        assert_eq!(picked(on), [""; 0], "premise: they go as it starts");
        on.run(removal);
        pick(on, &["0dir"]);
        refused(on);
        assert_eq!(picked(on), ["0dir"], "{:?}", on.said());
    });
}

/// Both columns show the folder. The picks of the one `R` was asked in come back there,
/// and what the other has picked meanwhile is its own.
#[test]
fn a_removal_that_fails_picks_again_in_its_own_column() {
    use crate::app::state::Side;
    with_loop(|on| {
        let here = on.here.clone();
        super::jumps::open_b(on, &here);
        super::jumps::land_all(on);
        on.ctrl('a');
        on.keys("a");
        asked_of_three(on);
        on.keys("y");
        on.ctrl('a');
        on.keys("b");
        assert_eq!(on.dir(), here, "premise");
        pick(on, &["z.txt"]);
        refused(on);
        let names = |side| on.app.state.col(side).picks.sorted();
        let all = ["x.txt", "y.txt", "z.txt"].map(|name| here.join(name));
        assert_eq!(names(Side::Left), all, "{:?}", on.said());
        assert_eq!(names(Side::Right), [here.join("z.txt")]);
    });
}

/// The user is in another project as it fails, and one of the files has a new name by
/// then: that one isn't what was picked.
#[test]
fn a_removal_that_fails_picks_again_in_its_own_project() {
    with_loop(|on| {
        let (first, here, other) = (on.app.state.active, on.here.clone(), on.other());
        asked_of_three(on);
        std::fs::rename(here.join("y.txt"), here.join("w.txt")).unwrap();
        let yes = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::empty());
        let removal = on.app.handle_input(Event::Key(yes)).unwrap();
        on.run(removal);
        let id = on.app.add_test_project(&other);
        on.app.switch_project(id);
        refused(on);
        assert_eq!(picked(on), [""; 0], "{:?}", on.said());
        on.app.switch_project(first);
        assert_eq!(picked(on), ["x.txt", "z.txt"], "{:?}", on.said());
    });
}
