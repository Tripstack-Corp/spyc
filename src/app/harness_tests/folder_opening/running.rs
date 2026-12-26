//! What a script asks for, the list having changed as it ran (#60). Its
//! requests are taken in order: until it moves the cursor, picks or filters
//! itself they are for the files selected as it started, and from then on for
//! what its own moves made. What the user or an agent moved decides nothing.

use super::check10::{MEANWHILE, acts_on, ended, key, while_it_runs, with_script};
use super::jumps::{land_all, navigate, open_b, serve};
use super::*;
use crate::app::Mode;
use crate::app::file_ops::FileOp;
use crate::app::inventory_ops::InventoryOp;
use crate::app::state::Side;
use crate::mcp_cmd::McpCommand;

/// Start `:mine`, whose body is `body`.
fn with_mine(body: &str, test: impl Fn(&mut Loop)) {
    let init = format!("spyc.command('mine', function() {body} end)");
    with_script(&init, |on| {
        on.keys(":mine\n");
        test(on);
    });
}

/// An agent opens `to`. A script that has ended meanwhile isn't heard yet.
fn agent_goes(on: &mut Loop, to: &Path) {
    serve(on, navigate(to), None);
    while on.app.state.a_folder_is_opening() {
        let results = &mut on.app.runtime.file_results;
        crate::patience::until("a read to land", Duration::from_millis(1), || {
            results.any(|(_, outcome)| !outcome.changes_nothing())
        });
        let (_, effects) = on.app.apply_file_outcomes();
        on.run(effects);
    }
    assert_eq!(on.dir(), to, "premise");
}

/// The names `side` has picked.
fn picked(on: &Loop, side: Side) -> Vec<String> {
    let picks = on.app.state.col(side).picks.iter();
    let names = picks.filter_map(|path| path.file_name());
    let mut names: Vec<_> = names.map(|n| n.to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn under_the_cursor(on: &Loop) -> PathBuf {
    let col = on.app.state.cur();
    col.rows[col.cursor.index].path.clone()
}

/// `root/other/x.tmp`, beside `o.txt`.
fn a_tmp_elsewhere(on: &Loop) -> PathBuf {
    let theirs = on.other().join("x.tmp");
    std::fs::write(&theirs, "theirs\n").unwrap();
    theirs
}

#[test]
fn a_script_takes_the_file_it_was_started_on() {
    for how in MEANWHILE {
        with_mine("spyc.action('take')", |on| {
            while_it_runs(on, how);
            let effects = ended(on);
            let [Effect::Inventory(InventoryOp::Yank { sources })] = &effects[..] else {
                panic!("{how}: {effects:?}");
            };
            let taken: Vec<_> = sources.iter().map(|s| s.read.clone()).collect();
            assert_eq!(taken, [on.here.join("z.txt")], "{how}");
        });
    }
}

#[test]
fn a_script_picks_the_file_it_was_started_on() {
    let now: [&[&str]; 3] = [&["z.txt"], &["z.txt"], &["y.txt", "z.txt"]];
    for (how, now) in MEANWHILE.into_iter().zip(now) {
        with_mine("spyc.action('toggle_pick')", |on| {
            while_it_runs(on, how);
            ended(on);
            assert_eq!(picked(on, Side::Left), now, "{how}");
        });
    }
}

/// A tracked file gone from disk is listed struck through.
#[test]
fn a_script_restores_the_file_it_was_started_on() {
    let init = "spyc.command('mine', function() spyc.action('git_restore') end)";
    for how in ["nothing", "the user's k", "an agent's folder"] {
        with_script(init, |on| {
            let here = on.here.clone();
            let col = on.app.state.cur_mut();
            col.git_cache.current_repo_root = Some(here.clone());
            for name in ["za", "zb"] {
                col.pending_ghosts.insert(name.into());
            }
            on.app.state.rebuild_rows();
            on.on(&here.join("zb"));
            on.keys(":mine\n");
            if how == "an agent's folder" {
                let other = on.other();
                agent_goes(on, &other);
            } else {
                while_it_runs(on, how);
            }
            let effects = ended(on);
            let [
                Effect::FileOp(FileOp::GitRestore {
                    rela_path,
                    repo_root,
                }),
            ] = &effects[..]
            else {
                panic!("{how}: {effects:?}, {:?}", on.said());
            };
            assert_eq!((rela_path.as_str(), repo_root), ("zb", &here), "{how}");
        });
    }
}

#[test]
fn a_script_puts_the_inventory_in_the_folder_it_was_started_in() {
    let init = "spyc.command('mine', function() spyc.action('drop') end)";
    with_script(init, |on| {
        let z = on.here.join("z.txt");
        on.app.state.inventory.yank(&z).unwrap();
        on.keys(":mine\n");
        let other = on.other();
        agent_goes(on, &other);
        let effects = ended(on);
        let [Effect::Inventory(InventoryOp::Put { dest_dir, .. })] = &effects[..] else {
            panic!("{effects:?}, {:?}", on.said());
        };
        assert_eq!(*dest_dir, on.here);
    });
}

/// What it picks is of the folder it was started in. The agent's stays as the
/// agent left it.
#[test]
fn a_script_picks_nothing_in_a_folder_an_agent_opened() {
    let sweep = "spyc.pick('*.tmp') spyc.action('remove_prompt')";
    with_mine(sweep, |on| {
        a_tmp_elsewhere(on);
        let other = on.other();
        agent_goes(on, &other);
        let effects = ended(on);
        assert_eq!(acts_on(&effects).0, [on.here.join("x.tmp")]);
        assert_eq!(on.dir(), other, "the column stays where the agent put it");
        assert_eq!(picked(on, Side::Left), [""; 0]);
        assert_eq!(on.app.state.cur().rows.len(), 2);
    });
}

/// The user goes to `b` as it runs, and stays there.
#[test]
fn a_script_started_in_a_picks_and_removes_there() {
    let sweep = "spyc.command('mine', function() spyc.pick('*.tmp') \
                 spyc.action('remove_prompt') end)";
    with_script(sweep, |on| {
        a_tmp_elsewhere(on);
        let other = on.other();
        open_b(on, &other);
        land_all(on);
        on.ctrl('a');
        on.keys("a:mine\n");
        on.ctrl('a');
        on.keys("b");
        assert_eq!(on.dir(), other, "premise");
        assert!(on.app.runtime.lua_inflight.is_some(), "premise");
        let effects = ended(on);
        assert_eq!(acts_on(&effects).0, [on.here.join("x.tmp")]);
        assert_eq!(on.app.state.focused_side(), Side::Right);
        assert_eq!(picked(on, Side::Right), [""; 0]);
    });
}

/// Its column closed as it ran: nothing is left to act on.
#[test]
fn a_script_whose_column_has_closed_asks_for_nothing() {
    let init = "spyc.command('mine', function() spyc.action('remove_prompt') end)";
    with_script(init, |on| {
        let other = on.other();
        open_b(on, &other);
        land_all(on);
        on.keys(":mine\n");
        on.app.close_second_commander();
        assert_eq!(on.app.state.focused_side(), Side::Left, "premise");
        let effects = ended(on);
        assert!(effects.is_empty(), "{effects:?}");
        assert!(on.said().contains("dropped"), "{:?}", on.said());
    });
}

/// It moves by the rows there were: `down` from a file that has gone since is
/// to the one that was next, and the last is the one that was last.
#[test]
fn a_script_moves_among_the_rows_there_were() {
    let down = "spyc.command('mine', function() spyc.action('down') \
                spyc.action('remove_prompt') end)";
    with_script(down, |on| {
        let [x, y] = ["x.tmp", "y.txt"].map(|name| on.here.join(name));
        on.on(&x);
        on.keys(":mine\n");
        std::fs::remove_file(&x).unwrap();
        on.app.state.refresh_listing();
        let effects = ended(on);
        assert_eq!(acts_on(&effects).0, [y]);
    });
    let last = "spyc.action('goto_last') spyc.action('remove_prompt')";
    with_mine(last, |on| {
        std::fs::write(on.here.join("zz.txt"), "new\n").unwrap();
        on.app.state.refresh_listing();
        let effects = ended(on);
        assert_eq!(acts_on(&effects).0, [on.here.join("z.txt")]);
        let listed = &on.app.state.cur().rows;
        assert!(listed.iter().any(|row| row.path.ends_with("zz.txt")));
    });
}

/// What it didn't move stays as the user has it, and what it moved is shown
/// beside what they did.
#[test]
fn a_scripts_moves_leave_the_users() {
    with_mine("spyc.pick('*.tmp')", |on| {
        on.keys("kTy.txt\n");
        assert_eq!(picked(on, Side::Left), ["y.txt"], "premise");
        ended(on);
        assert_eq!(picked(on, Side::Left), ["x.tmp", "y.txt"]);
        assert_eq!(under_the_cursor(on), on.here.join("y.txt"));
    });
    with_mine("spyc.action('take')", |on| {
        on.keys("k=*.t*\n");
        let (at, rows) = (under_the_cursor(on), on.app.state.cur().rows.len());
        ended(on);
        assert_eq!(under_the_cursor(on), at);
        assert_eq!(on.app.state.cur().rows.len(), rows);
        assert_eq!(on.app.state.cur().temp_filter.as_deref(), Some("*.t*"));
    });
    with_mine("spyc.filter('*.tmp')", |on| {
        on.keys("k");
        ended(on);
        assert_eq!(on.app.state.cur().temp_filter.as_deref(), Some("*.tmp"));
        assert_eq!(under_the_cursor(on), on.here.join("x.tmp"));
    });
}

/// A prompt it opens is on what was selected then, whatever it moves next.
#[test]
fn a_prompt_a_script_opens_is_of_its_place_in_the_order() {
    for how in MEANWHILE {
        let body = "spyc.action('move_prompt') spyc.action('goto_first')";
        with_mine(body, |on| {
            while_it_runs(on, how);
            assert!(ended(on).is_empty());
            assert!(matches!(on.app.state.mode, Mode::Prompting(_)), "{how}");
            on.keys("/nowhere/to");
            let (files, _) = acts_on(&key(on, KeyCode::Enter));
            assert_eq!(files, [on.here.join("z.txt")], "{how}");
        });
    }
}

/// `:cd` in a script starts from the folder the script was started in.
#[test]
fn a_scripts_cd_starts_from_its_folder() {
    with_mine("spyc.cmd('cd sub')", |on| {
        let other = on.other();
        std::fs::create_dir(other.join("sub")).unwrap();
        agent_goes(on, &other);
        let effects = ended(on);
        on.run(effects);
        land_all(on);
        assert_eq!(on.dir(), on.sub, "{:?}", on.said());
    });
}

/// `yy` takes what is picked. With the picks cleared between the two, it would
/// take the file under the cursor.
#[test]
fn a_chord_half_typed_ends_as_an_agent_clears_the_picks() {
    with_script("", |on| {
        let patterns = vec!["y.txt".into()];
        serve(on, McpCommand::PickFiles { patterns }, None);
        on.keys("y");
        serve(on, McpCommand::ClearPicks, None);
        let effects = key(on, KeyCode::Char('y'));
        assert!(effects.is_empty(), "{effects:?}");
    });
}

/// An agent's picks are refused while a folder opens. A script's aren't: they
/// are of the folder it ran in, and what comes after them counts on them.
#[test]
fn a_script_picks_though_a_folder_is_opening() {
    let sweep = "spyc.pick('*.tmp') spyc.action('remove_prompt')";
    with_mine(sweep, |on| {
        let other = on.other();
        serve(on, navigate(&other), None);
        assert!(on.app.state.a_folder_is_opening(), "premise");
        let effects = ended(on);
        assert_eq!(acts_on(&effects).0, [on.here.join("x.tmp")]);
        assert!(on.app.state.a_folder_is_opening(), "it goes on opening");
        land_all(on);
        assert_eq!(on.dir(), other);
    });
}

/// It goes to `b` and removes there, though the user has gone to the pane, from
/// where that key does nothing. With `b` closed there is nothing it can mean.
#[test]
fn a_script_goes_to_the_other_column_whatever_has_the_keys() {
    let init = "spyc.command('mine', function() spyc.action('vsplit_focus_right') \
                spyc.action('remove_prompt') end)";
    for closed in [false, true] {
        with_script(init, |on| {
            let other = on.other();
            open_b(on, &other);
            land_all(on);
            on.ctrl('a');
            on.keys("a:mine\n");
            assert_eq!(on.app.state.focused_side(), Side::Left, "premise");
            if closed {
                on.app.close_second_commander();
            } else {
                on.app.state.active_project_mut().focus = crate::app::state::Focus::Pane;
            }
            let effects = ended(on);
            if closed {
                assert!(effects.is_empty(), "{effects:?}");
                assert!(on.said().contains("dropped"), "{:?}", on.said());
            } else {
                assert_eq!(acts_on(&effects).0, [other.join("o.txt")]);
                assert!(on.app.state.pane_focused(), "the user stays in the pane");
            }
        });
    }
}

/// The row `enter_or_display` opens in the column the user went to is one the
/// script never saw, so what follows it is for nothing there.
#[test]
fn a_script_removes_nothing_in_a_folder_the_users_row_chose() {
    let init = "spyc.command('mine', function() spyc.action('enter_or_display') \
                spyc.action('remove_prompt') end)";
    with_script(init, |on| {
        let root = on.here.parent().unwrap().to_path_buf();
        open_b(on, &root);
        land_all(on);
        on.ctrl('a');
        on.keys("a:mine\n");
        on.ctrl('a');
        on.keys("b");
        assert_eq!(on.dir(), root, "premise");
        let effects = ended(on);
        let removes = |effects: &[Effect]| {
            let removal = |effect: &Effect| matches!(effect, Effect::Graveyard(_));
            effects.iter().any(removal)
        };
        assert!(!removes(&effects), "{effects:?}");
        assert!(on.said().contains("dropped"), "{:?}", on.said());
        on.run(effects);
        while on.app.state.a_folder_is_opening() {
            let results = &mut on.app.runtime.file_results;
            crate::patience::until("a read to land", Duration::from_millis(1), || {
                results.any(|(_, outcome)| !outcome.changes_nothing())
            });
            let (_, effects) = on.app.apply_file_outcomes();
            assert!(!removes(&effects), "{effects:?}");
        }
        assert_ne!(on.dir(), root, "it opened one");
    });
}

/// A put is of the inventory there was, whatever the user tags meanwhile.
#[test]
fn a_script_puts_what_was_in_the_inventory_as_it_started() {
    let init = "spyc.command('mine', function() spyc.action('drop') end)";
    with_script(init, |on| {
        let ids = |on: &Loop| -> Vec<String> {
            let items = on.app.state.inventory.items();
            items.map(|item| item.id.clone()).collect()
        };
        for name in ["y.txt", "z.txt"] {
            let file = on.here.join(name);
            on.app.state.inventory.yank(&file).unwrap();
        }
        let both = ids(on);
        on.keys(":mine\n");
        let x = on.here.join("x.tmp");
        on.app.state.inventory.yank(&x).unwrap();
        on.app.state.inventory.picks.insert(both[0].clone());
        let effects = ended(on);
        let [Effect::Inventory(InventoryOp::Put { ids: put, .. })] = &effects[..] else {
            panic!("{effects:?}, {:?}", on.said());
        };
        assert_eq!(*put, both);
        assert_eq!(ids(on).len(), 3, "the user's inventory is as it was");
        assert_eq!(on.app.state.inventory.picks.len(), 1);
    });
}

/// So too in a folder it opened, an agent opening another in `b`.
#[test]
fn a_script_picks_in_the_folder_it_opened_though_b_is_opening() {
    use crate::app::state::folder::{Seek, Want};
    let init = "spyc.command('mine', function() spyc.navigate(spyc.cwd() .. '/sub') \
                spyc.pick('*.tmp') spyc.action('remove_prompt') end)";
    with_script(init, |on| {
        for name in ["a.txt", "x.tmp"] {
            std::fs::write(on.sub.join(name), "work\n").unwrap();
        }
        let other = on.other();
        open_b(on, &other);
        land_all(on);
        on.ctrl('a');
        on.keys("a");
        // Never read, so it goes on opening.
        let mut want = Want::new(on.here.clone(), Seek::Folder, "");
        want.agents = true;
        let state = &mut on.app.state;
        let _read = state.begin_opening(Side::Right, want, std::time::Instant::now(), false);
        on.keys(":mine\n");
        let mut effects = ended(on);
        crate::patience::until("the folder", Duration::from_millis(1), || {
            effects.extend(on.app.apply_file_outcomes().1);
            on.app.state.col(Side::Left).opening.is_none()
        });
        assert_eq!(on.dir(), on.sub, "premise: {:?}", on.said());
        assert_eq!(acts_on(&effects).0, [on.sub.join("x.tmp")]);
    });
}
