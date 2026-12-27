//! A prompt a key typed ahead opens is about what the user saw as it opened.

use super::jumps::{land_all, navigate, serve};
use super::*;
use crate::app::file_ops::FileOp;
use crate::app::state::Side;

fn enter(on: &mut Loop) -> Vec<Effect> {
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::empty());
    on.app.handle_input(Event::Key(enter)).unwrap()
}

fn moved(effects: &[Effect]) -> Vec<PathBuf> {
    match effects {
        [Effect::FileOp(FileOp::Move { paths, .. } | FileOp::Copy { paths, .. })] => paths.clone(),
        _ => Vec::new(),
    }
}

/// A bound key that copies.
fn bind_a_copy(on: &mut Loop) {
    let bound = crate::config::dsl::parse("map X copy");
    let bound = bound.unwrap().expect("a binding");
    on.app.state.active_project_mut().user_keymap.push(bound);
}

/// `c`, `M` or a key of the user's typed as a folder opens asks once it is there,
/// about the file under the cursor there, whatever lands before `Enter`. The name
/// is typed then, or was pasted ahead too.
#[test]
fn a_move_typed_ahead_is_of_the_file_it_was_asked_of() {
    let mut wrong = Vec::new();
    for (key, pasted) in [("c", false), ("M", false), ("X", false), ("c", true)] {
        for how in ["agent", "gone", "picks"] {
            with_loop(|on| {
                bind_a_copy(on);
                let slow = ReadWatch::holding(&on.sub);
                on.keys(&format!("\n{key}"));
                if pasted {
                    on.send(Event::Paste("../to".into()));
                }
                slow.until_held();
                slow.let_go();
                on.land();
                assert_eq!(on.dir(), on.sub, "premise");
                assert!(
                    matches!(on.app.state.mode, crate::app::Mode::Prompting(_)),
                    "premise: it asks"
                );
                match how {
                    "agent" => {
                        let to = on.other();
                        serve(on, navigate(&to), None);
                    }
                    "gone" => {
                        std::fs::remove_file(on.sub.join("inner.txt")).unwrap();
                        on.app.state.refresh_listing();
                    }
                    _ => {
                        let patterns = vec!["later*".to_owned()];
                        serve(on, crate::mcp_cmd::McpCommand::PickFiles { patterns }, None);
                    }
                }
                land_all(on);
                if !pasted {
                    on.keys("../to");
                }
                let of = moved(&enter(on));
                if of != [on.sub.join("inner.txt")] {
                    wrong.push(format!("{key} {pasted} {how}: {of:?}"));
                }
            });
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `J` typed as a folder opens moves the column it was typed in.
#[test]
fn a_jump_typed_ahead_moves_its_own_column() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\nJ");
        slow.until_held();
        slow.let_go();
        on.land();
        let to = on.other();
        serve(on, super::ninth::worktree(&to), None);
        land_all(on);
        assert_eq!(on.app.state.focused_side(), Side::Right, "premise");
        on.keys("..\n");
        land_all(on);
        let dirs = [Side::Left, Side::Right].map(|s| on.app.state.col(s).listing.dir.clone());
        assert_eq!(dirs, [on.here.clone(), on.other()], "{:?}", on.said());
    });
}

/// The window shrank below a frame before the folder was there: nothing shows the
/// question, so nothing is asked, then or once it grows.
#[test]
fn a_copy_typed_ahead_into_a_window_too_small_asks_nothing() {
    with_loop(|on| {
        let size = on.app.view.term_size;
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\nc");
        on.send(Event::Paste("../to".into()));
        slow.until_held();
        on.app.view.term_size = (9, 2);
        slow.let_go();
        on.land();
        assert_eq!(on.dir(), on.sub, "premise");
        for _ in 0..2 {
            assert!(matches!(on.app.state.mode, crate::app::Mode::Normal));
            on.app.view.term_size = size;
            on.pass();
        }
    });
}
