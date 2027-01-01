//! What an agent's claims are kept as, and how they go (#2679, #2818): the
//! same claim made again renews it, the answers say what an agent still holds,
//! a claim in a worktree that is removed goes, an open menu drops the line of
//! an agent that has ended, and the menu lets the user drop a claim.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::Value;

use super::claimed_files::{files, on, settle};
use super::clicks::drawn;
use super::many_agents::Many;
use super::project_tabs::agent_tab_in;
use crate::app::view_state::CommandRow;
use crate::app::{HintEntry, Mode};
use crate::git::test_support::run_git;
use crate::mcp_cmd::{McpCommand, McpResponse};

/// The agent in tab `tab` of project 0 claims `paths` for `intent`; the answer.
fn register(t: &mut Many, tab: usize, paths: &[&str], intent: &str) -> Value {
    let pane = t.edit(0, tab, |info| info.id.clone());
    let answer = t.app.execute_mcp_command(McpCommand::RegisterScope {
        pane_id: Some(pane),
        pane: None,
        paths: paths.iter().copied().map(String::from).collect(),
        intent: intent.into(),
        pr: None,
        note: None,
    });
    let McpResponse::Ok { message } = answer else {
        panic!("{answer:?}");
    };
    serde_json::from_str(&message).expect("a JSON answer")
}

/// The agent in tab `tab` of project 0 reports `status`; the answer.
fn reports(t: &mut Many, tab: usize, status: &str) -> String {
    let pane = t.edit(0, tab, |info| info.id.clone());
    let answer = t.app.execute_mcp_command(McpCommand::ReportStatus {
        pane_id: Some(pane),
        pane: None,
        status: status.into(),
        ttl_ms: None,
        note: None,
        session_id: None,
        claude_home: None,
        claude_credential: None,
        hook_event: None,
    });
    let McpResponse::Ok { message } = answer else {
        panic!("{answer:?}");
    };
    message
}

/// The ids of the registry's claims, in order.
fn ids(t: &Many) -> Vec<u64> {
    t.app.state.scope_registry.iter().map(|c| c.id).collect()
}

/// The labels of the open menu's rows, and whether each goes to an agent.
fn menu(t: &Many) -> Vec<(String, bool)> {
    let hint = t.app.view.chord_hint.as_ref().expect("a menu");
    let rows = hint.rows.iter().zip(&hint.entries);
    let agent = |entry: &HintEntry| matches!(entry, HintEntry::Command(Some(CommandRow::Agent(_))));
    rows.map(|((_, label), entry)| (label.clone(), agent(entry)))
        .collect()
}

/// The frame, `w` columns wide, as lines.
fn frame(t: &mut Many, w: u16) -> Vec<String> {
    let was = t.app.view.term_size;
    t.app.view.term_size = (w, 30);
    let buf = drawn(&mut t.app);
    t.app.view.term_size = was;
    let line = |y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>();
    (0..30).map(line).map(|l| l.trim_end().to_owned()).collect()
}

fn key(t: &mut Many, code: KeyCode) {
    let effects = t.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    effects.expect("the key is taken");
}

/// The question up, if one is.
fn question(t: &Many) -> Option<String> {
    if let Mode::Prompting(prompt) = &t.app.state.mode {
        Some(prompt.prefix.clone())
    } else {
        None
    }
}

/// The same agent's claim of the same paths with the same intent renews its
/// claim, which keeps its id; another intent or another agent is a claim of its
/// own (#2679).
#[test]
fn a_claim_made_again_renews_the_one_there() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        let first = register(t, 0, &["src/a.rs", "src/b.rs"], "editing");
        let id = first["claim_id"].as_u64().expect("an id");
        assert_eq!(first.get("renewed"), None, "{first}");
        let was = t.app.state.scope_registry[0].claimed_at_secs;
        t.app.state.scope_registry[0].claimed_at_secs = was - 100;
        let again = register(t, 0, &["src/b.rs", " src/a.rs"], "editing");
        assert_eq!(again["claim_id"].as_u64(), Some(id), "{again}");
        assert_eq!(again["renewed"], Value::Bool(true), "{again}");
        assert_eq!(ids(t), [id]);
        assert!(
            t.app.state.scope_registry[0].claimed_at_secs >= was,
            "its time is new"
        );
        register(t, 0, &["src/a.rs", "src/b.rs"], "merging");
        register(t, 1, &["src/a.rs", "src/b.rs"], "editing");
        register(t, 0, &["src/a.rs"], "editing");
        assert_eq!(ids(t).len(), 4);
    });
}

/// A path that is no pattern is named to the agent, which hears that it covers
/// only that path. Braces are read (#2679).
#[test]
fn the_agent_hears_of_a_path_that_is_no_pattern() {
    files(|t| {
        t.agent(0);
        let answer = register(
            t,
            0,
            &["src/[", "src/{a,b}.rs", "{a,b", "top.md"],
            "editing",
        );
        let named = answer["not_patterns"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(named, ["src/[", "{a,b"], "{answer}");
        let good = register(t, 0, &["src/{a,b}.rs"], "editing");
        assert_eq!(good.get("not_patterns"), None, "{good}");
    });
}

/// The answers to `register_scope` and to `report_status done` say in a line
/// what else the agent holds; another agent's claims aren't its (#2818).
#[test]
fn the_answers_say_what_the_agent_still_holds() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        let alone = register(t, 0, &["src/a.rs"], "editing");
        assert_eq!(alone.get("still_holds"), None, "{alone}");
        register(t, 1, &["top.md"], "merging");
        let more = register(t, 0, &["src/b.rs", "top.md"], "merging");
        let line = more["still_holds"].as_str().unwrap_or_default().to_owned();
        assert!(
            line.contains("claim 1") && line.contains("src/a.rs"),
            "{more}"
        );
        assert!(!line.contains("claim 2") && !line.contains('\n'), "{line}");
        let done = reports(t, 0, "done");
        assert!(
            done.contains("claim 1") && done.contains("claim 3"),
            "{done}"
        );
        assert!(!done.contains("claim 2"), "{done}");
        let working = reports(t, 0, "working");
        assert!(!working.contains("claim 1"), "{working}");
        t.app
            .execute_mcp_command(McpCommand::ReleaseScope { id: 1 });
        t.app
            .execute_mcp_command(McpCommand::ReleaseScope { id: 3 });
        let none = reports(t, 0, "done");
        assert!(!none.contains("claim"), "{none}");
    });
}

/// A claim in a worktree that spyc removes goes with it; one elsewhere stays,
/// and so does one of a worktree whose removal is refused (#2818).
#[test]
fn a_claim_in_a_removed_worktree_goes() {
    files(|t| {
        let home = t.home(0);
        let tree = home.with_file_name("feat-tree");
        let at = tree.to_str().unwrap().to_owned();
        run_git(&home, &["worktree", "add", "-q", "-b", "feat", &at]);
        let id = t.ids[0];
        agent_tab_in(&mut t.app, id, &tree, "codex");
        t.agent(0);
        register(t, 0, &["src/a.rs", "notes.md"], "merging");
        register(t, 1, &["src/a.rs"], "editing");
        let top = format!("{at}/top.md");
        register(t, 1, &[top.as_str()], "editing");
        settle(t);
        assert_eq!(ids(t), [1, 2, 3], "premise");
        let answer = t
            .app
            .execute_mcp_command(McpCommand::RemoveWorktree { path: at });
        assert!(matches!(answer, McpResponse::Ok { .. }), "{answer:?}");
        assert!(!tree.exists(), "premise: removed");
        assert_eq!(ids(t), [2], "the claims in the removed tree go");
    });
}

/// A menu left open loses the line of an agent that ends while it is open, and
/// one whose every agent has ended says none has it (#2679).
#[test]
fn an_open_menu_loses_an_agent_that_ends() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        register(t, 0, &["src/a.rs"], "editing");
        register(t, 1, &["src/a.rs"], "editing");
        settle(t);
        t.app.open_entry_menu();
        let agents = |t: &Many| menu(t).iter().filter(|(_, agent)| *agent).count();
        assert_eq!(agents(t), 2, "premise: {:?}", menu(t));
        t.edit(0, 1, |info| info.command = "zsh".to_owned());
        drawn(&mut t.app);
        assert_eq!(agents(t), 1, "{:?}", menu(t));
        let shown = frame(t, 80).join("\n");
        assert!(
            !shown.contains("claude@2") && shown.contains("Claimed by"),
            "{shown}"
        );
        t.edit(0, 0, |info| info.command = "zsh".to_owned());
        drawn(&mut t.app);
        assert_eq!(agents(t), 0, "{:?}", menu(t));
        let shown = frame(t, 80).join("\n");
        assert!(!shown.contains("Claimed by"), "{shown}");
    });
}

/// A tab that closes under an open menu moves the keys of two agents of one
/// name, and their drop rows say the new keys. The highlight on a drop row stays
/// on it (#2818).
#[test]
fn a_drop_row_follows_its_tabs_key() {
    files(|t| {
        for _ in 0..3 {
            t.agent(0);
        }
        register(t, 1, &["src/a.rs"], "editing");
        register(t, 2, &["src/a.rs"], "editing");
        settle(t);
        t.app.open_entry_menu();
        let drops = |t: &Many| {
            let rows = menu(t).into_iter().map(|(label, _)| label);
            rows.filter(|label| label.starts_with("drop"))
                .collect::<Vec<_>>()
        };
        let before = drops(t);
        assert!(before[1].contains("^a 3"), "premise: {before:?}");
        let last = menu(t)
            .iter()
            .rposition(|(label, _)| label.starts_with("drop"));
        let hint = t.app.view.chord_hint.as_mut().expect("a menu");
        hint.menu.as_mut().expect("a menu's state").selected = last;
        t.close(0, 0);
        drawn(&mut t.app);
        let after = drops(t);
        assert!(
            after[0].contains("^a 1") && after[1].contains("^a 2"),
            "{after:?}"
        );
        let hint = t.app.view.chord_hint.as_ref().expect("a menu");
        let on = hint.menu.as_ref().and_then(|menu| menu.selected);
        let on = on
            .and_then(|at| hint.rows.get(at))
            .map(|(_, label)| label.clone());
        assert_eq!(on.as_ref(), after.get(1), "the highlight stays on its row");
    });
}

/// Below the agents of a claimed file's menu, past a rule, a row drops one
/// agent's claims on it. It asks first, naming the agent and how many paths;
/// for a merge's claim it says that a waiting merge goes on (#2818).
#[test]
fn the_menu_drops_an_agents_claim_once_asked() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        register(t, 0, &["src/a.rs", "src/b.rs", "top.md"], "merging");
        register(t, 1, &["src/b.rs"], "editing");
        settle(t);
        on(t, "b.rs");
        t.app.open_entry_menu();
        for w in [80, 50] {
            println!("the menu at {w} columns:\n{}", frame(t, w).join("\n"));
        }
        let both = menu(t).into_iter().map(|(label, _)| label);
        let both: Vec<String> = both.filter(|label| label.starts_with("drop")).collect();
        assert_eq!(both.len(), 2, "{both:?}");
        let told_apart = both[0] != both[1] && both.iter().all(|label| label.contains("^a"));
        assert!(told_apart, "two agents of one name: {both:?}");
        key(t, KeyCode::Esc);
        on(t, "a.rs");
        t.app.open_entry_menu();
        let rows = menu(t);
        let drop = rows.iter().position(|(label, _)| label.starts_with("drop"));
        let drop = drop.unwrap_or_else(|| panic!("a row to drop the claim: {rows:?}"));
        assert!(rows[drop].0.contains("claude"), "{rows:?}");
        let agents = rows.iter().filter(|(_, agent)| *agent).count();
        assert_eq!(drop, agents, "below the agents: {rows:?}");
        t.app.fire_chord_row(drop);
        let asked = question(t).expect("a question");
        println!("the question: {asked}");
        assert!(
            asked.contains("claude") && asked.contains("3 paths"),
            "{asked}"
        );
        assert!(asked.contains("merge"), "{asked}");
        key(t, KeyCode::Char('n'));
        assert_eq!(ids(t), [1, 2], "a no keeps it");
        t.app.open_entry_menu();
        t.app.fire_chord_row(drop);
        key(t, KeyCode::Char('y'));
        assert_eq!(question(t), None);
        assert_eq!(
            ids(t),
            [2],
            "dropped, and only the agent's claim on the file"
        );
        on(t, "b.rs");
        settle(t);
        t.app.open_entry_menu();
        let rows = menu(t);
        let drop = rows.iter().position(|(label, _)| label.starts_with("drop"));
        let drop = drop.expect("a row to drop the other's claim");
        t.app.fire_chord_row(drop);
        let asked = question(t).expect("a question");
        assert!(
            asked.contains("1 path") && !asked.contains("merge"),
            "{asked}"
        );
    });
}

/// Ask about the first drop row of the menu of the entry under the cursor.
fn ask_to_drop(t: &mut Many) {
    settle(t);
    t.app.open_entry_menu();
    let rows = menu(t);
    let drop = rows.iter().position(|(label, _)| label.starts_with("drop"));
    t.app
        .fire_chord_row(drop.expect("a row that drops a claim"));
    assert!(question(t).is_some(), "premise: it asks");
}

/// The claim asked about goes before the `y`, and another agent makes one: the
/// `y` was for the first agent's, so the other's stays.
#[test]
fn a_yes_never_drops_a_claim_made_since_the_question() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        let asked = register(t, 0, &["src/a.rs"], "editing")["claim_id"].as_u64();
        ask_to_drop(t);
        let id = asked.expect("an id");
        t.app.execute_mcp_command(McpCommand::ReleaseScope { id });
        let since = register(t, 1, &["src/b.rs"], "merging")["claim_id"].as_u64();
        key(t, KeyCode::Char('y'));
        assert_eq!(ids(t), [since.expect("an id")], "the other agent's stays");
    });
}

/// An agent isn't told that the user dropped its claim, and releases it as it
/// ends its work. By then another agent has claimed: that claim stays.
#[test]
fn a_release_after_a_drop_never_takes_anothers_claim() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        let dropped = register(t, 0, &["src/a.rs"], "editing")["claim_id"].as_u64();
        ask_to_drop(t);
        key(t, KeyCode::Char('y'));
        assert!(ids(t).is_empty(), "premise: dropped");
        let since = register(t, 1, &["src/b.rs"], "merging")["claim_id"].as_u64();
        let id = dropped.expect("an id");
        t.app.execute_mcp_command(McpCommand::ReleaseScope { id });
        assert_eq!(ids(t), [since.expect("an id")], "the other agent's stays");
    });
}

/// A worktree whose removal is refused, as one that is locked, keeps its
/// claims.
#[test]
fn a_claim_stays_while_its_worktree_does() {
    files(|t| {
        let home = t.home(0);
        let tree = home.with_file_name("held-tree");
        let at = tree.to_str().unwrap().to_owned();
        run_git(&home, &["worktree", "add", "-q", "-b", "held", &at]);
        run_git(&home, &["worktree", "lock", &at]);
        let id = t.ids[0];
        agent_tab_in(&mut t.app, id, &tree, "codex");
        register(t, 0, &["src/a.rs"], "merging");
        settle(t);
        let answer = t
            .app
            .execute_mcp_command(McpCommand::RemoveWorktree { path: at });
        assert!(matches!(answer, McpResponse::Error { .. }), "{answer:?}");
        assert!(tree.exists(), "premise: refused");
        assert_eq!(ids(t), [1]);
    });
}

/// On 50 columns and 12 rows the arrows rest only on rows that are drawn, and
/// the question is there whole. Any key but `y` keeps the claim.
#[test]
fn a_small_screen_shows_what_its_keys_are_on() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        register(t, 0, &["src/a.rs", "src/b.rs"], "merging");
        register(t, 1, &["src/a.rs"], "editing");
        settle(t);
        t.app.view.term_size = (50, 12);
        t.app.open_entry_menu();
        let lines = |t: &mut Many| {
            let buf = drawn(&mut t.app);
            let line = |y| (0..50).map(|x| buf[(x, y)].symbol()).collect::<String>();
            (0..12).map(line).collect::<Vec<_>>()
        };
        println!("the menu at 50x12:\n{}", lines(t).join("\n"));
        for step in 0..menu(t).len() {
            key(t, KeyCode::Down);
            drawn(&mut t.app);
            let hint = t.app.view.chord_hint.as_ref().expect("the menu stays");
            let on = hint.menu.as_ref().and_then(|menu| menu.selected);
            let on = on.expect("a row is highlighted");
            let menu = t.app.menu_drawn().expect("the menu is drawn");
            assert!(!menu.hides(on), "step {step}: {:?}", hint.rows[on]);
        }
        key(t, KeyCode::Esc);
        for no in [KeyCode::Char('j'), KeyCode::Enter, KeyCode::Esc] {
            ask_to_drop(t);
            let shown = lines(t);
            println!("the question at 50x12:\n{}", shown.join("\n"));
            let shown = shown.join("");
            assert!(shown.contains("Drop claude's claim on 2 paths?"), "{shown}");
            assert!(shown.contains("[y/N]"), "{shown}");
            key(t, no);
            assert_eq!(question(t), None);
            assert_eq!(ids(t), [1, 2], "{no:?} keeps it");
        }
    });
}
