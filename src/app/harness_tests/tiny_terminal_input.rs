//! Below the size a frame is laid out in, input does nothing (#1874). The
//! frame is one line of notice there, so a click, a wheel, a drag or a key
//! lands on nothing drawn: it must not open, close, switch, scroll, focus or
//! copy what a full-size frame would have put under it. Only detach answers,
//! and the panes keep the size they had until the terminal grows back. Every
//! key, paste and click here goes through `App::handle_input`, as the
//! terminal's do: that is where the floor applies.

use super::clicks::{drawn, drawn_at, listing};
use super::*;
use crate::pane::Pane;
use crate::pane::engine::TerminalScreen;
use crate::pane::tabs::{PaneTabs, TabEntry, TabInfo};
use crossterm::event::{Event, MouseButton, MouseEvent, MouseEventKind};
use std::path::Path;

/// `(columns, rows)`: 24x9, 2x80 and 1x1 as the report writes them, rows
/// first. Each is under the floor on one side or both.
const SQUEEZED: [(u16, u16); 3] = [(9, 24), (80, 2), (1, 1)];

/// What a full-size frame shows before the terminal is squeezed.
#[derive(Clone, Copy, Debug)]
enum Showing {
    ListAndTwoTabs,
    Help,
    ObjectMenu,
}

fn cat(app: &mut App, dir: &Path, label: &str) -> TabEntry {
    let wake = app.make_pane_wake();
    let pane = Pane::spawn("cat", 10, 100, dir, &app.view.project().context_path, wake)
        .expect("spawn cat");
    TabEntry::new(pane, TabInfo::new(label, dir))
}

/// The list over a pane of two tabs, the first one active, and `showing` on
/// top.
fn arrange(app: &mut App, dir: &Path, showing: Showing) {
    app.state.learned.menu_seen = true;
    let one = cat(app, dir, "one");
    let two = cat(app, dir, "two");
    let mut tabs = PaneTabs::new(one);
    tabs.push(two);
    tabs.switch_to(0);
    app.runtime.project_mut().pane_tabs = Some(tabs);
    match showing {
        Showing::ListAndTwoTabs => {}
        Showing::Help => {
            app.apply(&Action::Help).expect("? opens help");
            assert!(app.view.project().pager.is_some(), "premise: help is up");
        }
        Showing::ObjectMenu => {
            app.apply(&Action::ContextMenu)
                .expect("the object menu opens");
            assert!(app.view.chord_hint.is_some(), "premise: the menu is up");
        }
    }
    drawn(app);
}

/// Everything a gesture or a key could change, as one comparable line.
/// Clipboard writes, directory changes and tab closes are effects, checked
/// apart.
fn what_input_could_change(app: &App) -> String {
    let project = app.state.active_project();
    let view = app.view.project();
    let pager = |p: &Option<PagerView>| p.as_ref().map(|p| (p.scroll, p.visual.is_some()));
    let tab = app.runtime.project().pane_tabs.as_ref().map(|t| {
        t.active_info()
            .label
            .as_given(crate::pane::tabs::AsGiven::ForTest)
            .to_owned()
    });
    format!(
        "cwd {:?} cursor {} focus {:?} zoom {:?} hidden {} vsplit {:?} mode {:?} tab {tab:?} \
         pagers {:?} {:?} {:?} {:?} menu {} harpoon {} drag {:?} {} {:?} selections {} {} chord {} quit {} detach {}",
        app.state.cur().listing.dir,
        app.state.cur().cursor.index,
        project.focus,
        project.pane.zoom,
        project.pane.pane_hidden,
        project.vsplit.as_ref().map(|v| v.focus),
        std::mem::discriminant(&app.state.mode),
        pager(&view.pager),
        pager(&view.pager_right),
        pager(&view.right_pager),
        pager(&view.scroll_pager),
        app.view.chord_hint.is_some(),
        app.view.harpoon_menu.is_some(),
        app.view.mouse_selection,
        app.view.project_drag.is_some(),
        app.view.mouse_press_forwarded,
        app.view.list_selection.is_some(),
        app.view.pane_selection.is_some(),
        app.state.resolver.is_pending(),
        app.state.quit_pending.is_some(),
        app.runtime.handover_state.asked,
    )
}

/// A mouse event at `(column, row)`, dispatched as the terminal's are.
fn mouse(app: &mut App, kind: MouseEventKind, (column, row): (u16, u16)) -> Vec<Effect> {
    let event = MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_input(Event::Mouse(event))
        .expect("a mouse event is handled")
}

/// A key, dispatched as the terminal's are.
fn input_key(app: &mut App, key: KeyEvent) -> Vec<Effect> {
    app.handle_input(Event::Key(key)).expect("a key is handled")
}

fn click(app: &mut App, at: (u16, u16)) -> Vec<Effect> {
    press(app, MouseButton::Left, at)
}

fn double_click(app: &mut App, at: (u16, u16)) -> Vec<Effect> {
    let mut effects = click(app, at);
    effects.extend(click(app, at));
    effects
}

fn press(app: &mut App, button: MouseButton, at: (u16, u16)) -> Vec<Effect> {
    let mut effects = mouse(app, MouseEventKind::Down(button), at);
    effects.extend(mouse(app, MouseEventKind::Up(button), at));
    effects
}

fn drag(app: &mut App, at: (u16, u16)) -> Vec<Effect> {
    let mut effects = mouse(app, MouseEventKind::Down(MouseButton::Left), at);
    effects.extend(mouse(app, MouseEventKind::Drag(MouseButton::Left), (0, 0)));
    effects.extend(mouse(app, MouseEventKind::Up(MouseButton::Left), (0, 0)));
    effects
}

type Gesture = (&'static str, fn(&mut App, (u16, u16)) -> Vec<Effect>);

fn gestures() -> [Gesture; 8] {
    [
        ("a click", click),
        ("a double-click", double_click),
        ("a right click", |app, at| {
            press(app, MouseButton::Right, at)
        }),
        ("a middle click", |app, at| {
            press(app, MouseButton::Middle, at)
        }),
        ("the wheel up", |app, at| {
            mouse(app, MouseEventKind::ScrollUp, at)
        }),
        ("the wheel down", |app, at| {
            mouse(app, MouseEventKind::ScrollDown, at)
        }),
        ("a drag", drag),
        ("motion", |app, at| mouse(app, MouseEventKind::Moved, at)),
    ]
}

/// The first gesture at `size` that acted, over every cell of the squeezed
/// frame.
fn first_act(app: &mut App, size: (u16, u16)) -> Option<String> {
    let before = what_input_could_change(app);
    for y in 0..size.1 {
        for x in 0..size.0 {
            for (name, gesture) in gestures() {
                let effects = gesture(app, (x, y));
                let after = what_input_could_change(app);
                if !effects.is_empty() || after != before {
                    return Some(format!(
                        "{name} at ({x}, {y}): effects {effects:?}\n  before {before}\n  after  {after}"
                    ));
                }
            }
        }
    }
    None
}

#[test]
fn below_the_floor_no_click_wheel_or_drag_acts() {
    let mut acted = Vec::new();
    for showing in [Showing::ListAndTwoTabs, Showing::Help, Showing::ObjectMenu] {
        for size in SQUEEZED {
            listing(|app, work| {
                arrange(app, work, showing);
                app.handle_resize(size.0, size.1);
                drawn(app);
                if let Some(act) = first_act(app, size) {
                    acted.push(format!("{showing:?} at {size:?}: {act}"));
                }
            });
        }
    }
    assert!(acted.is_empty(), "{}", acted.join("\n"));
}

/// A drag begun on a full-size frame and released after the terminal shrank
/// below the floor copies nothing, and the release a later full-size frame
/// sees has no drag left to finish.
#[test]
fn a_drag_cut_short_by_a_squeeze_does_not_act() {
    listing(|app, _| {
        app.set_pager(PagerView::new_plain(
            "page",
            (0..40).map(|i| format!("line {i}")).collect(),
        ));
        let at = drawn_at(app, "line 3");
        assert!(
            mouse(app, MouseEventKind::Down(MouseButton::Left), at).is_empty()
                && mouse(
                    app,
                    MouseEventKind::Drag(MouseButton::Left),
                    (at.0 + 4, at.1)
                )
                .is_empty(),
            "premise: pressing and dragging over the pager copies nothing yet"
        );
        assert!(
            app.view.mouse_selection.is_some(),
            "premise: the pager owns the drag"
        );
        app.handle_resize(80, 2);
        drawn(app);
        let mut effects = mouse(app, MouseEventKind::Drag(MouseButton::Left), (5, 1));
        effects.extend(mouse(app, MouseEventKind::Up(MouseButton::Left), (5, 1)));
        assert!(effects.is_empty(), "a squeezed release acted: {effects:?}");
        app.handle_resize(100, 24);
        drawn(app);
        let effects = mouse(app, MouseEventKind::Up(MouseButton::Left), (at.0 + 4, at.1));
        assert!(effects.is_empty(), "a later release acted: {effects:?}");
        assert!(app.view.mouse_selection.is_none(), "no drag is left owned");
    });
}

fn press_key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

/// Key sequences that act on a full-size frame: each moves, opens, focuses,
/// quits or types into something, and each ends no chord half-made.
fn acting_keys() -> Vec<(&'static str, Vec<KeyEvent>)> {
    vec![
        ("j", vec![key('j')]),
        ("Enter", vec![press_key(KeyCode::Enter)]),
        ("l", vec![key('l')]),
        ("?", vec![key('?')]),
        (":", vec![key(':')]),
        ("/", vec![key('/')]),
        ("x", vec![key('x')]),
        ("Q Q", vec![key('Q'), key('Q')]),
        ("Space n", vec![key(' '), key('n')]),
        ("^a j", vec![ctrl('a'), key('j')]),
        ("^a z", vec![ctrl('a'), key('z')]),
        ("^a Space n", vec![ctrl('a'), key(' '), key('n')]),
        ("Esc", vec![press_key(KeyCode::Esc)]),
    ]
}

/// The first key sequence at `size` that acted, or a paste that did.
fn first_key_act(app: &mut App) -> Option<String> {
    let before = what_input_could_change(app);
    for (name, keys) in acting_keys() {
        let mut effects = Vec::new();
        for k in keys {
            effects.extend(input_key(app, k));
        }
        let after = what_input_could_change(app);
        if !effects.is_empty() || after != before {
            return Some(format!(
                "{name}: effects {effects:?}\n  before {before}\n  after  {after}"
            ));
        }
    }
    let effects = app
        .handle_input(Event::Paste("pasted".to_string()))
        .expect("a paste is handled");
    let after = what_input_could_change(app);
    (!effects.is_empty() || after != before)
        .then(|| format!("a paste: effects {effects:?}\n  before {before}\n  after  {after}"))
}

#[test]
fn below_the_floor_no_key_acts() {
    let mut acted = Vec::new();
    for showing in [Showing::ListAndTwoTabs, Showing::Help, Showing::ObjectMenu] {
        for pane_focused in [false, true] {
            for size in SQUEEZED {
                listing(|app, work| {
                    arrange(app, work, showing);
                    if pane_focused {
                        app.state.active_project_mut().focus = state::Focus::Pane;
                    }
                    app.handle_resize(size.0, size.1);
                    drawn(app);
                    if let Some(act) = first_key_act(app) {
                        acted.push(format!(
                            "{showing:?}, pane focused {pane_focused}, at {size:?}: {act}"
                        ));
                    }
                });
            }
        }
    }
    assert!(acted.is_empty(), "{}", acted.join("\n"));
}

/// Detach answers below the floor in each of its forms: `^d` and `Space d`
/// from the list, `^a Space d` from the list and from the pane, where `^d` is
/// the program's and goes nowhere.
#[test]
fn below_the_floor_detach_still_works() {
    let forms: [(&str, Vec<KeyEvent>); 3] = [
        ("^d", vec![ctrl('d'), ctrl('d')]),
        ("Space d", vec![key(' '), key('d')]),
        ("^a Space d", vec![ctrl('a'), key(' '), key('d')]),
    ];
    for size in SQUEEZED {
        for (name, keys) in &forms {
            listing(|app, _| {
                app.state.session_name = Some("session".to_string());
                app.handle_resize(size.0, size.1);
                drawn(app);
                for k in keys {
                    input_key(app, *k);
                }
                assert!(
                    app.runtime.handover_state.asked,
                    "{name} at {size:?} detached"
                );
            });
        }
        // From the pane, whose tabs run outside a jar here, so detach answers
        // with why it can't: the answer is detach's own.
        listing(|app, work| {
            arrange(app, work, Showing::ListAndTwoTabs);
            app.state.active_project_mut().focus = state::Focus::Pane;
            app.handle_resize(size.0, size.1);
            drawn(app);
            let effects = input_key(app, ctrl('d'));
            assert!(
                effects.is_empty(),
                "^d reached the program at {size:?}: {effects:?}"
            );
            for k in [ctrl('a'), key(' '), key('d')] {
                input_key(app, k);
            }
            let said = app.state.flash.as_ref().map(|f| f.text.clone());
            assert!(
                said.as_deref().is_some_and(|s| s.contains("can't detach")),
                "^a Space d from the pane at {size:?} reached detach: {said:?}"
            );
        });
    }
}

/// Each tab's `(rows, cols)`, in tab order.
fn pane_sizes(app: &App) -> Vec<(u16, u16)> {
    app.runtime
        .project()
        .pane_tabs
        .as_ref()
        .expect("premise: the pane is open")
        .tabs()
        .iter()
        .map(|tab| tab.pane.with_screen(TerminalScreen::size))
        .collect()
}

/// Below the floor no resize reaches a pane: each keeps its rows and columns,
/// and the next size that fits lays them out again.
#[test]
fn below_the_floor_the_panes_keep_their_size() {
    listing(|app, work| {
        arrange(app, work, Showing::ListAndTwoTabs);
        app.handle_resize(100, 24);
        drawn(app);
        let laid_out = pane_sizes(app);
        for size in SQUEEZED {
            app.handle_resize(size.0, size.1);
            drawn(app);
            assert_eq!(pane_sizes(app), laid_out, "the panes at {size:?}");
        }
        app.handle_resize(120, 40);
        drawn(app);
        let grown = pane_sizes(app);
        assert!(
            grown
                .iter()
                .all(|&(rows, cols)| cols == 120 && rows > laid_out[0].0),
            "grown back to 120x40, the panes are {grown:?} (were {laid_out:?})"
        );
    });
}

/// What `end` does on a full-size frame, as one line with the listing's
/// directory written `WORK`, after `start` was typed below the floor, or
/// after nothing.
fn after_growing_back(start: Option<KeyEvent>, end: KeyEvent) -> String {
    let mut seen = String::new();
    listing(|app, work| {
        arrange(app, work, Showing::ListAndTwoTabs);
        app.handle_resize(9, 2);
        drawn(app);
        if let Some(start) = start {
            input_key(app, start);
        }
        app.handle_resize(100, 24);
        drawn(app);
        let effects = input_key(app, end);
        let now = what_input_could_change(app);
        seen = format!("effects {effects:?}\n  then {now}")
            .replace(&work.display().to_string(), "WORK");
    });
    seen
}

/// A chord begun below the floor ends when the terminal grows back: the key
/// typed next does what it does alone, never what it would have done as the
/// chord's end.
#[test]
fn a_chord_begun_below_the_floor_does_not_end_above_it() {
    for (start, end) in [
        (ctrl('a'), key('z')),
        (key(' '), key('?')),
        (key(' '), key('n')),
    ] {
        let alone = after_growing_back(None, end);
        let after = after_growing_back(Some(start), end);
        assert_eq!(
            after, alone,
            "{start:?} below the floor, then {end:?} after growing back"
        );
    }
}

/// Below the floor a chord is kept only on its way to detach: `^a` and
/// `Space` are (`^a Space d`, `Space d`), `g`, `d`, `Z` and `[` are not.
#[test]
fn below_the_floor_only_a_chord_toward_detach_is_kept() {
    listing(|app, _| {
        app.handle_resize(9, 2);
        drawn(app);
        for (start, kept) in [
            (ctrl('a'), true),
            (key(' '), true),
            (key('g'), false),
            (key('d'), false),
            (key('Z'), false),
            (key('['), false),
        ] {
            input_key(app, start);
            assert_eq!(app.state.resolver.is_pending(), kept, "{start:?} kept");
            app.state.resolver.cancel();
        }
    });
}

/// A Lua worker for `app`, and the channel its wakes land on.
fn lua_worker(app: &mut App) -> std::sync::mpsc::Receiver<Message> {
    let (tx, rx) = std::sync::mpsc::channel();
    app.runtime.pane_wake_tx = Some(tx.clone());
    app.runtime.lua = Some(crate::lua::LuaWorker::spawn(move || {
        let _ = tx.send(Message::Wake(Wake::Lua));
    }));
    rx
}

/// Drain the Lua worker's outcomes until one has landed and `done` holds,
/// and return what they asked the executor for.
fn drain_lua(
    app: &mut App,
    rx: &std::sync::mpsc::Receiver<Message>,
    done: impl Fn(&App) -> bool,
) -> Vec<Effect> {
    let mut patience = crate::patience::Patience::new("the Lua scripts to land");
    let mut effects = Vec::new();
    loop {
        let (landed, more) = app.handle_lua_done();
        effects.extend(more);
        if landed && done(app) {
            return effects;
        }
        patience.tick(|| "the scripts never finished".to_string());
        let _ = rx.recv_timeout(std::time::Duration::from_millis(50));
    }
}

/// Bind `key` (in the DSL's spelling) to `action`.
fn bind(app: &mut App, key: &str, action: crate::keymap::BoundAction) {
    let chord = crate::config::dsl::parse_key(key).expect("a key");
    let binding = crate::keymap::user::UserBinding { chord, action };
    app.state.active_project_mut().user_keymap.push(binding);
}

/// Below the floor a config reload's `init.lua` acts as anywhere, through
/// the `startup` hook a reload fires again: only a key's script is held to
/// detach (#1874).
#[test]
fn below_the_floor_a_config_reload_s_lua_acts() {
    listing(|app, work| {
        let rx = lua_worker(app);
        let config = work.join("config");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("init.lua"),
            "spyc.command('reloaded', function() end)\n\
             spyc.on('startup', function() spyc.filter('*.md') end)",
        )
        .unwrap();
        app.handle_resize(9, 2);
        drawn(app);
        crate::state::with_config_root(&config, || app.reload_init_lua(false));
        drain_lua(app, &rx, |app| {
            app.runtime.lua_registry.commands.contains_key("reloaded")
                && app.runtime.lua_inflight.is_none()
        });
        assert_eq!(
            app.state.cur().temp_filter.as_deref(),
            Some("*.md"),
            "the reload's startup hook's filter was not done"
        );
    });
}

/// Detach passes through a prompt nothing draws below the floor, a Lua
/// script's "keep waiting?" among them, and no other key does (#1874).
#[test]
fn below_the_floor_detach_passes_through_a_prompt() {
    listing(|app, _| {
        app.state.session_name = Some("session".to_string());
        app.state.mode = Mode::Prompting(Prompt::simple(
            PromptKind::LuaRunaway,
            "keep waiting? [y/N]",
        ));
        app.handle_resize(9, 2);
        drawn(app);
        input_key(app, key('y'));
        assert!(
            matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::LuaRunaway)),
            "y answered the prompt below the floor"
        );
        input_key(app, ctrl('d'));
        input_key(app, ctrl('d'));
        assert!(
            app.runtime.handover_state.asked,
            "^d did not detach through the prompt"
        );
    });
}

/// A key bound to `command detach` detaches below the floor.
#[test]
fn below_the_floor_a_key_bound_to_command_detach_detaches() {
    listing(|app, _| {
        app.state.session_name = Some("session".to_string());
        bind(
            app,
            "<F8>",
            crate::keymap::BoundAction::Command("detach".to_string()),
        );
        app.handle_resize(9, 2);
        drawn(app);
        input_key(app, press_key(KeyCode::F(8)));
        input_key(app, press_key(KeyCode::F(8)));
        assert!(
            app.runtime.handover_state.asked,
            "F8, bound to command detach, detached"
        );
    });
}

/// Growing back above the floor leaves an open menu open: only a chord typed
/// where nothing showed it ends there.
#[test]
fn growing_back_leaves_an_open_menu_open() {
    listing(|app, work| {
        arrange(app, work, Showing::ObjectMenu);
        app.handle_resize(9, 2);
        drawn(app);
        app.handle_resize(100, 24);
        drawn(app);
        assert!(
            app.view
                .chord_hint
                .as_ref()
                .is_some_and(|hint| hint.menu.is_some()),
            "growing back closed the menu"
        );
    });
}

/// Below the floor a key bound to a script starts nothing: the key is
/// dropped where input is dispatched, so the script never runs (#1874).
#[test]
fn below_the_floor_a_key_bound_to_a_script_starts_none() {
    listing(|app, work| {
        let _rx = lua_worker(app);
        let config = work.join("config");
        std::fs::create_dir_all(config.join("lua")).unwrap();
        std::fs::write(config.join("lua").join("away.lua"), "spyc.filter('*.txt')").unwrap();
        bind(
            app,
            "<F7>",
            crate::keymap::BoundAction::Lua("away".to_string()),
        );
        app.handle_resize(9, 2);
        drawn(app);
        let f7 = press_key(KeyCode::F(7));
        crate::state::with_config_root(&config, || input_key(app, f7));
        assert!(
            app.runtime.lua_inflight.is_none(),
            "F7 started its script below the floor"
        );
    });
}

/// A key bound to detach with `map <F8> detach` passes through a prompt
/// nothing draws below the floor, as `^d` does (#1874).
#[test]
fn below_the_floor_a_key_mapped_to_detach_passes_through_a_prompt() {
    listing(|app, _| {
        app.state.session_name = Some("session".to_string());
        bind(
            app,
            "<F8>",
            crate::keymap::BoundAction::Plain(Action::Detach),
        );
        app.state.mode = Mode::Prompting(Prompt::simple(
            PromptKind::LuaRunaway,
            "keep waiting? [y/N]",
        ));
        app.handle_resize(9, 2);
        drawn(app);
        input_key(app, press_key(KeyCode::F(8)));
        input_key(app, press_key(KeyCode::F(8)));
        assert!(
            app.runtime.handover_state.asked,
            "F8, mapped to detach, did not detach through the prompt"
        );
    });
}

/// Whether each form of detach, typed below the floor with `open` up,
/// detaches: `^d`, `Space d` and a key mapped to detach. Nothing draws
/// what is open there, so it takes none of them (#1874). `is_open` is the
/// premise that it is still open once the terminal is squeezed.
fn detach_below_the_floor_over(
    what: &str,
    open: fn(&mut App, &Path),
    is_open: fn(&App) -> bool,
) -> Vec<String> {
    let forms: [(&str, Vec<KeyEvent>); 3] = [
        ("^d", vec![ctrl('d'), ctrl('d')]),
        ("Space d", vec![key(' '), key('d')]),
        (
            "F8, mapped to detach",
            vec![press_key(KeyCode::F(8)), press_key(KeyCode::F(8))],
        ),
    ];
    let mut kept = Vec::new();
    for (name, keys) in &forms {
        listing(|app, work| {
            app.state.session_name = Some("session".to_string());
            bind(
                app,
                "<F8>",
                crate::keymap::BoundAction::Plain(Action::Detach),
            );
            open(app, work);
            drawn(app);
            app.handle_resize(9, 2);
            drawn(app);
            assert!(
                is_open(app),
                "premise: {what} is still open below the floor"
            );
            for k in keys {
                input_key(app, *k);
            }
            if !app.runtime.handover_state.asked {
                kept.push(format!("{name} over {what}"));
            }
        });
    }
    kept
}

/// Below the floor detach answers with a pager open, the modal one `?`
/// opens and one mounted in place of the list as `D` mounts it (#1874).
#[test]
fn below_the_floor_detach_answers_over_a_pager() {
    let mut kept = detach_below_the_floor_over(
        "help",
        |app, _| {
            app.apply(&Action::Help).expect("? opens help");
        },
        |app| app.view.project().pager.is_some(),
    );
    kept.extend(detach_below_the_floor_over(
        "a pager in place of the list",
        |app, _| {
            let mut page =
                PagerView::new_plain("page", (0..40).map(|i| format!("line {i}")).collect());
            page.mount = crate::ui::pager::Mount::TopPane;
            app.set_pager(page);
        },
        |app| app.view.project().pager.is_some(),
    ));
    assert!(kept.is_empty(), "did not detach: {kept:?}");
}

/// Below the floor detach answers with an object's menu open (#1874).
#[test]
fn below_the_floor_detach_answers_over_a_menu() {
    let kept = detach_below_the_floor_over(
        "the object menu",
        |app, _| {
            app.state.learned.menu_seen = true;
            app.apply(&Action::ContextMenu)
                .expect("the object menu opens");
        },
        App::menu_is_open,
    );
    assert!(kept.is_empty(), "did not detach: {kept:?}");
}

/// Below the floor detach answers with an overlay open: the harpoon menu and
/// the image gallery, each of which takes every key above the floor (#1874).
#[test]
fn below_the_floor_detach_answers_over_an_overlay() {
    let mut kept = detach_below_the_floor_over(
        "the harpoon menu",
        |app, work| {
            let mut harpoon = crate::state::Harpoon::load(work);
            let _ = harpoon.append(work.join("alpha.txt"));
            app.state.cur_mut().harpoon = Some(harpoon);
            app.harpoon_open_menu();
        },
        |app| app.view.harpoon_menu.is_some(),
    );
    kept.extend(detach_below_the_floor_over(
        "the image gallery",
        |app, _| {
            app.view.image_gallery = Some(crate::app::ImageGallery {
                tab_id: String::new(),
                request_id: 0,
                received: Vec::new(),
                transcript_path: None,
                cursor: 0,
                loading: true,
            });
        },
        |app| app.view.image_gallery.is_some(),
    ));
    assert!(kept.is_empty(), "did not detach: {kept:?}");
}

/// A chord begun below the floor over an open menu ends when the terminal
/// grows back, and the menu stays open: the next key is the menu's, not the
/// chord's end.
#[test]
fn growing_back_ends_a_chord_begun_over_a_menu() {
    listing(|app, work| {
        arrange(app, work, Showing::ObjectMenu);
        app.handle_resize(9, 2);
        drawn(app);
        input_key(app, key(' '));
        app.handle_resize(100, 24);
        drawn(app);
        assert!(
            !app.state.resolver.is_pending(),
            "Space typed below the floor is still pending above it"
        );
        assert!(app.menu_is_open(), "growing back closed the menu");
    });
}
