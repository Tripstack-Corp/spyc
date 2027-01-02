//! A menu's hint fades as its key is learned. Once an action has been fired by
//! its own key `[ui] menu_hints_fade_after` times, a click on its row no longer
//! names the key. The counts persist in `learned.json`, `:hints` lists what has
//! faded, and the status bar shows `. menu` until an object's menu first
//! opens. Each case goes through `handle_key`, `handle_mouse`, a `:` command,
//! a drawn frame or a new `App` over the same state root.

use super::make_menu_tests::terminal_and_foreground;
use super::menu_tests::{app_over_entries, cursor_on, flash, menu_lines};
use super::status_menu_tests::{draw, esc, read_git, repo_app};
use super::tests::{FRAME, centre, click, drawn_row, open_the_leader_by_right_click, press};
use crate::app::{App, Effect};
use crate::keymap::Action;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::Path;
use std::time::{Duration, Instant};

const TOP_HINT: &str = "gg  top of column";

/// Run `body` over a fresh state root, with mouse reporting on, as a click
/// needs it.
fn with_mouse(body: impl FnOnce(&Path)) {
    let _lock = crate::mouse_test_lock();
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        crate::set_mouse_capture_for_test(true);
        body(tmp.path());
        crate::set_mouse_capture_for_test(false);
    });
}

/// A new spyc over the `work/` that [`app_over_entries`] made: what the next
/// launch sees of the state root.
fn restart(tmp: &Path) -> App {
    let mut app = App::test_app(tmp.join("work"));
    app.view.term_size = (FRAME.width, FRAME.height);
    app.state.refresh_listing();
    app
}

fn key(app: &mut App, c: char) -> Vec<Effect> {
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
        .unwrap()
}

/// Type `gg` `n` times; what the keys asked the loop to do.
fn type_gg(app: &mut App, n: usize) -> Vec<Effect> {
    let mut fx = Vec::new();
    for _ in 0..n {
        fx.extend(key(app, 'g'));
        fx.extend(key(app, 'g'));
    }
    fx
}

/// Open `g`'s which-key menu and click its "top of column" row.
fn click_top_of_column(app: &mut App) -> Vec<Effect> {
    press(app, 'g');
    app.settle_chord_hint(
        Instant::now() + Duration::from_secs(60),
        &mut crate::app::RunCtx::for_test(),
    );
    let row = drawn_row(app, "g", "top of column");
    click(app, row)
}

fn named_gg(app: &App) -> bool {
    flash(app).as_deref() == Some(TOP_HINT)
}

/// Make the writes to `learned.json` among `fx`, as `run_effects` does, and
/// count them.
fn persist(fx: Vec<Effect>) -> usize {
    fx.into_iter()
        .filter_map(|effect| match effect {
            Effect::SaveLearned(learned) => Some(learned),
            _ => None,
        })
        .map(|learned| crate::app::menu_hints::persist(&learned))
        .count()
}

/// Carry out `fx` as the loop does.
pub(super) fn run(app: &mut App, fx: Vec<Effect>) {
    let (mut terminal, fg) = terminal_and_foreground();
    app.run_effects(fx, &mut terminal, &fg);
}

/// Load `toml` as the user's config, through the config loader, and put it in
/// force in the active project.
fn with_config(app: &mut App, tmp: &Path, toml: &str) {
    let rc = tmp.join("rc.toml");
    std::fs::write(&rc, toml).unwrap();
    let config = crate::config::Config::load_from(&[Some(&rc)]).unwrap();
    let project = app.state.active_project_mut();
    project.user_keymap = crate::keymap::user::UserKeymap::from_bindings(config.bindings.clone());
    project.config = config;
}

fn learned_json(tmp: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(tmp.join("learned.json")).ok()?;
    Some(serde_json::from_str(&text).expect("learned.json is JSON"))
}

/// The count `learned.json` holds for the action named `name`.
pub(super) fn count_on_disk(tmp: &Path, name: &str) -> Option<u64> {
    learned_json(tmp)?.get("counts")?.get(name)?.as_u64()
}

fn status_row(app: &mut App) -> String {
    let buf = draw(app);
    (0..buf.area.width).map(|x| buf[(x, 0)].symbol()).collect()
}

/// Draw `app` too narrow for the prompt row to name the menu's key, which
/// leaves it to the status bar.
fn narrow(mut app: App) -> App {
    app.view.term_size = (34, FRAME.height);
    app
}

// ── the hint fades ──

/// Three `gg`s and the hint is learned: a click on `g`'s "top of column" row
/// still moves the cursor, and names no key. Two, and it still does.
#[test]
fn the_hint_fades_after_three_key_presses() {
    with_mouse(|tmp| {
        let mut app = app_over_entries(tmp);
        type_gg(&mut app, 2);
        click_top_of_column(&mut app);
        assert!(named_gg(&app), "two presses: {:?}", flash(&app));

        type_gg(&mut app, 1);
        app.state.cur_mut().cursor.index = 2;
        click_top_of_column(&mut app);

        assert_eq!(app.state.cur().cursor.index, 0, "the row still fires");
        assert!(!named_gg(&app), "three presses: {:?}", flash(&app));
    });
}

/// A click is not a key: clicking the row again and again never silences the
/// hint it is there to teach.
#[test]
fn menu_clicks_never_count() {
    with_mouse(|tmp| {
        let mut app = app_over_entries(tmp);
        for click_number in 1..=5 {
            let fx = click_top_of_column(&mut app);
            persist(fx);
            assert!(named_gg(&app), "click {click_number}: {:?}", flash(&app));
        }
    });
}

/// A row's key typed while its menu is open is a key, and counts.
#[test]
fn a_rows_key_typed_in_its_menu_counts() {
    with_mouse(|tmp| {
        let mut app = app_over_entries(tmp);
        for _ in 0..3 {
            cursor_on(&mut app, "notes.txt");
            key(&mut app, '.');
            key(&mut app, 't');
        }
        cursor_on(&mut app, "notes.txt");
        key(&mut app, '.');
        let row = drawn_row(&mut app, "notes.txt", "toggle pick");

        click(&mut app, row);

        assert!(
            !flash(&app).is_some_and(|f| f.starts_with("t  ")),
            "a learned key: {:?}",
            flash(&app)
        );
    });
}

/// A key of the user's own that fires the action teaches it as well as the
/// default does.
#[test]
fn a_user_bindings_action_counts() {
    with_mouse(|tmp| {
        let mut app = app_over_entries(tmp);
        with_config(&mut app, tmp, "keymap = [\"map X goto_first\"]\n");
        for _ in 0..3 {
            key(&mut app, 'X');
        }

        click_top_of_column(&mut app);

        assert!(!named_gg(&app), "learned by X: {:?}", flash(&app));
    });
}

/// `menu_hints = "always"` never fades.
#[test]
fn always_keeps_the_hint() {
    with_mouse(|tmp| {
        let mut app = app_over_entries(tmp);
        with_config(&mut app, tmp, "[ui]\nmenu_hints = \"always\"\n");
        persist(type_gg(&mut app, 3));

        click_top_of_column(&mut app);

        assert!(named_gg(&app), "always: {:?}", flash(&app));
    });
}

/// `menu_hints = "off"` names no key, counts nothing and writes nothing.
#[test]
fn off_names_nothing_and_writes_nothing() {
    with_mouse(|tmp| {
        let mut app = app_over_entries(tmp);
        with_config(&mut app, tmp, "[ui]\nmenu_hints = \"off\"\n");

        let writes = persist(type_gg(&mut app, 3));
        click_top_of_column(&mut app);
        assert!(flash(&app).is_none(), "off: {:?}", flash(&app));
        cursor_on(&mut app, "notes.txt");
        let writes = writes + persist(key(&mut app, '.'));

        assert_eq!(writes, 0, "no write");
        assert!(learned_json(tmp).is_none(), "no learned.json");
    });
}

/// `menu_hints_fade_after` is how many presses it takes.
#[test]
fn fade_after_sets_how_many_presses() {
    with_mouse(|tmp| {
        let mut app = app_over_entries(tmp);
        with_config(&mut app, tmp, "[ui]\nmenu_hints_fade_after = 1\n");
        persist(type_gg(&mut app, 1));

        click_top_of_column(&mut app);

        assert!(!named_gg(&app), "one press: {:?}", flash(&app));
    });
}

/// A setting outside what `[ui]` allows is a mistake, which is said.
#[test]
fn a_bad_ui_value_is_said() {
    let tmp = tempfile::tempdir().unwrap();
    for bad in ["menu_hints = \"sometimes\"", "menu_hints_fade_after = 0"] {
        let rc = tmp.path().join("rc.toml");
        std::fs::write(&rc, format!("[ui]\n{bad}\n")).unwrap();
        assert!(
            crate::config::Config::load_from(&[Some(&rc)]).is_err(),
            "{bad} loads"
        );
    }
}

/// A counted key's write goes before what the action asks for: an action may
/// end in a `ForegroundExec`, which must be the last effect of its tick.
#[test]
fn a_counted_keys_write_goes_before_the_actions_effects() {
    with_mouse(|tmp| {
        let mut app = app_over_entries(tmp);
        cursor_on(&mut app, "notes.txt");

        let fx = crate::shell::with_editor("cat", || key(&mut app, 'e'));

        assert!(
            matches!(fx.first(), Some(Effect::SaveLearned(_))),
            "the count's write first: {fx:?}"
        );
        assert!(
            matches!(fx.last(), Some(Effect::ForegroundExec { .. })),
            "the editor last: {fx:?}"
        );
    });
}

// ── the counts persist ──

/// The counts outlive the run: a new spyc over the same state root has the
/// hint faded already.
#[test]
fn counts_persist_across_a_restart() {
    with_mouse(|tmp| {
        let mut app = app_over_entries(tmp);
        persist(type_gg(&mut app, 3));
        drop(app);

        let mut app = restart(tmp);
        click_top_of_column(&mut app);

        assert!(!named_gg(&app), "after a restart: {:?}", flash(&app));
    });
}

/// A name this spyc doesn't know, a newer spyc's action, is kept as it was.
#[test]
fn an_unknown_name_survives_a_write() {
    with_mouse(|tmp| {
        std::fs::write(
            tmp.join("learned.json"),
            r#"{"counts": {"a_future_action": 2, "goto_first": 3}, "menu_seen": false}"#,
        )
        .unwrap();
        let mut app = app_over_entries(tmp);
        click_top_of_column(&mut app);
        assert!(!named_gg(&app), "the file's count: {:?}", flash(&app));

        let writes = persist(key(&mut app, 'G'));

        assert_eq!(writes, 1, "G's first press is written");
        assert_eq!(count_on_disk(tmp, "goto_last"), Some(1));
        assert_eq!(count_on_disk(tmp, "a_future_action"), Some(2));
        assert_eq!(count_on_disk(tmp, "goto_first"), Some(3));
    });
}

/// What a newer spyc might write: the two fields this one knows, and two
/// top-level keys it doesn't, an object and a scalar.
fn a_newer_spycs_file() -> serde_json::Value {
    serde_json::json!({
        "counts": {"goto_first": 1},
        "menu_seen": true,
        "a_future_table": {"since": "a newer spyc", "rows": [1, 2]},
        "a_future_flag": 7,
    })
}

/// A top-level key this spyc doesn't know, a newer spyc's, loads at startup
/// and is written back as it was when a key press here is counted.
#[test]
fn a_newer_spycs_keys_survive_a_counted_key() {
    with_mouse(|tmp| {
        let newer = a_newer_spycs_file();
        std::fs::write(tmp.join("learned.json"), newer.to_string()).unwrap();
        let mut app = app_over_entries(tmp);

        let fx = key(&mut app, 'G');
        run(&mut app, fx);

        assert_eq!(count_on_disk(tmp, "goto_last"), Some(1), "G was counted");
        let on_disk = learned_json(tmp).expect("learned.json is there");
        assert_eq!(on_disk["a_future_table"], newer["a_future_table"]);
        assert_eq!(on_disk["a_future_flag"], newer["a_future_flag"]);
    });
}

/// `:hints reset` forgets the counts and the first-menu flag, and keeps what a
/// newer spyc wrote that this one doesn't know.
#[test]
fn hints_reset_keeps_a_newer_spycs_keys() {
    with_mouse(|tmp| {
        let newer = a_newer_spycs_file();
        std::fs::write(tmp.join("learned.json"), newer.to_string()).unwrap();
        let mut app = app_over_entries(tmp);

        let fx = app.dispatch_command("hints reset");
        run(&mut app, fx);

        assert_eq!(count_on_disk(tmp, "goto_first"), None, "counts forgotten");
        let on_disk = learned_json(tmp).expect("learned.json is there");
        assert_eq!(on_disk["menu_seen"], false, "the first menu forgotten");
        assert_eq!(on_disk["a_future_table"], newer["a_future_table"]);
        assert_eq!(on_disk["a_future_flag"], newer["a_future_flag"]);
    });
}

/// A `learned.json` that isn't JSON starts over empty: spyc starts, the hint
/// shows, and the startup check says so.
#[test]
fn a_corrupt_file_loads_as_empty() {
    with_mouse(|tmp| {
        std::fs::write(tmp.join("learned.json"), "{ not json").unwrap();
        let mut app = app_over_entries(tmp);

        click_top_of_column(&mut app);

        assert!(named_gg(&app), "an empty count: {:?}", flash(&app));
        let warnings = crate::state::health::check(tmp).warnings;
        assert!(
            warnings.iter().any(|w| w.contains("learned.json")),
            "{warnings:?}"
        );
    });
}

/// A key pressed again and again writes only until its hint fades: the count
/// stops at the threshold.
#[test]
fn writes_stop_at_the_threshold() {
    with_mouse(|tmp| {
        let mut app = app_over_entries(tmp);

        let writes = persist(type_gg(&mut app, 13));

        assert_eq!(writes, 3, "one write per press until it fades");
        assert_eq!(count_on_disk(tmp, "goto_first"), Some(3));
    });
}

// ── `:hints` ──

/// The pager `:hints` opens, as text, closed again by `q` once read.
fn hints_pager(app: &mut App) -> String {
    app.dispatch_command("hints");
    let pager = app
        .view
        .project()
        .pager
        .as_ref()
        .expect(":hints opens a pager");
    let text = pager
        .lines
        .iter()
        .map(|line| line.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect::<Vec<String>>()
        .join("\n");
    key(app, 'q');
    assert!(app.view.project().pager.is_none(), "q closed it");
    text
}

/// `:hints` lists what has faded, and `:hints reset` brings every hint back.
#[test]
fn hints_lists_the_faded_and_reset_brings_them_back() {
    with_mouse(|tmp| {
        let mut app = app_over_entries(tmp);
        let before = hints_pager(&mut app);
        assert!(!before.contains("top of column"), "{before}");
        persist(type_gg(&mut app, 3));

        let listed = hints_pager(&mut app);
        assert!(listed.contains("top of column"), "{listed}");
        assert!(listed.contains("goto_first"), "{listed}");

        persist(app.dispatch_command("hints reset"));
        click_top_of_column(&mut app);

        assert!(named_gg(&app), "after a reset: {:?}", flash(&app));
        assert_eq!(count_on_disk(tmp, "goto_first"), None, "the file forgot");
    });
}

/// A pager's row fades as an action's does, and `:hints` lists it: by its
/// label, and the name its key is counted under.
#[test]
fn hints_lists_a_faded_pager_row() {
    with_mouse(|tmp| {
        let mut app = app_over_entries(tmp);
        for _ in 0..3 {
            cursor_on(&mut app, "notes.txt");
            let fx = key(&mut app, 'D');
            app.open_folders(fx);
            assert!(app.view.project().pager.is_some(), "premise: `D` opened it");
            key(&mut app, 'q');
        }

        let listed = hints_pager(&mut app);

        assert!(listed.contains("close the pager"), "{listed}");
        assert!(listed.contains("pager_close"), "{listed}");
    });
}

// ── the status bar's `. menu` ──

/// A fresh install's status bar shows `. menu`, where the prompt row has no
/// room for it, until `.` opens a menu, and never again, in a later run too.
#[test]
fn the_status_bar_teaches_the_menu_key_until_a_menu_opens() {
    with_mouse(|tmp| {
        let mut app = narrow(app_over_entries(tmp));
        assert!(status_row(&mut app).contains(". menu"), "a fresh install");

        cursor_on(&mut app, "notes.txt");
        persist(key(&mut app, '.'));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();

        assert!(!status_row(&mut app).contains(". menu"), "a menu opened");
        let mut app = narrow(restart(tmp));
        assert!(!status_row(&mut app).contains(". menu"), "the next run");
    });
}

/// With `menu_hints = "off"` the bar teaches nothing either.
#[test]
fn off_hides_the_status_bars_menu_key() {
    with_mouse(|tmp| {
        let mut app = narrow(app_over_entries(tmp));
        with_config(&mut app, tmp, "[ui]\nmenu_hints = \"off\"\n");

        assert!(!status_row(&mut app).contains(". menu"));
    });
}

// ── a key the user has bound ──

/// Open the menu of a changed file whose keys `keymap` rebinds, and return
/// its rows as drawn.
fn changed_files_menu(app: &mut App, base: &Path, keymap: &str) -> Vec<String> {
    with_config(app, base, &format!("keymap = [{keymap}]"));
    cursor_on(app, "seed.txt");
    press(app, '.');
    menu_lines(app, "seed.txt")
}

/// The row of `rows` that reads `label`, without its padding.
fn row_of(rows: &[String], label: &str) -> String {
    let row = rows.iter().find(|row| row.contains(label));
    row.unwrap_or_else(|| panic!("{label}: {rows:#?}"))
        .trim()
        .to_string()
}

/// A menu row names the key that does the same now (#909): the user's own
/// where one is bound, and none where a binding took the default's first key.
/// A click names what the row shows.
#[test]
fn a_menu_row_names_the_key_as_the_user_bound_it() {
    with_mouse(|tmp| {
        let base = std::fs::canonicalize(tmp).unwrap().join("repo");
        let mut app = repo_app(&base);
        app.view.term_size = (FRAME.width, FRAME.height);
        std::fs::write(base.join("seed.txt"), "changed\n").unwrap();
        read_git(&mut app, &base);
        app.state.refresh_listing();
        // Each as its first line reads.
        let blame = Action::GitBlame.describe();
        let (diff, edit) = ("git diff HEAD (staged", "enter folder / editor on file");
        assert!(Action::GitDiff.describe().starts_with(diff));
        assert!(Action::EnterOrEdit.describe().starts_with(edit));

        let rows = changed_files_menu(&mut app, tmp, "");
        assert_eq!(row_of(&rows, blame), format!("gb  {blame}"));
        esc(&mut app);

        let rows = changed_files_menu(&mut app, tmp, "\"unmap g\"");
        assert!(row_of(&rows, diff).starts_with(diff), "no key: {rows:#?}");
        assert_eq!(row_of(&rows, blame), blame, "no key left");
        let row = drawn_row(&mut app, "seed.txt", diff);
        click(&mut app, row);
        assert!(app.view.chord_hint.is_none(), "the row still fires");
        let said = flash(&app).unwrap_or_default();
        assert!(!said.contains("gd"), "and names no key: {said:?}");
        esc(&mut app);

        let rows = changed_files_menu(&mut app, tmp, "\"map e git_blame\"");
        assert_eq!(row_of(&rows, blame), format!("e  {blame}"));
        assert!(row_of(&rows, edit).starts_with(edit), "`e`: {rows:#?}");
        let row = drawn_row(&mut app, "seed.txt", blame);
        click(&mut app, row);
        assert_eq!(flash(&app), Some(format!("e  {blame}")));
    });
}

/// A right-click on the list opens the leader's menu where `Space` is bound
/// to something else too; a row then names the leader's other key.
#[test]
fn a_leader_row_names_a_key_that_reaches_the_leader() {
    with_mouse(|tmp| {
        let mut app = app_over_entries(tmp);
        with_config(&mut app, tmp, "keymap = [\"map <Space> down\"]");
        open_the_leader_by_right_click(&mut app, centre(FRAME));
        let row = drawn_row(&mut app, "leader", "make target");
        click(&mut app, row);
        let said = flash(&app).unwrap_or_default();
        assert!(said.starts_with("^a Space m "), "{said:?}");
    });
}
