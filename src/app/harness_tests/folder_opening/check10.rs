//! A checker's tests of what a prompt, a chord and a script act on once the
//! list has changed under them (#60).

use std::os::unix::fs::PermissionsExt as _;

use super::jumps::{land_all, navigate, open_b, serve};
use super::ninth::worktree;
use super::*;
use crate::app::file_ops::FileOp;
use crate::app::graveyard_ops::GraveyardOp;
use crate::app::state::Side;
use crate::app::{Mode, Wake};
use crate::lua::LuaWorker;
use crate::mcp_cmd::{McpCommand, McpResponse};

/// How the list changes between a prompt and its answer.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Change {
    Navigate,
    OtherColumn,
    Picks,
    Filter,
    ClearsPicks,
    Vanishes,
    Appears,
    Project,
}

const CHANGES: [Change; 8] = [
    Change::Navigate,
    Change::OtherColumn,
    Change::Picks,
    Change::Filter,
    Change::ClearsPicks,
    Change::Vanishes,
    Change::Appears,
    Change::Project,
];

fn change(on: &mut Loop, how: Change, cursor: &Path) {
    let other = on.other();
    let folder = cursor.parent().unwrap().to_path_buf();
    let ask = |on: &mut Loop, command| drop(serve(on, command, None));
    match how {
        Change::Navigate => ask(on, navigate(&other)),
        Change::OtherColumn => ask(on, worktree(&other)),
        Change::Picks => {
            let patterns = vec!["bystander*".into()];
            ask(on, McpCommand::PickFiles { patterns });
        }
        Change::Filter => {
            let pattern = Some("bystander*".into());
            ask(on, McpCommand::SetFilter { pattern });
        }
        Change::ClearsPicks => ask(on, McpCommand::ClearPicks),
        Change::Vanishes => {
            std::fs::remove_file(cursor).unwrap();
            on.app.state.refresh_listing();
        }
        Change::Appears => {
            std::fs::write(folder.join("0new.txt"), "").unwrap();
            on.app.state.refresh_listing();
        }
        Change::Project => {
            on.app.open_project_typed(&other.display().to_string());
        }
    }
    land_all(on);
    on.app.jars_in_every_project();
}

/// The column, `m.txt` under its cursor, among files nobody names.
fn set_up(on: &mut Loop, b: bool, picks: bool, filter: bool) -> PathBuf {
    let dir = if b { on.sub.clone() } else { on.here.clone() };
    if b {
        open_b(on, &dir);
        land_all(on);
        assert_eq!(on.app.state.focused_side(), Side::Right, "premise");
    }
    for name in [
        "bystander1.txt",
        "bystander2.txt",
        "m.txt",
        "p.txt",
        "q.txt",
    ] {
        std::fs::write(dir.join(name), "mine\n").unwrap();
        std::fs::write(on.other().join(name), "theirs\n").unwrap();
    }
    on.app.state.refresh_listing();
    if filter {
        on.app.state.cur_mut().temp_filter = Some("*.txt".into());
        on.app.state.rebuild_rows();
    }
    if picks {
        for name in ["p.txt", "q.txt"] {
            on.app.state.cur_mut().picks.insert(&dir.join(name));
        }
    }
    let m = dir.join("m.txt");
    let col = on.app.state.cur();
    assert!(
        col.rows.iter().any(|row| row.path == m),
        "premise: b={b} picks={picks} filter={filter}, {} in {}, unread {}, view {:?}, limit {:?}, {} on disk, {:?}",
        col.rows.len(),
        col.listing.dir.display(),
        col.unread,
        col.view,
        col.temp_filter,
        std::fs::read_dir(&dir).unwrap().count(),
        on.said()
    );
    on.on(&m);
    m
}

pub(super) fn key(on: &mut Loop, code: KeyCode) -> Vec<Effect> {
    let key = KeyEvent::new(code, KeyModifiers::empty());
    on.app.handle_input(Event::Key(key)).unwrap()
}

/// What an answer changes: its files, and where they go.
pub(super) fn acts_on(effects: &[Effect]) -> (Vec<PathBuf>, Option<PathBuf>) {
    let changes = |e: &&Effect| {
        let removes = matches!(e, Effect::Graveyard(GraveyardOp::Archive { .. }));
        removes || matches!(e, Effect::FileOp(_))
    };
    match effects.iter().find(changes) {
        Some(Effect::FileOp(FileOp::Move { paths, dest } | FileOp::Copy { paths, dest })) => {
            (paths.clone(), Some(dest.clone()))
        }
        Some(Effect::FileOp(FileOp::RenameEach { pairs, .. })) => (
            pairs.iter().map(|(from, _)| from.clone()).collect(),
            pairs[0].1.parent().map(Path::to_path_buf),
        ),
        Some(Effect::Graveyard(GraveyardOp::Archive { paths })) => (paths.clone(), None),
        _ => (Vec::new(), None),
    }
}

/// Every prompt that hands its files to a worker, in every place, under every
/// change.
#[test]
fn each_answer_is_for_what_its_prompt_was_opened_on() {
    let mut wrong = Vec::new();
    let mut ran = 0;
    for how in CHANGES {
        for (b, picks, filter) in
            [0, 1, 2, 3, 4, 5, 6, 7].map(|n| (n & 1 > 0, n & 2 > 0, n & 4 > 0))
        {
            for (keys, line) in [("c", "to"), ("M", "to"), ("M", "%.bak"), ("dd", "")] {
                with_loop(|on| {
                    let m = set_up(on, b, picks, filter);
                    let mut named: Vec<PathBuf> = on
                        .app
                        .state
                        .selection_paths()
                        .iter()
                        .map(|p| p.to_path_buf())
                        .collect();
                    named.sort();
                    assert_eq!(named.len(), if picks { 2 } else { 1 }, "premise");
                    on.keys(keys);
                    assert!(matches!(on.app.state.mode, Mode::Prompting(_)), "premise");
                    change(on, how, &m);
                    on.keys(line);
                    let code = if line.is_empty() {
                        KeyCode::Char('y')
                    } else {
                        KeyCode::Enter
                    };
                    let effects = key(on, code);
                    let (mut files, dest) = acts_on(&effects);
                    files.sort();
                    ran += 1;
                    let folder = m.parent().unwrap();
                    let there = dest.as_ref().is_none_or(|d| d.starts_with(folder));
                    if files != named || !there {
                        wrong.push(format!(
                            "{how:?} b={b} picks={picks} filter={filter} {keys} {line}: {files:?} to {dest:?}, {:?}",
                            on.said()
                        ));
                    }
                });
            }
        }
    }
    eprintln!("CHECK10 matrix ran {ran}, wrong {}", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Those that change files at once: `:!`, `!`, `;`, chmod, and the two that
/// make one.
#[test]
fn each_line_changes_only_what_it_was_opened_on() {
    let mut wrong = Vec::new();
    for how in CHANGES {
        for (b, picks) in [(false, false), (false, true), (true, false), (true, true)] {
            for line in ["!rm %", ":!rm %", ";rm %", ":chmod", "+made"] {
                with_loop(|on| {
                    let m = set_up(on, b, picks, false);
                    let folder = m.parent().unwrap().to_path_buf();
                    let named: Vec<PathBuf> = on
                        .app
                        .state
                        .selection_paths()
                        .iter()
                        .map(|p| p.to_path_buf())
                        .collect();
                    let (first, rest) = line.split_at(1);
                    on.keys(first);
                    change(on, how, &m);
                    on.keys(rest);
                    on.keys("\n");
                    let there = |path: &PathBuf| path.exists();
                    let gone_already = how == Change::Vanishes && !picks;
                    if line.contains("rm") && !gone_already {
                        crate::patience::until("the rm", Duration::from_millis(3), || {
                            on.pass();
                            !named.iter().any(there) || !on.other().join("m.txt").exists()
                        });
                    } else if line.contains("rm") {
                        std::thread::sleep(Duration::from_millis(150));
                        on.pass();
                    }
                    for dir in [folder.clone(), on.other()] {
                        for name in [
                            "bystander1.txt",
                            "bystander2.txt",
                            "m.txt",
                            "p.txt",
                            "q.txt",
                        ] {
                            let path = dir.join(name);
                            if named.contains(&path) || (how == Change::Vanishes && path == m) {
                                continue;
                            }
                            let meta = std::fs::metadata(&path);
                            let x = meta.as_ref().map(|m| m.permissions().mode() & 0o111 != 0);
                            if !matches!(x, Ok(false)) {
                                wrong.push(format!(
                                    "{how:?} b={b} picks={picks} {line}: {} {x:?}",
                                    path.display()
                                ));
                            }
                        }
                    }
                    if line == "+made" && !folder.join("made").exists() {
                        wrong.push(format!("{how:?} b={b} {line}: not made there"));
                    }
                });
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Run `test` with `init.lua` holding `init`, `x.tmp` and `y.txt` beside
/// `z.txt`, the cursor on `z.txt` and the deletes not asking.
pub(super) fn with_script(init: &str, test: impl FnOnce(&mut Loop)) {
    with_loop(|on| {
        for name in ["x.tmp", "y.txt"] {
            std::fs::write(on.here.join(name), "work\n").unwrap();
        }
        on.app.state.refresh_listing();
        let (tx, _rx) = std::sync::mpsc::channel();
        on.app.runtime.pane_wake_tx = Some(tx.clone());
        on.app.runtime.lua = Some(LuaWorker::spawn(move || {
            let _ = tx.send(Message::Wake(Wake::Lua));
        }));
        let config = on.here.parent().unwrap().join("config");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("init.lua"), init).unwrap();
        crate::state::with_config_root(&config, || on.app.load_init_lua());
        assert!(ended(on).is_empty());
        on.app.state.active_project_mut().config.delete.confirm = false;
        let z = on.here.join("z.txt");
        on.on(&z);
        test(on);
    });
}

/// Wait for the script to end: what it asked for, not yet done.
pub(super) fn ended(on: &mut Loop) -> Vec<Effect> {
    let mut effects = Vec::new();
    crate::patience::until("the script", Duration::from_millis(1), || {
        effects.extend(on.app.handle_lua_done().1);
        on.app.runtime.lua_inflight.is_none()
    });
    effects
}

const SWEEP: &str =
    "spyc.command('sweep', function() spyc.pick('*.tmp') spyc.action('remove_prompt') end)";

/// What the list does while the script runs.
pub(super) fn while_it_runs(on: &mut Loop, how: &str) {
    match how {
        "nothing" => {}
        "the user's k" => on.app.state.cur_mut().cursor.index -= 1,
        "an agent's picks" => {
            let patterns = vec!["y.txt".into()];
            serve(on, McpCommand::PickFiles { patterns }, None);
        }
        _ => unreachable!(),
    }
}

pub(super) const MEANWHILE: [&str; 3] = ["nothing", "the user's k", "an agent's picks"];

/// A script that picks `*.tmp` and removes the picks removes no file it never
/// named: `z.txt` was only under the cursor.
#[test]
fn a_script_that_picks_and_removes_takes_no_other_file() {
    for how in MEANWHILE {
        with_script(SWEEP, |on| {
            on.keys(":sweep\n");
            while_it_runs(on, how);
            let effects = ended(on);
            let (files, _) = acts_on(&effects);
            let z = on.here.join("z.txt");
            eprintln!("CHECK10 sweep, {how}: {files:?} {:?}", on.said());
            assert!(!files.contains(&z), "{how}: {files:?}");
        });
    }
}

/// The same by a shell command, which no graveyard keeps. The user moves the
/// cursor: no agent is needed.
#[test]
fn a_script_that_picks_and_runs_a_command_names_its_picks() {
    let init = "spyc.command('sweep', function() spyc.pick('*.tmp') spyc.cmd('!rm %') end)";
    for how in MEANWHILE {
        with_script(init, |on| {
            on.keys(":sweep\n");
            while_it_runs(on, how);
            let effects = ended(on);
            on.run(effects);
            let (x, z) = (on.here.join("x.tmp"), on.here.join("z.txt"));
            crate::patience::until("the rm", Duration::from_millis(3), || {
                on.pass();
                !x.exists() || !z.exists()
            });
            eprintln!("CHECK10 rm, {how}: x {} z {}", x.exists(), z.exists());
            assert!(
                z.exists(),
                "{how}: z.txt, which the script never named, is gone"
            );
        });
    }
}

/// A script that moves the cursor and then acts is for where it put it.
#[test]
fn a_script_that_moves_the_cursor_acts_there() {
    let init = "spyc.command('last', function() spyc.action('goto_first') \
                spyc.action('remove_prompt') end)";
    for how in MEANWHILE {
        with_script(init, |on| {
            on.keys(":last\n");
            while_it_runs(on, how);
            let effects = ended(on);
            let (files, _) = acts_on(&effects);
            let z = on.here.join("z.txt");
            eprintln!("CHECK10 goto_first, {how}: {files:?} {:?}", on.said());
            assert!(!files.contains(&z), "{how}: {files:?}");
        });
    }
}

/// With the question on, as it is by default: what `y` removes.
#[test]
fn a_question_a_script_asks_is_of_its_picks() {
    for how in MEANWHILE {
        with_script(SWEEP, |on| {
            on.app.state.active_project_mut().config.delete.confirm = true;
            on.keys(":sweep\n");
            while_it_runs(on, how);
            let z = on.here.join("z.txt");
            // The question counts them on a worker, and only them.
            let counted = |e: &Effect| {
                matches!(
                    e,
                    Effect::Graveyard(GraveyardOp::Count { paths, .. }) if !paths.contains(&z)
                )
            };
            let effects = ended(on);
            assert!(effects.iter().all(counted), "{how}: {effects:?}");
            let Mode::Prompting(asks) = &on.app.state.mode else {
                panic!("a question");
            };
            eprintln!(
                "CHECK10 asks, {how}: {} {:?}",
                asks.prefix,
                on.asked_to_delete()
            );
            let (files, _) = acts_on(&key(on, KeyCode::Char('y')));
            assert!(!files.contains(&z), "{how}: {files:?}");
        });
    }
}

/// `d`, then the file under the cursor goes by itself, then `d`, the deletes
/// not asking.
#[test]
fn the_second_d_is_for_the_file_the_first_was_typed_on() {
    let mut wrong = Vec::new();
    for how in [Change::Vanishes, Change::Appears] {
        with_loop(|on| {
            let m = set_up(on, false, false, false);
            on.app.state.active_project_mut().config.delete.confirm = false;
            on.keys("d");
            change(on, how, &m);
            let (files, _) = acts_on(&key(on, KeyCode::Char('d')));
            eprintln!("CHECK10 d d, {how:?}: {files:?} {:?}", on.said());
            assert_eq!(files.is_empty(), !on.said().contains("removing"), "{how:?}");
            if !(files.is_empty() || files == [m]) {
                wrong.push(format!("{how:?}: {files:?}"));
            }
        });
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// A tracked file above the cursor goes: its row goes with the refresh and
/// comes back struck through with git's word. The cursor stays on its file.
#[test]
fn gits_word_on_a_removed_file_leaves_the_cursor_on_its_file() {
    use crate::git::test_support::run_git;
    with_loop(|on| {
        let here = on.here.clone();
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(here.join(name), "text\n").unwrap();
        }
        run_git(&here, &["init", "-q"]);
        run_git(&here, &["add", "-A"]);
        run_git(&here, &["commit", "-q", "-m", "first"]);
        on.app.wire_git_worker();
        on.app.state.update_repo_root(Side::Left, &here);
        let walk = |on: &mut Loop| {
            on.app
                .state
                .cur_mut()
                .git_cache
                .pending_git_requests
                .clear();
            on.app.state.cur_mut().git_cache.git_poll_cache = None;
            on.app.state.cur_mut().git_cache.git_status_cache = None;
            on.app.look_at_git();
            let asked = std::mem::take(&mut on.app.state.cur_mut().git_cache.pending_git_requests);
            for req in asked {
                if let Some(result) = crate::app::git_state::answer(req) {
                    on.app.apply_git_worker_result(result);
                }
            }
        };
        on.app.state.refresh_listing();
        walk(on);
        let c = here.join("c.txt");
        on.on(&c);
        std::fs::remove_file(here.join("a.txt")).unwrap();
        on.app.state.refresh_listing();
        let at = |on: &Loop| {
            let col = on.app.state.cur();
            col.rows[col.cursor.index].path.clone()
        };
        assert_eq!(at(on), c, "premise: a refresh keeps the cursor on its file");
        walk(on);
        let ghosts = on.app.state.cur().rows.iter().filter(|r| r.deleted).count();
        assert_eq!(ghosts, 1, "premise: the ghost is listed");
        assert_eq!(at(on), c);
    });
}

/// Agents with every read they may have out, in both columns, leave the user
/// theirs, and each agent past the bound is answered at once.
#[test]
fn many_slow_agents_leave_the_user_every_way_to_a_folder() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        let mut refused = 0;
        for n in 0..60 {
            let file = on.sub.join(format!("f{n:02}.txt"));
            std::fs::write(&file, "").unwrap();
            let command = if n % 2 == 0 {
                navigate(&file)
            } else {
                worktree(&on.sub)
            };
            let answer = serve(on, command, None);
            on.pass();
            if let Ok(McpResponse::Error { message }) = answer.try_recv() {
                refused += usize::from(message.contains("haven't answered"));
            }
        }
        let out = on.app.runtime.listing_refresh.out.len();
        eprintln!("CHECK10 reads out {out}, refused {refused}");
        assert!(out <= 16, "{out}");
        let other = on.other();
        on.keys(&format!(":cd {}\n", other.display()));
        crate::patience::until("the user's folder", Duration::from_millis(1), || {
            on.pass();
            on.dir() == other || on.said().contains("haven't answered")
        });
        assert_eq!(on.dir(), other, "{:?}", on.said());
        slow.let_go();
    });
}
