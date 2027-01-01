//! The list's mark of a claimed file (#2443), as drawn: which rows have it,
//! that it goes with the claim, and what it does to the names beside it.

use std::path::Path;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::claimed_files::{claims, files, on, settle};
use super::clicks::{drawn, drawn_at, mouse};
use super::many_agents::Many;
use super::project_tabs::agent_tab_in;
use crate::app::HintEntry;
use crate::app::shell_agents::Change;
use crate::app::state::Side;
use crate::app::view_state::CommandRow;
use crate::git::test_support::run_git;
use crate::mcp_cmd::McpCommand;
use crate::pane::RunningAgent;
use crate::state::sessions::AgentKind;
use crate::ui::list_view::{GitChange, GitFileStatus};

/// The rows of `rect`, each without the blanks that end it, down to the last
/// that has any text.
fn text(buf: &Buffer, rect: Rect) -> Vec<String> {
    let row = |y| {
        let cells = (rect.x..rect.right()).map(|x| buf[(x, y)].symbol());
        cells.collect::<String>().trim_end().to_owned()
    };
    let mut rows: Vec<String> = (rect.y..rect.bottom()).map(row).collect();
    while rows.last().is_some_and(String::is_empty) {
        rows.pop();
    }
    rows
}

/// The list of `side` as things stand, no look waited for.
pub(super) fn list_now(t: &mut Many, side: Side) -> Vec<String> {
    let buf = drawn(&mut t.app);
    let (w, h) = t.app.view.term_size;
    let layout = t.app.frame_layout(Rect::new(0, 0, w, h));
    text(
        &buf,
        match side {
            Side::Left => layout.list,
            Side::Right => layout.right.expect("two columns"),
        },
    )
}

/// The left list once all is read.
pub(super) fn list(t: &mut Many) -> Vec<String> {
    settle(t);
    list_now(t, Side::Left)
}

pub(super) fn release(t: &mut Many, id: u64) {
    t.app.execute_mcp_command(McpCommand::ReleaseScope { id });
}

/// The left list while the agent of the first project's tab 0 claims `path`.
fn with(t: &mut Many, path: &str) -> Vec<String> {
    let claim = claims(t, 0, 0, &[path]);
    let rows = list(t);
    release(t, claim);
    rows
}

pub(super) fn go(t: &mut Many, dir: &Path) {
    t.app.state.chdir(dir).unwrap();
}

/// The file alone is marked, and the names stay where they are throughout.
#[test]
fn a_claimed_file_is_marked_until_it_is_released() {
    files(|t| {
        t.agent(0);
        assert_eq!(list(t), ["   a.rs", "   b.rs"], "nothing claimed");
        let claim = claims(t, 0, 0, &["src/a.rs"]);
        t.app.settle_claimed_files();
        let unread = list_now(t, Side::Left);
        assert_eq!(unread, ["   a.rs", "   b.rs"], "not read yet");
        assert_eq!(list(t), ["=  a.rs", "   b.rs"]);
        release(t, claim);
        assert_eq!(list(t), ["   a.rs", "   b.rs"], "released");
    });
}

/// A claim elsewhere in the repository, or in another one, marks nothing here.
#[test]
fn a_claim_elsewhere_marks_nothing() {
    files(|t| {
        t.agent(0);
        t.agent(1);
        for path in ["top.md", "src/c/d.rs", "/nowhere/a.rs"] {
            assert_eq!(with(t, path), ["   a.rs", "   b.rs"], "{path}");
        }
        claims(t, 1, 0, &["src/a.rs", "."]);
        assert_eq!(list(t), ["   a.rs", "   b.rs"], "another project's own");
    });
}

/// A claim on the folder shown is on every row of it; one on a folder around it
/// and any glob mark none.
#[test]
fn a_folder_marks_its_rows_and_a_wide_claim_none() {
    files(|t| {
        t.agent(0);
        let deep = t.home(0).join("src/deep");
        std::fs::create_dir(&deep).unwrap();
        std::fs::write(deep.join("c.rs"), "x\n").unwrap();
        go(t, &deep);
        for path in ["src/deep", "src/deep/", "./src/deep"] {
            assert_eq!(with(t, path), ["=  c.rs"], "{path}");
        }
        for wide in [
            "src",
            ".",
            "*",
            "**",
            "src/*",
            "src/deep/*",
            "src/deep/**",
            "src/deep/*.rs",
            "src/deep/c.*",
            "**/c.rs",
        ] {
            assert_eq!(with(t, wide), ["   c.rs"], "{wide}");
        }
    });
}

/// A folder that holds a claimed file is marked, at each step down to it, one
/// still to be made too. What a glob would match marks none.
#[test]
fn a_folder_that_holds_a_claimed_file_is_marked() {
    files(|t| {
        t.agent(0);
        let home = t.home(0);
        std::fs::create_dir_all(home.join("src/deep/er")).unwrap();
        go(t, &home);
        for path in ["src/a.rs", "src/deep/er/new.rs", "src/deep", "src"] {
            assert_eq!(with(t, path), ["= ?src/", "  ?top.md"], "{path}");
        }
        for wide in ["src/*.rs", "src/**", "src/[", "**/*.rs"] {
            assert_eq!(with(t, wide), ["  ?src/", "  ?top.md"], "{wide}");
        }
        assert_eq!(with(t, "."), ["= ?src/", "= ?top.md"], "this folder");
    });
}

/// A file whose own name has a glob's characters is named by it.
#[test]
fn a_name_with_a_globs_characters_is_a_name() {
    files(|t| {
        t.agent(0);
        let page = t.home(0).join("src/[id]");
        std::fs::create_dir(&page).unwrap();
        std::fs::write(page.join("p.tsx"), "x\n").unwrap();
        go(t, &page);
        assert_eq!(with(t, "src/[id]/p.tsx"), ["=  p.tsx"]);
        assert_eq!(with(t, "src/[id]/*.tsx"), ["   p.tsx"]);
    });
}

/// Several agents on one file have a mark of their own, whichever way the
/// second claimed it, and one agent's several claims don't.
#[test]
fn several_agents_on_one_file_have_a_mark_of_their_own() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        claims(t, 0, 0, &["src/a.rs"]);
        claims(t, 0, 0, &["src/a.rs", "src/*.rs", "src/b.rs"]);
        assert_eq!(list(t), ["=  a.rs", "=  b.rs"], "one agent's");
        for path in ["src/a.rs", "src/a.*", "."] {
            let claim = claims(t, 0, 1, &[path]);
            assert!(list(t)[0].starts_with("#  a"), "{path}");
            release(t, claim);
            assert_eq!(list(t)[0], "=  a.rs", "{path} let go");
        }
        claims(t, 0, 1, &["src/b.rs"]);
        assert_eq!(list(t), ["=  a.rs", "#  b.rs"]);
        go(t, &t.home(0));
        assert_eq!(list(t), ["# ?src/", "  ?top.md"], "both are in it");
    });
}

/// The mark goes at once with the agent's tab, and a claim no tab holds, as
/// one a restored session kept, has none.
#[test]
fn a_mark_goes_with_its_agents_tab() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        claims(t, 0, 1, &["src/a.rs"]);
        assert_eq!(list(t)[0], "=  a.rs", "premise");
        t.close(0, 1);
        assert_eq!(list_now(t, Side::Left)[0], "   a.rs", "at once");
        assert_eq!(t.app.state.scope_registry.len(), 1, "premise: kept");
        assert_eq!(list(t)[0], "   a.rs");
    });
}

/// The mark goes at once when the agent in a shell ends, and its claims aren't
/// the next one's.
#[test]
fn a_mark_goes_with_the_agent_in_a_shell() {
    files(|t| {
        t.agent(0);
        let (id, now) = (t.ids[0], crate::sysinfo::epoch_secs());
        let claude = |pid, started_epoch_secs| RunningAgent {
            kind: AgentKind::Claude,
            pid,
            started_epoch_secs,
            backgrounded: false,
            on_shared_daemon: false,
        };
        t.edit(0, 0, |info| {
            info.command = "zsh".to_owned();
            info.running = Some(claude(10, now - 60));
        });
        claims(t, 0, 0, &["src/a.rs"]);
        t.app.state.scope_registry[0].claimed_at_secs = now - 30;
        assert_eq!(list(t)[0], "=  a.rs", "premise");
        for change in [Change::Exited, Change::Started(claude(11, now - 10))] {
            t.app
                .as_project(id, |app| app.apply_shell_agent_change(0, change));
            assert_eq!(list_now(t, Side::Left)[0], "   a.rs");
        }
    });
}

/// A claim renewed again and again, each time before the last was read, keeps
/// its mark in every frame.
#[test]
fn a_renewed_claim_never_flickers() {
    files(|t| {
        t.agent(0);
        let mut held = claims(t, 0, 0, &["src/a.rs"]);
        assert_eq!(list(t)[0], "=  a.rs", "premise");
        for n in 0..50 {
            let next = claims(t, 0, 0, &["src/a.rs", "src/b.rs"][..=n / 25]);
            if n % 3 == 0 {
                t.app.settle_claimed_files();
                assert_eq!(list_now(t, Side::Left)[0], "=  a.rs", "both held, {n}");
            }
            // The same paths again renew the claim there and keep its id.
            if next != held {
                release(t, held);
            }
            held = next;
            t.app.settle_claimed_files();
            assert_eq!(list_now(t, Side::Left)[0], "=  a.rs", "renewed {n}");
            if n % 2 == 1 {
                settle(t);
            }
        }
        // The list read again: its rows are new and the claim is the same.
        t.app.state.rebuild_rows();
        t.app.settle_claimed_files();
        assert_eq!(list_now(t, Side::Left)[0], "=  a.rs", "new rows");
        release(t, held);
        t.app.settle_claimed_files();
        assert_eq!(list_now(t, Side::Left), ["   a.rs", "   b.rs"], "let go");
    });
}

/// A file claimed in one worktree is marked in every other. The worktree's own
/// folder is marked for what is claimed in it, not in another, and not for a
/// claim on the folder around it.
#[test]
fn worktrees_share_a_files_mark_and_each_folder_has_its_own() {
    files(|t| {
        let home = t.home(0);
        let trees = home.join("trees");
        for name in ["feat", "other"] {
            let tree = trees.join(name);
            let at = tree.to_str().unwrap();
            run_git(&home, &["worktree", "add", "-q", "-b", name, at]);
            std::fs::create_dir_all(tree.join("src")).unwrap();
            std::fs::write(tree.join("src/a.rs"), "x\n").unwrap();
        }
        agent_tab_in(&mut t.app, t.ids[0], &trees.join("feat"), "claude");
        t.agent(0);
        assert_eq!(with(t, "src/a.rs"), ["=  a.rs", "   b.rs"], "from feat");
        assert_eq!(with(t, "."), ["   a.rs", "   b.rs"], "all of feat");
        go(t, &trees);
        for path in [".", "src/a.rs"] {
            assert_eq!(with(t, path), ["=  feat/", "   other/"], "{path}");
        }
        claims(t, 0, 1, &["trees"]);
        assert_eq!(list(t), ["   feat/", "   other/"], "the folder around");
        go(t, &trees.join("other/src"));
        assert_eq!(with(t, "src/a.rs"), ["=  a.rs"], "one worktree to another");
    });
}

/// A link is marked for a claim on what it leads to, as the status bar has it,
/// and for one on itself.
#[test]
fn a_link_has_the_mark_of_what_it_leads_to() {
    files(|t| {
        t.agent(0);
        let src = t.home(0).join("src");
        std::os::unix::fs::symlink("a.rs", src.join("link")).unwrap();
        std::os::unix::fs::symlink("b.rs", src.join("other")).unwrap();
        go(t, &t.home(0));
        go(t, &src);
        for path in ["src/a.rs", "src/link"] {
            let rows = with(t, path);
            assert_eq!(
                rows,
                ["=  a.rs", "   b.rs", "=  link", "   other"],
                "{path}"
            );
        }
    });
}

/// A link is marked for everyone the status bar names on it: one by the link's
/// own path and the other by what it leads to, either of them by a glob or by a
/// folder around it.
#[test]
fn a_link_counts_the_claims_on_both_its_ends() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        let home = t.home(0);
        for dir in ["doc", "src/deep"] {
            std::fs::create_dir(home.join(dir)).unwrap();
        }
        std::fs::write(home.join("doc/x.md"), "x\n").unwrap();
        for (to, at) in [
            ("../doc/x.md", "src/link"),
            ("../../doc/x.md", "src/deep/link"),
        ] {
            std::os::unix::fs::symlink(to, home.join(at)).unwrap();
        }
        for (dir, one, two) in [
            ("src", "doc/x.md", "src/li*"),
            ("src/deep", "doc/x.md", "src"),
            ("src", "src", "doc/*"),
            ("src", "src/link", "doc"),
        ] {
            go(t, &home);
            go(t, &home.join(dir));
            on(t, "link");
            let held = [claims(t, 0, 0, &[one]), claims(t, 0, 1, &[two])];
            let rows = list(t);
            let head = t.app.claim_head();
            let agents = head.rows.iter().filter(|(.., entry)| {
                matches!(entry, HintEntry::Command(Some(CommandRow::Agent(_))))
            });
            assert_eq!(agents.count(), 2, "premise: the bar's");
            let row = rows.iter().find(|row| row.ends_with("link")).unwrap();
            assert!(row.starts_with('#'), "{one} and {two}: {rows:?}");
            for id in held {
                release(t, id);
            }
        }
    });
}

/// A link to a folder of another worktree has the mark that folder has, also for
/// the glob of an agent outside any repository, which is on that worktree's file
/// alone.
#[test]
fn a_link_to_another_worktrees_folder_counts_a_glob_from_outside() {
    files(|t| {
        let home = t.home(0);
        let base = home.parent().unwrap().to_owned();
        let feat = base.join("feat-tree");
        let at = feat.to_str().unwrap();
        run_git(&home, &["worktree", "add", "-q", "-b", "feat", at]);
        std::fs::create_dir_all(feat.join("src")).unwrap();
        std::fs::write(feat.join("src/a.rs"), "x\n").unwrap();
        for (to, at) in [("../feat-tree/src", "theirs"), ("src", "ours")] {
            std::os::unix::fs::symlink(to, home.join(at)).unwrap();
        }
        t.agent(0);
        let id = t.ids[0];
        agent_tab_in(&mut t.app, id, &base, "claude");
        claims(t, 0, 0, &["src/a.rs"]);
        let mark = |t: &mut Many, dir: &Path, name: &str| {
            go(t, dir);
            let rows = list(t);
            let row = rows.iter().find(|row| row.contains(name)).unwrap();
            row.chars().next().unwrap()
        };
        assert_eq!(mark(t, &home, "theirs"), '=', "one agent's");
        claims(t, 0, 1, &["feat*/src/*.rs"]);
        assert_eq!(mark(t, &feat.join("src"), "a.rs"), '#');
        assert_eq!(mark(t, &feat, "src"), '#');
        assert_eq!(mark(t, &home, "ours"), '=', "the glob isn't on this one");
        assert_eq!(mark(t, &home, "theirs"), '#');
    });
}

/// A folder has the mark of the files claimed in it: `#` over one that two
/// agents claimed, the second by a glob, and `=` where that is on no claimed
/// file.
#[test]
fn a_folder_over_a_file_of_two_agents_says_so() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        let home = t.home(0);
        let deep = home.join("src/deep");
        std::fs::create_dir(&deep).unwrap();
        std::fs::write(deep.join("c.rs"), "x\n").unwrap();
        std::os::unix::fs::symlink("src/deep", home.join("way")).unwrap();
        claims(t, 0, 0, &["src/deep/c.rs"]);
        for (glob, mark) in [("src/deep/*.rs", '#'), ("src/deep/*.md", '=')] {
            let claim = claims(t, 0, 1, &[glob]);
            for (dir, name) in [("src/deep", "c.rs"), ("src", "deep/"), ("", "src/")] {
                go(t, &home.join(dir));
                let rows = list(t);
                let row = rows.iter().find(|row| row.ends_with(name)).unwrap();
                assert!(row.starts_with(mark), "{glob}, {name}: {rows:?}");
            }
            let rows = list(t);
            let way = rows.iter().find(|row| row.contains("way")).unwrap();
            assert!(way.starts_with(mark), "{glob}, a link there: {rows:?}");
            release(t, claim);
        }
    });
}

/// An agent on all of a worktree is on none of the same files elsewhere, so a
/// file another claimed there has that one's mark here, and so has a link to
/// it or to its folder.
#[test]
fn a_whole_worktrees_claim_adds_no_agent_to_another_ones_files() {
    files(|t| {
        let home = t.home(0);
        let tree = home.join("trees/feat");
        let at = tree.to_str().unwrap();
        run_git(&home, &["worktree", "add", "-q", "-b", "feat", at]);
        std::fs::create_dir(home.join("ways")).unwrap();
        for (to, at) in [("../src/a.rs", "file"), ("../src", "folder")] {
            std::os::unix::fs::symlink(to, home.join("ways").join(at)).unwrap();
        }
        for _ in 0..2 {
            agent_tab_in(&mut t.app, t.ids[0], &tree, "claude");
        }
        std::fs::create_dir_all(tree.join("src")).unwrap();
        std::fs::write(tree.join("src/a.rs"), "x\n").unwrap();
        claims(t, 0, 0, &["src/a.rs"]);
        claims(t, 0, 1, &["."]);
        assert_eq!(list(t)[0], "=  a.rs");
        go(t, &home.join("ways"));
        let rows = list(t);
        assert!(rows.iter().all(|row| row.starts_with('=')), "{rows:?}");
        go(t, &tree.join("src"));
        assert_eq!(list(t), ["#  a.rs"], "there both are on it");
    });
}

/// A folder of a claimed one that is made a checkout is nobody's, from the
/// next time the list is read.
#[test]
fn a_folder_made_a_checkout_loses_the_mark() {
    files(|t| {
        t.agent(0);
        let dir = t.home(0).join("lib");
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        claims(t, 0, 0, &["lib"]);
        go(t, &dir);
        assert!(list(t)[0].starts_with('='), "premise");
        run_git(&dir.join("inner"), &["init", "-q"]);
        t.app.state.rebuild_rows();
        let rows = list(t);
        assert!(!rows[0].starts_with('='), "{rows:?}");
    });
}

/// A path still to be made may be claimed with a `//` or a `/./` in it: it is the
/// same file, and a glob on it counts, whichever claim came first.
#[test]
fn a_new_files_path_is_the_same_however_it_is_written() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        let home = t.home(0);
        let mut wrong = Vec::new();
        for odd in ["new//deep/y.rs", "new/./deep/y.rs"] {
            for own in [&[odd][..], &[odd, "new/deep/y.rs"], &["new/deep/y.rs", odd]] {
                let mut held: Vec<u64> = own.iter().map(|path| claims(t, 0, 0, &[path])).collect();
                held.push(claims(t, 0, 1, &["new/deep/y*"]));
                settle(t);
                std::fs::create_dir(home.join("new")).unwrap();
                go(t, &home);
                let rows = list(t);
                if !rows
                    .iter()
                    .any(|row| row.starts_with("# ") && row.ends_with("new/"))
                {
                    wrong.push(format!("{own:?}: {rows:?}"));
                }
                std::fs::remove_dir(home.join("new")).unwrap();
                for id in held {
                    release(t, id);
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    });
}

/// So is one that stopped being a checkout while another project was in view:
/// it has the mark of the folder around it once the look at it lands, though
/// the list isn't read again yet.
#[test]
fn a_folder_made_no_checkout_while_away_has_its_mark_back() {
    files(|t| {
        t.agent(0);
        let deep = t.home(0).join("src/deep");
        std::fs::create_dir(&deep).unwrap();
        run_git(&deep, &["init", "-q"]);
        claims(t, 0, 0, &["src"]);
        go(t, &t.home(0).join("src"));
        let rows = list(t);
        assert!(!rows[0].starts_with('='), "premise: a checkout: {rows:?}");
        t.app.switch_project(t.ids[1]);
        list(t);
        std::fs::remove_dir_all(deep.join(".git")).unwrap();
        t.app.switch_project(t.ids[0]);
        let rows = list(t);
        assert!(rows[0].starts_with('='), "{rows:?}");
    });
}

/// Column b closed and opened again on the same folder is looked at again: a
/// checkout made in it since has no mark, and a link to a claimed file has one.
#[test]
fn b_opened_again_is_looked_at_again() {
    files(|t| {
        t.agent(0);
        let dir = t.home(0).join("doc");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("x.md"), "x\n").unwrap();
        for claimed in ["doc", "src/a.rs"] {
            let claim = claims(t, 0, 0, &[claimed]);
            t.app.open_second_commander_at(&dir);
            settle(t);
            drawn(&mut t.app);
            t.app.close_second_commander();
            drawn(&mut t.app);
            let (new, mark) = if claimed == "doc" {
                std::fs::create_dir(dir.join("inner")).unwrap();
                run_git(&dir.join("inner"), &["init", "-q"]);
                ("inner/", false)
            } else {
                std::os::unix::fs::symlink("../src/a.rs", dir.join("link")).unwrap();
                ("link", true)
            };
            t.app.open_second_commander_at_after(&dir, |app| {
                drawn(app);
            });
            settle(t);
            let rows = list_now(t, Side::Right);
            let row = rows.iter().find(|row| row.contains(new)).expect(new);
            assert_eq!(row.starts_with('='), mark, "{claimed}: {rows:?}");
            t.app.close_second_commander();
            release(t, claim);
        }
    });
}

/// Each column has its own marks.
#[test]
fn each_column_has_its_own_marks() {
    files(|t| {
        t.agent(0);
        t.app.open_second_commander_at(&t.home(0));
        let claim = claims(t, 0, 0, &["top.md"]);
        settle(t);
        assert_eq!(list_now(t, Side::Left), ["   a.rs", "   b.rs"]);
        assert_eq!(list_now(t, Side::Right), ["  ?src/", "= ?top.md"]);
        claims(t, 0, 0, &["src/b.rs"]);
        release(t, claim);
        settle(t);
        assert_eq!(list_now(t, Side::Left), ["   a.rs", "=  b.rs"]);
        assert_eq!(list_now(t, Side::Right), ["= ?src/", "  ?top.md"]);
    });
}

/// The mark is beside Git's, a pick's and a take's, and the same with no
/// colour at all.
#[test]
fn the_mark_shows_beside_the_others_in_colour_and_without() {
    files(|t| {
        t.agent(0);
        t.agent(0);
        let src = t.home(0).join("src");
        for name in ["c.rs", "d.rs"] {
            std::fs::write(src.join(name), "x\n").unwrap();
        }
        go(t, &t.home(0));
        go(t, &src);
        let c = t.app.state.cur_mut();
        let both = GitFileStatus {
            staged: Some(GitChange::Added),
            ..GitFileStatus::unstaged(GitChange::Modified)
        };
        c.git.files.insert("a.rs".into(), both);
        let unstaged = GitFileStatus::unstaged(GitChange::Modified);
        c.git.files.insert("c.rs".into(), unstaged);
        c.picks.insert(&src.join("b.rs"));
        t.app.state.rebuild_rows();
        claims(t, 0, 0, &["src/a.rs", "src/b.rs", "src/d.rs"]);
        claims(t, 0, 1, &["src/b.rs"]);
        on(t, "d.rs");
        let want = ["=+~a.rs", "#* b.rs", "  ~c.rs", "=  d.rs"];
        assert_eq!(list(t), want, "in colour");
        let (x, y) = drawn_at(&mut t.app, "=+~a.rs");
        let buf = drawn(&mut t.app);
        let fg = |by| buf[(x, y + by)].fg;
        assert_ne!(fg(0), fg(1), "one agent and several");
        assert_ne!(fg(3), buf[(x, y + 3)].bg, "on the cursor's row");

        t.app.view.set_colours(crate::ui::color_depth::Colours {
            depth: crate::ui::color_depth::ColorDepth::TrueColor,
            none: true,
        });
        assert_eq!(list(t), want, "with no colour");
        let mut bare = drawn(&mut t.app);
        t.app.view.settle_colours(&mut bare);
        assert_eq!(bare[(x, y)].symbol(), "=");
        assert_eq!(bare[(x, y + 1)].symbol(), "#");
        assert!(bare.content.iter().all(|c| c.fg == Color::Reset));
    });
}

/// In a list 40 wide the marks take one column of the longest name, on every
/// page alike.
#[test]
fn a_list_of_40_columns_gives_the_mark_one() {
    files(|t| {
        t.agent(0);
        let dir = t.home(0).join("long");
        std::fs::create_dir(&dir).unwrap();
        for n in 0..60 {
            std::fs::write(dir.join(format!("n{n:02}-{}", "x".repeat(40))), "").unwrap();
        }
        t.app.view.term_size = (40, 24);
        go(t, &dir);
        let before = list(t);
        assert_eq!(before[0], format!("   n00-{}", "x".repeat(33)));
        // On the last page, so this one's rows are blank there.
        let last = format!("long/n59-{}", "x".repeat(40));
        let claim = claims(t, 0, 0, &[&last]);
        assert_eq!(list(t), before, "claimed on another page");
        t.app.state.cur_mut().cursor.index = 59;
        let page = list(t);
        let marked = page.iter().filter(|row| row.starts_with('=')).count();
        assert_eq!(
            (marked, page.last().unwrap().starts_with("=  n59")),
            (1, true)
        );
        release(t, claim);
        t.app.state.cur_mut().cursor.index = 0;
        assert_eq!(list(t), before, "released");
    });
}

/// A list of several short columns: what is under the pointer is what is drawn
/// there, the marks' cells in every one of them, and the keys go by as many
/// columns as are drawn.
#[test]
fn the_pointer_finds_the_row_drawn_under_it() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let _lock = crate::mouse_test_lock();
    crate::set_mouse_capture_for_test(true);
    files(|t| {
        t.agent(0);
        let dir = t.home(0).join("many");
        std::fs::create_dir(&dir).unwrap();
        for n in 0..300 {
            std::fs::write(dir.join(format!("row{n:03}")), "").unwrap();
        }
        go(t, &dir);
        let columns = |t: &mut Many| {
            let drawn = list(t)[0].matches("row").count();
            assert_eq!(usize::from(t.app.state.cur().grid_dims.cols), drawn);
            drawn
        };
        assert_eq!(columns(t), 11, "premise: 12 fit without the marks' cells");
        claims(t, 0, 0, &["many/row000"]);
        assert_eq!(columns(t), 11);
        for n in [0, 30, 60, 89] {
            let name = format!("row{n:03}");
            let (x, y) = drawn_at(&mut t.app, &name);
            // The name's last cell, which a cell too few before it would lose.
            let press = MouseEventKind::Down(MouseButton::Left);
            mouse(&mut t.app, press, (x + 5, y));
            assert_eq!(t.app.state.cur().cursor.index, n, "{name}");
        }
    });
    crate::set_mouse_capture_for_test(false);
}
