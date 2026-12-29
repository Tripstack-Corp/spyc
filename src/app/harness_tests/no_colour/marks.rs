//! Every place spyc marks a cell or a run of cells, and that the mark shows
//! with no colour to show it (#2601).

use super::super::clicks::{drawn, listing, mouse};
use super::super::many_agents::with_projects;
use super::super::project_tabs::{agent_tab_in, now, report_at};
use super::super::projects_open::leader;
use super::*;
use crate::app::mouse::{ChromeSelection, ListSelection};
use crate::ui::pager::PlacementCursor;
use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::buffer::{Buffer, Cell};

type At = (u16, u16);
/// A cell of a mark, a cell beside it, and what the two are.
type Pair = (At, At, &'static str);
/// Puts the mark on the screen and says where.
type Case = fn(&mut App) -> Vec<Pair>;

/// Where `text` is drawn, top to bottom.
fn all(app: &mut App, text: &str) -> Vec<At> {
    let buf = drawn(app);
    let mut found = Vec::new();
    for y in 0..buf.area.height {
        let row: Vec<&str> = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
        for x in 0..row.len() {
            if row[x..].concat().starts_with(text) {
                found.push((u16::try_from(x).unwrap(), y));
            }
        }
    }
    assert!(!found.is_empty(), "{text:?} is not drawn:\n{buf:?}");
    found
}

/// Where `text` is drawn last: in a popup, over the list that may hold it too.
fn at(app: &mut App, text: &str) -> At {
    *all(app, text).last().unwrap()
}

const fn right((x, y): At, by: u16) -> At {
    (x + by, y)
}

/// A pager over `lines`, with `query` searched for unless it's empty.
fn paged(app: &mut App, lines: &[&str], query: &str) {
    let lines = lines.iter().map(|l| (*l).to_string()).collect();
    let mut view = PagerView::new_plain("a pager", lines);
    if !query.is_empty() {
        view.begin_search();
        query.chars().for_each(|c| view.search_push_char(c));
        assert!(view.commit_search(20), "premise: a hit");
    }
    app.view.project_mut().pager = Some(view);
}

fn pager(app: &mut App) -> &mut PagerView {
    app.view.project_mut().pager.as_mut().unwrap()
}

/// Give the pane to a program that prints `bytes`, a `printf` format, once the
/// pane has its size, then `done` in the last row.
fn program(app: &mut App, bytes: &str) {
    use crate::pane::engine::TerminalScreen as _;
    let dir = app.state.cur().listing.dir.clone();
    app.open_landed_tab(&crate::test_programs::runs_once_written(&dir.join("go")));
    drawn(app);
    std::fs::write(
        dir.join("ready"),
        format!("printf '{bytes}\\033[99;1Hdone'"),
    )
    .unwrap();
    std::fs::rename(dir.join("ready"), dir.join("go")).unwrap();
    let mut patience = crate::patience::Patience::new("the program to paint");
    loop {
        app.drain_pane_output();
        let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
        if tabs.active().with_screen(|s| s.contents().contains("done")) {
            break;
        }
        patience.tick(String::new);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn drag(app: &mut App, from: At, to: At) {
    mouse(app, MouseEventKind::Down(MouseButton::Left), from);
    mouse(app, MouseEventKind::Drag(MouseButton::Left), to);
    assert!(app.view.pane_selection.is_some(), "premise: a drag");
}

fn drag_chrome(app: &mut App, (x, y): At, cells: u16) {
    app.view.chrome_selection = Some(ChromeSelection {
        y,
        anchor_col: x,
        focus_col: x + cells - 1,
        whole_row: false,
    });
}

fn list(app: &mut App) {
    app.seed_rows(&["aaa.rs", "bbb.rs", "ccc.rs", "ddd.rs"]);
    app.state.active_project_mut().left.cursor.index = 1;
}

fn list_cursor(app: &mut App) -> Vec<Pair> {
    list(app);
    vec![(
        at(app, "bbb"),
        at(app, "ccc"),
        "the cursor's row and another",
    )]
}

fn list_drag(app: &mut App) -> Vec<Pair> {
    list(app);
    app.view.list_selection = Some(ListSelection {
        side: state::Side::Left,
        anchor: 0,
        focus: 2,
        full_path: false,
        on_mark: false,
        pressed: (0, 1),
    });
    let [a, b, c, d] = ["aaa", "bbb", "ccc", "ddd"].map(|name| at(app, name));
    vec![
        (c, d, "a selected row and another"),
        (b, a, "the cursor's row and a selected one"),
        (b, c, "the cursor's row and a selected one"),
    ]
}

fn list_removal(app: &mut App) -> Vec<Pair> {
    list(app);
    let doomed = app.state.cur().listing.dir.join("ccc.rs");
    app.state.pending_delete_preview = Some(vec![doomed]);
    let question = Prompt::simple(PromptKind::RemoveConfirm, "remove? ");
    app.state.mode = Mode::Prompting(question);
    let [b, c, d] = ["bbb", "ccc", "ddd"].map(|name| at(app, name));
    vec![
        (c, d, "a row to be removed and another"),
        (c, b, "a row to be removed and the cursor's"),
    ]
}

/// The `!?` editor over `echo word`, once `typed`: its cursor at `col`.
fn history(app: &mut App, typed: &str, col: u16) -> Vec<Pair> {
    for command in ["echo old", "echo word"] {
        app.state.history.push(command);
    }
    app.show_history_popup();
    for c in typed.chars() {
        app.handle_key(key(c)).unwrap();
    }
    let cursor = right(at(app, "echo word"), col);
    let mut pairs = vec![(cursor, right(cursor, 1), "the cursor and the next cell")];
    if col > 0 {
        let before = (cursor.0 - 1, cursor.1);
        pairs.push((cursor, before, "the cursor and the cell before"));
    }
    pairs
}

fn history_h(app: &mut App) -> Vec<Pair> {
    history(app, "0llh", 1)
}

fn history_end(app: &mut App) -> Vec<Pair> {
    history(app, "0$", 8)
}

fn history_insert(app: &mut App) -> Vec<Pair> {
    history(app, "0li", 1)
}

fn prompt(app: &mut App) -> Vec<Pair> {
    let mut prompt = Prompt::shell(PromptKind::ShellCmd, "> ");
    prompt.buffer = "typed".into();
    let editor = prompt.editor.as_mut().unwrap();
    editor.set_content("typed");
    editor.cursor = 2;
    app.state.mode = Mode::Prompting(prompt);
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .unwrap();
    let Mode::Prompting(prompt) = &app.state.mode else {
        panic!("premise: Esc keeps the prompt");
    };
    let col = u16::try_from(prompt.editor.as_ref().unwrap().cursor).unwrap();
    let cursor = right(at(app, "typed"), col);
    vec![(cursor, right(cursor, 1), "the cursor and the next cell")]
}

const TEXT: [&str; 5] = [
    "plain one",
    "hit two",
    "hit three",
    "plain four",
    "hit five",
];

fn hits(app: &mut App) -> Vec<Pair> {
    paged(app, &TEXT, "hit");
    let [plain, current, other] = ["plain one", "hit two", "hit three"].map(|l| at(app, l));
    vec![
        (other, at(app, "plain four"), "a hit and another row"),
        (current, plain, "the current hit and another row"),
        (current, other, "the current hit and the next"),
    ]
}

fn picker_on_a_hit(app: &mut App) -> Vec<Pair> {
    paged(app, &TEXT, "hit");
    pager(app).picker_cursor = Some(2);
    let row = at(app, "hit three");
    vec![
        (row, at(app, "hit two"), "the picker's row and a hit"),
        (row, at(app, "plain four"), "the picker's row and another"),
    ]
}

/// `^v` at `row`, on the second character.
fn placed(app: &mut App, row: usize) -> Vec<Pair> {
    paged(app, &TEXT, "hit");
    pager(app).placement = Some(PlacementCursor {
        row,
        col: 1,
        kind: crate::ui::pager::VisualKind::Block,
    });
    let start = at(app, TEXT[row]);
    let cursor = right(start, 1);
    vec![
        (cursor, start, "the cursor and the cell before"),
        (cursor, right(cursor, 1), "the cursor and the next cell"),
    ]
}

fn placed_on_plain(app: &mut App) -> Vec<Pair> {
    placed(app, 0)
}

fn placed_on_a_hit(app: &mut App) -> Vec<Pair> {
    placed(app, 2)
}

fn placed_line(app: &mut App) -> Vec<Pair> {
    paged(app, &TEXT, "hit");
    pager(app).placement = Some(PlacementCursor {
        row: 2,
        col: 0,
        kind: crate::ui::pager::VisualKind::Line,
    });
    let row = at(app, "hit three");
    vec![
        (row, at(app, "hit two"), "the first `V`'s row and a hit"),
        (
            row,
            at(app, "plain four"),
            "the first `V`'s row and another",
        ),
    ]
}

fn visual_line(app: &mut App) -> Vec<Pair> {
    paged(app, &TEXT, "hit");
    pager(app).enter_visual();
    let sel = pager(app).visual.as_mut().unwrap();
    (sel.anchor, sel.cursor) = (0, 3);
    vec![
        (
            at(app, "plain four"),
            at(app, "plain one"),
            "the cursor's row and a selected one",
        ),
        (
            right(at(app, "plain four"), 15),
            right(at(app, "plain one"), 15),
            "the same past the text",
        ),
        (
            at(app, "hit three"),
            at(app, "hit five"),
            "a selected hit and another",
        ),
    ]
}

/// A selection of columns 1 to 3 of `row`, its cursor at the end.
fn visual_cells(app: &mut App, kind: crate::ui::pager::VisualKind, row: usize) -> Vec<Pair> {
    paged(app, &TEXT, "hit");
    pager(app).enter_visual();
    let sel = pager(app).visual.as_mut().unwrap();
    (sel.anchor, sel.cursor, sel.kind) = (row, row, kind);
    (sel.anchor_col, sel.cursor_col) = (1, 3);
    let start = at(app, TEXT[row]);
    let cells = [0, 1, 2, 3, 4].map(|by| right(start, by));
    vec![
        (cells[1], cells[0], "the selection and the cell before"),
        (cells[3], cells[2], "the cursor and the selection"),
        (cells[3], cells[4], "the cursor and the cell after"),
    ]
}

fn visual_block(app: &mut App) -> Vec<Pair> {
    visual_cells(app, crate::ui::pager::VisualKind::Block, 0)
}

fn visual_chars_on_a_hit(app: &mut App) -> Vec<Pair> {
    visual_cells(app, crate::ui::pager::VisualKind::Char, 2)
}

/// A drag over `mno`, in a program that printed `bytes` and then `lmnop`.
fn dragged(app: &mut App, bytes: &str) -> Vec<Pair> {
    program(app, &format!("\\033[?25l{bytes}lmnop"));
    let text = at(app, "lmnop");
    drag(app, right(text, 1), right(text, 3));
    let cells = [0, 1, 3, 4].map(|by| right(text, by));
    vec![
        (cells[1], cells[0], "the drag and the cell before"),
        (cells[2], cells[3], "the drag and the cell after"),
    ]
}

fn drag_plain(app: &mut App) -> Vec<Pair> {
    dragged(app, "")
}

fn drag_painted(app: &mut App) -> Vec<Pair> {
    dragged(app, "\\033[44m\\033[2J\\033[H")
}

fn drag_background(app: &mut App) -> Vec<Pair> {
    dragged(app, "\\033[44m")
}

fn drag_reversed(app: &mut App) -> Vec<Pair> {
    dragged(app, "\\033[7m")
}

/// A program that paints its whole screen and three rows of its own on it.
fn painted_rows(app: &mut App) -> Vec<Pair> {
    program(
        app,
        "\\033[?25l\\033[44m\\033[2J\\033[Hfirst\\r\\n\\033[46mchosen\\033[44m\\r\\nsecond\\r\\n\\033[7mturned\\033[27m\\r\\nthird",
    );
    let [first, chosen, second, turned, third] =
        ["first", "chosen", "second", "turned", "third"].map(|t| at(app, t));
    vec![
        (chosen, first, "a row of another background"),
        (chosen, second, "a row of another background"),
        (turned, second, "a row in reverse video"),
        (turned, third, "a row in reverse video"),
    ]
}

/// The same with a row the program left in the terminal's own background, as
/// `mc` leaves its command line.
fn painted_but_a_row(app: &mut App) -> Vec<Pair> {
    program(
        app,
        "\\033[?25l\\033[44m\\033[2J\\033[Hfirst\\r\\n\\033[46mchosen\\033[44m\\r\\n\\033[49m\\033[2Kbare\\r\\n\\033[44msecond",
    );
    let [first, chosen, bare, second] = ["first", "chosen", "bare", "second"].map(|t| at(app, t));
    vec![
        (chosen, first, "a row of another background"),
        (bare, second, "a row of none"),
    ]
}

fn pane_cursor(app: &mut App) -> Vec<Pair> {
    program(app, "\\033[44m\\033[2J\\033[Hlmnop");
    let end = at(app, "done");
    vec![(right(end, 4), right(end, 3), "the pane's cursor")]
}

/// `^a u`'s label on an address a program printed after `bytes`.
fn labelled(app: &mut App, bytes: &str) -> Vec<Pair> {
    let url = "https://example.com/a";
    program(app, &format!("\\033[?25l{bytes}{url}\\033[0m"));
    let start = at(app, url);
    app.open_quick_select();
    assert!(app.view.quick_select.is_some(), "premise: a label");
    vec![(start, right(start, 1), "the label and what it labels")]
}

fn label_plain(app: &mut App) -> Vec<Pair> {
    labelled(app, "")
}

fn label_background(app: &mut App) -> Vec<Pair> {
    labelled(app, "\\033[46m")
}

fn label_reversed(app: &mut App) -> Vec<Pair> {
    labelled(app, "\\033[7m")
}

fn label_reversed_background(app: &mut App) -> Vec<Pair> {
    labelled(app, "\\033[7;46m")
}

fn menu(app: &mut App) -> Vec<Pair> {
    app.open_entry_menu();
    let menu = app.view.chord_hint.as_mut().expect("premise: a menu");
    menu.menu.as_mut().unwrap().selected = Some(0);
    let rows = menu.rows.clone();
    let [first, second] = [0, 1].map(|i: usize| at(app, &rows[i].1));
    vec![(first, second, "the menu's row and the next")]
}

fn harpoon(app: &mut App) -> Vec<Pair> {
    let dir = app.state.cur().listing.dir.clone();
    let mut slots = crate::state::Harpoon::default();
    slots.slots = vec![dir.join("slot-a"), dir.join("slot-b")];
    slots.project = dir;
    app.state.cur_mut().harpoon = Some(slots);
    app.view.harpoon_menu = Some(crate::app::HarpoonMenu {
        cursor: 0,
        delete_armed: false,
    });
    vec![(at(app, "slot-a"), at(app, "slot-b"), "the slot's row")]
}

/// A hidden character's mark, on a row and on one that is itself marked.
fn hidden_mark(app: &mut App, select: bool) -> Vec<Pair> {
    paged(app, &["ab\u{200b}cd", "hit\u{200b}cd", "end"], "hit");
    if select {
        pager(app).enter_visual();
        pager(app).visual.as_mut().unwrap().cursor = 1;
    }
    let mark = "<U+200B>cd";
    all(app, mark)
        .into_iter()
        .take(2)
        .flat_map(|start| {
            [
                (start, (start.0 - 1, start.1), "a mark and the text before"),
                (
                    right(start, 7),
                    right(start, 8),
                    "a mark and the text after",
                ),
            ]
        })
        .collect()
}

fn hidden_marks(app: &mut App) -> Vec<Pair> {
    hidden_mark(app, false)
}

fn hidden_marks_selected(app: &mut App) -> Vec<Pair> {
    hidden_mark(app, true)
}

/// The agent board (`Space b`) over three agents that need the user, with
/// `query` searched for unless it's empty.
fn board(app: &mut App, query: &str) -> Vec<Pair> {
    let (id, home) = (app.state.active, app.state.cur().listing.dir.clone());
    for tab in 0..3 {
        agent_tab_in(app, id, &home, "claude");
        let blocked = crate::pane::AgentActivity::Blocked;
        report_at(app, id, tab, blocked, now());
    }
    leader(app, 'b');
    if !query.is_empty() {
        let view = pager(app);
        view.begin_search();
        query.chars().for_each(|c| view.search_push_char(c));
        assert!(view.commit_search(20), "premise: a hit");
    }
    let on = pager(app).picker_cursor.expect("premise: the board");
    let rows = [1, 2, 3].map(|n| at(app, &format!("tab {n}  ")));
    let (on, off) = (rows[on - 1], rows[on % 3]);
    let mut pairs = vec![(on, off, "the highlighted agent and another")];
    if query.is_empty() {
        pairs.push((on, at(app, "Needs you (3)"), "the same and a heading"));
    }
    pairs
}

fn board_row(app: &mut App) -> Vec<Pair> {
    board(app, "")
}

fn board_row_on_a_hit(app: &mut App) -> Vec<Pair> {
    board(app, "needs you")
}

/// Two tabs: the label of the one not in view and of the one that is.
fn two_tabs(app: &mut App) -> (At, At) {
    app.open_landed_tab("cat");
    app.open_landed_tab("cat");
    let row = at(app, "[2]").1;
    let labels: Vec<At> = all(app, "cat").into_iter().filter(|c| c.1 == row).collect();
    assert_eq!(labels.len(), 2, "premise: two labels");
    (labels[0], labels[1])
}

fn tab_bar(app: &mut App) -> Vec<Pair> {
    let (other, active) = two_tabs(app);
    vec![(active, other, "the active tab and the other")]
}

fn drag_active_tab(app: &mut App) -> Vec<Pair> {
    let (_, active) = two_tabs(app);
    drag_chrome(app, active, 2);
    vec![(right(active, 1), right(active, 2), "the drag and the rest")]
}

const CASES: &[(&str, Case)] = &[
    ("the list's cursor", list_cursor),
    ("a drag over the list", list_drag),
    ("rows to be removed", list_removal),
    ("`!?` after `h`", history_h),
    ("`!?` after `$`", history_end),
    ("`!?` in Insert", history_insert),
    ("a prompt in Normal", prompt),
    ("a pager's hits", hits),
    ("a picker's row on a hit", picker_on_a_hit),
    ("`^v` on a plain row", placed_on_plain),
    ("`^v` on a hit", placed_on_a_hit),
    ("the first `V`", placed_line),
    ("`V` over rows", visual_line),
    ("`^v^v` over columns", visual_block),
    ("a drag over a hit", visual_chars_on_a_hit),
    ("a hidden character's mark", hidden_marks),
    ("a hidden character's mark under `V`", hidden_marks_selected),
    ("a drag over plain text", drag_plain),
    ("a drag over a painted screen", drag_painted),
    ("a drag over a background", drag_background),
    ("a drag over reversed text", drag_reversed),
    ("a painted program's rows", painted_rows),
    ("a painted program's bare row", painted_but_a_row),
    ("the pane's cursor", pane_cursor),
    ("a label on plain text", label_plain),
    ("a label on a background", label_background),
    ("a label on reversed text", label_reversed),
    ("a label on both", label_reversed_background),
    ("a menu's row", menu),
    ("the harpoon menu's row", harpoon),
    ("the agent board's row", board_row),
    ("the agent board's row on a hit", board_row_on_a_hit),
    ("the active tab", tab_bar),
    ("a drag over the active tab", drag_active_tab),
];

/// The palettes a mark has to show in: the default, made for a dark terminal;
/// one a `[colors]` table makes for a light one; and mono, by `C`, in a
/// terminal that asks for its colours.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Palette {
    Dark,
    Light,
    Mono,
}

impl Palette {
    fn put_on(self, app: &mut App) {
        if self == Self::Light {
            let light = toml::from_str(
                r##"
                file = "#343b58"
                cursor_bg = "#99a7df"
                cursor_bg_dim = "#d0d5e3"
                cursor_fg = "black"
                pick = "#8f5e15"
                other = "white"
                prompt_prefix = "#8f5e15"
                delete_warning = "light_red"
                "##,
            );
            app.view.theme = app.view.theme.clone().with_overrides(&light.unwrap());
        }
        if self == Self::Mono {
            app.view.theme.mono = true;
        } else {
            app.view.set_colours(colours(true));
        }
    }

    /// What sets one cell apart from another: reverse video and an underline
    /// where there is no colour, since bold alone is too little to find a
    /// cursor by.
    fn look(self, cell: &Cell) -> (Color, Color, Modifier) {
        let modifier = cell.modifier & (Modifier::REVERSED | Modifier::UNDERLINED);
        if self != Self::Mono {
            assert_eq!((cell.fg, cell.bg), (Color::Reset, Color::Reset));
        }
        (cell.fg, cell.bg, modifier)
    }
}

/// The next frame as the terminal gets it.
fn settled(app: &mut App) -> Buffer {
    let mut buf = drawn(app);
    app.view.settle_colours(&mut buf);
    buf
}

fn every_mark_shows_in(palette: Palette) {
    let mut hidden = Vec::new();
    let jars = super::super::jar_start::short_dir();
    for (name, case) in CASES {
        listing(|app, _| {
            app.take_stand_in_jars(&jars);
            palette.put_on(app);
            let pairs = case(app);
            let buf = settled(app);
            for (mark, beside, what) in pairs {
                let [mark, beside] = [mark, beside].map(|c| palette.look(&buf[c]));
                if mark == beside {
                    hidden.push(format!("{name}: {what}"));
                }
            }
        });
    }
    assert!(hidden.is_empty(), "alike in {palette:?}:\n{hidden:#?}");
}

#[test]
fn every_mark_shows_with_no_colour() {
    every_mark_shows_in(Palette::Dark);
}

#[test]
fn every_mark_shows_with_no_colour_in_a_light_palette() {
    every_mark_shows_in(Palette::Light);
}

#[test]
fn every_mark_shows_in_mono() {
    every_mark_shows_in(Palette::Mono);
}

/// Each dot of the agent board is drawn with no colour, and what one says is
/// told without it, by its shape and by the words of its row.
#[test]
fn the_agent_boards_dots_are_told_apart_with_no_colour() {
    use crate::pane::AgentActivity::{Blocked, Done, Waiting, Working};
    with_projects(&["aproj", "bproj"], 0, |t| {
        t.app.view.term_size = (100, 24);
        t.app.view.set_colours(colours(true));
        t.all_say(&[
            (1, Blocked, 1),
            (1, Done, 2),
            (1, Working, 3),
            (1, Waiting, 4),
        ]);
        leader(&mut t.app, 'b');
        for (dot, tab, word) in [
            ("\u{25a0}", 1, "needs you"),
            ("\u{25ca}", 2, "finished"),
            ("\u{25cf}", 3, "working"),
            ("\u{25cb}", 4, "waiting"),
        ] {
            let (_, y) = at(&mut t.app, &format!("bproj:{tab}"));
            let buf = settled(&mut t.app);
            let row: String = (0..100).map(|x| buf[(x, y)].symbol()).collect();
            assert!(row.contains(&format!("{dot} claude")), "{word}: {row}");
            assert!(row.contains(word), "{word}: {row}");
        }
    });
}

/// The next frame's rows as text.
fn rows(app: &mut App) -> Vec<String> {
    let buf = settled(app);
    (0..buf.area.height)
        .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

/// The mark of an agent that needs you and of one that finished, wherever
/// spyc draws them: on the tab bar, a project's chip, its `Space j` row and
/// the agent board. In colour both are a square, red or teal; with none they
/// differ by shape.
#[test]
fn needs_you_and_finished_differ_by_shape_with_no_colour() {
    use crate::pane::AgentActivity::{Blocked, Done};
    let palettes = [Palette::Dark, Palette::Light, Palette::Mono].map(Some);
    for palette in palettes.into_iter().chain([None]) {
        let finished = palette.map_or("\u{25a0}", |_| "\u{25ca}");
        with_projects(&["aproj", "bproj", "cproj"], 0, |t| {
            t.app.view.term_size = (120, 30);
            if let Some(palette) = palette {
                palette.put_on(&mut t.app);
            }
            t.agent(0);
            t.all_say(&[(0, Blocked, 1), (0, Done, 2), (1, Blocked, 3), (2, Done, 4)]);
            let shows = |app: &mut App, text: &str| {
                let rows = rows(app);
                let shown = rows.iter().any(|row| row.contains(text));
                assert!(shown, "{palette:?}: no {text:?} in {rows:#?}");
            };
            shows(&mut t.app, "[2]\u{25a0}");
            shows(&mut t.app, &format!("[3]{finished}"));
            shows(&mut t.app, "bproj \u{25a0}");
            shows(&mut t.app, &format!("cproj {finished}"));
            leader(&mut t.app, 'j');
            shows(&mut t.app, "[2] \u{25a0}");
            shows(&mut t.app, &format!("[3] {finished}"));
            t.app.handle_key(esc()).unwrap();
            leader(&mut t.app, 'b');
            for (place, dot) in [("bproj:1", "\u{25a0}"), ("cproj:1", finished)] {
                let y = usize::from(at(&mut t.app, place).1);
                let row = rows(&mut t.app).swap_remove(y);
                assert!(row.contains(&format!("{dot} claude")), "{palette:?}: {row}");
            }
        });
    }
}
