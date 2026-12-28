//! A folder an agent opens is not one the user asked for (#60): it takes no key
//! they type at the rows they see, and nothing they are opening themselves.

use super::jumps::{land_all, navigate, open_b, serve};
use super::*;
use crate::app::state::{Focus, Side};
use crate::mcp_cmd::{McpCommand, McpResponse};

fn worktree(path: &Path) -> McpCommand {
    let path = path.display().to_string();
    McpCommand::OpenWorktree { path }
}

fn refused(answer: &std::sync::mpsc::Receiver<McpResponse>) -> bool {
    matches!(
        answer.try_recv(),
        Ok(McpResponse::Error { message }) if message.contains("opening")
    )
}

/// `dd` as an agent's folder opens, or its column `b`, asks about the row the
/// user sees, at once, and still about that one once the folder is there.
#[test]
fn a_delete_typed_as_an_agents_folder_opens_is_of_the_row_shown() {
    for command in [navigate, worktree] {
        with_loop(|on| {
            let (other, z) = (on.other(), on.here.join("z.txt"));
            let slow = ReadWatch::holding(&other);
            on.on(&z);
            serve(on, command(&other), None);
            slow.until_held();
            on.keys("dd");
            assert_eq!(on.asked_to_delete(), Some(&[z.clone()][..]));
            slow.let_go();
            land_all(on);
            assert_eq!(on.dir(), other, "premise: it opened");
            assert_eq!(on.asked_to_delete(), Some(&[z][..]));
        });
    }
}

/// The first `d` was typed at one folder's rows and the second at another's:
/// they are no `dd`.
#[test]
fn a_chord_half_typed_as_an_agents_folder_lands_ends_there() {
    for command in [navigate, worktree] {
        with_loop(|on| {
            let other = on.other();
            let slow = ReadWatch::holding(&other);
            serve(on, command(&other), None);
            slow.until_held();
            on.keys("d");
            slow.let_go();
            land_all(on);
            on.keys("d");
            assert_eq!(on.dir(), other, "premise: it opened");
            assert_eq!(on.asked_to_delete(), None);
        });
    }
}

/// An agent's folder is asked for between the landing of the user's and the
/// keys typed for it: they run where the user went.
#[test]
fn keys_typed_ahead_run_before_an_agents_folder_takes_the_column() {
    with_loop(|on| {
        let other = on.other();
        let (theirs, agents) = (ReadWatch::holding(&on.sub), ReadWatch::holding(&other));
        on.keys("\ndd");
        theirs.let_go();
        let results = &mut on.app.runtime.file_results;
        crate::patience::until("the read", Duration::from_millis(1), || !results.is_empty());
        let (_, then) = on.app.apply_file_outcomes();
        on.run(then);
        assert_eq!(on.dir(), on.sub, "premise: landed");
        // `serve` settles what was typed.
        serve(on, navigate(&other), None);
        assert_eq!(on.asked_to_delete(), Some(&[on.sub.join("inner.txt")][..]));
        agents.let_go();
        land_all(on);
        assert_eq!(on.asked_to_delete(), Some(&[on.sub.join("inner.txt")][..]));
    });
}

/// In a `b` an agent has pointed elsewhere there is no row to type at. What is
/// typed there is for neither folder.
#[test]
fn keys_typed_in_an_empty_b_an_agent_opens_run_nowhere() {
    with_loop(|on| {
        let (sub, other) = (on.sub.clone(), on.other());
        open_b(on, &sub);
        land_all(on);
        let slow = ReadWatch::holding(&other);
        serve(on, worktree(&other), None);
        slow.until_held();
        assert_eq!(on.app.state.focused_side(), Side::Right, "premise");
        on.keys("dd");
        slow.let_go();
        land_all(on);
        assert_eq!(on.dir(), other);
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// `Enter` as an agent's folder opens is the user's, so it wins.
#[test]
fn a_user_who_moves_on_ends_what_an_agent_opens() {
    with_loop(|on| {
        let other = on.other();
        let slow = ReadWatch::holding(&other);
        let answer = serve(on, navigate(&other), None);
        slow.until_held();
        on.keys("\n");
        while on.dir() != on.sub {
            on.land();
        }
        slow.let_go();
        assert!(matches!(answer.try_recv(), Ok(McpResponse::Error { .. })));
        assert!(!on.app.state.a_folder_is_opening());
    });
}

/// `Esc` gives up an agent's folder, and first ends a chord under way.
#[test]
fn esc_ends_a_chord_before_an_agents_folder() {
    with_loop(|on| {
        let _slow = ReadWatch::holding(&on.sub);
        serve(on, navigate(&on.sub.clone()), None);
        on.keys("d");
        on.press(KeyCode::Esc);
        assert!(on.app.state.a_folder_is_opening(), "the chord alone");
        assert!(!on.app.state.resolver.is_pending());
        on.press(KeyCode::Esc);
        assert!(!on.app.state.a_folder_is_opening());
    });
}

/// Whatever path an agent gives, good or bad, while a folder the user asked
/// for is on its way, the user's opens and the agent is told to try again.
#[test]
fn an_agent_may_not_end_what_the_user_opens() {
    for command in [navigate, worktree] {
        for to in ["other", "here/nowhere"] {
            with_loop(|on| {
                let to = on.here.parent().unwrap().join(to);
                let slow = ReadWatch::holding(&on.sub);
                on.keys("\ndd");
                slow.until_held();
                let answer = serve(on, command(&to), None);
                assert!(refused(&answer), "{}", to.display());
                slow.let_go();
                land_all(on);
                assert_eq!(on.dir(), on.sub, "{:?}", on.said());
                assert_eq!(on.asked_to_delete(), Some(&[on.sub.join("inner.txt")][..]));
                assert_eq!(on.app.state.focused_side(), Side::Left);
            });
        }
    }
}

/// The same of a column `b` the user opens.
#[test]
fn an_agent_may_not_end_the_b_the_user_opens() {
    for command in [navigate, worktree] {
        with_loop(|on| {
            let other = on.other();
            let slow = ReadWatch::holding(&other);
            open_b(on, &other);
            slow.until_held();
            let answer = serve(on, command(&on.here.join("nowhere")), None);
            assert!(refused(&answer));
            slow.let_go();
            land_all(on);
            let b = on.app.state.get_col(Side::Right);
            let b = b.map(|b| b.listing.dir.clone());
            assert_eq!(b, Some(other), "{:?}", on.said());
        });
    }
}

/// `gf` from the pane, and an agent's call before it lands: the user ends in
/// the list, in the folder they asked for.
#[test]
fn an_agent_may_not_end_a_jump_from_the_pane() {
    with_loop(|on| {
        let (here, other) = (on.here.clone(), on.other());
        assert!(on.app.open_landed_tab_in("cat", &here), "premise: a tab");
        on.app.state.active_project_mut().focus = Focus::Pane;
        let slow = ReadWatch::holding(&other);
        let lines = vec![format!("see {}/o.txt", other.display())];
        on.app.goto_file_navigate(lines, here.clone(), false);
        on.app.snapshot_pane_routing();
        slow.until_held();
        assert!(refused(&serve(on, navigate(&here.join("nowhere")), None)));
        slow.let_go();
        land_all(on);
        assert_eq!(on.dir(), other);
        assert!(!on.app.state.pane_focused());
    });
}

/// After `open_worktree`, before it is answered, the agent's next call is for
/// that column, and its picks wait.
#[test]
fn an_agents_next_call_is_for_the_b_it_opens() {
    with_loop(|on| {
        let (other, sub) = (on.other(), on.sub.clone());
        let slow = ReadWatch::holding(&other);
        serve(on, worktree(&other), None);
        slow.until_held();
        let patterns = vec!["*".to_owned()];
        let picks = on
            .app
            .execute_mcp_command(McpCommand::PickFiles { patterns });
        assert!(matches!(picks, McpResponse::Error { .. }), "{picks:?}");
        serve(on, navigate(&sub), None);
        land_all(on);
        assert_eq!(on.app.state.col(Side::Left).listing.dir, on.here);
        assert_eq!(on.app.state.col(Side::Right).listing.dir, sub);
    });
}

/// A `J` typed while a folder never answers waits for it. `Esc` gives the
/// folder up, and what was typed, and then `J` goes.
#[test]
fn another_folder_is_asked_for_after_esc() {
    with_loop(|on| {
        let other = on.other();
        let _slow = ReadWatch::holding(&on.sub);
        let jump = format!("J{}\n", other.display());
        on.keys("\n");
        on.keys(&jump);
        on.pass();
        assert_eq!(on.dir(), on.here);
        on.press(KeyCode::Esc);
        on.keys(&jump);
        land_all(on);
        assert_eq!(on.dir(), other);
    });
}
