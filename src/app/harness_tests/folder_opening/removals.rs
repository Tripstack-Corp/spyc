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

/// `x.txt`, `y.txt` and `z.txt` picked, and `R` asked about them.
fn asked_of_three(on: &mut Loop) {
    for name in ["x.txt", "y.txt"] {
        std::fs::write(on.here.join(name), "").unwrap();
    }
    on.app.state.refresh_listing();
    pick(on, &["?.txt"]);
    assert_eq!(picked(on), ["x.txt", "y.txt", "z.txt"], "premise");
    on.keys("R");
    assert_eq!(on.asked_to_delete().map(<[_]>::len), Some(3), "premise");
}

/// A worker has no graveyard in a test, so it removes nothing.
fn refused(on: &mut Loop) {
    crate::patience::until("the refusal", Duration::from_millis(5), || {
        on.pass();
        on.said().contains("NOT removed")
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
