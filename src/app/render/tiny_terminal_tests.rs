//! No terminal size makes a frame panic (#1874). A terminal squeezed to 0 rows,
//! or a window dragged down to a couple of cells, drew rects past the buffer's
//! edge and ratatui panicked with "index outside of buffer"; under `spyc
//! attach` that panic ended every tab. Each layout below is drawn through the
//! real `App::render` at every size from 0x0 to 4x12, past the 3x10 floor on
//! both sides, and at the sizes the issue showed, then at a usable size again,
//! where the frame must come back whole. The attached session's sweep is
//! `tests/session_jar.rs`'s.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};
use strum::IntoEnumIterator;

use crate::app::{App, Mode, Prompt, PromptKind, state};
use crate::config::StatusPosition;
use crate::fork_lock::no_agents::for_this_test;
use crate::pane::Pane;
use crate::pane::jar::test_dir::TestDir;
use crate::pane::tabs::{PaneTabs, TabEntry, TabInfo};
use crate::shell::in_this_test_shell;
use crate::ui::pager::{Mount, PagerView};

/// `(width, height)` the issue's table names (it writes rows x columns):
/// 0x80 with the pane showing or attached, 0x0 and 2x2 hidden or zoomed, and
/// the list-zoomed sizes that survived (0x0, 24x0, 3x3, 1x1). Its 0x0 runs
/// panicked on a 1x1 area, so 1x1 stands in for them too.
const ISSUE_SIZES: [(u16, u16); 6] = [(80, 0), (0, 0), (2, 2), (0, 24), (3, 3), (1, 1)];

/// Every size from 0x0 to 4x12 (rows x columns), past the 3x10 floor on both
/// sides, then the issue's.
fn small_sizes() -> Vec<(u16, u16)> {
    let mut sizes: Vec<(u16, u16)> = (0..=12)
        .flat_map(|w| (0..=4).map(move |h| (w, h)))
        .collect();
    sizes.extend(ISSUE_SIZES);
    sizes
}

/// What a layout puts on screen before the terminal shrinks. The sweep takes
/// every variant, so a new layout is swept from the moment it is written.
#[derive(Clone, Copy, Debug, strum::EnumIter)]
enum Layout {
    List,
    TwoColumns,
    ListStatusAtBottom,
    PaneShowing,
    PaneShowingStatusAtBottom,
    PaneHidden,
    ListZoomed,
    PaneZoomed,
    SplitTopOnly,
    SplitFullHeight,
    ColumnBZoomed,
    ColumnBPager,
    TopPanePager,
    CentredPager,
    Help,
    Scrollback,
    TopOverlay,
    ActivityMonitor,
    WhichKey,
    ObjectMenu,
    HarpoonMenu,
    ImageGallery,
    ImageOverlay,
    VisualBell,
    LongPrompt,
    ConsentPopup,
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn cat(app: &mut App, dir: &Path) -> Pane {
    let wake = app.make_pane_wake();
    Pane::spawn("cat", 24, 80, dir, &app.view.project().context_path, wake).expect("spawn cat")
}

fn open_pane(app: &mut App, dir: &Path) {
    let pane = cat(app, dir);
    app.runtime.project_mut().pane_tabs =
        Some(PaneTabs::new(TabEntry::new(pane, TabInfo::new("cat", dir))));
}

fn pager(mount: Mount) -> PagerView {
    let mut view = PagerView::new_plain("page", (0..40).map(|i| format!("line {i}")).collect());
    view.mount = mount;
    view
}

fn split(app: &mut App, mode: state::VsplitMode) {
    app.state.active_project_mut().vsplit = Some(state::VSplit {
        width_pct: 50,
        mode,
        focus: state::Side::Left,
    });
    app.view.project_mut().right_pager = Some(pager(Mount::RightPane));
}

/// A directory with files in it.
const FILES: &[&str] = &["alpha.txt", "beta.rs", "gamma.md", "delta"];
/// An empty directory, where the list says that it is empty: the issue's
/// runs were in one.
const EMPTY: &[&str] = &[];

/// An `App` at 80x24 listing `names` and showing `layout`.
fn arrange(app: &mut App, layout: Layout, dir: &Path, names: &[&str]) {
    app.state.learned.menu_seen = true;
    app.view.term_size = (80, 24);
    app.seed_rows(names);
    let project = app.state.active_project_mut();
    match layout {
        Layout::List => {}
        Layout::TwoColumns => {
            app.open_second_commander();
            assert!(
                app.state.active_project().right.is_some(),
                "premise: column b is open"
            );
        }
        Layout::ListStatusAtBottom => {
            project.config.layout.status_position = StatusPosition::Bottom;
        }
        Layout::PaneShowing => open_pane(app, dir),
        Layout::PaneShowingStatusAtBottom => {
            project.config.layout.status_position = StatusPosition::Bottom;
            open_pane(app, dir);
        }
        Layout::PaneHidden => {
            open_pane(app, dir);
            app.state.active_project_mut().pane.pane_hidden = true;
        }
        Layout::ListZoomed => {
            open_pane(app, dir);
            app.state.active_project_mut().pane.zoom = state::ZoomTarget::TopList;
        }
        Layout::PaneZoomed => {
            open_pane(app, dir);
            let project = app.state.active_project_mut();
            project.focus = state::Focus::Pane;
            project.pane.zoom = state::ZoomTarget::BottomPane;
        }
        Layout::SplitTopOnly => {
            open_pane(app, dir);
            split(app, state::VsplitMode::TopOnly);
        }
        Layout::SplitFullHeight => {
            open_pane(app, dir);
            split(app, state::VsplitMode::FullHeight);
        }
        Layout::ColumnBZoomed => {
            open_pane(app, dir);
            split(app, state::VsplitMode::TopOnly);
            app.state.active_project_mut().pane.zoom = state::ZoomTarget::RightColumn;
        }
        Layout::ColumnBPager => {
            split(app, state::VsplitMode::FullHeight);
            app.view.project_mut().pager_right = Some(pager(Mount::TopPane));
        }
        Layout::TopPanePager => {
            open_pane(app, dir);
            app.view.project_mut().pager = Some(pager(Mount::TopPane));
            app.state.active_project_mut().focus = state::Focus::Pager(Mount::TopPane);
        }
        Layout::CentredPager => {
            app.view.project_mut().pager = Some(pager(Mount::Overlay));
            app.state.active_project_mut().focus = state::Focus::Pager(Mount::Overlay);
        }
        Layout::Help => {
            app.handle_key(key(KeyCode::Char('?')))
                .expect("? opens help");
        }
        Layout::Scrollback => {
            open_pane(app, dir);
            app.view.project_mut().scroll_pager = Some(pager(Mount::LowerPane));
        }
        Layout::TopOverlay => {
            open_pane(app, dir);
            let overlay = cat(app, dir);
            app.runtime.project_mut().top_overlay = Some(overlay);
        }
        Layout::ActivityMonitor => app.view.show_activity = true,
        Layout::WhichKey => {
            app.handle_key(key(KeyCode::Char(' ')))
                .expect("Space arms the leader");
            // Settled at the moment it falls due, as the loop does.
            let due = app
                .view
                .chord_hint_due
                .expect("premise: Space schedules the which-key popup");
            app.settle_chord_hint(due, &mut crate::app::RunCtx::for_test());
            assert!(
                app.view.chord_hint.is_some(),
                "premise: the which-key popup is up"
            );
        }
        Layout::ObjectMenu => {
            // The menu is the cursor entry's, and an empty directory has none.
            if names.is_empty() {
                app.seed_rows(FILES);
            }
            app.apply(&crate::keymap::Action::ContextMenu)
                .expect("the object menu opens");
            assert!(
                app.view.chord_hint.is_some(),
                "premise: the object menu is up"
            );
        }
        Layout::HarpoonMenu => {
            let mut harpoon = crate::state::Harpoon::load(dir);
            let _ = harpoon.append(dir.join("alpha.txt"));
            app.state.cur_mut().harpoon = Some(harpoon);
            app.harpoon_open_menu();
            assert!(
                app.view.harpoon_menu.is_some(),
                "premise: the harpoon menu is up"
            );
        }
        Layout::ImageGallery => {
            open_pane(app, dir);
            app.view.image_gallery = Some(crate::app::ImageGallery {
                tab_id: String::new(),
                request_id: 0,
                received: Vec::new(),
                transcript_path: None,
                cursor: 0,
                loading: true,
            });
        }
        Layout::ImageOverlay => {
            let protocol = crate::app::image_ops::raster_to_protocol(
                image::DynamicImage::new_rgba8(8, 8),
                &ratatui_image::picker::Picker::halfblocks(),
                8,
                8,
            )
            .expect("a protocol for an 8x8 image");
            app.view.image_view = Some(crate::app::ImageView {
                protocol,
                encoded: Vec::new().into(),
                ext: "png",
                dims: (8, 8),
                origin: crate::app::image_ops::ImageOrigin::Pending { seq: 0 },
                dark: false,
                flash: None,
            });
        }
        Layout::VisualBell => {
            open_pane(app, dir);
            app.pulse_border();
        }
        Layout::LongPrompt => {
            app.handle_key(key(KeyCode::Char(':')))
                .expect(": opens the prompt");
            for c in "echo a command line long enough to wrap over several rows".chars() {
                app.handle_key(key(KeyCode::Char(c)))
                    .expect("typing into the prompt");
            }
        }
        Layout::ConsentPopup => {
            open_pane(app, dir);
            app.state.mode = Mode::Prompting(Prompt::simple(
                PromptKind::OrphanJars { asking: false },
                "Two jars hold programs no spyc owns. Restore them?",
            ));
        }
    }
}

/// Draw one frame at `(width, height)`, as the loop does after a resize: the
/// terminal follows its backend's new size, then `App::render` fills it.
fn draw(app: &mut App, terminal: &mut Terminal<TestBackend>, (w, h): (u16, u16)) -> Buffer {
    terminal.backend_mut().resize(w, h);
    app.handle_resize(w, h);
    terminal.draw(|f| app.render(f)).expect("draw");
    terminal.backend().buffer().clone()
}

/// The sizes (and panic messages) at which drawing `layout` panicked, over a
/// directory with files and over an empty one.
fn panics(layout: Layout, sizes: &[(u16, u16)]) -> Vec<String> {
    sweep(layout, sizes).1
}

/// How many frames of `layout` were drawn whole at `sizes`, a buffer of each
/// size, over a directory with files and over an empty one; and the sizes at
/// which drawing panicked.
fn sweep(layout: Layout, sizes: &[(u16, u16)]) -> (usize, Vec<String>) {
    let (drawn, mut failures) = sweep_listing(layout, sizes, FILES);
    let (drawn_empty, failures_empty) = sweep_listing(layout, sizes, EMPTY);
    failures.extend(failures_empty);
    (drawn + drawn_empty, failures)
}

fn sweep_listing(layout: Layout, sizes: &[(u16, u16)], names: &[&str]) -> (usize, Vec<String>) {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        let mut failures = Vec::new();
        let mut drawn = 0;
        for &size in sizes {
            let mut app = App::test_app(tmp.path().to_path_buf());
            arrange(&mut app, layout, tmp.path(), names);
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
            draw(&mut app, &mut terminal, (80, 24));
            let drew = catch_unwind(AssertUnwindSafe(|| draw(&mut app, &mut terminal, size)));
            if drew
                .as_ref()
                .is_ok_and(|buf| (buf.area.width, buf.area.height) == size)
            {
                drawn += 1;
            }
            if let Err(cause) = drew {
                let why = cause
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| cause.downcast_ref::<&str>().map(ToString::to_string))
                    .unwrap_or_default();
                let (w, h, n) = (size.0, size.1, names.len());
                failures.push(format!(
                    "{layout:?} at {h}x{w} (rows x cols), {n} files: {why}"
                ));
            }
            // Ends its programs as spyc does at exit: a dropped pane's program
            // is never reaped, and a sweep's thousands would fill the process
            // table. The overlay's isn't a tab's, so it is ended here.
            if let Some(mut overlay) = app.runtime.project_mut().top_overlay.take() {
                overlay.shutdown_reporting(std::time::Duration::from_millis(250), || {});
            }
            app.run_teardown();
        }
        (drawn, failures)
    })
}

fn row(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width)
        .map(|x| buf.cell((x, y)).map_or(" ", |c| c.symbol()))
        .collect()
}

#[test]
fn the_pane_showing_survives_a_terminal_of_0_rows() {
    let failures = panics(Layout::PaneShowing, &[(80, 0)]);
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn a_hidden_pane_survives_0x0_and_2x2() {
    let failures = panics(Layout::PaneHidden, &[(0, 0), (1, 1), (2, 2)]);
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn a_zoomed_pane_survives_0x0() {
    let failures = panics(Layout::PaneZoomed, &[(0, 0), (1, 1)]);
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn a_zoomed_list_survives_0x0_24x0_3x3_and_1x1() {
    let failures = panics(Layout::ListZoomed, &[(0, 0), (0, 24), (3, 3), (1, 1)]);
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Nearly all of a sweep is the wait for its panes' programs to end, so the
/// layouts are swept a few at a time.
#[test]
fn no_layout_panics_at_any_size_up_to_4x12() {
    let sizes = small_sizes();
    let layouts: Vec<_> = Layout::iter().collect();
    let (drawn, failures) = std::thread::scope(|s| {
        let sweeps: Vec<_> = (layouts.chunks(4))
            .map(|some| {
                let sweeps = || -> Vec<_> { some.iter().map(|&l| sweep(l, &sizes)).collect() };
                s.spawn(for_this_test(in_this_test_shell(sweeps)))
            })
            .collect();
        let mut drawn = 0;
        let mut failures = Vec::new();
        for (whole, panicked) in sweeps.into_iter().flat_map(|s| s.join().expect("swept")) {
            drawn += whole;
            failures.extend(panicked);
        }
        (drawn, failures)
    });
    assert!(
        failures.is_empty(),
        "{} panics:\n{}",
        failures.len(),
        failures.join("\n")
    );
    let every = Layout::iter().count() * 2 * sizes.len();
    assert_eq!(
        drawn, every,
        "frames drawn whole, of every layout at every size"
    );
}

/// The attached case: a session's spyc hears the attaching terminal's size
/// as a resize event, so it is the same entry point, reached through
/// `App::handle_resize` and the next frame. Squeezed to 0 rows and back, it
/// must draw its whole frame again.
#[test]
fn a_resize_to_0_rows_and_back_draws_the_whole_frame_again() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        arrange(&mut app, Layout::PaneShowing, tmp.path(), FILES);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        let before = draw(&mut app, &mut terminal, (80, 24));
        for size in [(80, 0), (0, 0), (2, 2), (80, 1)] {
            draw(&mut app, &mut terminal, size);
        }
        let after = draw(&mut app, &mut terminal, (80, 24));
        assert_eq!(app.view.term_size, (80, 24));
        let status = |b: &Buffer| row(b, 0);
        assert_eq!(status(&after), status(&before), "the status row came back");
        assert!(
            (0..24).any(|y| row(&after, y).contains("alpha.txt")),
            "the list came back:\n{}",
            (0..24)
                .map(|y| row(&after, y))
                .collect::<Vec<_>>()
                .join("\n")
        );
    });
}

/// #1885: a burst of resizes with no frame between them, ending at the size it
/// began at. The terminal dropped the cells it was squeezed out of, and the
/// frame's size is the last one's, so only a full repaint brings them back.
#[test]
fn a_burst_of_resizes_back_to_the_first_size_draws_the_whole_frame_again() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        for squeeze in [(10, 3), (9, 2), (79, 24), (80, 23)] {
            let mut app = App::test_app(tmp.path().to_path_buf());
            arrange(&mut app, Layout::PaneShowing, tmp.path(), FILES);
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
            let before = draw(&mut app, &mut terminal, (80, 24));
            app.step_pager_repaint();
            for (w, h) in [squeeze, (80, 24)] {
                terminal.backend_mut().resize(w, h);
                app.handle_resize(w, h);
            }
            assert_ne!(
                terminal.backend().buffer(),
                &before,
                "premise: {squeeze:?} costs the terminal cells"
            );
            let (dirty, clear) = app.step_pager_repaint();
            if clear {
                let area = ratatui::layout::Rect::new(0, 0, 80, 24);
                terminal.resize(area).expect("clear");
            }
            terminal.draw(|f| app.render(f)).expect("draw");
            assert!(dirty, "{squeeze:?}: a frame is asked for");
            assert_eq!(terminal.backend().buffer(), &before, "{squeeze:?}");
        }
    });
}

/// #1885 as the loop hears it: told of a change that has come back to the size
/// laid out, it still draws the whole frame again.
#[test]
fn a_change_told_of_draws_the_whole_frame_again_at_the_same_size() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let size = crossterm::terminal::size().unwrap_or((80, 24));
        app.view.term_size = size;
        app.view.needs_full_repaint = false;
        app.follow_window(Some(size));
        assert!(app.view.needs_full_repaint);
    });
}

/// Below a usable size the frame is one line saying so and nothing else, and
/// it lays out again from the smallest size it fits.
#[test]
fn a_window_too_small_shows_one_line_until_it_fits() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        arrange(&mut app, Layout::PaneShowing, tmp.path(), FILES);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        for size in [(80, 2), (80, 1), (9, 24), (4, 4)] {
            let buf = draw(&mut app, &mut terminal, size);
            let want: String = "spyc: window too small"
                .chars()
                .take(usize::from(size.0))
                .collect();
            assert_eq!(row(&buf, 0).trim_end(), want, "the notice at {size:?}");
            for y in 1..size.1 {
                assert_eq!(row(&buf, y).trim(), "", "row {y} at {size:?} is blank");
            }
        }
        let buf = draw(&mut app, &mut terminal, (10, 3));
        assert!(
            !row(&buf, 0).contains("spyc: window"),
            "10x3 is laid out: {:?}",
            (0..3).map(|y| row(&buf, y)).collect::<Vec<_>>()
        );
    });
}

/// A window too small to lay out keeps none of the rows the last frame
/// recorded for the mouse, so a click there hits nothing that isn't drawn.
#[test]
fn a_window_too_small_leaves_the_mouse_nothing_to_hit() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        arrange(&mut app, Layout::PaneShowing, tmp.path(), FILES);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        draw(&mut app, &mut terminal, (80, 24));
        assert!(
            app.view.status_row.borrow().is_some() && !app.view.chrome_rows.borrow().is_empty(),
            "premise: a whole frame records its status and chrome rows"
        );
        draw(&mut app, &mut terminal, (80, 2));
        assert!(app.view.status_row.borrow().is_none(), "a status row");
        assert!(app.view.chrome_rows.borrow().is_empty(), "chrome rows");
        assert!(app.view.held_chords.borrow().is_empty(), "held chords");
        assert!(
            app.view.tasks_indicator.borrow().is_none(),
            "a tasks indicator"
        );
        assert!(
            app.view.confirm_choices.borrow().is_empty(),
            "confirm choices"
        );
    });
}

/// An agent acts below the floor as anywhere (#1874): MCP's `open_worktree`
/// opens column b, and a pane tab opens, at every swept size under the floor,
/// with no panic, and both are there once the terminal grows back. spyc's MCP
/// has no tool that opens a pane tab, so the tab opens as `[pane] tabs` and
/// an agent's own start open one.
#[test]
fn what_an_agent_opens_below_the_floor_is_there_once_it_grows() {
    let tmp = TestDir::new("js");
    crate::state::with_state_root(tmp.path(), || {
        let other = tmp.path().join("other");
        std::fs::create_dir_all(&other).expect("a directory for column b");
        let other = std::fs::canonicalize(&other).expect("canonical");
        let below: Vec<(u16, u16)> = small_sizes()
            .into_iter()
            .filter(|&(w, h)| w < 10 || h < 3)
            .collect();
        let mut opened = 0;
        let mut failures = Vec::new();
        for &size in &below {
            let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
            arrange(&mut app, Layout::PaneShowing, tmp.path(), FILES);
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
            draw(&mut app, &mut terminal, (80, 24));
            draw(&mut app, &mut terminal, size);
            let acted = catch_unwind(AssertUnwindSafe(|| {
                let reply = app.answer_to(crate::mcp_cmd::McpCommand::OpenWorktree {
                    path: other.display().to_string(),
                });
                app.open_landed_tab("cat");
                draw(&mut app, &mut terminal, size);
                draw(&mut app, &mut terminal, (80, 24));
                reply
            }));
            let Ok(reply) = acted else {
                failures.push(format!("{size:?}: panicked"));
                app.run_teardown();
                continue;
            };
            let right = app
                .state
                .active_project()
                .right
                .as_ref()
                .map(|b| b.listing.dir.clone());
            let tabs = app
                .runtime
                .project()
                .pane_tabs
                .as_ref()
                .map_or(0, |tabs| tabs.tabs().len());
            if right.as_deref() == Some(other.as_path()) && tabs == 2 {
                opened += 1;
            } else {
                failures.push(format!(
                    "{size:?}: column b at {right:?}, {tabs} tabs, MCP said {reply:?}"
                ));
            }
            app.run_teardown();
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        assert_eq!(
            opened,
            below.len(),
            "every size under the floor was reached"
        );
    });
}

/// A Lua script running when the terminal shrinks below the floor carries on
/// unfiltered (#1874): started by a key at full size, at every swept size under
/// the floor it lands while the frame is one line, with no panic, and what it
/// asked for is done.
#[test]
fn a_script_running_across_the_shrink_carries_on() {
    let tmp = tempfile::tempdir().expect("tempdir");
    crate::state::with_state_root(tmp.path(), || {
        let config = tmp.path().join("config");
        std::fs::create_dir_all(config.join("lua")).expect("a lua dir");
        std::fs::write(config.join("lua").join("narrow.lua"), "spyc.filter('*.md')")
            .expect("a script");
        let below: Vec<(u16, u16)> = small_sizes()
            .into_iter()
            .filter(|&(w, h)| w < 10 || h < 3)
            .collect();
        let mut landed = 0;
        let mut failures = Vec::new();
        for &size in &below {
            let mut app = App::test_app(tmp.path().to_path_buf());
            arrange(&mut app, Layout::List, tmp.path(), FILES);
            let (tx, rx) = std::sync::mpsc::channel();
            app.runtime.pane_wake_tx = Some(tx.clone());
            app.runtime.lua = Some(crate::lua::LuaWorker::spawn(move || {
                let _ = tx.send(crate::app::Message::Wake(crate::app::Wake::Lua));
            }));
            let chord = crate::config::dsl::parse_key("<F7>").expect("a key");
            let action = crate::keymap::BoundAction::Lua("narrow".to_string());
            let binding = crate::keymap::user::UserBinding { chord, action };
            app.state.active_project_mut().user_keymap.push(binding);
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
            draw(&mut app, &mut terminal, (80, 24));
            let f7 = Event::Key(KeyEvent::new(KeyCode::F(7), KeyModifiers::NONE));
            crate::state::with_config_root(&config, || app.handle_input(f7))
                .expect("a key is handled");
            assert!(
                app.runtime.lua_inflight.is_some(),
                "premise: F7 started its script at full size"
            );
            let ran = catch_unwind(AssertUnwindSafe(|| {
                draw(&mut app, &mut terminal, size);
                let mut patience = crate::patience::Patience::new("the script to land");
                while !app.handle_lua_done().0 {
                    patience.tick(|| "the script never landed".to_string());
                    let _ = rx.recv_timeout(std::time::Duration::from_millis(50));
                }
                draw(&mut app, &mut terminal, size);
                draw(&mut app, &mut terminal, (80, 24));
            }));
            if ran.is_err() {
                failures.push(format!("{size:?}: panicked"));
                break;
            }
            let filter = app.state.cur().temp_filter.clone();
            if filter.as_deref() == Some("*.md") {
                landed += 1;
            } else {
                failures.push(format!("{size:?}: the script's filter is {filter:?}"));
                break;
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        assert_eq!(
            landed,
            below.len(),
            "every size under the floor was reached"
        );
    });
}
