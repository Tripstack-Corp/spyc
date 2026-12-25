//! What a user is to see as a folder opens off the loop (#60): keys typed ahead
//! do what the same keys do typed one by one once the folder shows, and what
//! happened meanwhile is neither lost nor undone.

use super::*;
use crate::app::Mode;
use crate::app::file_ops::{FileOp, FileOutcome, run_file_op};
use crate::app::state::folder::{After, DROPPED, FolderRead, Want};
use crate::app::state::{Side, ZoomTarget};
use crate::mcp_cmd::{McpCommand, McpResponse};

/// Do what a worker does with `op`, here, up to the landing.
pub(super) fn read_now(op: FileOp) -> (u64, Result<FolderRead, String>) {
    match run_file_op(op) {
        FileOutcome::FolderOpened { number, read } => (number, read),
        _ => panic!("a folder read"),
    }
}

pub(super) fn lists(on: &Loop, name: &str) -> bool {
    let rows = &on.app.state.cur().rows;
    rows.iter().any(|row| row.display.contains(name))
}

pub(super) fn opens(path: PathBuf) -> Want {
    Want {
        path,
        focus: None,
        on_ok: None,
        err_prefix: "chdir",
        after: After::Stay,
    }
}

/// What a run of keys leaves behind it.
#[derive(Debug, PartialEq)]
struct Left {
    row: String,
    asked: Option<Vec<std::ffi::OsString>>,
    said: String,
    prompting: bool,
    pager_at: Option<usize>,
}

/// What `keys` leave, typed after an `Enter` in the list `set_up` leaves:
/// before the folder or file opens, or once it is drawn. `↓` and `↑` stand for
/// `PageDown` and `PageUp`.
fn left_by(set_up: fn(&mut Loop), keys: &str, ahead: bool) -> Left {
    let mut left = None;
    with_loop(|on| {
        for n in 0..400 {
            let long = "x".repeat(n % 7);
            std::fs::write(on.sub.join(format!("file-{n:03}{long}.txt")), "").unwrap();
        }
        std::fs::write(on.sub.join("inner.txt"), "line\n".repeat(500)).unwrap();
        set_up(on);
        on.app.snapshot_pane_routing();
        drawn(&mut on.app);
        on.keys("\n");
        if !ahead {
            on.land();
            drawn(&mut on.app);
        }
        for key in keys.chars() {
            on.press(match key {
                '\n' => KeyCode::Enter,
                '↓' => KeyCode::PageDown,
                '↑' => KeyCode::PageUp,
                c => KeyCode::Char(c),
            });
            // As the loop does after each key it takes from the terminal.
            drawn(&mut on.app);
        }
        if ahead {
            on.land();
        }
        drawn(&mut on.app);
        let names = |files: &[PathBuf]| {
            let names = files.iter().filter_map(|file| file.file_name());
            names.map(std::ffi::OsStr::to_owned).collect()
        };
        let col = on.app.state.cur();
        left = Some(Left {
            row: col.rows[col.cursor.index].display.clone(),
            asked: on.asked_to_delete().map(names),
            said: on.said().to_owned(),
            prompting: matches!(on.app.state.mode, Mode::Prompting(_)),
            pager_at: on.app.view.project().pager.as_ref().map(|p| p.scroll),
        });
    });
    left.unwrap()
}

#[track_caller]
fn same_either_way(set_up: fn(&mut Loop), keys: &str) -> Left {
    let after = left_by(set_up, keys, false);
    assert_eq!(left_by(set_up, keys, true), after, "{keys:?}");
    after
}

/// `Enter`, `PageDown`, `dd`: the file asked about is on the second page.
#[test]
fn a_delete_after_a_page_down_typed_ahead_names_the_same_file() {
    let left = same_either_way(|_| (), "↓dd");
    assert!(left.asked.is_some(), "premise: {left:?}");
    assert!(!left.row.contains("file-000"), "premise: more than a page");
}

#[test]
fn moves_typed_ahead_land_where_they_would_have() {
    for keys in ["↓", "↓↓", "↑", "↓↓↑", "G", "lj", "lgg", "↓ljdd"] {
        same_either_way(|_| (), keys);
    }
}

/// Each column has its own pages, by its own width.
#[test]
fn pages_typed_ahead_are_the_focused_columns() {
    fn split(on: &mut Loop, side: Side) {
        let (here, sub) = (on.here.clone(), on.sub.clone());
        on.app.open_second_commander_at(&here);
        let vsplit = on.app.state.active_project_mut().vsplit.as_mut().unwrap();
        (vsplit.width_pct, vsplit.focus) = (25, side);
        assert_eq!(on.app.state.focused_side(), side, "premise");
        on.on(&sub);
    }
    let wide = same_either_way(|on| split(on, Side::Left), "↓jdd");
    let narrow = same_either_way(|on| split(on, Side::Right), "↓jdd");
    assert_ne!(wide.row, narrow.row, "premise: pages of two sizes");
}

/// With a pane under the list, and with the list zoomed over it.
#[test]
fn pages_typed_ahead_fit_the_room_the_list_has() {
    fn over_a_pane(on: &mut Loop, zoom: ZoomTarget) {
        let here = on.here.clone();
        assert!(on.app.open_pane_tab_in("cat", &here), "premise: a tab");
        on.app.set_pane_focus(false);
        on.app.state.active_project_mut().pane.zoom = zoom;
    }
    let shared = same_either_way(|on| over_a_pane(on, ZoomTarget::None), "↓dd");
    let zoomed = same_either_way(|on| over_a_pane(on, ZoomTarget::TopList), "↓dd");
    assert_ne!(shared.row, zoomed.row, "premise: pages of two sizes");
}

/// A prompt among the keys: answered, refused, wider than its row, left open.
#[test]
fn prompts_typed_ahead_leave_the_pages_as_they_would_have() {
    let wide = format!(":{}\n↓dd", "nothing ".repeat(30));
    for keys in ["↓:sort reverse\n↓dd", "/file-2\n↓dd", "↓:sort", &wide] {
        same_either_way(|_| (), keys);
    }
}

/// Keys typed as a link to a long file opens move its pager by the pager's own
/// height.
#[cfg(unix)]
#[test]
fn pages_typed_ahead_of_a_file_are_its_pagers() {
    for keys in ["↓", "↓↓", "G", "G↑", ":490\n"] {
        let left = same_either_way(on_a_link_to_a_file, keys);
        assert!(left.pager_at > Some(0), "premise: {left:?}");
    }
}

/// A prompt the user opened with `^a` as the folder opened is theirs: it takes
/// none of the keys typed at the list.
#[test]
fn a_prompt_opened_meanwhile_takes_no_key_typed_at_the_list() {
    fn text(on: &Loop) -> String {
        match &on.app.state.mode {
            Mode::Prompting(prompt) => prompt.buffer.clone(),
            Mode::Normal => panic!("a prompt"),
        }
    }
    with_loop(|on| {
        let here = on.here.clone();
        assert!(on.app.open_pane_tab_in("cat", &here), "premise: a tab");
        on.app.set_pane_focus(false);
        on.app.snapshot_pane_routing();
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\ndd");
        on.ctrl('a');
        on.keys("r");
        let before = text(on);
        slow.let_go();
        on.land();
        assert_eq!(on.dir(), on.sub);
        assert_eq!(text(on), before);
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// A file made in the folder after its names were read, and before the read
/// ended, was heard, since the column's watch covers it.
#[test]
fn a_file_made_while_its_folder_opens_is_listed_in_the_end() {
    late_file_is_listed(false);
}

/// The same event, with the folder landed before the debounce runs out.
#[test]
fn a_file_made_just_before_its_folder_lands_is_listed() {
    late_file_is_listed(true);
}

fn late_file_is_listed(landed_first: bool) {
    with_loop(|on| {
        let start = on.ctx.last_refresh;
        let op = on.app.ask_for_folder(opens(on.sub.clone())).unwrap();
        let (number, read) = read_now(op);
        let late = on.sub.join("0late.txt");
        std::fs::write(&late, "").unwrap();
        on.ctx
            .fs_pending
            .push(notify::Event::new(notify::EventKind::Any).add_path(late));
        let mut read = Some(read);
        if landed_first {
            let then = on.app.land_folder(number, read.take().unwrap());
            on.run(then);
        }
        refresh_until(on, start, 0..5, |_| false);
        if let Some(read) = read {
            assert_eq!(on.dir(), on.here, "premise: not landed");
            let then = on.app.land_folder(number, read);
            on.run(then);
        }
        assert_eq!(on.dir(), on.sub);
        refresh_until(on, start, 5..15, |on| lists(on, "0late"));
        assert!(lists(on, "0late"), "{:?}", on.app.state.cur().listing);
    });
}

/// The event's refresh has gone out for the folder being left, and is still out
/// as the other lands: nothing is left to say that a file was made there.
#[test]
fn a_file_whose_refresh_is_still_out_as_its_folder_lands_is_listed() {
    with_loop(|on| {
        let start = on.ctx.last_refresh;
        let op = on.app.ask_for_folder(opens(on.sub.clone())).unwrap();
        let (number, read) = read_now(op);
        let late = on.sub.join("0late.txt");
        std::fs::write(&late, "").unwrap();
        on.ctx
            .fs_pending
            .push(notify::Event::new(notify::EventKind::Any).add_path(late));
        for second in 0..2 {
            let now = start + Duration::from_secs(second);
            on.app.ingest_fs_and_maybe_refresh(now, &mut on.ctx);
        }
        assert_eq!(on.ctx.last_event_at, None, "premise: the event is spent");
        let then = on.app.land_folder(number, read);
        on.run(then);
        refresh_until(on, start, 2..12, |on| lists(on, "0late"));
        assert!(lists(on, "0late"));
    });
}

/// Pass the loop once for each of `seconds` after `start`, so that each
/// debounce runs out and lands, until `done`.
pub(super) fn refresh_until(
    on: &mut Loop,
    start: std::time::Instant,
    seconds: std::ops::Range<u64>,
    done: fn(&Loop) -> bool,
) {
    for second in seconds {
        let now = start + Duration::from_secs(second);
        on.app.ingest_fs_and_maybe_refresh(now, &mut on.ctx);
        std::thread::sleep(Duration::from_millis(50));
        on.pass();
        if done(on) {
            return;
        }
    }
}

/// `:cd .` in a folder whose listing is refreshed while the read is out: the
/// older read isn't to put back what the newer one replaced.
#[test]
fn an_older_read_of_the_same_folder_does_not_undo_a_newer_one() {
    with_loop(|on| {
        let op = on.app.ask_for_folder(opens(on.here.clone())).unwrap();
        let (number, read) = read_now(op);
        std::fs::remove_file(on.here.join("z.txt")).unwrap();
        on.app.state.refresh_listing();
        assert!(!lists(on, "z.txt"), "premise");
        on.app.land_folder(number, read);
        assert!(!lists(on, "z.txt"));
    });
}

/// With no refresh meanwhile, `:cd .` shows what it read.
#[test]
fn opening_the_same_folder_shows_what_was_read() {
    with_loop(|on| {
        std::fs::write(on.here.join("new.txt"), "").unwrap();
        assert!(!lists(on, "new.txt"), "premise");
        on.keys(":cd .\n");
        on.land();
        assert!(lists(on, "new.txt"));
    });
}

/// An agent's picks and filter would be made in the folder being left and go
/// as the other lands, so it is told to ask again.
#[test]
fn an_agent_may_not_pick_or_filter_while_a_folder_opens() {
    with_loop(|on| {
        let asks = || {
            let pattern = "*.txt".to_owned();
            [
                McpCommand::SetFilter {
                    pattern: Some(pattern.clone()),
                },
                McpCommand::PickFiles {
                    patterns: vec![pattern],
                },
            ]
        };
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\n");
        for command in asks() {
            match on.app.execute_mcp_command(command) {
                McpResponse::Error { message } => {
                    assert!(message.contains("opening"), "{message}");
                }
                McpResponse::Ok { message } => panic!("{message}"),
            }
        }
        assert_eq!(on.app.state.cur().picks.iter().count(), 0);
        assert_eq!(on.app.state.cur().temp_filter, None);
        slow.let_go();
        on.land();
        for command in asks() {
            let told = on.app.execute_mcp_command(command);
            assert!(matches!(told, McpResponse::Ok { .. }));
        }
        assert_eq!(on.app.state.cur().picks.iter().count(), 2);
    });
}

/// `e` on a slow link, then on to the pane: the editor doesn't take the
/// terminal from what is typed there, and the user is told.
#[cfg(unix)]
#[test]
fn an_editor_does_not_take_the_terminal_from_the_pane() {
    let (stayed, _) = after_e_on_a_link(false);
    assert!(stayed, "premise: an editor, for a user still at the list");
    let (went, said) = after_e_on_a_link(true);
    assert!(!went);
    assert!(said.contains("1file"), "{said:?}");
}

/// Whether `e` on a link to a file starts an editor, and what is said, with
/// the user gone `to_the_pane` before the link's read lands.
#[cfg(unix)]
fn after_e_on_a_link(to_the_pane: bool) -> (bool, String) {
    let mut found = None;
    with_loop(|on| {
        on_a_link_to_a_file(on);
        let here = on.here.clone();
        assert!(on.app.open_pane_tab_in("cat", &here), "premise: a tab");
        on.app.set_pane_focus(false);
        on.app.snapshot_pane_routing();
        on.keys("e");
        if to_the_pane {
            on.ctrl('a');
            on.keys("j");
        }
        assert_eq!(on.app.state.pane_focused(), to_the_pane, "premise");
        let results = &mut on.app.runtime.file_results;
        crate::patience::until("the link's read", Duration::from_millis(1), || {
            !results.is_empty()
        });
        // Not run: it would start the editor.
        let (_, effects) = on.app.apply_file_outcomes();
        let starts = |effect: &Effect| matches!(effect, Effect::ForegroundExec { .. });
        found = Some((effects.iter().any(starts), on.said().to_owned()));
    });
    found.unwrap()
}

/// Both columns open a folder at once, each with a `dd` typed for it, and land
/// in the other order. Each `dd` asks once, about its own folder.
#[test]
fn two_columns_opening_at_once_keep_their_own_keys() {
    with_loop(|on| {
        let other = on.here.parent().unwrap().join("other");
        let deep = other.join("0deep");
        std::fs::create_dir(&deep).unwrap();
        std::fs::write(deep.join("x.txt"), "").unwrap();
        on.app.open_second_commander_at(&other);
        assert_eq!(on.app.state.focused_side(), Side::Right, "premise");
        on.on(&deep);
        on.ctrl('a');
        on.keys("a");
        assert_eq!(on.app.state.focused_side(), Side::Left, "premise: `^a a`");

        let (slow_a, slow_b) = (ReadWatch::holding(&on.sub), ReadWatch::holding(&deep));
        on.keys("\ndd");
        on.ctrl('a');
        on.keys("b");
        assert_eq!(on.app.state.focused_side(), Side::Right, "premise: `^a b`");
        on.app.view.focus_chord_completed = None;
        on.keys("\ndd");
        assert_eq!(on.asked_to_delete(), None);
        slow_b.let_go();
        on.land();
        assert_eq!(on.asked_to_delete(), Some(&[deep.join("x.txt")][..]));
        on.keys("n");
        assert_eq!(on.asked_to_delete(), None);
        on.ctrl('a');
        on.keys("a");
        assert_eq!(on.dir(), on.here);
        slow_a.let_go();
        on.land();
        assert_eq!(on.asked_to_delete(), Some(&[on.sub.join("inner.txt")][..]));
        on.keys("n");
        on.pass();
        assert_eq!(on.asked_to_delete(), None, "once");
    });
}

/// Away to another project and back before the folder lands: the keys are
/// still for it, and run once.
#[test]
fn keys_wait_through_a_trip_to_another_project() {
    with_loop(|on| {
        let other = on.here.parent().unwrap().join("other");
        let x = on.app.state.active;
        let y = on.app.add_test_project(&other);
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\ndd");
        on.app.make_active(y);
        on.pass();
        on.keys("j");
        on.app.make_active(x);
        on.pass();
        slow.let_go();
        on.land();
        assert_eq!(on.asked_to_delete(), Some(&[on.sub.join("inner.txt")][..]));
    });
}

/// The watch leaves a folder with its project, so what changed there while the
/// user was in another was not heard: the folder is read again.
#[test]
fn a_file_made_while_the_user_was_in_another_project_is_listed() {
    with_loop(|on| {
        let start = on.ctx.last_refresh;
        let other = on.here.parent().unwrap().join("other");
        let x = on.app.state.active;
        let y = on.app.add_test_project(&other);
        let op = on.app.ask_for_folder(opens(on.sub.clone())).unwrap();
        let (number, read) = read_now(op);
        on.app.make_active(y);
        refresh_until(on, start, 0..1, |_| false);
        std::fs::write(on.sub.join("0late.txt"), "").unwrap();
        on.app.make_active(x);
        let then = on.app.land_folder(number, read);
        on.run(then);
        assert_eq!(on.dir(), on.sub);
        refresh_until(on, start, 1..11, |on| lists(on, "0late"));
        assert!(lists(on, "0late"));
    });
}

/// Column `b` is closed as it opens a folder: nothing waits for it after.
#[test]
fn closing_column_b_ends_what_it_was_opening() {
    with_loop(|on| {
        let other = on.here.parent().unwrap().join("other");
        let deep = other.join("0deep");
        std::fs::create_dir(&deep).unwrap();
        on.app.open_second_commander_at(&other);
        on.on(&deep);
        let slow = ReadWatch::holding(&deep);
        on.keys("\ndd");
        assert!(on.app.state.close_second());
        assert!(!on.app.state.a_folder_is_opening());
        on.on(&on.sub.clone());
        on.keys("k");
        slow.let_go();
        on.land();
        assert_eq!(on.dir(), on.here);
        assert_eq!(on.asked_to_delete(), None);
    });
}

/// The older of two reads lands while the newer is still out: it is dropped,
/// and the column goes to the folder asked for last.
#[test]
fn an_older_read_that_lands_first_is_dropped() {
    with_loop(|on| {
        let first = on.app.ask_for_folder(opens(on.sub.clone())).unwrap();
        let other = on.here.parent().unwrap().join("other");
        let second = on.app.ask_for_folder(opens(other.clone())).unwrap();
        let (number, read) = read_now(first);
        on.app.land_folder(number, read);
        assert_eq!(on.dir(), on.here, "the older one is dropped");
        assert!(on.app.state.a_folder_is_opening(), "the newer is still out");
        let (number, read) = read_now(second);
        on.app.land_folder(number, read);
        assert_eq!(on.dir(), other);
    });
}

/// The user went to the pane: what was typed at the list is dropped, said so,
/// and not sent to the pane's program.
#[test]
fn keys_typed_at_the_list_are_not_sent_to_the_pane() {
    with_loop(|on| {
        let here = on.here.clone();
        assert!(on.app.open_pane_tab_in("cat", &here), "premise: a tab");
        on.app.set_pane_focus(false);
        on.app.snapshot_pane_routing();
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\ndd");
        on.ctrl('a');
        on.keys("j");
        assert!(on.app.state.pane_focused(), "premise");
        slow.let_go();
        on.land();
        assert_eq!(on.dir(), on.sub);
        assert_eq!(on.said(), DROPPED);
    });
}
