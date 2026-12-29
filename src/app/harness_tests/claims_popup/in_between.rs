//! The lines that say who claimed something, when things move between a claim,
//! the look at its paths, the menu and the key that fires a line; and where a
//! row isn't what its name says.

use super::*;
use crate::state::scope_registry::ScopeClaim;

fn flash(t: &Many) -> Option<&str> {
    t.app.state.flash.as_ref().map(|flash| flash.text.as_str())
}

/// The list was read again and the look at its folders is still out: a click
/// on a claimed folder's mark, which is still drawn, says who claimed it.
#[test]
fn a_click_while_a_look_is_out_says_who_claimed_the_folder() {
    pointed(|t| {
        t.agent(0);
        claims(t, 0, 0, &["src"]);
        go(t, &t.home(0));
        on(t, "top.md");
        let at = mark_of(t, "src/");
        go(t, &t.home(0));
        on(t, "top.md");
        t.app.settle_claimed_files();
        assert!(!t.app.claims_are_known(), "premise: a look is out");
        assert_eq!(drawn(&mut t.app)[at].symbol(), "=", "premise: the mark");
        click(&mut t.app, at);
        assert_eq!(flash(t), None);
        let drawn = popup(t);
        assert!(drawn[1].starts_with("│ Claimed by:"), "{drawn:?}");
        assert!(drawn[2].contains("^a 1  claude"), "{drawn:?}");
    });
}

/// Through a link the paths are those the link shows, and a worktree in the
/// project has its own.
#[test]
fn a_links_paths_are_as_it_shows_them() {
    pointed(|t| {
        let home = t.home(0);
        let nested = home.join("trees/own");
        let at = nested.to_str().unwrap();
        run_git(&home, &["worktree", "add", "-q", "-b", "own", at]);
        std::fs::create_dir_all(nested.join("src")).unwrap();
        std::os::unix::fs::symlink("src", home.join("link")).unwrap();
        t.agent(0);
        let id = t.ids[0];
        agent_tab_in(&mut t.app, id, &nested, "codex");
        claims(t, 0, 0, &["src/a.rs", "src/b.rs"]);
        claims(t, 0, 1, &["src/new.rs"]);
        for (dir, row, want) in [
            (home.clone(), "link", "│          a.rs, b.rs "),
            (home.join("trees"), "own/", "│          src/new.rs "),
        ] {
            go(t, &dir);
            let at = mark_of(t, row);
            click(&mut t.app, at);
            let drawn = popup(t);
            assert!(drawn[1].starts_with("│ Claimed inside by:"), "{drawn:?}");
            assert!(drawn[3].starts_with(want), "{want:?} in {drawn:?}");
            key(t, KeyCode::Esc);
        }
    });
}

/// A glob marks no row, so nothing is said of a folder of its files; a file it
/// is on has its agent in the menu, and beside a claim that names the file, in
/// the mark's pop-up.
#[test]
fn a_globs_agent_is_named_on_the_files_it_is_on() {
    pointed(|t| {
        t.agent(0);
        t.agent(0);
        claims(t, 0, 0, &["src/*.rs"]);
        let head = menu_head(t);
        assert!(head[2].contains("^a 1  claude"), "{head:?}");
        key(t, KeyCode::Esc);
        go(t, &t.home(0));
        on(t, "src");
        open_menu(t);
        assert!(!popup(t).concat().contains("Claimed"));
        key(t, KeyCode::Esc);

        claims(t, 0, 1, &["src/a.rs"]);
        let at = mark_of(t, "src/");
        click(&mut t.app, at);
        let drawn = popup(t);
        assert_eq!(drawn.len(), 7, "{drawn:?}");
        for (agent, paths) in [(2, 3), (4, 5)] {
            assert!(drawn[agent].contains("claude   1 file"), "{drawn:?}");
            assert!(drawn[paths].starts_with("│          a.rs "), "{drawn:?}");
        }
    });
}

/// Forty claims on one folder are counted for each agent, and four of the
/// eight agents are named.
#[test]
fn forty_claims_on_one_folder_are_a_line_an_agent() {
    pointed(|t| {
        let many = t.home(0).join("many");
        std::fs::create_dir(&many).unwrap();
        for _ in 0..8 {
            t.agent(0);
        }
        for n in 0..40 {
            claims(t, 0, n % 8, &[&format!("many/f{n:02}")]);
        }
        go(t, &t.home(0));
        let at = mark_of(t, "many/");
        click(&mut t.app, at);
        for w in [60, 100] {
            t.app.view.term_size = (w, 30);
            let drawn = popup(t);
            assert_eq!(drawn.len(), 12, "{drawn:?}");
            assert!(drawn[2].contains("^a 1  claude   5 files"), "{drawn:?}");
            assert!(drawn[3].contains("f00, f08, f16 and 2 more"), "{drawn:?}");
            assert!(drawn[10].contains("and 4 more"), "{drawn:?}");
        }
    });
}

/// A project closed under an open menu: its agent's line says that the tab has
/// closed and goes nowhere. One closed under a menu of its own takes the menu
/// along.
#[test]
fn a_line_of_a_closed_project_goes_nowhere() {
    pointed(|t| {
        three(t);
        let was = whereabouts(t);
        open_menu(t);
        for _ in 0..3 {
            key(t, KeyCode::Down);
        }
        assert!(popup(t).concat().contains("bproj › codex"));
        t.app.close_project_now(t.ids[1]);
        assert!(!popup(t).is_empty(), "the menu is of the project in view");
        key(t, KeyCode::Enter);
        assert_eq!(flash(t), Some("that tab has closed"));
        assert_eq!(whereabouts(t), was);
        assert!(!menu_head(t).concat().contains("bproj"));
    });
    pointed(|t| {
        three(t);
        let at = mark_of(t, "a.rs");
        click(&mut t.app, at);
        assert!(!popup(t).is_empty(), "premise");
        t.app.close_project_now(t.ids[0]);
        key(t, KeyCode::Enter);
        assert_eq!(whereabouts(t), (1, 0));
        assert_eq!(popup(t), CLOSED);
    });
}

/// An agent whose tab has gone, and one whose tab another spyc has, are
/// nobody here: no mark, no line, and a click on the cell is one on the row.
#[test]
fn an_agent_with_no_tab_here_is_not_named() {
    pointed(|t| {
        t.agent(0);
        t.agent(0);
        claims(t, 0, 0, &["src/a.rs"]);
        claims(t, 0, 1, &["src/a.rs", "src/b.rs"]);
        let last = t.app.state.scope_registry.last().expect("a claim").clone();
        t.app.state.scope_registry.push(ScopeClaim {
            id: last.id + 1,
            owner: "a tab of another spyc".to_owned(),
            ..last
        });
        assert_eq!(list(t), ["#  a.rs", "=  b.rs"]);
        let (x, y) = mark_of(t, "b.rs");
        t.close(0, 1);
        assert_eq!(list(t), ["=  a.rs", "   b.rs"]);
        let head = menu_head(t);
        assert_eq!(head.len(), 4, "{head:?}");
        assert!(head[2].contains("^a 1  claude"), "{head:?}");
        key(t, KeyCode::Esc);
        assert_eq!(copied(&click(&mut t.app, (x, y))), None);
        assert_eq!(t.app.state.cur().cursor.index, 1);
        assert_eq!(popup(t), CLOSED);
        assert_eq!(said(t), "");
    });
}
