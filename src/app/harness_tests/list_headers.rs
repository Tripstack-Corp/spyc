//! A list's keys stand in a section of their own, between its title and its
//! rows (`ui::pager::list_keys`): how each list of spyc's looks, and that its
//! rows are where they are drawn, for a click, the wheel, a search and the keys.

use std::collections::BTreeSet;

use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use serde_json::json;

use super::agent_board::{board, highlight, press, settle};
use super::board_posts::posts;
use super::clicks::{drawn, mouse};
use super::many_agents::Many;
use super::projects_open::leader;
use super::remote_hosts::with_hosts;
use super::*;
use crate::pane::AgentActivity;
use crate::state::sessions::{ClosedProject, Manifest};
use crate::ui::pager::pager_inner_area;
use crate::ui::remote_hosts::{Board, More, Row, State};
use crate::ui::remote_programs::{Program, Programs};

mod help;
mod places;

/// One of spyc's lists, as `open` opens it.
struct List {
    name: &'static str,
    title: &'static str,
    open: fn(&mut Many),
}

const fn list(name: &'static str, title: &'static str, open: fn(&mut Many)) -> List {
    List { name, title, open }
}

const HOSTS: List = list("hosts", "remote hosts", hosts);
const AGENTS: List = list("agents", "agents", agents);
const ON_A_THREAD: List = list("agents_on_a_thread", "agents", on_a_thread);
const WORKTREES: List = list("worktrees", "git worktrees", worktrees);
const JUMPS: List = list("jump_history", "jump history", jumps);

/// Each list, and each that has other keys by what it shows.
const LISTS: [List; 14] = [
    HOSTS,
    list("programs", "programs on studio", programs),
    list("projects", "projects", projects),
    list("projects_and_closed", "projects", projects_and_closed),
    AGENTS,
    ON_A_THREAD,
    list("thread", "#1 on the board of web", thread),
    WORKTREES,
    list(
        "worktrees_not_by_time",
        "git worktrees \u{2014} not by time",
        worktrees_not_by_time,
    ),
    list("sessions", "sessions", sessions),
    list(
        "session_to_restore",
        "taking over SAFFRON_CUMIN: checking its jars, then restoring it",
        session_to_restore,
    ),
    list("history", "history", shell_history),
    list("command_history", ": history", command_history),
    JUMPS,
];

fn hosts(t: &mut Many) {
    leader(&mut t.app, 'h');
    let row = |host: &str, ours: bool, address: &str, state: State| Row {
        host: host.into(),
        ours,
        address: address.into(),
        production: false,
        state,
        system: String::new(),
        tabs: 0,
        elsewhere: Vec::new(),
        more: More::Unasked,
    };
    let connected = |row: Row, system: &str, more: usize| Row {
        system: system.into(),
        more: More::Runs(more),
        ..row
    };
    let studio = row("studio", true, "192.0.2.7", State::Connected);
    let shop = row("shop", false, "192.0.2.80", State::Connected);
    let made_up = Board::new(vec![
        connected(studio, "macos-aarch64", 1),
        row("gpu", true, "gpu.example", State::NotConnected),
        row("build", false, "build.example", State::NotConnected),
        Row {
            production: true,
            tabs: 2,
            ..connected(shop, "linux-x86_64", 0)
        },
    ]);
    let view = t.app.view.project().pager.as_ref().unwrap();
    let room = t.app.hosts_room(view);
    let lines = made_up.lines(room, &t.app.view.theme);
    let view = pager(&mut t.app);
    view.column_names = made_up.column_names(room);
    view.picker_cursor = made_up.line_of("studio");
    (view.lines, view.remote_hosts) = (lines.into(), Some(made_up));
}

fn programs(t: &mut Many) {
    leader(&mut t.app, 'h');
    highlight(t, "studio");
    press(t, KeyCode::Enter);
    let program = |name: &str, project: &str, has: &str, opens: bool| Program {
        socket: format!("{name}-{project}"),
        name: name.into(),
        project: project.into(),
        cwd: format!("/srv/{project}"),
        has: has.into(),
        opens,
    };
    let made_up = Programs::new(
        "studio".into(),
        vec![
            program("claude", "web", "no tab has it", true),
            program("zsh", "api", "in a tab here", true),
            program("make", "web", "started from elsewhere", false),
        ],
        String::new(),
    );
    let view = t.app.view.project().pager.as_ref().unwrap();
    let room = t.app.hosts_room(view);
    let lines = made_up.lines(room, &t.app.view.theme);
    let view = pager(&mut t.app);
    view.column_names = made_up.column_names(room);
    view.picker_cursor = Some(0);
    (view.lines, view.remote_programs) = (lines.into(), Some(made_up));
}

/// Both projects under `/src`: the switcher shows where each is.
fn projects(t: &mut Many) {
    for (id, home) in t.ids.clone().into_iter().zip(["/src/web", "/src/api"]) {
        t.app.as_project(id, |app| {
            app.state.active_project_mut().home = Some(home.into());
        });
    }
    leader(&mut t.app, 'j');
}

fn projects_and_closed(t: &mut Many) {
    projects(t);
    let docs = Manifest::one_project(3, 0, "", "/src/docs", Vec::new());
    let closed = ClosedProject {
        closed_secs: crate::sysinfo::epoch_secs() - 7_200,
        project: docs.projects.into_iter().next().unwrap(),
    };
    assert!(
        t.app.show_closed_rows(vec![closed]),
        "premise: it is listed"
    );
}

/// Four agents, a thread that takes answers and one that has stopped.
fn agents(t: &mut Many) {
    let tabs = t.all_say(&[
        (0, AgentActivity::Blocked, 1),
        (0, AgentActivity::Working, 2),
        (1, AgentActivity::Working, 3),
        (1, AgentActivity::Idle, 4),
    ]);
    t.edit(0, tabs[0], |info| {
        info.reported.as_mut().expect("a report").blocked_on = Some("Bash".to_owned());
    });
    let ask = json!({"text": "keep the old name?", "kind": "question"});
    posts(t, 0, tabs[1], ask);
    posts(
        t,
        0,
        tabs[0],
        json!({"text": "yes, for one release", "answers": 1}),
    );
    let long = json!({"text": "read the parser", "body": "It keeps its place.\nAll of it."});
    posts(t, 0, tabs[0], long);
    board(t);
    settle(t, 65, &mut RunCtx::for_test());
}

fn on_a_thread(t: &mut Many) {
    agents(t);
    highlight(t, " #1 ");
    settle(t, 65, &mut RunCtx::for_test());
}

fn thread(t: &mut Many) {
    on_a_thread(t);
    press(t, KeyCode::Enter);
    settle(t, 65, &mut RunCtx::for_test());
}

const TREES: [(&str, &str, u64); 4] = [
    ("/src/web", "main", 4_000),
    ("/src/web.worktrees/login", "feat/login", 3),
    ("/src/web.worktrees/menu", "fix/menu", 95),
    ("/src/web.worktrees/docs", "docs/keys", 1_500),
];

fn worktrees(t: &mut Many) {
    t.app.open_dated_worktrees(TREES[1].0, &TREES, true);
}

fn worktrees_not_by_time(t: &mut Many) {
    t.app.open_dated_worktrees(TREES[1].0, &TREES, false);
}

fn sessions(t: &mut Many) {
    let now = crate::sysinfo::epoch_secs();
    for (id, name, dir, hours) in [
        (1, "SAFFRON_CUMIN", "/src/web", 2),
        (2, "GINGER_CLOVE", "/src/api", 26),
    ] {
        let mut saved = Manifest::one_project(id, now - hours * 3_600, name, dir, Vec::new());
        left_by_a_gone_spyc(&mut saved);
        crate::state::sessions::save_session(&saved).unwrap();
    }
    t.app.show_session_picker();
}

/// What `-r` shows once a session is picked, until its jars have answered.
fn session_to_restore(t: &mut Many) {
    let saved = crate::sysinfo::epoch_secs() - 7_200;
    let name = "SAFFRON_CUMIN";
    let mut manifest = Manifest::one_project(1, saved, name, "/src/web", Vec::new());
    left_by_a_gone_spyc(&mut manifest);
    t.app
        .show_the_one_to_restore(&format!("taking over {name}"), manifest);
}

fn shell_history(t: &mut Many) {
    for line in ["cargo build", "git log --oneline", "make check"] {
        t.app.state.history.push(line);
    }
    t.app.show_history_popup();
}

fn command_history(t: &mut Many) {
    for line in ["remote add studio", "hints off", "grep keys"] {
        t.app.state.command_history.push(line);
    }
    t.app
        .show_history_editor(crate::app::session::EditedHistory::Command);
}

fn jumps(t: &mut Many) {
    for dir in ["/src/web", "/src/api/tests", "~/notes"] {
        t.app.state.jump_history.push(dir);
    }
    t.app.show_jump_history_popup();
}

/// The keys the list in view shows, `Enter go, s seen`.
pub(super) fn keys(app: &App) -> String {
    let view = app.view.project().pager.as_ref().expect("a list");
    let keys = view.list_keys.expect("its keys").shown().iter();
    let keys: Vec<String> = keys
        .map(|key| format!("{} {}", key.key, key.words))
        .collect();
    keys.join(", ")
}

fn pager(app: &mut App) -> &mut PagerView {
    app.view.project_mut().pager.as_mut().expect("a list")
}

/// Runs `test` with `list` open in a terminal of `size`.
fn opened(list: &List, size: (u16, u16), test: impl FnOnce(&mut Many)) {
    with_hosts(&["build", "gpu", "studio"], |t| {
        t.app.view.term_size = size;
        (list.open)(t);
        test(t);
    });
}

/// A list as it is drawn: its box in the frame, and the frame.
struct Drawn {
    buf: Buffer,
    area: Rect,
    /// The row its list begins on, under its keys and its columns' names.
    top: u16,
}

fn draw(app: &mut App) -> Drawn {
    let buf = drawn(app);
    let area = pager_inner_area(buf.area, pager(app));
    let top = pager(app).last_content_area.get().y;
    Drawn { buf, area, top }
}

impl Drawn {
    fn row(&self, y: u16) -> String {
        let cells = (self.area.left()..self.area.right()).map(|x| self.buf[(x, y)].symbol());
        cells.collect()
    }

    /// The box's rows, a date and a time of day in them always the same.
    fn rows(&self) -> Vec<String> {
        let date = regex::Regex::new(r"\b\d{4}-\d\d-\d\d\b").unwrap();
        let clock = regex::Regex::new(r"\b\d\d:\d\d\b").unwrap();
        (self.area.top()..self.area.bottom())
            .map(|y| {
                let row = self.row(y);
                let row = date.replace_all(&row, "2026-12-30");
                clock.replace_all(&row, "14:25").into_owned()
            })
            .collect()
    }

    fn title(&self) -> String {
        let row = self.row(self.area.y);
        row.trim_matches(['\u{250c}', '\u{2500}', '\u{2510}', ' '])
            .to_owned()
    }

    /// How many rows of keys it has, over the rule.
    fn key_rows(&self) -> u16 {
        let rule = |y: &u16| self.row(*y).starts_with('\u{251c}');
        let rule = (self.area.top()..self.area.bottom()).find(rule);
        rule.map_or(0, |y| y - self.area.y - 1)
    }

    /// The rows the list has inside the box, under its keys and its columns'
    /// names, which take one row at most.
    fn list_rows(&self) -> std::ops::Range<u16> {
        let keys = self.key_rows();
        let from = self.area.y + 1 + keys + u16::from(keys > 0);
        assert!((from..=from + 1).contains(&self.top), "{} rows", self.top);
        self.top..self.area.bottom() - 1
    }

    /// The text drawn on row `y` of the list and the column it starts in, or
    /// `None` below the last. The `…` of one cut at the edge is no text of the list's.
    fn text(&self, y: u16) -> Option<(u16, String)> {
        let row = self.row(y);
        let text = row.trim_matches('\u{2502}');
        let from = text.len() - text.trim_start().len() + 1;
        let text = text.trim();
        let text = text.strip_suffix('…').unwrap_or(text);
        (!text.is_empty() && text != "~" && text != "[EOF]")
            .then(|| (self.area.x + u16::try_from(from).unwrap(), text.to_owned()))
    }

    /// Under each row down to the rule, what its cells are drawn in: `B` bold,
    /// `d` dim.
    fn weights(&self) -> Vec<String> {
        let mut out = Vec::new();
        for y in self.area.y..self.list_rows().start {
            out.push(self.row(y).trim_end().to_owned());
            let cell = |x| match &self.buf[(x, y)] {
                cell if cell.symbol() == " " => ' ',
                cell if cell.modifier.contains(Modifier::BOLD) => 'B',
                cell if cell.modifier.contains(Modifier::DIM) => 'd',
                _ => ' ',
            };
            let weights: String = (self.area.left()..self.area.right()).map(cell).collect();
            out.push(weights.trim_end().to_owned());
        }
        out
    }
}

/// Every list at 60, 100 and 160 columns, and at 100 in short windows.
#[test]
fn each_list_as_it_is_drawn() {
    for list in LISTS {
        let mut frames = Vec::new();
        for (w, h) in [(60, 24), (100, 24), (160, 24), (100, 12), (100, 8)] {
            opened(&list, (w, h), |t| {
                let shown = draw(&mut t.app);
                // A long one is cut at the border.
                let room = usize::from(shown.area.width) - 4;
                let title: String = list.title.chars().take(room).collect();
                assert_eq!(shown.title(), title.trim_end(), "{} at {w}x{h}", list.name);
                let rows = shown.rows().join("\n");
                frames.push(format!("{w} by {h}\n{rows}"));
            });
        }
        insta::assert_snapshot!(format!("list_{}", list.name), frames.join("\n\n"));
    }
}

/// A key is bold and its words are dim, with colour and with none.
#[test]
fn a_key_stands_out_with_colour_and_with_none() {
    let mut both = Vec::new();
    for mono in [false, true] {
        opened(&HOSTS, (100, 24), |t| {
            t.app.view.theme.mono = mono;
            both.push(draw(&mut t.app).weights().join("\n"));
        });
    }
    assert_eq!(both[0], both[1]);
    insta::assert_snapshot!("list_keys_weights", both[0]);
}

/// A press on each row that is drawn is on the line drawn there, whatever the
/// keys above take, scrolled or not. One on the keys selects nothing and closes
/// nothing.
#[test]
fn a_press_is_on_the_row_it_points_at() {
    let _lock = crate::mouse_test_lock();
    crate::set_mouse_capture_for_test(true);
    let mut seen = BTreeSet::new();
    for list in LISTS {
        for size in [
            (160, 24),
            (100, 24),
            (60, 24),
            (44, 24),
            (34, 24),
            (100, 12),
            (100, 8),
        ] {
            opened(&list, size, |t| {
                let what = format!("{} at {size:?}", list.name);
                let shown = draw(&mut t.app);
                seen.insert((list.name, shown.key_rows()));
                for y in shown.area.y + 1..shown.list_rows().start {
                    press_at(&mut t.app, (shown.area.x + 3, y));
                    assert!(
                        pager(&mut t.app).visual.is_none(),
                        "{what}: the keys' row {y}"
                    );
                }
                rows_are_where_they_are_drawn(&mut t.app, &shown, &what);
                let first = shown.list_rows().start;
                for _ in 0..2 {
                    mouse(
                        &mut t.app,
                        MouseEventKind::ScrollDown,
                        (shown.area.x + 3, first),
                    );
                    let shown = draw(&mut t.app);
                    rows_are_where_they_are_drawn(&mut t.app, &shown, &what);
                }
            });
        }
    }
    crate::set_mouse_capture_for_test(false);
    for rows in 0..=3 {
        for list in ["hosts", "projects", "agents", "worktrees", "history"] {
            assert!(seen.contains(&(list, rows)), "{list}, {rows} rows of keys");
        }
    }
}

/// Left down and up at `at`, which moves nothing.
fn press_at(app: &mut App, at: (u16, u16)) {
    mouse(app, MouseEventKind::Down(MouseButton::Left), at);
}

fn rows_are_where_they_are_drawn(app: &mut App, shown: &Drawn, what: &str) {
    let lines: Vec<String> = pager(app).lines.iter().map(ToString::to_string).collect();
    let mut checked = 0;
    for y in shown.list_rows() {
        let Some((x, text)) = shown.text(y) else {
            continue;
        };
        let of: Vec<usize> = (0..lines.len())
            .filter(|i| lines[*i].contains(&text))
            .collect();
        press_at(app, (x, y));
        let pressed = pager(app).visual.map(|v| v.anchor);
        mouse(app, MouseEventKind::Up(MouseButton::Left), (x, y));
        let pressed = pressed.unwrap_or_else(|| panic!("{what}: nothing at {y}, {text:?}"));
        assert!(
            of.contains(&pressed),
            "{what}: {text:?} is {of:?}, not {pressed}"
        );
        checked += usize::from(of.len() == 1);
    }
    assert!(checked > 0, "{what}: no row checked in {lines:#?}");
}

/// The wheel over the keys scrolls the list, as it does over its rows: the keys
/// stay, and the list moves under them.
#[test]
fn the_wheel_moves_the_list_and_not_its_keys() {
    let _lock = crate::mouse_test_lock();
    crate::set_mouse_capture_for_test(true);
    for on_the_keys in [false, true] {
        opened(&JUMPS, (100, 24), |t| {
            press(t, KeyCode::Char('q'));
            for n in 0..60 {
                t.app.state.jump_history.push(&format!("/src/{n}"));
            }
            t.app.show_jump_history_popup();
            let before = draw(&mut t.app);
            let first = before.list_rows().start;
            let y = if on_the_keys {
                before.area.y + 1
            } else {
                first
            };
            mouse(
                &mut t.app,
                MouseEventKind::ScrollDown,
                (before.area.x + 3, y),
            );
            let after = draw(&mut t.app);
            assert_eq!(after.list_rows(), before.list_rows());
            for y in before.area.y..first {
                assert_eq!(after.row(y), before.row(y), "on the keys: {on_the_keys}");
            }
            assert_ne!(
                after.row(first),
                before.row(first),
                "on the keys: {on_the_keys}"
            );
        });
    }
    crate::set_mouse_capture_for_test(false);
}

/// The agents' keys are others on a thread, and the rows stay where they are.
#[test]
fn the_rows_stay_as_the_keys_change() {
    let mut other = 0;
    for w in 44..80 {
        opened(&AGENTS, (w, 24), |t| {
            let before = draw(&mut t.app);
            highlight(t, " #1 ");
            settle(t, 65, &mut RunCtx::for_test());
            let after = draw(&mut t.app);
            assert_eq!(after.list_rows(), before.list_rows(), "{w} columns");
            let keys = |shown: &Drawn| shown.weights();
            assert_ne!(keys(&after), keys(&before), "{w} columns: the keys");
            // One row of a thread's keys would do where an agent's take two.
            let last = after.row(after.area.y + after.key_rows());
            other += usize::from(last.trim_matches(['\u{2502}', ' ']).is_empty());
        });
    }
    assert!(other > 0, "premise: a width where they take fewer rows");
}

/// A copy of a list has its title and its rows, not its keys.
#[test]
fn a_copy_has_the_title_and_the_rows() {
    for list in [HOSTS, WORKTREES, JUMPS] {
        opened(&list, (100, 24), |t| {
            draw(&mut t.app);
            let rows: Vec<String> = pager(&mut t.app)
                .lines
                .iter()
                .map(ToString::to_string)
                .collect();
            let want = format!("# {}\n\n{}", list.title, rows.join("\n"));
            for key in ['y', 'Y'] {
                let copies = t.app.handle_key(key_of(key)).unwrap();
                let copied = copies.iter().find_map(|effect| match effect {
                    Effect::CopyToPagerClipboard { text, .. } => Some(text.clone()),
                    _ => None,
                });
                // `y` copies the rows alone.
                let copied = copied.unwrap_or_else(|| panic!("{key} copied nothing"));
                assert!(want.ends_with(&copied), "{} {key}: {copied:?}", list.name);
                assert!(
                    copied.ends_with(&rows.join("\n")),
                    "{} {key}: {copied:?}",
                    list.name
                );
            }
        });
    }
}

const fn key_of(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

/// The row that is highlighted is drawn, whatever the keys take of the window:
/// as the list opens far down, after a page, at either end, at a search's hit
/// and in a window that has become a smaller one.
#[test]
fn the_highlighted_row_is_always_in_view() {
    let paths: Vec<String> = (0..60)
        .map(|n| format!("/src/web.worktrees/n{n}n"))
        .collect();
    let trees: Vec<(&str, &str, u64)> = (60..)
        .zip(&paths)
        .map(|(m, p)| (p.as_str(), "b", m))
        .collect();
    let in_view = |app: &mut App, what: &str| {
        let shown = draw(app);
        let view = pager(app);
        let line = view.lines[view.picker_cursor.expect("a highlight")].to_string();
        let on = |y| shown.text(y).is_some_and(|(_, text)| line.contains(&text));
        assert!(
            shown.list_rows().any(on),
            "{what}: {line:?}\n{:#?}",
            shown.rows()
        );
    };
    with_hosts(&[], |t| {
        for size in [(160, 24), (60, 24), (34, 24), (100, 12), (100, 8)] {
            for start in [0, 9, 15, 17, 18, 19, 20, 21, 59] {
                t.app.clear_pager();
                t.app.handle_resize(size.0, size.1);
                t.app.open_dated_worktrees(&paths[start], &trees, true);
                in_view(&mut t.app, &format!("{size:?}, opened on {start}"));
            }
            for typed in ["g", "jjjjj", "G", "kkk", "/n30n\n", "g/n59n\n"] {
                for c in typed.chars() {
                    let code = if c == '\n' {
                        KeyCode::Enter
                    } else {
                        KeyCode::Char(c)
                    };
                    press(t, code);
                }
                in_view(&mut t.app, &format!("{size:?}, after {typed:?}"));
            }
            for (w, h) in [(size.0, size.1 - 4), (40, size.1 - 6), (160, 40), (60, 16)] {
                t.app.handle_resize(w, h.max(8));
                in_view(&mut t.app, &format!("{size:?}, then {w} by {h}"));
            }
        }
    });
}
