//! What a prompt, a question or a menu acts on is what was on screen when it
//! was opened, whatever has landed under it since: an agent's folder, a
//! refresh or an agent's picks (#60).

use std::os::unix::fs::PermissionsExt as _;

use super::super::archive::{build_zip, mount_inline};
use super::jumps::{land_all, navigate, open_b, serve};
use super::ninth::{two_worktrees, worktree};
use super::*;
use crate::app::file_ops::FileOp;
use crate::app::graveyard_ops::{GraveyardOp, run_graveyard_op};
use crate::app::state::Side;
use crate::app::worktree_ops::WorktreeAnswer;
use crate::app::{Mode, View};
use crate::mcp_cmd::McpCommand;
use crate::state::graveyard::{Entry, Graveyard};

type Command = fn(&Path) -> McpCommand;

/// An agent's folder, in the user's column and in a `b` that takes the focus.
const COMMANDS: [Command; 2] = [navigate, worktree];

/// Type `keys` as an agent's folder `to` opens, then let it land.
fn lands_under(on: &mut Loop, command: Command, to: &Path, keys: &str) {
    let slow = ReadWatch::holding(to);
    serve(on, command(to), None);
    slow.until_held();
    on.keys(keys);
    slow.let_go();
    land_all(on);
    assert_eq!(on.dir(), to, "premise: {:?}", on.said());
}

/// `keys` typed on `z.txt`, and `root/other` landed under what they opened.
fn on_z_then_other(on: &mut Loop, command: Command, keys: &str) {
    let (other, z) = (on.other(), on.here.join("z.txt"));
    on.on(&z);
    lands_under(on, command, &other, keys);
}

/// `Enter`, with what it asks for handed back rather than done.
fn enter(on: &mut Loop) -> Vec<Effect> {
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::empty());
    on.app.handle_input(Event::Key(enter)).unwrap()
}

/// The files a copy or a move is of.
fn moved(effects: &[Effect]) -> &[PathBuf] {
    match effects {
        [Effect::FileOp(FileOp::Move { paths, .. } | FileOp::Copy { paths, .. })] => paths,
        _ => &[],
    }
}

#[test]
fn a_copy_and_a_move_are_of_the_file_they_were_opened_on() {
    for command in COMMANDS {
        for (key, to) in [("c", "../to"), ("M", "../to"), ("M", "%.bak")] {
            with_loop(|on| {
                let z = on.here.join("z.txt");
                on_z_then_other(on, command, key);
                on.keys(to);
                assert_eq!(moved(&enter(on)), [z], "{key} {to}");
            });
        }
    }
}

/// Where a relative name leads, too: `M` to `new.txt` renames the file.
#[test]
fn a_move_by_name_stays_in_the_files_folder() {
    with_loop(|on| {
        let to = on.here.join("new.txt");
        on_z_then_other(on, navigate, "M");
        on.keys("new.txt");
        let effects = enter(on);
        assert!(
            matches!(&effects[..], [Effect::FileOp(FileOp::Move { dest, .. })] if *dest == to),
            "{effects:?}"
        );
    });
}

/// The file under the cursor goes as the name is typed, and a refresh puts the
/// cursor on another.
#[test]
fn a_file_gone_since_the_prompt_opened_is_not_replaced_by_its_neighbour() {
    with_loop(|on| {
        let z = on.here.join("z.txt");
        on.on(&z);
        on.keys("M");
        std::fs::remove_file(&z).unwrap();
        on.app.state.refresh_listing();
        on.keys("../to");
        assert_eq!(moved(&enter(on)), [z]);
    });
}

/// An agent picks a file as the user types where theirs is to go.
#[test]
fn an_agents_picks_dont_join_a_move_under_way() {
    with_loop(|on| {
        let z = on.here.join("z.txt");
        on.on(&z);
        on.keys("M");
        let patterns = vec!["sub*".to_owned()];
        serve(on, McpCommand::PickFiles { patterns }, None);
        assert!(!on.app.state.cur().picks.is_empty(), "premise");
        on.keys("../to");
        assert_eq!(moved(&enter(on)), [z]);
    });
}

/// `%` and the folder it runs in, in every way to a shell command that waits
/// for a line to be typed.
#[test]
fn a_shell_command_runs_on_the_file_and_in_the_folder_it_was_opened_on() {
    for command in COMMANDS {
        for keys in ["!", ";", ":!", ":;"] {
            with_loop(|on| {
                on_z_then_other(on, command, keys);
                on.keys("touch got-%\n");
                ran(on, "got-z.txt", "got-o.txt", keys);
            });
        }
    }
}

/// Wait for a command to have made `right` in `here`, or `wrong` in `other`.
fn ran(on: &mut Loop, right: &str, wrong: &str, what: &str) {
    let (right, wrong) = (on.here.join(right), on.other().join(wrong));
    crate::patience::until("the command", Duration::from_millis(5), || {
        on.pass();
        right.exists() || wrong.exists()
    });
    assert!(right.exists(), "{what:?} ran in the agent's folder");
}

/// A line picked from the history a prompt opens is that prompt's.
#[test]
fn a_command_from_the_history_runs_where_its_prompt_was_opened() {
    with_loop(|on| {
        on.app.state.history.push("touch got-%");
        on_z_then_other(on, navigate, "!?");
        assert!(on.app.view.pending_history_pick.is_some(), "premise");
        on.app.snapshot_pane_routing();
        on.keys("\n");
        ran(on, "got-z.txt", "got-o.txt", "!?");
    });
}

fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o111 != 0
}

#[test]
fn chmod_is_of_the_file_the_line_was_opened_on() {
    for command in COMMANDS {
        with_loop(|on| {
            on_z_then_other(on, command, ":");
            on.keys("chmod\n");
            assert!(!is_executable(&on.other().join("o.txt")), "{:?}", on.said());
            assert!(is_executable(&on.here.join("z.txt")), "{:?}", on.said());
        });
    }
}

#[test]
fn exec_runs_the_program_the_line_was_opened_on() {
    with_loop(|on| {
        let other = on.other();
        for dir in [&on.here, &other] {
            let program = dir.join("0run");
            crate::fork_lock::write_file(&program, "#!/bin/sh\ntouch ran\n").unwrap();
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(&program, mode).unwrap();
        }
        on.app.state.refresh_listing();
        let program = on.here.join("0run");
        on.on(&program);
        lands_under(on, navigate, &other, ":");
        on.keys("exec\n");
        ran(on, "ran", "ran", ":exec");
    });
}

#[test]
fn a_folder_and_a_file_are_made_where_the_prompt_was_opened() {
    for command in COMMANDS {
        for key in ["+", "O"] {
            with_loop(|on| {
                let other = on.other();
                on_z_then_other(on, command, key);
                on.keys("made");
                // Not run: it would start the editor.
                drop(enter(on));
                assert!(!other.join("made").exists(), "{key}: in the agent's");
                assert!(on.here.join("made").exists(), "{key}: {:?}", on.said());
            });
        }
    }
}

#[test]
fn a_worktree_is_made_from_the_repository_the_prompt_was_opened_in() {
    for command in COMMANDS {
        with_loop(|on| {
            let [wa, wb] = two_worktrees(on.here.parent().unwrap());
            on.keys(&format!(":cd {}\n", wa.display()));
            land_all(on);
            lands_under(on, command, &wb, "Wn");
            on.keys("new");
            let effects = enter(on);
            assert!(
                matches!(&effects[..], [Effect::Worktree(WorktreeAnswer::New { dir, .. })]
                    if *dir == wa),
                "{:?}",
                on.said()
            );
        });
    }
}

/// A relative path is typed for the folder on screen as the prompt opened.
#[test]
fn a_relative_path_starts_from_the_folder_it_was_typed_for() {
    for (key, line) in [(":", "cd sub\n"), ("J", "sub\n")] {
        with_loop(|on| {
            on_z_then_other(on, navigate, key);
            on.keys(line);
            land_all(on);
            assert_eq!(on.dir(), on.sub, "{key}{line:?}: {:?}", on.said());
        });
    }
}

/// The column that moves is the one on screen as the prompt opened, though an
/// agent's `b` has the keyboard by the time the line is typed.
#[test]
fn a_jump_moves_the_column_its_prompt_was_opened_on() {
    for (key, line) in [(":", "cd sub\n"), ("J", "sub\n"), ("J", "sub/later.txt\n")] {
        with_loop(|on| {
            on_z_then_other(on, worktree, key);
            on.keys(line);
            land_all(on);
            let dirs = [Side::Left, Side::Right].map(|side| {
                let col = on.app.state.col(side);
                col.listing.dir.clone()
            });
            let wanted = [on.sub.clone(), on.other()];
            assert_eq!(dirs, wanted, "{key}{line:?}: {:?}", on.said());
        });
    }
}

/// The names picked in `side`'s column, in order.
fn picked(on: &Loop, side: Side) -> Vec<String> {
    let picks = on.app.state.col(side).picks.iter();
    let names = picks.filter_map(|path| path.file_name());
    let mut names: Vec<_> = names.map(|n| n.to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn agent_picks(on: &mut Loop, pattern: &str) {
    let patterns = vec![pattern.to_owned()];
    serve(on, McpCommand::PickFiles { patterns }, None);
}

/// Answer a removal's question, and remove on this thread: a worker has no
/// graveyard in a test.
fn yes(on: &mut Loop) {
    let yes = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::empty());
    for effect in on.app.handle_input(Event::Key(yes)).unwrap() {
        if let Effect::Graveyard(op) = effect {
            on.app.file_graveyard_outcome(run_graveyard_op(op));
        }
    }
}

/// A copy, a move and a removal of what is picked in `a` end once an agent's
/// `b` has the keyboard, with a pick of its own. Only `a`'s go.
#[test]
fn an_operation_ends_the_picks_it_worked_on_and_no_others() {
    for (keys, answer) in [("c", "../to\n"), ("M", "../to\n"), ("dd", "y")] {
        with_loop(|on| {
            let to = on.here.parent().unwrap().join("to");
            std::fs::create_dir(&to).unwrap();
            agent_picks(on, "z.txt");
            assert_eq!(picked(on, Side::Left), ["z.txt"], "premise");
            on_z_then_other(on, worktree, keys);
            agent_picks(on, "o.txt");
            if answer == "y" {
                yes(on);
            } else {
                on.keys(answer);
            }
            crate::patience::until("the operation", Duration::from_millis(5), || {
                on.pass();
                to.join("z.txt").exists() || !on.here.join("z.txt").exists()
            });
            crate::patience::until("its word", Duration::from_millis(5), || {
                on.pass();
                ["copied", "moved", "removed"].map(|word| on.said().contains(word)) != [false; 3]
            });
            let picks = [Side::Left, Side::Right].map(|side| picked(on, side));
            assert_eq!(picks, [vec![], vec!["o.txt".to_owned()]], "{keys}");
        });
    }
}

/// The picks of a rename inside an archive and of a copy out of one, which
/// waits for the file to be extracted.
#[test]
fn an_operation_in_an_archive_ends_the_picks_it_worked_on() {
    for keys in ["M", "c"] {
        with_loop(|on| {
            let root = on.here.parent().unwrap().to_path_buf();
            std::fs::create_dir(root.join("to")).unwrap();
            let archive = on.here.join("pkg.zip");
            build_zip(&archive);
            mount_inline(&mut on.app, &archive, &root.join("staging"));
            on.app.state.chdir(&archive).unwrap();
            agent_picks(on, "README.md");
            assert_eq!(picked(on, Side::Left), ["README.md"], "premise");
            let to = match keys {
                "M" => "NEW.md".to_owned(),
                _ => root.join("to").display().to_string(),
            };
            on.keys(&format!("{keys}{to}\n"));
            let copied = root.join("to/README.md");
            crate::patience::until("the operation", Duration::from_millis(5), || {
                on.pass();
                copied.exists() || on.app.mount_is_dirty(&archive)
            });
            assert_eq!(picked(on, Side::Left), [""; 0], "{keys}: {:?}", on.said());
        });
    }
}

/// Mounting one is for the user at the list, as for `J`: the other column has
/// the keyboard, and doesn't go there in its place.
#[test]
fn a_cd_into_an_archive_moves_no_other_column() {
    with_loop(|on| {
        build_zip(&on.here.join("pkg.zip"));
        on_z_then_other(on, worktree, ":");
        on.keys("cd pkg.zip\n");
        land_all(on);
        let dirs = [Side::Left, Side::Right].map(|side| {
            let col = on.app.state.col(side);
            col.listing.dir.clone()
        });
        assert_eq!(dirs, [on.here.clone(), on.other()]);
        assert!(on.said().contains("not opened"), "{:?}", on.said());
    });
}

/// Type `d` with `[delete] confirm = false`, and return what it asks for.
fn d(on: &mut Loop) -> Vec<Effect> {
    on.app.state.active_project_mut().config.delete.confirm = false;
    let d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::empty());
    on.app.handle_input(Event::Key(d)).unwrap()
}

/// What `count`, `d`, a refresh once `gone` has gone and `d` again remove, typed
/// on `y.txt` with `z.txt` below it, and what is said.
fn removed_after(count: &str, gone: Option<&str>) -> (Vec<String>, String) {
    let mut left = None;
    with_loop(|on| {
        std::fs::write(on.here.join("y.txt"), "").unwrap();
        on.app.state.refresh_listing();
        let y = on.here.join("y.txt");
        on.on(&y);
        on.keys(count);
        assert!(d(on).is_empty(), "premise: half a chord");
        if let Some(gone) = gone {
            std::fs::remove_file(on.here.join(gone)).unwrap();
            on.app.state.refresh_listing();
        }
        let mut effects = d(on);
        effects.retain(|effect| !matches!(effect, Effect::SaveLearned(_)));
        let names = match &effects[..] {
            [Effect::Graveyard(GraveyardOp::Archive { paths })] => {
                let names = paths.iter().filter_map(|path| path.file_name());
                let names = names.map(|name| name.to_string_lossy().into_owned());
                names.collect()
            }
            [] => Vec::new(),
            other => panic!("{other:?}"),
        };
        left = Some((names, on.said().to_owned()));
    });
    left.unwrap()
}

/// With no question asked, a `dd` whose file goes by itself between the two
/// keys doesn't take the neighbour the cursor is left on.
#[test]
fn a_dd_removes_what_its_first_d_was_typed_at_or_nothing() {
    assert_eq!(removed_after("", None).0, ["y.txt"]);
    assert_eq!(removed_after("", Some("z.txt")).0, ["y.txt"]);
    assert_eq!(removed_after("2", None).0, ["y.txt", "z.txt"]);
    for (count, gone) in [("", "y.txt"), ("2", "y.txt"), ("2", "z.txt")] {
        let (names, said) = removed_after(count, Some(gone));
        assert!(names.is_empty(), "{count}dd, {gone} gone: {names:?}");
        assert!(said.contains("nothing removed"), "{said:?}");
    }
}

/// `Tab` completes from there too, so the name it gives is the one used.
#[test]
fn tab_completes_from_the_folder_the_prompt_was_opened_in() {
    with_loop(|on| {
        on_z_then_other(on, navigate, "M");
        on.keys("su");
        on.press(KeyCode::Tab);
        let Mode::Prompting(prompt) = &on.app.state.mode else {
            panic!("the prompt closed");
        };
        assert_eq!(prompt.buffer, "sub/");
    });
}

/// A pattern would pick files in a folder the user hadn't seen.
#[test]
fn a_pattern_picks_nothing_in_a_folder_landed_since() {
    with_loop(|on| {
        on_z_then_other(on, navigate, "T");
        on.keys("*\n");
        assert!(on.app.state.cur().picks.is_empty());
    });
}

/// `:archive discard` drops the changes of the archive on screen as the line
/// was opened, not those of one under the cursor in the agent's folder.
#[test]
fn archive_discard_is_of_the_archive_the_line_was_opened_in() {
    with_loop(|on| {
        let other = on.other();
        let (theirs, agents) = (on.here.join("pkg.zip"), other.join("0.zip"));
        for (n, archive) in [&theirs, &agents].into_iter().enumerate() {
            build_zip(archive);
            let staging = on.here.parent().unwrap().join(format!("staging{n}"));
            mount_inline(&mut on.app, archive, &staging);
            let mount = on.app.state.mounts.get_mut(archive).unwrap();
            mount.journal.delete("README.md");
            assert!(on.app.mount_is_dirty(archive), "premise");
        }
        on.app.state.chdir(&theirs).unwrap();
        lands_under(on, navigate, &other, ":");
        on.keys("archive discard\n");
        assert!(on.app.mount_is_dirty(&agents), "{:?}", on.said());
        assert!(!on.app.mount_is_dirty(&theirs), "{:?}", on.said());
    });
}

/// A menu names one entry. Neither its row nor a row's key acts on another.
#[test]
fn a_menu_acts_on_no_entry_but_the_one_it_names() {
    for command in COMMANDS {
        for keys in ["R", "t", "x"] {
            with_loop(|on| {
                on_z_then_other(on, command, ".");
                on.keys(keys);
                assert_eq!(on.asked_to_delete(), None, "{keys}");
                assert!(on.app.state.cur().picks.is_empty(), "{keys}");
                let said = on.said();
                assert!(said.contains("z.txt"), "{keys}: {said:?}");
            });
        }
    }
}

/// The same menu, its entry gone from the folder on screen.
#[test]
fn a_menu_whose_entry_has_gone_acts_on_no_neighbour() {
    with_loop(|on| {
        let z = on.here.join("z.txt");
        on.on(&z);
        on.keys(".");
        std::fs::remove_file(&z).unwrap();
        on.app.state.refresh_listing();
        on.keys("R");
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// Bury `name`, so that no purge of it reaches the system trash: its archive
/// can't be read.
fn bury(on: &Loop, name: &str) -> Entry {
    let root = on.here.parent().unwrap();
    let file = root.join(name);
    std::fs::write(&file, name).unwrap();
    let entry = Graveyard::write_entry(&file).unwrap();
    let kept = root.join("state/graveyard");
    let kept = kept.join(format!("{}.tar.zst", entry.id));
    assert!(kept.exists(), "premise: {}", kept.display());
    std::fs::write(kept, "not an archive").unwrap();
    entry
}

fn open_graveyard(on: &mut Loop) {
    on.keys(":graveyard\n");
    assert_eq!(on.app.state.cur().view, View::Graveyard, "premise");
}

/// Whether a purge was begun, by what spyc says until its worker lands.
fn purged(on: &Loop) -> bool {
    on.said().contains("to the system trash")
}

/// The graveyard's first `d` ends with its view, however that ends.
#[test]
fn half_a_purge_ends_with_the_graveyards_view() {
    for lands in [false, true] {
        with_loop(|on| {
            bury(on, "one");
            open_graveyard(on);
            on.keys("d");
            if lands {
                let other = on.other();
                serve(on, navigate(&other), None);
                land_all(on);
                assert_eq!(on.dir(), other, "premise");
            } else {
                on.press(KeyCode::Esc);
            }
            open_graveyard(on);
            on.keys("d");
            assert!(!purged(on), "a folder landed: {lands}, {:?}", on.said());
            on.keys("d");
            assert!(purged(on), "premise: `dd` purges, {:?}", on.said());
        });
    }
}

/// The entry under the cursor goes between the two, and another takes its row.
#[test]
fn the_second_d_purges_no_entry_but_the_firsts() {
    with_loop(|on| {
        let entries = ["one", "two"].map(|name| bury(on, name));
        open_graveyard(on);
        on.keys("d");
        let col = on.app.state.cur();
        let first = col.rows[col.cursor.index].entry_id.clone();
        let gone = entries.iter().find(|e| Some(&e.id) == first.as_ref());
        Graveyard::delete_entry(gone.unwrap());
        on.app.reload_graveyard_rows();
        on.keys("d");
        assert!(!purged(on), "{:?}", on.said());
    });
}

/// `Z` asks about the entries on screen. One buried since isn't among them.
#[test]
fn purge_all_is_of_the_entries_there_as_it_asked() {
    with_loop(|on| {
        let one = bury(on, "one");
        open_graveyard(on);
        on.keys("Z");
        bury(on, "two");
        on.app.reload_graveyard_rows();
        let yes = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::empty());
        let effects = on.app.handle_input(Event::Key(yes)).unwrap();
        let [Effect::Graveyard(GraveyardOp::PurgeAll { entries })] = &effects[..] else {
            panic!("{effects:?}");
        };
        let ids: Vec<_> = entries.iter().map(|e| &e.id).collect();
        assert_eq!(ids, [&one.id]);
    });
}

/// A `b` the user is in, pointed elsewhere by an agent, is a column like `a`.
#[test]
fn a_move_from_b_is_of_the_file_that_was_in_b() {
    with_loop(|on| {
        let (sub, other) = (on.sub.clone(), on.other());
        open_b(on, &sub);
        land_all(on);
        let inner = sub.join("inner.txt");
        on.on(&inner);
        on.keys("M");
        serve(on, worktree(&other), None);
        land_all(on);
        assert_eq!(on.dir(), other, "premise");
        on.keys("../to");
        assert_eq!(moved(&enter(on)), [inner]);
    });
}
