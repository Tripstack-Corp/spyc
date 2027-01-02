//! The keys of the view that has the keyboard (#96, #97): on the prompt row
//! while it is idle, and first in `?`. Each case goes through `handle_key` and
//! a drawn frame. `view_own_keys` types the ones no binding moves.

use super::clicks::drawn;
use super::*;
use crate::keymap::user::UserKeymap;
use std::path::Path;

/// A spyc over an empty state root, 120 columns wide, with `one.txt` in its
/// directory and in the inventory.
pub(super) fn with_app(body: impl FnOnce(&mut App, &Path)) {
    let tmp = super::jar_start::short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("one.txt"), "one\n").unwrap();
        let mut app = App::test_app_in_jars(work.clone(), &tmp);
        app.view.term_size = (120, 24);
        app.state.refresh_listing();
        app.state.inventory.yank(&work.join("one.txt")).unwrap();
        app.recompute_focus();
        body(&mut app, &work);
    });
}

pub(super) fn press(app: &mut App, keys: &[KeyEvent]) -> Vec<Effect> {
    let mut fx = Vec::new();
    for key in keys {
        fx.extend(app.handle_key(*key).unwrap());
        app.recompute_focus();
    }
    fx
}

/// A pane with a program in it that prints nothing, and the keyboard there.
pub(super) fn open_a_pane(app: &mut App, dir: &Path) {
    assert!(app.open_landed_tab_in("tail -f /dev/null", dir));
    app.set_pane_focus(true);
    app.state.flash = None;
}

/// The pane's history open over it, with the keyboard.
pub(super) fn open_the_history(app: &mut App) {
    let mut pager = PagerView::new_plain("history", vec!["a".to_string()]);
    pager.mount = crate::ui::pager::Mount::LowerPane;
    app.view.project_mut().scroll_pager = Some(pager);
}

fn bind(app: &mut App, lines: &[&str]) {
    let bindings = lines
        .iter()
        .map(|line| crate::config::dsl::parse(line).unwrap().unwrap())
        .collect();
    app.state.active_project_mut().user_keymap = UserKeymap::from_bindings(bindings);
}

/// The prompt row as drawn, with no flash on it.
fn prompt_row(app: &mut App) -> String {
    app.state.flash = None;
    prompt_row_as_is(app)
}

fn prompt_row_as_is(app: &mut App) -> String {
    let buf = drawn(app);
    let y = app.frame_layout(buf.area).prompt.y;
    (0..buf.area.width)
        .map(|x| buf[(x, y)].symbol())
        .collect::<String>()
        .trim()
        .to_string()
}

/// `?`'s first section: its title, then its rows.
fn first_section(app: &App) -> Vec<String> {
    let view = app.view.project().pager.as_ref().expect("`?` is open");
    view.lines
        .iter()
        .map(|line| line.to_string().trim().to_string())
        .take_while(|line| !line.is_empty())
        .collect()
}

/// The row names the view's keys, `?` last, and follows the view.
#[test]
fn the_idle_prompt_row_shows_the_views_keys() {
    with_app(|app, dir| {
        let list = prompt_row(app);
        assert!(list.starts_with("Enter open  t pick"), "{list:?}");
        assert!(list.ends_with("? help"), "{list:?}");

        press(app, &[key('i')]);
        let inventory = prompt_row(app);
        assert!(inventory.contains("x remove"), "{inventory:?}");
        assert!(!inventory.contains("Enter open"), "{inventory:?}");
        press(app, &[esc()]);

        app.state.open_graveyard_view();
        let graveyard = prompt_row(app);
        assert!(
            graveyard.contains("Z all to the system trash"),
            "{graveyard:?}"
        );
        press(app, &[esc()]);

        open_a_pane(app, dir);
        let pane = prompt_row(app);
        assert!(pane.starts_with("^a k up"), "{pane:?}");
        assert!(pane.ends_with("^a Space ? help"), "{pane:?}");
    });
}

/// A key that would do nothing just now isn't shown: the way to the pane is
/// the one that leads there, and the next tab needs a second one.
#[test]
fn the_pane_keys_shown_are_the_ones_that_work_now() {
    with_app(|app, dir| {
        let none = prompt_row(app);
        assert!(none.contains("^a c new tab"), "{none:?}");
        assert!(!none.contains("pane"), "{none:?}");

        open_a_pane(app, dir);
        assert!(!prompt_row(app).contains("next tab"));
        open_a_pane(app, dir);
        assert!(prompt_row(app).contains("^a n next tab"));

        app.set_pane_focus(false);
        let open = prompt_row(app);
        assert!(open.contains("^a j pane"), "{open:?}");
        assert!(!open.contains("new tab"), "{open:?}");

        app.toggle_pane();
        let hidden = prompt_row(app);
        assert!(hidden.contains("^\\ pane"), "{hidden:?}");
        assert!(!hidden.contains("^a j"), "{hidden:?}");
    });
}

/// A prompt, a flash and a chord under way each have the row to themselves,
/// and a pager being typed in takes its keys off it.
#[test]
fn the_views_keys_give_way_to_what_the_row_has_to_say() {
    with_app(|app, dir| {
        assert!(prompt_row(app).contains("t pick"), "premise");
        app.state.flash_info("copied");
        assert_eq!(prompt_row_as_is(app), "copied");
        press(app, &[key('g')]);
        assert_eq!(prompt_row(app), "g-");
        press(app, &[esc(), key('/')]);
        assert!(!prompt_row(app).contains("t pick"));
        press(app, &[esc(), esc()]);

        open_a_pane(app, dir);
        open_the_history(app);
        assert!(prompt_row(app).contains("q close"), "premise");
        for typing in ['/', ':', 'V'] {
            press(app, &[key(typing)]);
            assert_eq!(prompt_row(app), "", "after {typing}");
            press(app, &[esc()]);
            assert!(prompt_row(app).contains("q close"), "{typing} is over");
        }
    });
}

/// The keys are a hint, not a message: a drag along them has nothing to copy.
#[test]
fn the_views_keys_are_not_text_to_select() {
    with_app(|app, _| {
        assert!(prompt_row(app).contains("t pick"), "premise");
        let y = app
            .frame_layout(ratatui::layout::Rect::new(0, 0, 120, 24))
            .prompt
            .y;
        assert!(app.view.chrome_rows.borrow().iter().all(|row| row.y != y));
    });
}

/// A narrow row drops whole keys from the end, and keeps `?`.
#[test]
fn a_narrow_row_keeps_whole_keys_and_the_help_key() {
    with_app(|app, _| {
        app.view.term_size = (30, 24);
        assert_eq!(prompt_row(app), "Enter open  t pick  ? help");
        app.view.term_size = (10, 24);
        assert_eq!(prompt_row(app), "? help");
    });
}

/// A key the user bound to the same is the one shown, and one bound to
/// something else isn't.
#[test]
fn a_rebound_key_is_the_one_shown() {
    with_app(|app, _| {
        bind(app, &["map K toggle_pick", "map ? down"]);
        let row = prompt_row(app);
        assert!(row.contains("K pick"), "{row:?}");
        assert!(!row.contains("t pick"), "{row:?}");
        assert!(row.ends_with("F1 help"), "{row:?}");

        press(app, &[KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE)]);
        let section = first_section(app);
        assert!(section.iter().any(|l| l.starts_with("K ")), "{section:?}");
        assert!(!section.iter().any(|l| l.starts_with("t ")), "{section:?}");
    });
}

/// The inventory takes some keys before the keymap does, so none of those is
/// its way to `?`, whatever the user bound it to.
#[test]
fn the_inventorys_help_key_isnt_one_it_takes() {
    with_app(|app, _| {
        press(app, &[key('i')]);
        for (binds, shown) in [
            (vec!["map x help"], "? help"),
            (vec!["map ? down", "map <F1> down"], "^a Space ? help"),
        ] {
            bind(app, &binds);
            let row = prompt_row(app);
            assert!(row.ends_with(&format!("back  {shown}")), "{binds:?}: {row}");
        }
    });
}

/// `?` opens on the keys of the view it was asked from, and keeps them when
/// the terminal is resized under it.
#[test]
fn help_opens_on_the_views_keys() {
    with_app(|app, dir| {
        press(app, &[key('?')]);
        let list = first_section(app);
        assert_eq!(list[0], "Keys here: the file list");
        press(app, &[esc(), key('i'), key('?')]);
        let inventory = first_section(app);
        assert_eq!(inventory[0], "Keys here: the inventory");
        assert!(
            inventory.iter().any(|l| l.starts_with("x ")),
            "{inventory:?}"
        );
        app.handle_resize(100, 30);
        assert_eq!(first_section(app)[0], "Keys here: the inventory");
        press(app, &[esc(), esc()]);

        open_a_pane(app, dir);
        let ctrl_a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
        press(app, &[ctrl_a, key(' '), key('?')]);
        assert_eq!(first_section(app)[0], "Keys here: the pane");
    });
}

/// Until a menu first opens its key is named in one place: the prompt row,
/// else the status bar, where the row is too narrow for it or has given its
/// place to a zoomed pane's bar. A flash or a prompt on the row, or a pager
/// over the frame, moves nothing on the bar.
#[test]
fn the_menu_key_is_named_in_one_place() {
    with_app(|app, dir| {
        let named = |app: &mut App| (prompt_row(app).contains(". menu"), bar_names_menu(app));
        assert_eq!(named(app), (true, false), "the list");
        app.state.flash_info("copied");
        assert!(!bar_names_menu(app), "under a flash");
        press(app, &[key('/')]);
        assert!(!bar_names_menu(app), "under a prompt");
        press(app, &[esc(), esc()]);
        press(app, &[key('?')]);
        assert!(!bar_names_menu(app), "under a pager over the frame");
        press(app, &[esc()]);

        app.view.term_size = (34, 24);
        assert_eq!(named(app), (false, true), "too narrow for the row");
        press(app, &[key('i')]);
        assert_eq!(named(app), (false, false), "the inventory has no menu");
        press(app, &[esc()]);
        app.view.term_size = (35, 24);
        assert_eq!(named(app), (true, false), "just wide enough");

        app.view.term_size = (120, 24);
        open_a_pane(app, dir);
        assert_eq!(named(app), (true, false), "the pane's own menu key");
        app.view.term_size = (60, 24);
        assert_eq!(named(app), (false, true), "the pane, narrow");
        app.view.term_size = (120, 24);
        app.state.active_project_mut().pane.zoom = state::ZoomTarget::BottomPane;
        assert!(bar_names_menu(app), "a zoomed pane");
    });
}

/// Whether the status bar, on the top row, names the menu's key.
fn bar_names_menu(app: &mut App) -> bool {
    status_bar(app).contains(". menu")
}

fn status_bar(app: &mut App) -> String {
    let buf = drawn(app);
    (0..buf.area.width).map(|x| buf[(x, 0)].symbol()).collect()
}

/// The status bar names the key that opens a menu from where the user is, as
/// they have it bound: `.` typed in the pane goes to its program (#2685).
#[test]
fn the_status_bar_names_the_menu_key_of_the_view() {
    with_app(|app, dir| {
        app.view.term_size = (34, 24);
        let bar = status_bar(app);
        assert!(bar.contains(" . menu"), "the list: {bar}");
        bind(app, &["map K context_menu", "map . down"]);
        let bar = status_bar(app);
        assert!(bar.contains(" K menu"), "the user's key: {bar}");
        app.view.term_size = (60, 24);
        open_a_pane(app, dir);
        let bar = status_bar(app);
        assert!(bar.contains(" ^a . menu"), "the pane: {bar}");
    });
}

/// `:hints off` clears the row, and the status bar's `. menu` with it, and
/// `:hints on` or `:hints reset` brings both back; `?` keeps its section.
#[test]
fn hints_off_clears_the_row_for_this_run() {
    with_app(|app, _| {
        for back_on in ["hints on", "hints reset"] {
            let _ = app.dispatch_command("hints off");
            assert_eq!(prompt_row(app), "");
            assert!(!bar_names_menu(app), "the bar takes it up");
            press(app, &[key('?')]);
            assert_eq!(first_section(app)[0], "Keys here: the file list");
            press(app, &[esc()]);

            let _ = app.dispatch_command(back_on);
            assert!(prompt_row(app).contains("t pick"), "{back_on}");
        }

        app.state.active_project_mut().config.ui.menu_hints = crate::config::MenuHints::Off;
        assert_eq!(prompt_row(app), "", "`[ui] menu_hints = \"off\"`");
    });
}

/// A program on the alternate screen, no agent, has no history for `^a v` to
/// show, so neither the row nor `?` names the key while it is there.
#[test]
fn the_scroll_key_isnt_shown_where_there_is_nothing_to_scroll() {
    with_app(|app, dir| {
        open_a_pane(app, dir);
        assert!(prompt_row(app).contains("^a v scroll"), "premise");

        let full = "/bin/sh -c 'printf \"\\033[?1049h\"; exec tail -f /dev/null'";
        assert!(app.open_landed_tab_in(full, dir));
        app.set_pane_focus(true);
        crate::patience::until(
            "the program to take the alternate screen",
            std::time::Duration::from_millis(10),
            || {
                let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
                tabs.active_mut().drain_output();
                tabs.active().is_alternate_screen()
            },
        );
        let row = prompt_row(app);
        assert!(!row.contains("^a v"), "{row:?}");
        assert!(row.contains("^a z zoom"), "{row:?}");
        app.open_help();
        let section = first_section(app);
        assert!(
            !section.iter().any(|l| l.starts_with("^a v")),
            "{section:?}"
        );
    });
}
