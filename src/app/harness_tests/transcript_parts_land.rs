//! What a user does while an agent's transcript loads in `^a v`: each part
//! lands when the test sends it, so between any two of their keys.

use super::transcript_mermaid::{agent_tab, app_in, press, screen};
use super::*;
use crate::state::TranscriptDoc;
use crate::state::transcript_parts::TranscriptPart;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use std::sync::mpsc::Sender;

/// Lines `from..to` of a conversation of 3,000, with `above` still to come.
fn part(from: usize, to: usize, above: Option<usize>) -> TranscriptPart {
    let mut doc = TranscriptDoc::default();
    doc.lines.extend((from..to).map(|i| line(i).into()));
    TranscriptPart { doc, above }
}

fn line(i: usize) -> String {
    format!("line {i:04} of the conversation")
}

/// An app with a Claude tab beside a shell's, `^a v` open on it with the newest
/// 600 lines there, and the end that the other parts are sent from.
fn loading(body: impl FnOnce(&mut App, &Sender<TranscriptPart>, &std::path::Path)) {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let mut app = app_in(&dir);
        agent_tab(&mut app, &dir, "cat");
        let tabs = app.runtime.project_mut().pane_tabs.as_mut();
        let shell = tabs.unwrap().take_active().unwrap();
        agent_tab(&mut app, &dir, "claude");
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.push(shell);
        tabs.switch_to(0);
        let parts = app.hand_fed_transcript();
        land(&mut app, &parts, part(2400, 3000, None));
        assert!(screen(&mut app).contains(&line(2999)));
        body(&mut app, &parts, &dir);
    });
}

/// Send `part` and take it in, as the loop does.
fn land(app: &mut App, parts: &Sender<TranscriptPart>, part: TranscriptPart) {
    parts.send(part).unwrap();
    app.drain_pager_stream();
}

fn view(app: &App) -> &PagerView {
    let view = app.view.project().scroll_pager.as_ref();
    view.expect("a scrollback is open")
}

/// The conversation's lines on the screen.
fn shown(app: &mut App) -> Vec<String> {
    let screen = screen(app);
    let rows = screen
        .lines()
        .filter_map(|row| row.find("line ").map(|at| &row[at..]));
    rows.map(|row| row.trim_end().to_owned()).collect()
}

/// The view holds the whole conversation, and has no more to wait for.
fn assert_whole(app: &App) {
    let lines: Vec<String> = view(app).lines.iter().map(ToString::to_string).collect();
    assert_eq!(lines, (0..3000).map(line).collect::<Vec<_>>());
    assert!(!view(app).more_above);
    assert!(app.runtime.project().scroll_stream.is_none());
}

/// Behind the help (`H`), on another tab and in another project, parts wait
/// for the view to come back. It then shows the lines it showed, and has all.
#[test]
fn parts_that_come_while_the_view_is_away_are_there_when_it_is_back() {
    for away in ["help", "tab", "project"] {
        loading(|app, parts, dir| {
            press(app, KeyCode::PageUp);
            let before = shown(app);
            assert!(before.len() > 5, "{before:?}");
            let first = app.state.active;
            match away {
                "help" => drop(press(app, KeyCode::Char('H'))),
                "tab" => app.go_to_tab(|tabs| tabs.switch_to(1)),
                _ => {
                    let other = dir.join("other");
                    std::fs::create_dir(&other).unwrap();
                    let other = app.add_test_project(&other);
                    app.switch_project(other);
                }
            }
            assert!(!screen(app).contains(&before[0]), "{away}");
            land(app, parts, part(400, 2400, None));
            land(app, parts, part(0, 400, Some(0)));
            assert!(!screen(app).contains(&before[0]), "{away}");
            match away {
                "help" => drop(press(app, KeyCode::Esc)),
                "tab" => app.go_to_tab(|tabs| tabs.switch_to(0)),
                _ => app.switch_project(first),
            }
            assert_eq!(shown(app), before, "{away}");
            app.drain_pager_stream();
            assert_eq!(shown(app), before, "{away}");
            assert_whole(app);
        });
    }
}

/// The text the effects copy.
fn copied(effects: &[Effect]) -> &str {
    let text = effects.iter().find_map(|effect| match effect {
        Effect::CopyToPagerClipboard { text, .. } => Some(text.as_str()),
        _ => None,
    });
    text.expect("a copy")
}

/// A line selection made with `V` while parts land copies the lines the user
/// saw marked, under the view's title.
#[test]
fn a_selection_made_while_parts_land_copies_what_it_marked() {
    loading(|app, parts, _| {
        press(app, KeyCode::PageUp);
        let rows = shown(app);
        press(app, KeyCode::Char('V'));
        press(app, KeyCode::Char('j'));
        land(app, parts, part(1000, 2400, None));
        press(app, KeyCode::Char('V'));
        land(app, parts, part(500, 1000, None));
        press(app, KeyCode::Char('j'));
        land(app, parts, part(0, 500, Some(0)));
        // The selection's own count has the last row.
        assert_eq!(shown(app), rows[..rows.len() - 1]);
        let effects = press(app, KeyCode::Char('y'));
        let title = &view(app).title;
        let want = format!("# {title}\n\n{}", rows[1..3].join("\n"));
        assert_eq!(copied(&effects), want);
        assert_whole(app);
    });
}

/// So does one of the newest line, which waits for nothing: what is still to
/// come goes above it.
#[test]
fn the_newest_line_is_copied_while_older_ones_load() {
    loading(|app, _parts, _| {
        assert!(view(app).more_above);
        for key in ['V', 'G', 'V'] {
            press(app, KeyCode::Char(key));
        }
        let effects = press(app, KeyCode::Char('y'));
        let want = format!("# {}\n\n{}", view(app).title, line(2999));
        assert_eq!(copied(&effects), want);
    });
}

/// `s`, `y`, `Y` and `v` before the first part has come say that nothing is
/// there yet, and save and copy nothing.
#[test]
fn a_copy_before_anything_has_come_says_so() {
    loading(|app, _, _| {
        let _parts = app.hand_fed_transcript();
        screen(app);
        for key in ['s', 'y', 'Y', 'v'] {
            let effects = press(app, KeyCode::Char(key));
            // The use of a key is counted, whatever it did.
            let counted = |effect: &Effect| matches!(effect, Effect::SaveLearned(_));
            assert!(effects.iter().all(counted), "{key}: {effects:?}");
            let said = view(app).flash.as_deref();
            assert_eq!(said, Some(&*format!("{key} waits: nothing is here yet")));
        }
    });
}

/// A drag with the button held as parts land copies from the character it
/// began on to the one it ended on.
#[test]
fn a_drag_held_while_parts_land_copies_what_it_marked() {
    loading(|app, parts, _| {
        press(app, KeyCode::PageUp);
        let rows = shown(app);
        let area = view(app).last_content_area.get();
        let mouse = |app: &mut App, kind, row: u16| {
            let (column, row) = (area.x + 5, area.y + row);
            let modifiers = KeyModifiers::NONE;
            let effects = app.handle_mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers,
            });
            screen(app);
            effects
        };
        crate::set_mouse_capture_for_test(true);
        mouse(app, MouseEventKind::Down(MouseButton::Left), 1);
        land(app, parts, part(1000, 2400, None));
        mouse(app, MouseEventKind::Drag(MouseButton::Left), 2);
        land(app, parts, part(0, 1000, Some(0)));
        let effects = mouse(app, MouseEventKind::Up(MouseButton::Left), 3);
        crate::set_mouse_capture_for_test(false);
        let want = format!("{}\n{}\n{}", &rows[1][5..], rows[2], &rows[3][..6]);
        assert_eq!(copied(&effects), want);
        assert_whole(app);
    });
}

/// `g` shows the first message once it is there, unless other keys moved the
/// view meanwhile, even back to where it was.
#[test]
fn the_first_message_shows_once_it_is_there_after_g() {
    for then in ["", "j", "G", "jk"] {
        loading(|app, parts, _| {
            press(app, KeyCode::Char('g'));
            assert_eq!(shown(app)[0], line(2400));
            land(app, parts, part(1000, 2400, None));
            assert_eq!(shown(app)[0], line(2400), "it moves once, at the end");
            for key in then.chars() {
                press(app, KeyCode::Char(key));
            }
            let before = shown(app);
            land(app, parts, part(0, 1000, Some(0)));
            let now = shown(app);
            if then.is_empty() {
                assert_eq!(now[0], line(0));
            } else {
                // The word that older lines are loading may have had the last row.
                assert!(now.starts_with(&before), "{then}: {now:#?}");
            }
        });
    }
}

/// Lines `from..to`, with `needle` in those of `at`.
fn part_with(from: usize, to: usize, above: Option<usize>, at: &[usize]) -> TranscriptPart {
    let mut part = part(from, to, above);
    for i in at.iter().filter(|i| (from..to).contains(i)) {
        part.doc.lines[i - from] = format!("{} needle", line(*i)).into();
    }
    part
}

fn search(app: &mut App, keys: &str) {
    super::transcript_newest_first::type_keys(app, keys);
}

/// A search that finds nothing in the newest lines goes on in the older ones
/// as they come, and ends where one begun at the end does: `/` at the first
/// hit of all, `?` at the nearest one above.
#[test]
fn a_search_goes_on_in_the_older_lines_as_they_come() {
    let at = [100, 700, 1500];
    for (typed, hit, then) in [("/needle\n", 100, 700), ("?needle\n", 1500, 700)] {
        loading(|app, parts, _| {
            search(app, typed);
            let said = view(app).flash.clone().unwrap_or_default();
            assert_eq!(said, "no matches so far: older lines are still loading");
            for (from, to) in [(2000, 2400), (1000, 2000), (500, 1000)] {
                land(app, parts, part_with(from, to, None, &at));
                // Upward, the first hit there is is the nearest.
                let shown = screen(app).contains(&format!("{} needle", line(1500)));
                assert_eq!(shown, typed.starts_with('?') && from <= 1500, "{typed}");
            }
            land(app, parts, part_with(0, 500, Some(0), &at));
            assert_eq!(view(app).current_match_line(), Some(hit), "{typed}");
            let on_screen = |app: &mut App, i| screen(app).contains(&format!("{} needle", line(i)));
            assert!(on_screen(app, hit), "{typed}");
            assert_eq!(view(app).flash, None, "{typed}");
            search(app, "n");
            assert_eq!(view(app).current_match_line(), Some(then), "{typed}");
            assert!(on_screen(app, then), "{typed}");
        });
    }
}

/// A user who moved meanwhile stays where they are, and `n` goes to the hit
/// nearest to them that way; before all is there too.
#[test]
fn a_search_still_going_on_moves_no_one_who_went_elsewhere() {
    let at = [100, 1500];
    for (typed, early, hit) in [
        ("/needle\n", false, 100),
        ("/needle\n", true, 1500),
        ("?needle\n", false, 1500),
        ("?needle\n", true, 1500),
    ] {
        loading(|app, parts, _| {
            search(app, typed);
            press(app, KeyCode::PageUp);
            let before = shown(app);
            land(app, parts, part_with(1000, 2400, None, &at));
            assert_eq!(shown(app), before, "{typed}");
            if early {
                search(app, "n");
                assert_eq!(view(app).current_match_line(), Some(500), "{typed}");
            }
            land(app, parts, part_with(0, 1000, Some(0), &at));
            if !early {
                assert_eq!(shown(app), before, "{typed}");
                search(app, "n");
            }
            assert_eq!(
                view(app).current_match_line(),
                Some(hit),
                "{typed}, early {early}"
            );
        });
    }
}

/// With no hit in any of it, it says so once all is there.
#[test]
fn a_search_with_no_hit_in_any_of_it_says_so_at_the_end() {
    loading(|app, parts, _| {
        search(app, "/needle\n");
        land(app, parts, part(1000, 2400, None));
        land(app, parts, part(0, 1000, Some(0)));
        assert_eq!(view(app).flash.as_deref(), Some("no matches"));
        assert_eq!(view(app).current_match_line(), None);
        assert_whole(app);
    });
}

/// So does one begun before anything has come, whether its hit is in the
/// newest lines or further up.
#[test]
fn a_search_before_anything_has_come_finds_what_does() {
    for (at, hit) in [([2990], 2990), ([10], 10)] {
        loading(|app, _, _| {
            let parts = app.hand_fed_transcript();
            screen(app);
            search(app, "/needle\n");
            land(app, &parts, part_with(2400, 3000, None, &at));
            screen(app);
            land(app, &parts, part_with(0, 2400, Some(0), &at));
            assert_eq!(view(app).current_match_line(), Some(hit));
            assert!(screen(app).contains(&format!("{} needle", line(hit))));
        });
    }
}

#[path = "check_view_2.rs"]
mod check_view_2;

#[path = "pager_help.rs"]
mod pager_help;

/// A history opened a page up (`Shift-PgUp`) whose newest part is shorter than
/// a page has gone a page up once the older parts are there, and stays where
/// the user went meanwhile.
#[test]
fn a_page_up_goes_on_in_the_older_parts_of_a_transcript() {
    for moved in [false, true] {
        loading(|app, _, _| {
            let whole = app.hand_fed_transcript();
            let view_of = |app: &mut App| {
                let view = app.view.project_mut().scroll_pager.as_mut();
                view.expect("a scrollback is open").page_up_once_settled = true;
            };
            view_of(app);
            land(app, &whole, part(2990, 3000, None));
            assert!(shown(app).contains(&line(2990)), "all there is so far");
            if moved {
                press(app, KeyCode::Char('G'));
            }
            land(app, &whole, part(2980, 2990, None));
            let _ = screen(app);
            land(app, &whole, part(0, 2980, Some(0)));
            let rows = shown(app);
            assert!(rows.len() > 5, "{rows:?}");
            let last = rows.last().unwrap();
            if moved {
                assert_eq!(*last, line(2999), "at the end, as `G` asked");
            } else {
                // The end is one row past the last line, and the page's last
                // row is what the first row of the end was.
                let top = view(app).scroll;
                app.close_pane_scroll_pager();
                let again = app.hand_fed_transcript();
                view_of(app);
                land(app, &again, part(0, 3000, Some(0)));
                let _ = screen(app);
                assert_eq!(top, view(app).scroll, "as with all of it there at once");
            }
        });
    }
}

/// Keys that move or select, typed before the first part has come, wait for it
/// and then do what they do in a view at rest: none closes the view, so none of
/// those after it reaches the agent (#2683).
#[test]
fn keys_typed_before_anything_has_come_wait_for_it() {
    loading(|app, _, _| {
        let parts = app.hand_fed_transcript();
        screen(app);
        for c in "kgVVjjy".chars() {
            let effects = app.handle_key(key(c)).unwrap();
            let to_pane = |effect: &Effect| matches!(effect, Effect::SendToPane { .. });
            assert!(!effects.iter().any(to_pane), "{c}: {effects:?}");
        }
        assert!(app.view.project().scroll_pager.is_some());
        land(app, &parts, part(2400, 3000, None));
        let effects = app.land_due_copies().1;
        let lines = [line(2400), line(2401), line(2402)].join("\n");
        let want = format!("# {}\n\n{lines}", view(app).title);
        assert_eq!(copied(&effects), want);
    });
}

/// `j` and `PgDn` there no longer leave the view, and `Esc` still does, with what
/// was typed before it dropped.
#[test]
fn only_esc_leaves_a_view_before_anything_has_come() {
    for code in [KeyCode::Char('j'), KeyCode::PageDown, KeyCode::Down] {
        loading(|app, _, _| {
            let _parts = app.hand_fed_transcript();
            screen(app);
            press(app, code);
            assert!(app.view.project().scroll_pager.is_some(), "{code:?}");
            press(app, KeyCode::Esc);
            assert!(app.view.project().scroll_pager.is_none(), "{code:?}");
        });
    }
}

/// Past the oldest hit there is, a step up stays there and says that more may
/// come, and goes on once it has. With all there it goes round (#2683).
#[test]
fn a_step_past_the_oldest_hit_waits_for_older_lines() {
    let at = [100, 2100, 2300];
    loading(|app, parts, _| {
        land(app, parts, part_with(2000, 2400, None, &at));
        let hit = |app: &App| {
            let line = view(app).current_match_line().expect("a hit");
            view(app).lines[line].to_string()
        };
        let needle = |i: usize| format!("{} needle", line(i));
        search(app, "?needle\n");
        assert_eq!(hit(app), needle(2300));
        search(app, "n");
        assert_eq!(hit(app), needle(2100));
        search(app, "n");
        assert_eq!(hit(app), needle(2100), "not round to the newest");
        let said = view(app).flash.as_deref();
        assert_eq!(
            said,
            Some("the oldest match so far: older lines are still loading")
        );
        land(app, parts, part_with(0, 2000, Some(0), &at));
        search(app, "n");
        assert_eq!(hit(app), needle(100));
        search(app, "n");
        assert_eq!(hit(app), needle(2300), "round, with all there");
    });
}

/// Keys that wait are dropped once the user leaves the view: pressed when they
/// are back, a `y` would take the place of what they copied since.
#[test]
fn keys_that_wait_are_dropped_as_the_view_is_left() {
    for to_a_tab in [false, true] {
        loading(|app, _, _| {
            let parts = app.hand_fed_transcript();
            screen(app);
            for c in "gVVjjy".chars() {
                app.handle_key(key(c)).unwrap();
            }
            if to_a_tab {
                app.go_to_tab(|tabs| tabs.switch_to(1));
            } else {
                app.state.active_project_mut().focus = state::Focus::FileList;
            }
            app.land_due_copies();
            if to_a_tab {
                app.go_to_tab(|tabs| tabs.switch_to(0));
            } else {
                app.state.active_project_mut().focus = state::Focus::Pane;
            }
            land(app, &parts, part(2400, 3000, None));
            let effects = app.land_due_copies().1;
            assert!(effects.is_empty(), "to a tab {to_a_tab}: {effects:?}");
            assert!(!view(app).is_visual() && !view(app).is_placement());
        });
    }
}

/// From elsewhere, the step up that has no older hit goes back to the oldest.
#[test]
fn a_step_from_elsewhere_goes_back_to_the_oldest_hit() {
    loading(|app, parts, _| {
        land(app, parts, part_with(2000, 2400, None, &[2100]));
        let on_screen = |app: &mut App| screen(app).contains(&format!("{} needle", line(2100)));
        search(app, "?needle\n");
        assert!(on_screen(app));
        search(app, "G");
        assert!(!on_screen(app));
        search(app, "n");
        assert!(on_screen(app));
    });
}

/// The wheel turned down over a history with nothing in it yet doesn't close it,
/// as `j` doesn't: what is typed next would reach the agent (#2683).
#[test]
fn the_wheel_doesnt_leave_a_view_before_anything_has_come() {
    loading(|app, _, _| {
        let _parts = app.hand_fed_transcript();
        screen(app);
        let wheel = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 10,
            row: 20,
            modifiers: KeyModifiers::NONE,
        };
        app.wheel_over_pager(wheel, crate::app::pager_handler::PagerSlot::Scrollback, 3);
        assert!(app.view.project().scroll_pager.is_some());
    });
}

/// What the view says of keys that wait, and of the oldest hit so far, is whole
/// on one row of 80 columns.
#[test]
fn what_it_says_of_waiting_fits_a_row() {
    loading(|app, parts, _| {
        app.view.term_size = (80, 24);
        let row_with = |app: &mut App, text: &str| {
            let shown = screen(app);
            let row = shown.lines().find(|row| row.contains(text));
            row.unwrap_or_else(|| panic!("{text}: {shown}"))
                .trim()
                .to_owned()
        };
        land(app, parts, part_with(2000, 2400, None, &[2100]));
        search(app, "?needle\nn");
        insta::assert_snapshot!(row_with(app, "the oldest match so far: older lines are still loading"), @"the oldest match so far: older lines are still loading");
        let _parts = app.hand_fed_transcript();
        press(app, KeyCode::Char('j'));
        insta::assert_snapshot!(row_with(app, "the keys wait: the history is still being read"), @"the keys wait: the history is still being read");
    });
}
