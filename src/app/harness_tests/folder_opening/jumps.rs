//! Every other way to a folder opens it off the loop too (#60): `J` and its
//! history, harpoon, `gf`, the pickers, column `b`, a script and an agent.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use super::*;
use crate::app::state::{Focus, ProjectId, Side};
use crate::lua::LuaRequest;
use crate::mcp_cmd::{McpCommand, McpRequest, McpResponse};

/// Ask for a folder `ask`'s way and type `dd` before it has answered. The loop
/// stays free, the column goes there once it answers, and `dd` is about the
/// file there.
fn leaves_the_loop_free(ask: impl FnOnce(&mut Loop, &Path)) {
    with_loop(|on| {
        let other = on.other();
        let slow = ReadWatch::holding(&other);
        ask(on, &other);
        slow.until_held();
        on.keys("dd");
        assert_eq!(on.asked_to_delete(), None, "before the folder has answered");

        slow.let_go();
        land_all(on);
        assert_eq!(on.dir(), other, "{:?}", on.said());
        assert_eq!(slow.reads_on_this_thread(), 0);
        assert_eq!(on.asked_to_delete(), Some(&[other.join("o.txt")][..]));
    });
}

pub(super) fn land_all(on: &mut Loop) {
    while on.app.state.a_folder_is_opening() {
        on.land();
    }
}

/// [`land_all`], with the split's file.
pub(super) fn land_all_and_split(on: &mut Loop) {
    while on.app.state.a_folder_is_opening() || on.app.view.project().beside.is_some() {
        on.land();
    }
}

/// What the loop does with an agent's call, and where its answer comes.
pub(super) fn serve(
    on: &mut Loop,
    command: McpCommand,
    project: Option<ProjectId>,
) -> Receiver<McpResponse> {
    let (reply, answer) = channel();
    on.app.route_mcp_request(McpRequest {
        command,
        reply,
        project,
        pane_id: None,
        conn: None,
    });
    on.settle();
    answer
}

pub(super) fn navigate(path: &Path) -> McpCommand {
    let path = path.display().to_string();
    McpCommand::NavigateTo { path }
}

pub(super) fn open_in_b(path: &Path) -> McpCommand {
    let path = path.display().to_string();
    McpCommand::OpenWorktree { path }
}

/// `^s n`, with home at `to`.
pub(super) fn open_b(on: &mut Loop, to: &Path) {
    on.app.state.active_project_mut().home = Some(to.to_path_buf());
    on.ctrl('s');
    on.keys("n");
}

#[test]
fn j_to_a_folder() {
    leaves_the_loop_free(|on, to| on.keys(&format!("J{}\n", to.display())));
}

#[test]
fn j_to_a_file() {
    leaves_the_loop_free(|on, to| on.keys(&format!("J{}/o.txt\n", to.display())));
}

#[test]
fn the_jump_history() {
    leaves_the_loop_free(|on, to| {
        on.app.state.jump_history.push(&to.display().to_string());
        on.keys("J");
        on.press(KeyCode::Esc);
        on.keys(" ");
        assert!(on.app.view.pending_jump_history.is_some(), "premise");
        on.app.snapshot_pane_routing();
        on.keys("\n");
    });
}

#[test]
fn a_binding_that_jumps() {
    leaves_the_loop_free(|on, to| {
        let bound = crate::keymap::BoundAction::Jump(to.display().to_string());
        let effects = on.app.apply_user(&bound).unwrap();
        on.run(effects);
    });
}

#[test]
fn a_harpoon_slot() {
    leaves_the_loop_free(|on, to| {
        let mut list = crate::state::Harpoon::load(&on.here);
        list.append(to.join("o.txt"));
        on.app.state.cur_mut().harpoon = Some(list);
        let effects = on.app.harpoon_jump(1);
        on.run(effects);
    });
}

#[test]
fn a_path_the_pane_printed() {
    leaves_the_loop_free(|on, to| {
        let printed = format!("error: --> {}/o.txt:1", to.display());
        let here = on.here.clone();
        on.app.goto_file_navigate(vec![printed], here, false);
    });
}

#[test]
fn a_quick_select_open() {
    leaves_the_loop_free(|on, to| {
        let printed = to.join("o.txt").display().to_string();
        on.app.jump_to_pane_path(&printed);
    });
}

#[test]
fn the_find_picker() {
    leaves_the_loop_free(|on, to| {
        on.app.runtime.find_picker = Some(crate::app::find_picker::FindPicker {
            candidates: vec!["o.txt".into()],
            root: to.to_path_buf(),
            query: String::new(),
            filtered: vec!["o.txt".into()],
            selected: 0,
            limit: 200,
            walk_rx: None,
            walk_complete: true,
            passed: crate::fs::Tally::default(),
            there: None,
            top: crate::fs::finder::TopK::default(),
        });
        on.keys("\n");
    });
}

#[test]
fn the_worktree_picker() {
    leaves_the_loop_free(|on, to| {
        on.app.open_test_worktrees(&[to]);
        on.app.snapshot_pane_routing();
        on.keys("\n");
        on.app.snapshot_pane_routing();
    });
}

#[test]
fn column_b() {
    leaves_the_loop_free(|on, to| {
        open_b(on, to);
        assert_eq!(on.app.state.focused_side(), Side::Right, "premise: `b`");
    });
}

#[test]
fn a_script_that_navigates() {
    leaves_the_loop_free(|on, to| {
        let navigate = LuaRequest::Navigate(to.display().to_string());
        let effects = on.app.apply_lua_requests(vec![navigate]);
        on.run(effects);
    });
}

/// An agent's folder leaves the loop free too. The keys stay with the rows the
/// user sees until it lands (`super::agents`).
#[test]
fn an_agent_that_navigates_or_opens_column_b() {
    for command in [navigate, open_in_b] {
        with_loop(|on| {
            let other = on.other();
            let slow = ReadWatch::holding(&other);
            serve(on, command(&other), None);
            slow.until_held();
            on.keys("G");
            assert_eq!(on.dir(), on.here);
            assert_eq!(on.app.state.cur().cursor.index, 2, "the list answers");
            slow.let_go();
            land_all(on);
            assert_eq!(on.dir(), other, "{:?}", on.said());
            assert_eq!(slow.reads_on_this_thread(), 0);
        });
    }
}

/// `navigate_to` is answered once the folder has landed, with where the column
/// is then, or once it has failed, with why.
#[test]
fn an_agent_is_answered_when_the_folder_has_landed_or_failed() {
    with_loop(|on| {
        let slow = ReadWatch::holding(&on.sub);
        let answer = serve(on, navigate(&on.sub.join("later.txt")), None);
        slow.until_held();
        assert_eq!(answer.try_recv().unwrap_err(), TryRecvError::Empty);
        slow.let_go();
        land_all(on);
        let McpResponse::Ok { message } = answer.try_recv().expect("an answer") else {
            panic!("it opened");
        };
        let context: serde_json::Value = serde_json::from_str(&message).unwrap();
        assert_eq!(context["cwd"], on.sub.display().to_string());
        assert_eq!(context["cursor_file"], "later.txt");

        let answer = serve(on, navigate(&on.sub.join("nowhere")), None);
        land_all(on);
        let McpResponse::Error { message } = answer.try_recv().expect("an answer") else {
            panic!("it isn't there");
        };
        assert!(message.contains("nowhere"), "{message}");
        assert_eq!(on.dir(), on.sub);
    });
}

/// `open_worktree` is answered once `b` shows the folder, and a `b` that can't
/// open leaves the columns as they were.
#[test]
fn an_agent_is_answered_when_column_b_has_opened_or_failed() {
    with_loop(|on| {
        let other = on.other();
        let answer = serve(on, open_in_b(&on.here.join("nowhere")), None);
        land_all(on);
        let McpResponse::Error { message } = answer.try_recv().expect("an answer") else {
            panic!("it isn't there");
        };
        assert!(message.contains("nowhere"), "{message}");
        assert!(on.app.state.active_project().right.is_none());
        assert!(on.app.state.active_project().vsplit.is_none());

        let slow = ReadWatch::holding(&other);
        let answer = serve(on, open_in_b(&other), None);
        slow.until_held();
        assert_eq!(answer.try_recv().unwrap_err(), TryRecvError::Empty);
        slow.let_go();
        land_all(on);
        let answer = answer.try_recv().expect("an answer");
        assert!(matches!(answer, McpResponse::Ok { .. }), "{answer:?}");
        assert_eq!(on.dir(), other);
        assert_eq!(on.app.state.cur().rows.len(), 1);
    });
}

/// Two moves at once: the last asked for wins, whichever read ends last. The
/// other's agent is told that it didn't get there, and the user nothing.
#[test]
fn the_last_of_two_moves_wins_and_the_other_is_told() {
    with_loop(|on| {
        let other = on.other();
        let (first, last) = (ReadWatch::holding(&on.sub), ReadWatch::holding(&other));
        let answer = serve(on, navigate(&on.sub), None);
        on.run(vec![Effect::ChangeDir {
            path: other.clone(),
            focus: None,
            on_ok: Some("there".into()),
            err_prefix: "chdir",
        }]);
        last.let_go();
        on.land();
        assert_eq!(on.dir(), other);
        assert_eq!(on.said(), "there");
        first.let_go();
        on.land();
        assert_eq!(on.dir(), other, "the older read landed late");
        assert_eq!(on.said(), "there");
        let answer = answer.try_recv().expect("an answer");
        assert!(matches!(answer, McpResponse::Error { .. }), "{answer:?}");
    });
}

/// `Esc` gives up an agent's folder as it does the user's, and a project that
/// closes ends what it was opening: either way the agent hears.
#[test]
fn an_agent_hears_when_its_folder_is_given_up() {
    for closes in [false, true] {
        with_loop(|on| {
            let _slow = ReadWatch::holding(&on.sub);
            let answer = serve(on, navigate(&on.sub), None);
            if closes {
                let other = on.other();
                let x = on.app.state.active;
                let y = on.app.add_test_project(&other);
                on.app.make_active(y);
                on.app.remove_test_project(x);
                on.settle();
            } else {
                on.press(KeyCode::Esc);
            }
            let answer = answer.try_recv().expect("an answer");
            assert!(matches!(answer, McpResponse::Error { .. }), "{answer:?}");
        });
    }
}

/// An agent in a project out of view is answered too, and the user's view,
/// flash and `J` list are left alone.
#[test]
fn an_agent_out_of_view_navigates_its_own_project() {
    with_loop(|on| {
        let other = on.other();
        let deep = other.join("0deep");
        std::fs::create_dir(&deep).unwrap();
        let y = on.app.add_test_project(&other);
        on.app.state.flash_info("the user's");
        let slow = ReadWatch::holding(&deep);
        let answer = serve(on, navigate(&deep), Some(y));
        slow.until_held();
        slow.let_go();
        land_all(on);
        let answer = answer.try_recv().expect("an answer");
        assert!(matches!(answer, McpResponse::Ok { .. }), "{answer:?}");
        assert_eq!(on.app.state.project(y).unwrap().left.listing.dir, deep);
        assert_eq!(on.dir(), on.here);
        assert_eq!(on.said(), "the user's");
        assert_eq!(on.app.state.frecency.search("0deep"), Vec::<PathBuf>::new());
        assert_eq!(slow.reads_on_this_thread(), 0);
    });
}

/// `gf` that finds no path leaves the user in the pane they pressed it in, and
/// runs nothing they typed after it.
#[test]
fn a_jump_from_the_pane_that_finds_nothing_goes_back_to_it() {
    with_loop(|on| {
        let here = on.here.clone();
        assert!(on.app.open_landed_tab_in("cat", &here), "premise: a tab");
        on.app.state.active_project_mut().focus = Focus::Pane;
        let lines = vec!["nothing here".to_owned()];
        on.app.goto_file_navigate(lines, here.clone(), false);
        on.app.snapshot_pane_routing();
        if on.app.state.a_folder_is_opening() {
            on.keys("dd");
        }
        land_all(on);
        assert!(on.app.state.pane_focused());
        assert!(on.said().contains("no path"), "{:?}", on.said());
        assert_eq!(on.asked_to_delete(), None);

        // One that finds a file goes to the list.
        let lines = vec!["see sub/later.txt".to_owned()];
        on.app.goto_file_navigate(lines, here, false);
        land_all(on);
        assert!(!on.app.state.pane_focused());
        assert_eq!(on.dir(), on.sub);
    });
}

/// `gf` to a file in the folder the column is in moves the cursor alone: the
/// picks stay.
#[test]
fn a_path_in_the_same_folder_keeps_the_picks() {
    with_loop(|on| {
        let (here, z) = (on.here.clone(), on.here.join("z.txt"));
        on.app.state.cur_mut().picks.insert(&z);
        let lines = vec!["see z.txt:7".to_owned()];
        on.app.goto_file_navigate(lines, here, false);
        land_all(on);
        let col = on.app.state.cur();
        assert_eq!(col.rows[col.cursor.index].path, z);
        assert_eq!(col.picks.iter().count(), 1);
        assert_eq!(on.said(), "z.txt:7");
    });
}

/// `gF` opens the file at its line once its folder has, and the keys typed
/// after it are for the pager.
#[test]
fn a_line_the_pane_printed_opens_once_its_folder_has() {
    with_loop(|on| {
        let (sub, here) = (on.sub.clone(), on.here.clone());
        std::fs::write(sub.join("long.txt"), "line\n".repeat(500)).unwrap();
        let slow = ReadWatch::holding(&sub);
        let lines = vec!["see sub/long.txt:90".to_owned()];
        on.app.goto_file_navigate(lines, here, true);
        slow.until_held();
        assert!(on.app.view.project().pager.is_none());
        on.keys("j");
        slow.let_go();
        land_all(on);
        let pager = on.app.view.project().pager.as_ref().expect("a pager");
        assert_eq!(pager.scroll, 90, "line 90, then `j`");
        assert_eq!(on.dir(), sub);
    });
}

/// `Esc`, or a folder that isn't there, puts back what column `b` was opened
/// over: a preview, or another `b`.
#[test]
fn a_column_b_that_never_opens_puts_back_what_was_there() {
    for gives_up in [false, true] {
        with_loop(|on| {
            let (other, z) = (on.other(), on.here.join("z.txt"));
            let try_b = |on: &mut Loop| {
                let slow = gives_up.then(|| ReadWatch::holding(&other));
                if gives_up {
                    open_b(on, &other);
                    on.press(KeyCode::Esc);
                } else {
                    open_b(on, &other.join("nowhere"));
                }
                land_all(on);
                drop(slow);
            };
            on.on(&z);
            on.ctrl('s');
            on.keys("|");
            on.land();
            assert!(on.app.view.project().right_pager.is_some(), "premise");
            let shape = on.app.state.active_project().vsplit;
            try_b(on);
            assert!(on.app.state.active_project().right.is_none());
            assert!(on.app.view.project().right_pager.is_some());
            assert_eq!(on.app.state.active_project().vsplit, shape);

            let sub = on.sub.clone();
            open_b(on, &sub);
            land_all(on);
            assert_eq!(on.dir(), sub, "premise: `b` is open");
            try_b(on);
            assert_eq!(on.dir(), sub);
            assert_eq!(on.app.state.focused_side(), Side::Right);
            assert_eq!(on.app.state.cur().rows.len(), 2);
        });
    }
}

/// A preview still being read when `b` opens over it is whole once `b` is given
/// up.
#[test]
fn a_preview_that_loads_under_a_column_b_is_whole_when_it_is_put_back() {
    with_loop(|on| {
        const LINES: usize = 20_000;
        let (other, z) = (on.other(), on.here.join("z.txt"));
        std::fs::write(&z, "a line of a long file\n".repeat(LINES)).unwrap();
        on.on(&z);
        let file = ReadWatch::holding(&z);
        on.ctrl('s');
        on.keys("|");
        file.until_held();
        let folder = ReadWatch::holding(&other);
        open_b(on, &other);
        assert!(on.app.view.project().right_pager.is_none(), "premise");
        file.let_go();
        crate::patience::until("the file to be in", Duration::from_millis(1), || {
            on.pass();
            let its_view = on.app.view.project().beside.is_none();
            its_view && on.app.runtime.project().file_loads.is_empty()
        });
        on.press(KeyCode::Esc);
        land_all(on);
        drop(folder);
        let view = on.app.view.project().right_pager.as_ref();
        let view = view.expect("the preview is back");
        assert_eq!(view.lines.len(), LINES);
        assert!(view.loading.is_none() && !view.streaming);
    });
}

/// A project nobody has looked at yet has no rows: what is typed as the user
/// comes to it is for the folder it shows.
#[test]
fn keys_typed_on_the_way_to_a_new_project_are_for_its_folder() {
    leaves_the_loop_free(|on, to| on.app.open_project_now(to));
}

/// The folder a column shows is removed, and home is slow. The loop goes on,
/// the column goes home once it answers, and no key typed at the rows of the
/// folder that has gone is run there.
#[test]
fn a_column_whose_folder_has_gone_is_sent_home_off_the_loop() {
    with_loop(|on| {
        let start = on.ctx.last_refresh;
        let (sub, other) = (on.sub.clone(), on.other());
        on.keys("\n");
        on.land();
        assert_eq!(on.dir(), sub, "premise");
        on.app.state.active_project_mut().home = Some(other.clone());
        let slow = ReadWatch::holding(&other);
        std::fs::remove_dir_all(&sub).unwrap();
        on.ctx
            .fs_pending
            .push(notify::Event::new(notify::EventKind::Any).add_path(sub));
        super::meanwhile::refresh_until(on, start, 0..6, |on| on.app.state.a_folder_is_opening());
        slow.until_held();
        on.keys("dd");
        slow.let_go();
        land_all(on);
        assert_eq!(on.dir(), other);
        assert_eq!(on.asked_to_delete(), None);
        assert!(on.said().contains("directory not found"), "{:?}", on.said());
        assert_eq!(slow.reads_on_this_thread(), 0);
    });
}

/// A listing read on the loop, after a `mkdir` say, sends a column whose
/// folder has gone home too, whichever column it is.
#[test]
fn a_refresh_sends_the_other_column_home() {
    with_loop(|on| {
        let (sub, other) = (on.sub.clone(), on.other());
        open_b(on, &sub);
        land_all(on);
        on.ctrl('a');
        on.keys("a");
        assert_eq!(on.app.state.focused_side(), Side::Left, "premise");
        on.app.state.active_project_mut().home = Some(other.clone());
        let home = ReadWatch::counting(&other);
        std::fs::remove_dir_all(&sub).unwrap();
        on.app.state.refresh_listing();
        on.settle();
        while on.app.state.col(Side::Right).listing.dir != other {
            on.land();
        }
        assert_eq!(on.app.state.col(Side::Right).rows.len(), 1);
        assert_eq!(on.dir(), on.here);
        assert_eq!(home.reads_on_this_thread(), 0);
    });
}

/// A saved column `b` whose folder has gone leaves no split, and one whose
/// folder is slow holds nothing up.
#[test]
fn a_restored_column_b_is_read_off_the_loop() {
    let saved = |dir: PathBuf| crate::state::sessions::SavedVsplit {
        width_pct: 42,
        full_height: false,
        focus_right: false,
        preview_path: None,
        right_cwd: Some(dir),
        right_column: None,
    };
    with_loop(|on| {
        let other = on.other();
        on.app.restore_vsplit(&saved(other.join("nowhere")), false);
        land_all(on);
        assert!(on.app.state.active_project().right.is_none());
        assert!(on.app.state.active_project().vsplit.is_none());

        let slow = ReadWatch::holding(&other);
        on.app.restore_vsplit(&saved(other.clone()), false);
        slow.until_held();
        assert_eq!(on.app.state.focused_side(), Side::Left);
        on.keys("G");
        assert_eq!(on.app.state.cur().cursor.index, 2, "`a` answers");
        slow.let_go();
        land_all(on);
        let shape = on.app.state.active_project().vsplit.expect("a split");
        assert_eq!((shape.width_pct, shape.focus), (42, Side::Left));
        assert_eq!(on.app.state.col(Side::Right).listing.dir, other);
        assert_eq!(on.app.state.col(Side::Right).rows.len(), 1);
    });
}
