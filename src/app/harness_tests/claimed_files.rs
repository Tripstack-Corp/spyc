//! Who claimed the file under the cursor (#2443): the status bar names the
//! agent and its tab, and the file's menu goes there. What a claim's paths
//! cover is tested beside the code (`app/claimed_files.rs`).

use std::path::Path;
use std::time::Duration;

use super::many_agents::{Many, whereabouts, with_projects};
use super::project_tabs::agent_tab_in;
use crate::app::HintEntry;
use crate::app::view_state::CommandRow;
use crate::git::test_support::run_git;
use crate::mcp_cmd::{McpCommand, McpResponse};
use crate::patience::until_seen;

/// Two projects, the first a repository that holds `src/a.rs`, `src/b.rs` and
/// `top.md`, in view with the cursor on `src/a.rs`.
pub(super) fn files(test: impl FnOnce(&mut Many)) {
    with_projects(&["aproj", "bproj"], 0, |t| {
        let home = t.home(0);
        std::fs::create_dir(home.join("src")).unwrap();
        for file in ["src/a.rs", "src/b.rs", "top.md"] {
            std::fs::write(home.join(file), "x\n").unwrap();
        }
        run_git(&home, &["init", "-q", "--initial-branch", "trunk"]);
        run_git(&home, &["commit", "-q", "--allow-empty", "-m", "c1"]);
        t.app.view.term_size = (120, 30);
        t.app.state.chdir(&home.join("src")).unwrap();
        on(t, "a.rs");
        test(t);
    });
}

/// Put the cursor on `name`.
pub(super) fn on(t: &mut Many, name: &str) {
    let c = t.app.state.cur_mut();
    let row = c.rows.iter().position(|row| row.path.ends_with(name));
    c.cursor.index = row.unwrap_or_else(|| panic!("no row {name}"));
}

/// The agent in tab `tab` of project `i` claims `paths`. Returns the claim.
pub(super) fn claims(t: &mut Many, i: usize, tab: usize, paths: &[&str]) -> u64 {
    let pane = t.edit(i, tab, |info| info.id.clone());
    let id = t.ids[i];
    let answer = t.app.as_project(id, |app| {
        app.execute_mcp_command(McpCommand::RegisterScope {
            pane_id: Some(pane),
            pane: None,
            paths: paths.iter().copied().map(String::from).collect(),
            intent: "editing".into(),
            pr: None,
            note: None,
        })
    });
    assert!(matches!(answer, McpResponse::Ok { .. }), "{answer:?}");
    let last = t.app.state.scope_registry.last();
    last.expect("a claim").id
}

/// The loop's steps before a wait, until nothing is out.
pub(super) fn settle(t: &mut Many) {
    until_seen(
        "the claims' looks to land",
        Duration::from_millis(5),
        || {
            t.app.apply_claim_looks();
            t.app.settle_claimed_files();
            t.app.claims_are_known()
        },
        String::new,
    );
}

/// The status bar, drawn `w` wide.
pub(super) fn bar(t: &mut Many, w: u16) -> String {
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 30)).unwrap();
    terminal.draw(|f| t.app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    let row = |y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>();
    (0..30)
        .map(row)
        .find(|row| row.contains("aproj"))
        .expect("a status bar")
}

/// What the bar says of the claims on the cursor's file once all is read.
pub(super) fn said(t: &mut Many) -> Option<String> {
    settle(t);
    let bar = bar(t, 200);
    let from = bar.find("claimed:")?;
    let rest = &bar[from..];
    Some(rest[..rest.find([' ', ']']).unwrap_or(rest.len())].to_owned())
}

/// The rows of the cursor's menu that go to an agent.
fn rows(t: &mut Many) -> Vec<String> {
    t.app.open_entry_menu();
    let hint = t.app.view.chord_hint.as_ref().expect("a menu");
    let rows = hint.rows.iter().zip(&hint.entries);
    rows.filter(|(_, entry)| matches!(entry, HintEntry::Command(Some(CommandRow::Agent(_)))))
        .map(|((_, label), _)| label.clone())
        .collect()
}

/// The bar names the agent only while the cursor is on what it claimed, and
/// only until it lets go.
#[test]
fn the_status_bar_names_the_agent_that_claimed_the_file() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        assert_eq!(said(t), None, "nothing is claimed");
        let claim = claims(t, 0, 1, &["src/a.rs"]);
        assert_eq!(said(t).as_deref(), Some("claimed:claude@2"));
        on(t, "b.rs");
        assert_eq!(said(t), None, "on another file");
        on(t, "a.rs");
        t.app
            .execute_mcp_command(McpCommand::ReleaseScope { id: claim });
        assert_eq!(said(t), None, "released");
    });
}

/// A claim on the directory or on a glob is on the files in it.
#[test]
fn a_claim_on_a_directory_or_a_glob_is_on_the_files_in_it() {
    files(|t| {
        t.agent(0);
        for path in ["src", "src/*.rs", "."] {
            let claim = claims(t, 0, 0, &["nothing.md", path]);
            assert_eq!(said(t).as_deref(), Some("claimed:claude@1"), "{path}");
            t.app
                .execute_mcp_command(McpCommand::ReleaseScope { id: claim });
            assert_eq!(said(t), None);
        }
    });
}

/// An agent in another worktree claims the file by its path there, and the
/// user sees it in the main checkout.
#[test]
fn a_claim_from_another_worktree_is_on_the_same_file() {
    files(|t| {
        let tree = t.home(0).with_file_name("feat-tree");
        let at = tree.to_str().unwrap();
        run_git(&t.home(0), &["worktree", "add", "-q", "-b", "feat", at]);
        let id = t.ids[0];
        agent_tab_in(&mut t.app, id, Path::new(at), "codex");
        claims(t, 0, 0, &["src/a.rs"]);
        assert_eq!(said(t).as_deref(), Some("claimed:codex@1"));
    });
}

/// Two agents' claims name both, one in another project by its project too,
/// and one agent's two claims name it once. Each has its row in the menu.
#[test]
fn two_agents_that_claimed_one_file_are_both_named() {
    files(|t| {
        t.agent(0);
        let (id, home) = (t.ids[1], t.home(0));
        agent_tab_in(&mut t.app, id, &home, "codex");
        claims(t, 0, 0, &["src/a.rs"]);
        claims(t, 1, 0, &["src"]);
        claims(t, 0, 0, &["src/*.rs"]);
        assert_eq!(said(t).as_deref(), Some("claimed:claude@1,codex@bproj:1"));
        assert_eq!(rows(t), ["claude", "bproj › codex"]);
        let hint = t.app.view.chord_hint.as_ref().expect("a menu");
        assert!(hint.rows[0].1 == "claude", "first, always drawn");
    });
}

/// The claim of an agent that has gone isn't shown: its program ended, its tab
/// closed, or it left the shell it ran in at its prompt.
#[test]
fn a_claim_whose_agent_has_gone_is_not_shown() {
    files(|t| {
        for _ in 0..3 {
            t.agent(0);
        }
        claims(t, 0, 2, &["src/a.rs"]);
        assert_eq!(said(t).as_deref(), Some("claimed:claude@3"));
        t.edit(0, 2, |info| info.command = "zsh".to_owned());
        assert_eq!(said(t), None, "a shell at its prompt");

        claims(t, 0, 1, &["src/a.rs"]);
        assert_eq!(said(t).as_deref(), Some("claimed:claude@2"));
        t.close(0, 1);
        assert_eq!(said(t), None, "its tab closed");

        claims(t, 0, 0, &["src/a.rs"]);
        assert_eq!(said(t).as_deref(), Some("claimed:claude@1"));
        let id = t.ids[0];
        t.app.as_project(id, |app| {
            let tabs = app.runtime.project_mut().pane_tabs.as_mut();
            let entry = &mut tabs.expect("a tab").tabs_mut()[0];
            entry.pane.send_bytes(b"\x04").expect("the end of input");
            until_seen(
                "the program to end",
                Duration::from_millis(5),
                || {
                    entry.pane.drain_output();
                    entry.pane.is_closed()
                },
                String::new,
            );
        });
        assert_eq!(said(t), None, "its program ended");
        assert_eq!(rows(t), [""; 0]);
    });
}

/// The menu's row goes to the agent's tab in its own project, though the tabs
/// moved while the menu was open, and one that closed is said to have.
#[test]
fn the_menus_row_goes_to_the_agents_tab() {
    files(|t| {
        t.agent(1);
        let (id, home) = (t.ids[1], t.home(0));
        agent_tab_in(&mut t.app, id, &home, "codex");
        claims(t, 1, 1, &["src/a.rs"]);
        settle(t);
        let fire = |t: &mut Many| {
            let hint = t.app.view.chord_hint.as_ref().expect("a menu");
            let row = hint.rows.iter().position(|(_, l)| l.contains("codex"));
            t.app.fire_chord_row(row.expect("the agent's row"));
        };
        assert_eq!(rows(t).len(), 1);
        t.close(1, 0);
        fire(t);
        assert_eq!(whereabouts(t), (1, 0));

        let first = t.ids[0];
        t.app.switch_project(first);
        assert_eq!(rows(t).len(), 1);
        t.agent(1);
        t.close(1, 0);
        fire(t);
        let said = t.app.state.flash.as_ref().map(|f| f.text.clone());
        assert_eq!(said.as_deref(), Some("that tab has closed"));
        assert_eq!(whereabouts(t).0, 0, "it stays");
    });
}

/// A tab's label is another program's text: cleaned, and cut to fit.
#[test]
fn a_claimers_name_is_shown_cleaned_and_cut() {
    files(|t| {
        t.agent(0);
        t.edit(0, 0, |info| {
            info.label = crate::pane::tabs::TabLabel::new("a\u{202e}b\x1b[31m".repeat(9));
        });
        claims(t, 0, 0, &["src/a.rs", "\u{202e}\x1b]0;x\x07"]);
        settle(t);
        let bar = bar(t, 200);
        let from = bar.find("claimed:").expect("a claim") + "claimed:".len();
        let name = &bar[from..from + bar[from..].find("@1").expect("its tab")];
        assert!(name.starts_with("a\\u{"), "{name:?}");
        assert!(name.chars().count() <= 16, "{name:?}");
        let rows = rows(t).concat();
        assert!(!rows.contains(['\u{202e}', '\x1b']), "{rows:?}");
    });
}

/// Claims with no room leave the bar the rest of what it says: a pick shows at
/// every width it would with nothing claimed.
#[test]
fn claims_never_push_the_other_flags_off_the_bar() {
    files(|t| {
        let home = t.home(0);
        t.app.state.chdir(&home).unwrap();
        on(t, "top.md");
        t.agent(0);
        let id = t.ids[1];
        agent_tab_in(&mut t.app, id, &home, "codex");
        settle(t);
        t.app.apply(&crate::keymap::Action::TogglePick).unwrap();
        on(t, "top.md");
        let picked = |t: &mut Many| -> Vec<u16> {
            let shows = |bar: String| bar.contains("picks:1") || bar.contains("p:1");
            (40..200).filter(|w| shows(bar(t, *w))).collect()
        };
        let before = picked(t);
        assert!(before.len() > 80, "premise: {before:?}");
        claims(t, 0, 0, &["top.md"]);
        claims(t, 1, 0, &["*.md"]);
        assert!(said(t).is_some(), "premise");
        assert_eq!(picked(t), before);
    });
}

/// With less room the words shorten before the path is cut.
#[test]
fn a_narrow_bar_names_the_agent_in_short() {
    files(|t| {
        t.agent(0);
        claims(t, 0, 0, &["src/a.rs"]);
        settle(t);
        let wide = bar(t, 200);
        assert!(wide.contains("claimed:claude@1"), "{wide:?}");
        let short = (60..200).rev().map(|w| bar(t, w));
        let mut short = short.filter(|bar| !bar.contains("claimed:"));
        let first = short.next().expect("a width with no room for the words");
        assert!(first.contains("c:claude@1"), "{first:?}");
    });
}
