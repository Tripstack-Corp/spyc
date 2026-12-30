//! The other column's host on the status bar (`other_column`), in whole frames at
//! 80, 120 and 200 columns: each way round, both columns far, a host the user
//! disconnected, a light theme and no colour. In each drawing `~` is under what
//! it adds.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ratatui::style::{Color, Modifier};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer, buffer::Cell};

use crate::app::state::Side;
use crate::app::{App, state};
use crate::remote::far_path;
use crate::ui::theme::Theme;

/// Two columns, `left` and `right`, with the keys in `keys`. A folder that
/// starts with a host's name and a `:` is on that host.
fn columns(left: &str, right: &str, keys: Side, test: impl FnOnce(&mut App)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        for name in ["lib.rs", "main.rs"] {
            std::fs::write(tmp.path().join(name), "").unwrap();
        }
        let mut app = App::test_app(std::env::temp_dir());
        app.state.learned.menu_seen = true;
        app.seed_rows(&["app/", "notes.txt"]);
        app.open_second_commander_at(tmp.path());
        app.state.flash = None;
        go(&mut app, Side::Left, left);
        go(&mut app, Side::Right, right);
        app.state
            .active_project_mut()
            .vsplit
            .as_mut()
            .unwrap()
            .focus = keys;
        test(&mut app);
    });
}

fn go(app: &mut App, side: Side, folder: &str) {
    let dir = match folder.split_once(':') {
        Some((host, there)) => far_path::held(host, Path::new(there)).unwrap(),
        None => PathBuf::from(folder),
    };
    app.state.col_mut(side).listing.dir = dir;
}

/// As it looks with a session, a project and a branch on the bar.
fn dressed(app: &mut App) {
    app.state.session_name = Some("SAFFRON_CUMIN".into());
    app.state.active_project_mut().home = Some("/home/me/web".into());
    let side = app.state.focused_side();
    if !app.state.col(side).is_far() {
        app.state.col_mut(side).git.info = Some("main*".into());
    }
}

fn draw(app: &mut App, width: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, 12)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    terminal.backend().buffer().clone()
}

fn row(buf: &Buffer, y: u16) -> String {
    let cells = (0..buf.area.width).map(|x| buf[(x, y)].symbol());
    cells.collect::<String>().trim_end().to_string()
}

/// The columns of the bar past its last segment that aren't blank.
fn added(app: &App, buf: &Buffer) -> Vec<u16> {
    let bar = app.view.status_row.borrow();
    let bar = bar.as_ref().expect("the bar is drawn");
    let segments = &bar.segments;
    let end = segments.iter().map(|s| s.end).max().unwrap_or(0);
    (u16::try_from(end).unwrap()..bar.x + bar.width)
        .filter(|&x| buf[(x, 0)].symbol() != " ")
        .collect()
}

/// The top row, what is added to it marked, and the first rows of the lists, at
/// each width.
fn drawing(app: &mut App) -> String {
    let mut out = String::new();
    for width in [80, 120, 200] {
        let buf = draw(app, width);
        let added = added(app, &buf);
        let marks: String = (0..width)
            .map(|x| if added.contains(&x) { '~' } else { ' ' })
            .collect();
        writeln!(out, "{width} columns").unwrap();
        for line in [
            &row(&buf, 0),
            marks.trim_end(),
            &row(&buf, 1),
            &row(&buf, 2),
        ] {
            writeln!(out, "{line}").unwrap();
        }
    }
    out
}

const HERE: &str = "/home/me/web";
const THERE: &str = "buildbox:/srv";

#[test]
fn the_keys_here_and_the_right_column_on_a_host() {
    columns(HERE, THERE, Side::Left, |app| {
        insta::assert_snapshot!("keys_here_right_far", drawing(app));
        dressed(app);
        insta::assert_snapshot!("keys_here_right_far_dressed", drawing(app));
    });
}

#[test]
fn the_keys_here_and_the_left_column_on_a_host() {
    columns(THERE, HERE, Side::Right, |app| {
        insta::assert_snapshot!("keys_here_left_far", drawing(app));
        dressed(app);
        insta::assert_snapshot!("keys_here_left_far_dressed", drawing(app));
    });
}

/// With the keys in the column that is on the host the bar names it already, and
/// says nothing of the one that is here.
#[test]
fn the_keys_there_and_the_other_column_here() {
    for (left, right, keys) in [(THERE, HERE, Side::Left), (HERE, THERE, Side::Right)] {
        columns(left, right, keys, |app| {
            for width in [80, 120, 200] {
                let buf = draw(app, width);
                assert!(row(&buf, 0).contains(THERE), "{:?}", row(&buf, 0));
                assert_eq!(added(app, &buf), Vec::<u16>::new(), "at {width}");
            }
            insta::assert_snapshot!(format!("keys_there_{keys:?}"), drawing(app));
        });
    }
}

#[test]
fn both_columns_on_a_host() {
    for keys in [Side::Left, Side::Right] {
        columns(THERE, "gpu:/data/runs/17", keys, |app| {
            insta::assert_snapshot!(format!("both_far_{keys:?}"), drawing(app));
        });
    }
}

/// The column keeps its list, so it keeps its host's name.
#[test]
fn a_disconnected_host_is_named_as_before() {
    columns(HERE, "other-gone:/srv", Side::Left, |app| {
        let before = drawing(app);
        crate::remote::ssh::hosts().cut_off("other-gone");
        assert_eq!(drawing(app), before);
        insta::assert_snapshot!("disconnected", before);
    });
}

/// The names' cells, over the right column at 120.
fn cells(app: &mut App) -> Vec<Cell> {
    let buf = draw(app, 120);
    let cells: Vec<Cell> = added(app, &buf)
        .iter()
        .map(|&x| buf[(x, 0)].clone())
        .collect();
    let text: String = cells.iter().map(Cell::symbol).collect();
    assert_eq!(text, THERE);
    cells
}

/// Dim as the bar's own suffix is: the theme's quiet colour, which a light
/// theme sets, and with no colour the dim attribute. Never on a background.
#[test]
fn it_is_dim_in_each_theme() {
    columns(HERE, THERE, Side::Left, |app| {
        let quiet = app.view.theme.status_suffix;
        assert!(cells(app).iter().all(|c| c.fg == quiet));

        let light = toml::from_str("status_suffix = \"#8990b3\"\nstatus_path = \"#343b58\"");
        app.view.theme = Theme::default().with_overrides(&light.unwrap());
        let quiet = Color::Rgb(0x89, 0x90, 0xb3);
        for cell in cells(app) {
            assert_eq!((cell.fg, cell.bg), (quiet, Color::Reset));
            assert!(!cell.modifier.contains(Modifier::DIM), "faded twice");
        }
        insta::assert_snapshot!("light", drawing(app));

        app.view.theme.mono = true;
        for cell in cells(app) {
            assert_eq!((cell.fg, cell.bg), (Color::Reset, Color::Reset));
            assert!(cell.modifier.contains(Modifier::DIM), "dim by itself");
        }
        insta::assert_snapshot!("no_colour", drawing(app));
        dressed(app);
        insta::assert_snapshot!("no_colour_dressed", drawing(app));
    });
}

/// At every width: the bar is as it is without the name, the name is whole or cut
/// as `fitted` cuts it, over its own column alone, and it shows somewhere.
#[test]
fn it_takes_nothing_from_the_bar_at_any_width() {
    for far in [Side::Left, Side::Right] {
        for mono in [false, true] {
            let long = "buildbox:/srv/app/releases/2026-12-29";
            let (left, right) = match far {
                Side::Left => (long, HERE),
                Side::Right => (HERE, long),
            };
            columns(left, right, far.other(), |app| {
                dressed(app);
                app.view.theme.mono = mono;
                let mut seen = std::collections::BTreeSet::new();
                for width in 30..=240 {
                    go(app, far, "/here");
                    let plain = draw(app, width);
                    go(app, far, long);
                    let buf = draw(app, width);
                    let added = added(app, &buf);
                    let first = added.first().copied().unwrap_or(width);
                    for x in 0..first {
                        assert_eq!(buf[(x, 0)], plain[(x, 0)], "{far:?} {width}: column {x}");
                    }
                    let text: String = added.iter().map(|&x| buf[(x, 0)].symbol()).collect();
                    let Some(&last) = added.last() else { continue };
                    let area = ratatui::layout::Rect::new(0, 0, width, 12);
                    let divider = app.frame_layout(area).vdivider.unwrap().x;
                    let within = match far {
                        Side::Left => last + 1 < divider,
                        Side::Right => first > divider + 1 && last + 1 < width,
                    };
                    assert!(within, "{far:?} {width}: {first}..={last}, {divider}");
                    let cut = text.strip_prefix("buildbox:…");
                    let whole = cut.is_none_or(|tail| long.ends_with(tail));
                    assert!(
                        whole && (cut.is_some() || text == long),
                        "{width}: {text:?}"
                    );
                    seen.insert(text);
                }
                assert!(seen.contains(long), "{far:?} never whole: {seen:?}");
                assert!(seen.len() > 2, "{far:?} never cut: {seen:?}");
            });
        }
    }
}

/// The bar has no place over the right column of a full-height split, and none
/// for a column that isn't on the screen or shows something else.
#[test]
fn a_column_with_no_bar_over_it_isnt_named() {
    let none = |app: &mut App, why: &str| {
        let buf = draw(app, 200);
        assert_eq!(added(app, &buf), Vec::<u16>::new(), "{why}");
    };
    columns(HERE, THERE, Side::Left, |app| {
        assert_eq!(cells(app).len(), THERE.len(), "premise: it is named");
        app.state.col_mut(Side::Right).view = crate::app::View::Inventory;
        none(app, "it shows the inventory");
        app.state.col_mut(Side::Right).view = crate::app::View::Dir;
        app.state.active_project_mut().pane.zoom = state::ZoomTarget::TopList;
        none(app, "zoomed");
        app.state.active_project_mut().pane.zoom = state::ZoomTarget::None;
        let split = app.state.active_project_mut().vsplit.as_mut().unwrap();
        split.mode = state::VsplitMode::FullHeight;
        none(app, "full height");
    });
}

/// The `A` overlay is drawn over the end of the row: the name ends before it.
#[test]
fn the_activity_overlay_doesnt_cut_it() {
    columns(HERE, "buildbox:/srv/app/releases/2026", Side::Left, |app| {
        app.view.show_activity = true;
        let mut named = 0;
        for width in 80..=240 {
            let buf = draw(app, width);
            let area = ratatui::layout::Rect::new(0, 0, width, 12);
            let Some((from, _)) = app.activity_hud_span(area, 0) else {
                continue;
            };
            let text: String = (0..from).map(|x| buf[(x, 0)].symbol()).collect();
            let Some((_, path)) = text.split_once("buildbox:") else {
                continue;
            };
            named += 1;
            assert!(path.ends_with(' '), "{width}: {text:?}");
            let path = path.trim_end();
            let tail = path.strip_prefix('…').unwrap_or(path);
            assert!(
                "/srv/app/releases/2026".ends_with(tail),
                "{width}: {text:?}"
            );
        }
        assert!(named > 0, "never named beside the overlay");
    });
}

/// A name whose characters don't show is escaped, as the bar escapes its own.
#[test]
fn what_doesnt_show_in_it_is_escaped() {
    columns(HERE, "buildbox:/a\u{1b}[2Jb", Side::Left, |app| {
        let top = row(&draw(app, 200), 0);
        assert!(top.contains("buildbox:/a\\u{1b}[2Jb"), "{top:?}");
    });
}
