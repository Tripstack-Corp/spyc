//! A project's label on the status bar, or a tab's on the divider, is drawn as
//! held once it has been held still for `HELD_LABEL_DELAY`, or at once when it
//! is dragged, until it is let go (#2871). Every case goes through
//! `handle_mouse_at`, with the time of each event given, and reads the frame
//! as drawn: a cell drawn as held is underlined and, in colour, amber on the
//! status bar and teal on the divider.

use std::time::{Duration, Instant};

use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

use super::status_menu_tests::{draw, on_bar, projects};
use super::tests::at;
use super::{HELD_DRAG_LIMIT, HELD_LABEL_DELAY};
use crate::app::App;
use crate::app::harness_tests::tab_order::{divider, named_tabs, order};
use crate::pane::jar::test_dir::TestDir;
use crate::pane::tabs::TabLabel;

const MS: Duration = Duration::from_millis(1);

/// A millisecond before `at`.
fn before(at: Instant) -> Instant {
    at.checked_sub(MS)
        .expect("an instant a millisecond earlier")
}

/// Run `body` with a project for each of `names`, `width` columns wide, the
/// first in view, and mouse reporting on.
fn with_projects(names: &[&str], width: u16, body: impl FnOnce(&mut App)) {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let state = base.join("state");
    std::fs::create_dir_all(&state).unwrap();
    crate::state::with_state_root(&state, || {
        crate::set_mouse_capture_for_test(true);
        let (mut app, _) = projects(&base, names, width);
        body(&mut app);
        crate::set_mouse_capture_for_test(false);
    });
}

/// Run `body` with a tab for each of `names`, `width` columns wide, the last in
/// view, and mouse reporting on.
fn with_tabs(names: &[&str], width: u16, body: impl FnOnce(&mut App)) {
    let _lock = crate::mouse_test_lock();
    let tmp = TestDir::new("hl");
    crate::state::with_state_root(tmp.path(), || {
        crate::set_mouse_capture_for_test(true);
        let mut app = named_tabs(&tmp, names, width);
        body(&mut app);
        crate::set_mouse_capture_for_test(false);
    });
}

/// `kind` at `(col, row)`, made at `when`, after a frame as the loop draws one.
fn send(app: &mut App, kind: MouseEventKind, (col, row): (u16, u16), when: Instant) {
    draw(app);
    app.handle_mouse_at(at(kind, col, row), when);
}

fn press(app: &mut App, to: (u16, u16), when: Instant) {
    send(app, MouseEventKind::Down(MouseButton::Left), to, when);
}

fn drag(app: &mut App, to: (u16, u16), when: Instant) {
    send(app, MouseEventKind::Drag(MouseButton::Left), to, when);
}

fn release(app: &mut App, to: (u16, u16), when: Instant) {
    send(app, MouseEventKind::Up(MouseButton::Left), to, when);
}

/// Whether the cell at `(x, y)` is drawn as held.
fn is_held(app: &App, buf: &Buffer, x: u16, y: u16) -> bool {
    let cell = &buf[(x, y)];
    let underlined = cell.modifier.contains(Modifier::UNDERLINED);
    let theme = &app.view.theme;
    let (w, h) = app.view.term_size;
    let divider = app.frame_layout(Rect::new(0, 0, w, h)).divider;
    let on_divider = divider.is_some_and(|divider| divider.y == y);
    if theme.mono {
        underlined && cell.modifier.contains(Modifier::REVERSED) != on_divider
    } else {
        underlined && cell.bg == if on_divider { theme.take } else { theme.pick }
    }
}

/// The text of the cells of row `y` drawn as held, trimmed.
fn held_on_row(app: &mut App, y: u16) -> String {
    let buf = draw(app);
    let cells = (0..buf.area.width).filter(|x| is_held(app, &buf, *x, y));
    let text: String = cells.map(|x| buf[(x, y)].symbol().to_owned()).collect();
    text.trim().to_owned()
}

fn bar_y(app: &App) -> u16 {
    let (w, h) = app.view.term_size;
    app.frame_layout(Rect::new(0, 0, w, h)).status.y
}

fn divider_y(app: &App) -> u16 {
    let (w, h) = app.view.term_size;
    let divider = app.frame_layout(Rect::new(0, 0, w, h)).divider;
    divider.expect("a divider").y
}

/// What the status bar draws as held.
fn held_on_bar(app: &mut App) -> String {
    let y = bar_y(app);
    held_on_row(app, y)
}

/// What the divider draws as held.
fn held_on_divider(app: &mut App) -> String {
    let y = divider_y(app);
    held_on_row(app, y)
}

/// The cell `text` starts at on the divider.
fn on_divider(app: &mut App, text: &str) -> (u16, u16) {
    let row = divider(app);
    let byte = row.find(text).unwrap_or_else(|| panic!("{text}: {row}"));
    let x = row[..byte].chars().count();
    (u16::try_from(x).unwrap(), divider_y(app))
}

/// The open projects' labels, in order.
fn project_order(app: &App) -> Vec<String> {
    app.state
        .open_projects()
        .map(crate::app::state::Project::label)
        .collect()
}

/// A project's label held still is drawn as held once the delay is over, and
/// not a moment before; that frame is asked for once, and letting go puts the
/// label back.
#[test]
fn a_project_label_held_still_is_drawn_held_after_the_delay() {
    with_projects(&["alpha", "bravo", "charlie"], 120, |app| {
        let on = on_bar(app, "charlie");
        let t0 = app.view.started_at;
        press(app, on, t0);
        let due = t0 + HELD_LABEL_DELAY;
        assert_eq!(app.lapse_held_label(before(due)), (false, Some(due)));
        assert_eq!(held_on_bar(app), "", "drawn held before the delay");
        let (shown, _) = app.lapse_held_label(due);
        assert!(shown, "no frame asked for when the delay is over");
        assert_eq!(held_on_bar(app), "charlie");
        assert!(!app.lapse_held_label(due + MS).0, "asked for twice");
        release(app, on, due + MS);
        assert_eq!(held_on_bar(app), "", "still drawn held after letting go");
        assert_eq!(app.lapse_held_label(due + 2 * MS), (false, None));
    });
}

/// A tab's label held still is drawn as held once the delay is over, and not
/// a moment before; letting go puts it back.
#[test]
fn a_tab_label_held_still_is_drawn_held_after_the_delay() {
    with_tabs(&["aa", "bb", "cc"], 120, |app| {
        let on = on_divider(app, "aa");
        let t0 = app.view.started_at;
        press(app, on, t0);
        let due = t0 + HELD_LABEL_DELAY;
        assert_eq!(app.lapse_held_label(before(due)), (false, Some(due)));
        assert_eq!(held_on_divider(app), "", "drawn held before the delay");
        assert!(app.lapse_held_label(due).0, "no frame asked for");
        let held = held_on_divider(app);
        assert!(held.contains("aa"), "{held:?} on {}", divider(app));
        assert!(!held.contains("bb") && !held.contains("cc"), "{held:?}");
        release(app, on, due + MS);
        assert_eq!(
            held_on_divider(app),
            "",
            "still drawn held after letting go"
        );
    });
}

/// A click shorter than the delay never draws a label as held, on either bar.
#[test]
fn a_click_never_draws_a_label_held() {
    with_projects(&["alpha", "bravo"], 120, |app| {
        let on = on_bar(app, "bravo");
        let t0 = app.view.started_at;
        press(app, on, t0);
        app.lapse_held_label(before(t0 + HELD_LABEL_DELAY));
        assert_eq!(held_on_bar(app), "", "drawn held while the button is down");
        release(app, on, before(t0 + HELD_LABEL_DELAY));
        assert_eq!(
            app.lapse_held_label(t0 + Duration::from_secs(1)),
            (false, None)
        );
        assert_eq!(held_on_bar(app), "");
    });
    with_tabs(&["aa", "bb"], 120, |app| {
        let on = on_divider(app, "aa");
        let t0 = app.view.started_at;
        press(app, on, t0);
        app.lapse_held_label(before(t0 + HELD_LABEL_DELAY));
        assert_eq!(
            held_on_divider(app),
            "",
            "drawn held while the button is down"
        );
        release(app, on, before(t0 + HELD_LABEL_DELAY));
        assert_eq!(
            app.lapse_held_label(t0 + Duration::from_secs(1)),
            (false, None)
        );
        assert_eq!(held_on_divider(app), "");
    });
}

/// A drag draws the project's label as held at once, without the delay, and it
/// stays on that project as the order changes under it.
#[test]
fn a_dragged_project_label_is_drawn_held_at_once_and_stays_on_it() {
    with_projects(&["alpha", "bravo", "charlie"], 120, |app| {
        let from = on_bar(app, "alpha");
        let to = on_bar(app, "charlie").0;
        let t0 = app.view.started_at;
        press(app, from, t0);
        drag(app, (from.0 + 1, from.1), t0 + MS);
        assert_eq!(held_on_bar(app), "", "a cell's slip is no drag");
        for (k, x) in (from.0 + 2..=to).enumerate() {
            drag(app, (x, from.1), t0 + MS * (u32::try_from(k).unwrap() + 2));
            assert_eq!(
                held_on_bar(app),
                "alpha",
                "at {x}: {:?}",
                project_order(app)
            );
        }
        assert_eq!(project_order(app), ["bravo", "charlie", "alpha"], "premise");
        release(app, (to, from.1), t0 + 50 * MS);
        assert_eq!(held_on_bar(app), "");
    });
}

/// A drag draws the tab's label as held at once, and it stays on that tab as
/// the order changes under it.
#[test]
fn a_dragged_tab_label_is_drawn_held_at_once_and_stays_on_it() {
    with_tabs(&["aa", "bb", "cc"], 120, |app| {
        let from = on_divider(app, "aa");
        let to = on_divider(app, "cc").0;
        let t0 = app.view.started_at;
        press(app, from, t0);
        drag(app, (from.0 + 1, from.1), t0 + MS);
        assert_eq!(held_on_divider(app), "", "a cell's slip is no drag");
        for (k, x) in (from.0 + 2..=to).enumerate() {
            drag(app, (x, from.1), t0 + MS * (u32::try_from(k).unwrap() + 2));
            let held = held_on_divider(app);
            assert!(
                held.contains("aa") && !held.contains("bb"),
                "at {x}: {held:?}"
            );
        }
        assert_eq!(order(app), ["bb", "cc", "aa"], "premise");
        release(app, (to, from.1), t0 + 50 * MS);
        assert_eq!(held_on_divider(app), "");
    });
}

/// Another button, or no mouse event for `HELD_DRAG_LIMIT`, puts a held label
/// back as letting go does. The limit counts from the last motion, and a
/// release after it moves nothing.
#[test]
fn another_button_or_the_limit_puts_the_label_back() {
    with_projects(&["alpha", "bravo", "charlie"], 120, |app| {
        let on = on_bar(app, "alpha");
        let t0 = app.view.started_at;
        press(app, on, t0);
        app.lapse_held_label(t0 + HELD_LABEL_DELAY);
        assert_eq!(held_on_bar(app), "alpha", "premise");
        send(
            app,
            MouseEventKind::Down(MouseButton::Middle),
            on,
            t0 + HELD_LABEL_DELAY,
        );
        assert_eq!(held_on_bar(app), "", "another button");
        release(app, on, t0 + HELD_LABEL_DELAY);

        let t1 = t0 + Duration::from_secs(1);
        press(app, on, t1);
        let last = t1 + Duration::from_secs(10);
        drag(app, on, last);
        app.lapse_held_label(last);
        assert_eq!(held_on_bar(app), "alpha", "premise");
        let limit = last + HELD_DRAG_LIMIT;
        assert_eq!(app.lapse_held_label(before(limit)), (false, Some(limit)));
        assert_eq!(held_on_bar(app), "alpha", "dropped before the limit");
        assert_eq!(app.lapse_held_label(limit), (true, None));
        assert_eq!(held_on_bar(app), "", "the limit");
        let to = on_bar(app, "charlie");
        drag(app, to, limit + MS);
        release(app, to, limit + MS);
        assert_eq!(project_order(app), ["alpha", "bravo", "charlie"]);
    });
    with_tabs(&["aa", "bb"], 120, |app| {
        let on = on_divider(app, "aa");
        let t0 = app.view.started_at;
        press(app, on, t0);
        let limit = t0 + HELD_DRAG_LIMIT;
        assert!(app.lapse_held_label(t0 + HELD_LABEL_DELAY).0, "premise");
        assert_eq!(app.lapse_held_label(limit), (true, None));
        assert_eq!(held_on_divider(app), "", "the limit");
    });
}

/// With colours off a held label is still told from the one in view: the
/// label in view is never underlined, the held one is, on both bars.
#[test]
fn a_held_label_is_told_from_the_one_in_view_without_colour() {
    let underlined = |app: &mut App, y: u16| {
        let buf = draw(app);
        let cells = (0..buf.area.width).filter(|x| {
            let modifier = buf[(*x, y)].modifier;
            modifier.contains(Modifier::UNDERLINED)
        });
        let text: String = cells.map(|x| buf[(x, y)].symbol().to_owned()).collect();
        text.trim().to_owned()
    };
    with_projects(&["alpha", "bravo"], 120, |app| {
        app.view.theme = app.view.theme.toggled();
        let on = on_bar(app, "bravo");
        let t0 = app.view.started_at;
        press(app, on, t0);
        let y = bar_y(app);
        assert_eq!(underlined(app, y), "", "the label in view");
        app.lapse_held_label(t0 + HELD_LABEL_DELAY);
        assert_eq!(underlined(app, y), "bravo");
        assert_eq!(held_on_bar(app), "bravo");
    });
    with_tabs(&["aa", "bb"], 120, |app| {
        app.view.theme = app.view.theme.toggled();
        let on = on_divider(app, "aa");
        let t0 = app.view.started_at;
        press(app, on, t0);
        let y = divider_y(app);
        assert_eq!(underlined(app, y), "", "the label in view");
        app.lapse_held_label(t0 + HELD_LABEL_DELAY);
        assert!(underlined(app, y).contains("aa"), "{}", divider(app));
        assert!(held_on_divider(app).contains("aa"));
    });
}

/// A label drawn as held keeps its width, so the bars read the same and every
/// click lands where it did.
#[test]
fn a_held_label_keeps_its_width() {
    for width in [60, 100] {
        with_projects(&["alpha", "bravo", "charlie"], width, |app| {
            let on = on_bar(app, "alpha");
            let t0 = app.view.started_at;
            press(app, on, t0);
            let y = bar_y(app);
            let text = |app: &mut App| {
                let buf = draw(app);
                let cells = (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_owned());
                cells.collect::<String>()
            };
            let places = |app: &App| {
                let row = app.view.status_row.borrow();
                let row = row.as_ref().expect("a bar");
                format!("{:?}", row.segments)
            };
            let before = (text(app), places(app));
            app.lapse_held_label(t0 + HELD_LABEL_DELAY);
            assert_eq!(held_on_bar(app), "alpha", "premise at {width}");
            assert_eq!((text(app), places(app)), before, "at {width}");
        });
        with_tabs(&["aa", "bb", "cc"], width, |app| {
            let on = on_divider(app, "bb");
            let t0 = app.view.started_at;
            press(app, on, t0);
            let before = divider(app);
            let widths = app.divider_tab_widths(width);
            app.lapse_held_label(t0 + HELD_LABEL_DELAY);
            assert!(held_on_divider(app).contains("bb"), "premise at {width}");
            assert_eq!(divider(app), before, "at {width}");
            assert_eq!(app.divider_tab_widths(width), widths, "at {width}");
        });
    }
}

/// With one project or one tab open a press holds nothing, and nothing is
/// drawn as held however long it is held.
#[test]
fn with_nothing_to_drag_past_nothing_is_drawn_held() {
    with_projects(&["alpha"], 120, |app| {
        let on = on_bar(app, "alpha");
        let t0 = app.view.started_at;
        press(app, on, t0);
        assert_eq!(
            app.lapse_held_label(t0 + Duration::from_secs(1)),
            (false, None)
        );
        assert_eq!(held_on_bar(app), "");
    });
    with_tabs(&["aa"], 120, |app| {
        let on = on_divider(app, "aa");
        let t0 = app.view.started_at;
        press(app, on, t0);
        assert_eq!(
            app.lapse_held_label(t0 + Duration::from_secs(1)),
            (false, None)
        );
        assert_eq!(held_on_divider(app), "");
    });
}

/// Where the bar shows only the label of the project in view, for want of room,
/// there is no label to drag it past, so a hold draws nothing. Every width is
/// tried: where another label shows, the hold does too.
#[test]
fn a_label_alone_on_a_narrow_bar_is_never_drawn_held() {
    use crate::ui::status_segments::StatusSegment;
    let names = ["alpha", "bravo", "charlie", "delta", "echo"];
    with_projects(&names, 140, |app| {
        let mut when = app.view.started_at;
        let (mut alone, mut among) = (0, 0);
        for width in (40..=140).rev() {
            app.view.term_size.0 = width;
            draw(app);
            let (at, shown) = {
                let row = app.view.status_row.borrow();
                let row = row.as_ref().expect("a bar");
                let labels = row.segments.iter().filter_map(|s| match s.segment {
                    StatusSegment::ProjectLabel(place) => Some((place, s.start)),
                    _ => None,
                });
                let labels: Vec<(usize, usize)> = labels.collect();
                let first = labels.iter().find(|(place, _)| *place == 0);
                let start = first.expect("the label in view").1;
                let x = row.x + u16::try_from(start).unwrap() + 1;
                let others = labels.iter().any(|(place, _)| *place != 0);
                ((x, row.y), others)
            };
            when += Duration::from_secs(1);
            press(app, at, when);
            app.lapse_held_label(when + HELD_LABEL_DELAY);
            let held = held_on_bar(app);
            if shown {
                among += 1;
                assert!(!held.is_empty(), "not drawn held at {width}");
            } else {
                alone += 1;
                assert_eq!(held, "", "nothing to drag past at {width}");
                drag(app, (width - 1, at.1), when + HELD_LABEL_DELAY);
                assert_eq!(held_on_bar(app), "", "dragged at {width}");
            }
            release(app, at, when + HELD_LABEL_DELAY);
            assert_eq!(project_order(app), names, "at {width}");
        }
        assert!(alone > 0 && among > 0, "alone {alone}, among {among}");
    });
}

/// The colour goes with the drag: a held tab that closes is drawn held no
/// more; one renamed stays held; a wheel turn, or a key that opens something
/// over the bars, leaves the drag and its colour, and letting go then puts it
/// back.
#[test]
fn the_colour_goes_with_the_drag() {
    with_tabs(&["aa", "bb", "cc"], 120, |app| {
        let on = on_divider(app, "aa");
        let t0 = app.view.started_at;
        press(app, on, t0);
        app.lapse_held_label(t0 + HELD_LABEL_DELAY);
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.active_info_mut().label = TabLabel::new("zz".to_owned());
        assert!(held_on_divider(app).contains("zz"), "renamed");
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.remove_at(0, &crate::pane::Closes::default());
        assert_eq!(held_on_divider(app), "", "closed");
        release(app, on, t0 + HELD_LABEL_DELAY);
    });
    with_tabs(&["aa", "bb", "cc"], 120, |app| {
        let on = on_divider(app, "bb");
        let t0 = app.view.started_at;
        press(app, on, t0);
        app.lapse_held_label(t0 + HELD_LABEL_DELAY);
        send(app, MouseEventKind::ScrollUp, on, t0 + HELD_LABEL_DELAY);
        assert!(held_on_divider(app).contains("bb"), "a wheel turn");
        app.apply(&crate::keymap::Action::Help).unwrap();
        assert!(app.view.project().pager.is_some(), "premise");
        release(app, on, t0 + HELD_LABEL_DELAY);
        app.view.project_mut().pager = None;
        assert_eq!(held_on_divider(app), "", "let go");
    });
    with_projects(&["alpha", "bravo", "charlie"], 120, |app| {
        let on = on_bar(app, "charlie");
        let t0 = app.view.started_at;
        press(app, on, t0);
        app.lapse_held_label(t0 + HELD_LABEL_DELAY);
        let held = app.state.active;
        app.close_project_now(held);
        assert_eq!(held_on_bar(app), "", "closed");
        assert!(
            !app.lapse_held_label(t0 + HELD_LABEL_DELAY).0,
            "asked to draw for nothing"
        );
    });
}

/// A held tab whose program ends stays held, as its label stays, with the mark
/// of its end beside the number and not on the held colour; letting go puts it
/// back.
#[test]
fn a_tab_whose_program_ends_while_held_stays_held_until_let_go() {
    with_tabs(&["aa", "bb", "cc"], 120, |app| {
        let on = on_divider(app, "aa");
        let t0 = app.view.started_at;
        press(app, on, t0);
        app.lapse_held_label(t0 + HELD_LABEL_DELAY);
        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
        tabs.active_mut().send_bytes(b"\x04").unwrap();
        crate::patience::until("the program to end", MS * 5, || {
            app.drain_pane_output();
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.mark_exited();
            tabs.active_info().ended.is_some()
        });
        let row = divider(app);
        assert!(row.contains('\u{2715}') || row.contains("[1]?"), "{row}");
        let held = held_on_divider(app);
        assert!(held.contains("[1]") && held.contains("aa"), "{held:?}");
        assert!(!held.contains(['\u{2715}', '?']), "{held:?}");
        release(app, on, t0 + HELD_LABEL_DELAY);
        assert_eq!(held_on_divider(app), "", "let go");
        assert_eq!(app.lapse_held_label(t0 + HELD_DRAG_LIMIT), (false, None));
    });
}

/// A second press of the left button with no release between, as when one was
/// lost, drops the first hold at once and starts another with a delay of its own.
#[test]
fn a_second_press_drops_the_first_hold() {
    with_tabs(&["aa", "bb", "cc"], 120, |app| {
        let (first, second) = (on_divider(app, "aa"), on_divider(app, "cc"));
        let t0 = app.view.started_at;
        press(app, first, t0);
        drag(app, (first.0 + 2, first.1), t0 + MS);
        assert!(held_on_divider(app).contains("aa"), "premise");
        let again = t0 + Duration::from_secs(1);
        press(app, second, again);
        assert_eq!(held_on_divider(app), "", "the first is still held");
        let due = again + HELD_LABEL_DELAY;
        assert_eq!(app.lapse_held_label(before(due)), (false, Some(due)));
        assert!(app.lapse_held_label(due).0, "no frame asked for");
        let held = held_on_divider(app);
        assert!(held.contains("cc") && !held.contains("aa"), "{held:?}");
        release(app, second, due);
        assert_eq!(held_on_divider(app), "");
    });
}

/// Row `y` of `buf` from column 0 to `end`, and under it a `^` below each cell
/// drawn as held.
fn drawn_with_marks(app: &App, buf: &Buffer, y: u16, end: u16) -> String {
    let text: String = (0..end).map(|x| buf[(x, y)].symbol()).collect();
    let marks: String = (0..end)
        .map(|x| if is_held(app, buf, x, y) { '^' } else { ' ' })
        .collect();
    format!("{text}\n{marks}\n")
}

/// The status bar to the end of the projects' chips, and the divider to the
/// end of its last label, at 60 and 100 columns, in colour and without, a
/// label held: what the owner sees. `^` is under what is drawn as held.
#[test]
fn snapshots_of_a_held_label() {
    let mut bar = String::new();
    let mut tabs = String::new();
    for width in [60, 100] {
        for mono in [false, true] {
            let heading = format!(
                "{width} columns, {}\n",
                if mono { "no colour" } else { "colour" }
            );
            with_projects(&["alpha", "bravo", "charlie"], width, |app| {
                if mono {
                    app.view.theme = app.view.theme.toggled();
                }
                let on = on_bar(app, "alpha");
                let t0 = app.view.started_at;
                press(app, on, t0);
                app.lapse_held_label(t0 + HELD_LABEL_DELAY);
                let buf = draw(app);
                let row = app.view.status_row.borrow();
                let row = row.as_ref().expect("a bar");
                let chips = row
                    .segments
                    .iter()
                    .filter(|s| s.segment == crate::ui::status_segments::StatusSegment::Projects);
                let end = chips.map(|s| s.end).max().expect("the chips");
                let end = row.x + u16::try_from(end).unwrap();
                bar.push_str(&heading);
                bar.push_str(&drawn_with_marks(app, &buf, row.y, end));
            });
            with_tabs(&["aa", "bb", "cc"], width, |app| {
                if mono {
                    app.view.theme = app.view.theme.toggled();
                }
                let on = on_divider(app, "bb");
                let t0 = app.view.started_at;
                press(app, on, t0);
                app.lapse_held_label(t0 + HELD_LABEL_DELAY);
                let end = on_divider(app, "cc").0 + 3;
                let buf = draw(app);
                tabs.push_str(&heading);
                tabs.push_str(&drawn_with_marks(app, &buf, divider_y(app), end));
            });
        }
    }
    insta::assert_snapshot!("held_label_on_the_bar", bar);
    insta::assert_snapshot!("held_label_on_the_divider", tabs);
}

/// The divider to the end of its last label, before a hold and during it, at 60
/// and 100 columns, in colour and without, each cell's fill under it: `A` amber,
/// `T` teal, `R` reverse video with no colour, and `_` on the next row where it is
/// underlined.
#[test]
fn snapshot_of_the_divider_before_and_during_a_hold() {
    let mut looks = String::new();
    for width in [60, 100] {
        for mono in [false, true] {
            with_tabs(&["aa", "bb", "cc"], width, |app| {
                if mono {
                    app.view.theme = app.view.theme.toggled();
                }
                let on = on_divider(app, "bb");
                let end = on_divider(app, "cc").0 + 3;
                let y = divider_y(app);
                let t0 = app.view.started_at;
                press(app, on, t0);
                for held in [false, true] {
                    if held {
                        app.lapse_held_label(t0 + HELD_LABEL_DELAY);
                    }
                    let colour = if mono { "no colour" } else { "colour" };
                    let when = if held { "held" } else { "in view" };
                    let buf = draw(app);
                    let row = |of: &dyn Fn(&ratatui::buffer::Cell) -> String| -> String {
                        let cells = (0..end).map(|x| of(&buf[(x, y)]));
                        cells.collect::<String>().trim_end().to_owned()
                    };
                    let text = row(&|cell| cell.symbol().to_owned());
                    let fill = row(&|cell| fill_letter(app, cell).to_owned());
                    let line = row(&|cell| {
                        let underlined = cell.modifier.contains(Modifier::UNDERLINED);
                        if underlined { "_" } else { " " }.to_owned()
                    });
                    let look =
                        format!("{width} columns, {colour}, {when}\n{text}\n{fill}\n{line}\n");
                    looks.push_str(&look);
                }
            });
        }
    }
    insta::assert_snapshot!("divider_before_and_during_a_hold", looks);
}

/// A held tab's fill isn't the one the tab in view has, in colour or without: the
/// press puts the tab in view, so the fill is what the eye sees change.
#[test]
fn a_held_tab_has_another_fill_than_the_tab_in_view() {
    for mono in [false, true] {
        with_tabs(&["aa", "bb"], 100, |app| {
            if mono {
                app.view.theme = app.view.theme.toggled();
            }
            let on = on_divider(app, "aa");
            let t0 = app.view.started_at;
            press(app, on, t0);
            let buf = draw(app);
            let in_view = fill_letter(app, &buf[on]);
            app.lapse_held_label(t0 + HELD_LABEL_DELAY);
            let buf = draw(app);
            let held = fill_letter(app, &buf[on]);
            assert_ne!(held, in_view, "mono {mono}");
        });
    }
}

/// The letter of `cell`'s fill, by what the eye sees: in reverse video the text's
/// colour.
fn fill_letter(app: &App, cell: &ratatui::buffer::Cell) -> &'static str {
    let theme = &app.view.theme;
    let reversed = cell.modifier.contains(Modifier::REVERSED);
    if theme.mono {
        return if reversed { "R" } else { " " };
    }
    let fill = if reversed { cell.fg } else { cell.bg };
    if fill == theme.pick {
        "A"
    } else if fill == theme.take {
        "T"
    } else {
        " "
    }
}

/// One deadline serves the hold: none at rest, armed by the press for the
/// delay, then for the limit once the label is drawn as held, and disarmed by
/// the release, so a spyc at rest doesn't wake for it.
#[test]
fn one_deadline_is_armed_by_the_press_and_disarmed_by_the_release() {
    use crate::app::RunCtx;
    use crate::app::scheduler::Deadline;
    with_projects(&["alpha", "bravo"], 120, |app| {
        let mut ctx = RunCtx::for_test();
        let t0 = app.view.started_at;
        app.settle_held_label(t0, &mut ctx);
        assert_eq!(ctx.scheduler.at(Deadline::HeldLabel), None, "armed at rest");
        let on = on_bar(app, "bravo");
        press(app, on, t0);
        app.settle_held_label(t0, &mut ctx);
        let due = t0 + HELD_LABEL_DELAY;
        assert_eq!(ctx.scheduler.at(Deadline::HeldLabel), Some(due));
        app.settle_held_label(due, &mut ctx);
        let limit = t0 + HELD_DRAG_LIMIT;
        assert_eq!(ctx.scheduler.at(Deadline::HeldLabel), Some(limit));
        release(app, on, due);
        app.settle_held_label(due, &mut ctx);
        assert_eq!(
            ctx.scheduler.at(Deadline::HeldLabel),
            None,
            "armed after the release"
        );
    });
}
