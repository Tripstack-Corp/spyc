//! A script acts on what the user saw as they started it, though an agent
//! changed the list before it ended, and a chord half typed ends as an agent
//! changes what it would act on (#60).

use std::os::unix::fs::PermissionsExt as _;

use super::jumps::{land_all, open_b, serve};
use super::*;
use crate::app::file_ops::FileOp;
use crate::app::state::Side;
use crate::app::{Message, Wake};
use crate::mcp_cmd::McpCommand;

/// Run `test` with `init.lua` holding `init`, a `y.txt` beside `z.txt` and the
/// cursor on `z.txt`.
fn with_script(init: &str, test: impl FnOnce(&mut Loop)) {
    with_loop(|on| {
        std::fs::write(on.here.join("y.txt"), "").unwrap();
        on.app.state.refresh_listing();
        let (tx, _rx) = std::sync::mpsc::channel();
        on.app.runtime.pane_wake_tx = Some(tx.clone());
        on.app.runtime.lua = Some(crate::lua::LuaWorker::spawn(move || {
            let _ = tx.send(Message::Wake(Wake::Lua));
        }));
        let config = on.here.parent().unwrap().join("config");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("init.lua"), init).unwrap();
        crate::state::with_config_root(&config, || on.app.load_init_lua());
        ended(on);
        let z = on.here.join("z.txt");
        on.on(&z);
        test(on);
    });
}

/// Wait for the script to end, and do what it asked for.
fn ended(on: &mut Loop) {
    crate::patience::until("the script", Duration::from_millis(1), || {
        on.pass();
        on.app.runtime.lua_inflight.is_none()
    });
}

/// An agent picks `y.txt`.
fn pick_y(on: &mut Loop) {
    let patterns = vec!["y.txt".into()];
    serve(on, McpCommand::PickFiles { patterns }, None);
    assert!(!on.app.state.cur().picks.is_empty(), "premise");
}

fn is_executable(on: &Loop, name: &str) -> bool {
    let of = std::fs::metadata(on.here.join(name)).unwrap();
    of.permissions().mode() & 0o100 != 0
}

const CHMOD: &str = "spyc.command('mine', function() spyc.cmd('chmod') end)";

#[test]
fn a_script_acts_on_the_file_it_was_started_on() {
    with_script(CHMOD, |on| {
        on.keys(":mine\n");
        pick_y(on);
        ended(on);
        assert!(!is_executable(on, "y.txt"), "{:?}", on.said());
        assert!(is_executable(on, "z.txt"), "{:?}", on.said());
    });
}

/// The user goes to `b` as the script runs. The row it opens is `b`'s, and so
/// is the column that moves.
#[test]
fn a_script_opens_a_folder_in_the_column_with_the_keyboard() {
    let init = "spyc.command('mine', function() spyc.action('enter_or_display') end)";
    with_script(init, |on| {
        let (here, root) = (on.here.clone(), on.here.parent().unwrap().to_path_buf());
        open_b(on, &root);
        land_all(on);
        on.ctrl('a');
        on.keys("a:mine\n");
        on.ctrl('a');
        on.keys("b");
        assert_eq!(on.dir(), root, "premise");
        assert!(on.app.runtime.lua_inflight.is_some(), "premise");
        ended(on);
        land_all(on);
        let left = &on.app.state.col(Side::Left).listing.dir;
        assert_eq!(*left, here, "{:?}", on.said());
        assert_eq!(on.dir().parent(), Some(root.as_path()), "{:?}", on.said());
    });
}

/// The script reads the list, so it isn't started on another than the user
/// typed its name over.
#[test]
fn a_scripts_command_is_not_run_on_a_list_changed_since() {
    with_script(CHMOD, |on| {
        on.keys(":mine");
        pick_y(on);
        on.keys("\n");
        ended(on);
        assert!(!is_executable(on, "y.txt"), "{:?}", on.said());
        assert!(on.said().contains("mine"), "{:?}", on.said());
    });
}

#[test]
fn a_prompt_a_script_opens_is_on_what_was_there_then() {
    let init = "spyc.command('mine', function() spyc.action('move_prompt') end)";
    with_script(init, |on| {
        on.keys(":mine\n");
        ended(on);
        pick_y(on);
        on.keys("/nowhere/to");
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::empty());
        let effects = on.app.handle_input(Event::Key(enter)).unwrap();
        let [Effect::FileOp(FileOp::Move { paths, .. })] = &effects[..] else {
            panic!("{effects:?}, {:?}", on.said());
        };
        assert_eq!(*paths, [on.here.join("z.txt")]);
    });
}

/// With no question asked, the second `d` would take what the agent picked.
#[test]
fn a_d_typed_before_an_agents_picks_removes_none_of_them() {
    let y = McpCommand::PickFiles {
        patterns: vec!["y.txt".into()],
    };
    let filter = McpCommand::SetFilter {
        pattern: Some("y*".into()),
    };
    for command in [y, filter] {
        with_script("", |on| {
            on.app.state.active_project_mut().config.delete.confirm = false;
            on.keys("d");
            serve(on, command, None);
            let d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::empty());
            let effects = on.app.handle_input(Event::Key(d)).unwrap();
            assert!(effects.is_empty(), "{effects:?}");
        });
    }
}

/// What follows is about what the pattern would have picked, not `y.txt`, picked before.
#[test]
fn a_script_ends_at_a_pattern_that_isnt_valid() {
    let init = "spyc.command('mine', function()
        spyc.pick('z*', '[')
        spyc.cmd('chmod')
        spyc.notify('all done')
    end)";
    with_script(init, |on| {
        pick_y(on);
        on.keys(":mine\n");
        ended(on);
        assert!(!is_executable(on, "y.txt"), "{:?}", on.said());
        let said = on.said();
        assert!(
            said.contains('[') && said.contains("wasn't done"),
            "{said:?}"
        );
        let picks = on.app.state.cur().picks.sorted();
        assert_eq!(picks, [on.here.join("y.txt")]);
    });
}

/// The one it asks for in the folder it opens, too.
#[test]
fn a_script_ends_at_a_pattern_that_isnt_valid_in_a_folder_it_opened() {
    let init = "spyc.command('mine', function()
        spyc.navigate(spyc.cwd() .. '/sub')
        spyc.pick('[')
        spyc.cmd('chmod')
    end)";
    with_script(init, |on| {
        on.keys(":mine\n");
        ended(on);
        land_all(on);
        assert_eq!(on.dir(), on.sub, "premise: {:?}", on.said());
        assert!(!is_executable(on, "sub/inner.txt"), "{:?}", on.said());
    });
}

/// Where the program that `mine` starts runs, the user having gone to `other` since. As the
/// executor has it: `None` is the folder the column is in by then.
fn shells_folder(init: &str, check: impl FnOnce(&Loop, Option<PathBuf>)) {
    with_script(init, |on| {
        on.keys(":mine\n");
        let other = on.other();
        on.app.state.chdir(&other).unwrap();
        let mut asked = Vec::new();
        crate::patience::until("the script", Duration::from_millis(1), || {
            asked.extend(on.app.handle_lua_done().1);
            on.app.runtime.lua_inflight.is_none()
        });
        let shell = asked.into_iter().find_map(|effect| match effect {
            Effect::ForegroundExec { cwd, .. } => Some(cwd),
            _ => None,
        });
        check(on, shell.expect("a shell"));
    });
}

#[test]
fn a_scripts_shell_opens_where_the_script_started() {
    let init = "spyc.command('mine', function() spyc.action('start_shell') end)";
    shells_folder(init, |on, folder| {
        assert_eq!(on.dir(), on.other(), "premise");
        assert_eq!(folder.as_deref(), Some(&*on.here));
    });
}

/// It waits for the folder, and is for that one.
#[test]
fn a_scripts_shell_after_a_cd_opens_where_that_went() {
    let init = "spyc.command('mine', function()
        spyc.cmd('cd sub')
        spyc.action('start_shell')
    end)";
    shells_folder(init, |_, folder| assert_eq!(folder, None));
}
