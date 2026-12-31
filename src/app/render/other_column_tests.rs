//! The other column's host on the status bar (`other_column`), in whole frames at
//! 80, 120 and 200 columns: each way round, both columns far, a host the user
//! disconnected, a light theme and no colour. In each drawing `~` is under what
//! it adds. The left column's host stands at the bar's right end, marked with a
//! `<`, where its own half has no room.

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

/// The columns of the bar past its last segment, from the first that isn't blank
/// to the last.
fn added(app: &App, buf: &Buffer) -> Vec<u16> {
    let bar = app.view.status_row.borrow();
    let bar = bar.as_ref().expect("the bar is drawn");
    let segments = &bar.segments;
    let end = segments.iter().map(|s| s.end).max().unwrap_or(0);
    let drawn = |x: &u16| buf[(*x, 0)].symbol() != " ";
    let mut past = u16::try_from(end).unwrap()..bar.x + bar.width;
    let Some(first) = past.clone().find(drawn) else {
        return Vec::new();
    };
    (first..=past.rfind(drawn).unwrap()).collect()
}

/// What is added to the bar at `width`.
fn added_text(app: &mut App, width: u16) -> String {
    let buf = draw(app, width);
    let added = added(app, &buf);
    added.iter().map(|&x| buf[(x, 0)].symbol()).collect()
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
        app.view.theme.mono = true;
        insta::assert_snapshot!("no_colour_left_far_dressed", drawing(app));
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

/// At the right end too the name stays as the host's connection is ended.
#[test]
fn a_host_disconnected_while_it_shows_at_the_right_end_stays_there() {
    let host = "right-end-gone";
    columns(&format!("{host}:/srv"), HERE, Side::Right, |app| {
        dressed(app);
        let texts = |app: &mut App| -> Vec<String> {
            (40..=200).map(|width| added_text(app, width)).collect()
        };
        let before = texts(app);
        let marked = before
            .iter()
            .any(|text| text.starts_with("< right-end-gone:"));
        assert!(marked, "premise: it is at the right end");
        let hosts = crate::remote::ssh::hosts();
        hosts.cut_off(host);
        assert_eq!(texts(app), before, "as it is disconnected");
        hosts.end_cut_off(host);
        assert_eq!(texts(app), before, "once it is");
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
                    let marked = text.starts_with("< ");
                    let within = match far {
                        Side::Left if marked => last + 2 == width,
                        Side::Left => last + 1 < divider,
                        Side::Right => !marked && first > divider + 1 && last + 1 < width,
                    };
                    assert!(within, "{far:?} {width}: {first}..={last}, {divider}");
                    let text = text.trim_start_matches("< ").to_string();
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

/// The name at the bar's right end, by width: only where the left half has no
/// room for even the shortest form, and there wherever the rest of the row has.
/// Each is worked out here from where the bar's segments end and the divider is.
#[test]
fn the_right_end_is_used_only_where_the_left_half_has_no_room() {
    // `buildbox:…`, and what the mark and its space take.
    let (least, mark) = (10, 2);
    for mono in [false, true] {
        columns("buildbox:/srv/app/releases", HERE, Side::Right, |app| {
            dressed(app);
            app.view.theme.mono = mono;
            let (mut over, mut at_end) = (0, 0);
            for width in 30..=240 {
                let text = added_text(app, width);
                let bar = app.view.status_row.borrow().clone().unwrap();
                let end = bar.segments.iter().map(|s| s.end).max().unwrap();
                let area = ratatui::layout::Rect::new(0, 0, width, 12);
                let Some(divider) = app.frame_layout(area).vdivider else {
                    assert_eq!(text, "", "one column at {width}");
                    continue;
                };
                let divider = usize::from(divider.x);
                // Two blanks before the name and one after it.
                let fits = |to: usize, takes: usize| end + 2 + takes < to;
                let want = if fits(divider, least) {
                    over += 1;
                    "buildbox:"
                } else if fits(usize::from(width), mark + least) {
                    at_end += 1;
                    "< buildbox:"
                } else {
                    assert_eq!(text, "", "at {width}");
                    continue;
                };
                assert!(text.starts_with(want), "at {width}: {text:?}, not {want:?}");
                assert_eq!(text.matches("buildbox").count(), 1, "at {width}: {text:?}");
            }
            assert!(
                over > 0 && at_end > 0,
                "{over} over it, {at_end} at the end"
            );
        });
    }
}

/// With less room at the right end the path gives way from its start, then the
/// whole name goes at once: the mark is there with the last of it.
#[test]
fn at_the_right_end_the_path_goes_before_the_host_and_the_mark_stays() {
    columns("buildbox:/srv/app", HERE, Side::Right, |app| {
        dressed(app);
        let mut seen: Vec<String> = Vec::new();
        // Narrower still, the bar drops the session, and there is room again.
        for width in (30..=80).rev() {
            let text = added_text(app, width);
            let gone = text.is_empty();
            if seen.last() != Some(&text) {
                seen.push(text);
            }
            if gone {
                break;
            }
        }
        let want = [
            "< buildbox:/srv/app",
            "< buildbox:…/app",
            "< buildbox:…",
            "",
        ];
        assert_eq!(seen, want);
    });
}

/// Both columns on a host and the keys right: the line begins with the right
/// one's, and the other one has the mark at every width where it isn't over its
/// own column.
#[test]
fn the_mark_tells_the_two_hosts_apart() {
    columns(THERE, "gpu:/data/runs/17", Side::Right, |app| {
        let mut marked = 0;
        for width in 30..=240 {
            let text = added_text(app, width);
            let top = row(&draw(app, width), 0);
            let (gpu, other) = (top.find("gpu:"), top.find("buildbox"));
            assert!(other.is_none() || gpu < other, "at {width}: {top:?}");
            marked += u16::from(text.starts_with("< buildbox:"));
        }
        assert!(marked > 0, "never at the right end");
    });
}

/// The right end is as the other place is: nothing there for a column that isn't
/// on the screen or shows something else, nor in a full-height split, whose bar
/// ends with the left column.
#[test]
fn the_right_end_names_no_column_the_other_place_wouldnt() {
    columns(THERE, HERE, Side::Right, |app| {
        dressed(app);
        let none = |app: &mut App, why: &str| {
            for width in [80, 120] {
                assert_eq!(added_text(app, width), "", "{why}, at {width}");
            }
        };
        let premise = |app: &mut App| {
            for width in [80, 120] {
                assert_eq!(added_text(app, width), "< buildbox:/srv", "at {width}");
            }
        };
        premise(app);
        for view in [crate::app::View::Inventory, crate::app::View::Graveyard] {
            app.state.col_mut(Side::Left).view = view;
            none(app, "it shows something else");
        }
        app.state.col_mut(Side::Left).view = crate::app::View::Dir;
        premise(app);
        for zoom in [state::ZoomTarget::TopList, state::ZoomTarget::RightColumn] {
            app.state.active_project_mut().pane.zoom = zoom;
            none(app, "zoomed");
        }
        app.state.active_project_mut().pane.zoom = state::ZoomTarget::None;
        premise(app);
        let split = app.state.active_project_mut().vsplit.as_mut().unwrap();
        split.mode = state::VsplitMode::FullHeight;
        none(app, "full height");
    });
}

/// A click on the name does the same at the right end as over its own column.
#[test]
fn a_click_on_it_does_the_same_in_both_places() {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let _lock = crate::mouse_test_lock();
    crate::set_mouse_capture_for_test(true);
    // An app for each press, so that no two of them are a double-click.
    let did = |width: u16, starts: &str, button: MouseButton, part: usize| {
        let mut did = String::new();
        columns(THERE, HERE, Side::Right, |app| {
            dressed(app);
            app.view.term_size = (width, 12);
            assert!(added_text(app, width).starts_with(starts), "premise");
            let buf = draw(app, width);
            let named = added(app, &buf);
            let column = named[(named.len() - 1) * part / 2];
            let mut effects = Vec::new();
            for kind in [MouseEventKind::Down(button), MouseEventKind::Up(button)] {
                let modifiers = KeyModifiers::NONE;
                effects.extend(app.handle_mouse(MouseEvent {
                    kind,
                    column,
                    row: 0,
                    modifiers,
                }));
            }
            did = format!(
                "{effects:?} {:?} {:?} {:?} {} {}",
                app.state.focused_side(),
                app.state.resolver.pending_display(),
                app.state.flash.as_ref().map(|f| &f.text),
                matches!(app.state.mode, crate::app::Mode::Normal),
                app.state.col(Side::Left).listing.dir.display(),
            );
        });
        did
    };
    for button in [MouseButton::Left, MouseButton::Right] {
        for part in 0..=2 {
            let over = did(200, "buildbox:", button, part);
            let at_end = did(80, "< buildbox:", button, part);
            assert_eq!(at_end, over, "{button:?}, {part}/2 along it");
        }
    }
    crate::set_mouse_capture_for_test(false);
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
    let there = "buildbox:/srv/app/releases/2026";
    for (left, right, keys) in [(HERE, there, Side::Left), (there, HERE, Side::Right)] {
        columns(left, right, keys, |app| {
            dressed(app);
            // It fills the left half at widths where the overlay leaves room.
            let side = app.state.focused_side();
            if side == Side::Right {
                app.state.col_mut(side).git.info = Some("feature/".repeat(7) + "*");
            }
            app.view.show_activity = true;
            let (mut named, mut marked) = (0, 0);
            for width in 80..=240 {
                let buf = draw(app, width);
                let area = ratatui::layout::Rect::new(0, 0, width, 12);
                let Some((from, _)) = app.activity_hud_span(area, 0) else {
                    continue;
                };
                let text: String = (0..from).map(|x| buf[(x, 0)].symbol()).collect();
                let Some((before, path)) = text.split_once("buildbox:") else {
                    continue;
                };
                named += 1;
                marked += u16::from(before.ends_with("  < "));
                assert!(path.ends_with(' '), "{width}: {text:?}");
                let path = path.trim_end();
                let tail = path.strip_prefix('…').unwrap_or(path);
                assert!(
                    "/srv/app/releases/2026".ends_with(tail),
                    "{width}: {text:?}"
                );
            }
            assert!(named > 0, "never named beside the overlay");
            let left_far = keys == Side::Right;
            assert_eq!(marked > 0, left_far, "{keys:?}: marked {marked} times");
        });
    }
}

/// A drag along the name at the right end copies it, at each width from 40 to 200,
/// also where its characters are two wide, and moves no divider and no keys.
#[test]
fn a_drag_along_it_copies_it() {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let _lock = crate::mouse_test_lock();
    crate::set_mouse_capture_for_test(true);
    // The cell after a wide character is a blank.
    let packed = |text: &str| text.replace(' ', "");
    for host in ["buildbox", "日本語の機械"] {
        columns(
            &format!("{host}:/srv/資料/app"),
            HERE,
            Side::Right,
            |app| {
                dressed(app);
                let mut dragged = 0;
                for width in 40..=200 {
                    app.view.term_size = (width, 12);
                    let buf = draw(app, width);
                    let named = added(app, &buf);
                    let text: String = named.iter().map(|&x| buf[(x, 0)].symbol()).collect();
                    if !text.starts_with("< ") {
                        continue;
                    }
                    let area = ratatui::layout::Rect::new(0, 0, width, 12);
                    let divider = app.frame_layout(area).vdivider;
                    let (first, last) = (named[0], named[named.len() - 1]);
                    app.view.last_chrome_click = None;
                    let mut effects = Vec::new();
                    for (kind, column) in [
                        (MouseEventKind::Down(MouseButton::Left), first),
                        (MouseEventKind::Drag(MouseButton::Left), last),
                        (MouseEventKind::Up(MouseButton::Left), last),
                    ] {
                        let modifiers = KeyModifiers::NONE;
                        effects.extend(app.handle_mouse(MouseEvent {
                            kind,
                            column,
                            row: 0,
                            modifiers,
                        }));
                    }
                    let copied: Vec<&String> = (effects.iter())
                        .filter_map(|e| match e {
                            crate::app::Effect::CopyToClipboard { text, .. } => Some(text),
                            _ => None,
                        })
                        .collect();
                    let [copied] = copied[..] else {
                        panic!("{host} at {width}: {effects:?}");
                    };
                    assert_eq!(packed(copied), packed(&text), "{host} at {width}");
                    assert_eq!(app.frame_layout(area).vdivider, divider, "at {width}");
                    assert_eq!(app.state.focused_side(), Side::Right, "at {width}");
                    app.view.chrome_selection = None;
                    dragged += 1;
                }
                assert!(dragged > 10, "{host}: only {dragged} widths");
            },
        );
    }
    crate::set_mouse_capture_for_test(false);
}

/// A name whose characters don't show is escaped, as the bar escapes its own.
#[test]
fn what_doesnt_show_in_it_is_escaped() {
    columns(HERE, "buildbox:/a\u{1b}[2Jb", Side::Left, |app| {
        let top = row(&draw(app, 200), 0);
        assert!(top.contains("buildbox:/a\\u{1b}[2Jb"), "{top:?}");
    });
    columns("buildbox:/a\u{1b}[2Jb", HERE, Side::Right, |app| {
        dressed(app);
        assert_eq!(added_text(app, 100), "< buildbox:/a\\u{1b}[2Jb");
    });
}

/// What the other column's host adds to a frame, in which only that column's
/// folder differs: the row and the columns, and its text.
fn name_in(app: &mut App, far: Side, folder: &str, width: u16, beside: &str) -> Option<Named> {
    app.view.term_size = (width, 12);
    go(app, far, "/here");
    let plain = draw(app, width);
    go(app, far, folder);
    let buf = draw(app, width);
    let area = ratatui::layout::Rect::new(0, 0, width, 12);
    let layout = app.frame_layout(area);
    let cells = (0..12).flat_map(|y| (0..width).map(move |x| (x, y)));
    let new: Vec<(u16, u16)> = cells.filter(|&at| buf[at] != plain[at]).collect();
    let (&(first, y), &(last, _)) = (new.first()?, new.last()?);
    let text: String = new.iter().map(|&at| buf[at].symbol()).collect();
    let end = last + u16::try_from(crate::ui::display_width(buf[(last, y)].symbol())).unwrap();
    let at = format!("{beside}, {far:?} at {width}: {text:?} in {first}..{end}");
    let divider = layout
        .vdivider
        .unwrap_or_else(|| panic!("{at}: one column"));
    for &(x, row) in &new {
        assert_eq!(row, layout.status.y, "{at}: off the bar");
        assert_eq!(plain[(x, row)].symbol(), " ", "{at}: over the bar's own");
    }
    match far {
        // Help and a question may cover the mark.
        Side::Left if text.starts_with("< ") || ["help", "a question"].contains(&beside) => {
            assert!(end < layout.status.right(), "{at}: past the bar's end");
        }
        Side::Left => assert!(end < divider.x, "{at}: past the divider {}", divider.x),
        Side::Right => assert!(first > divider.x && end < width, "{at}: {}", divider.x),
    }
    Some(Named {
        text,
        first,
        before: plain[(first - 1, y)].symbol().to_string() + plain[(first - 2, y)].symbol(),
    })
}

struct Named {
    text: String,
    first: u16,
    /// The two cells before it.
    before: String,
}

/// Whether `text` is `folder`, `host:/path`, as `fitted` cuts it, with or without
/// the mark of the right end.
fn is_cut_of(text: &str, folder: &str) -> bool {
    let text = text.strip_prefix("< ").unwrap_or(text);
    let (host, path) = folder.split_once(":/").unwrap();
    let host = spyc_jar::clean::seen(host);
    let tail = text.strip_prefix(&host).and_then(|t| t.strip_prefix(':'));
    tail.is_some_and(|tail| {
        let path = format!("/{path}");
        tail == path || tail.strip_prefix('…').is_some_and(|t| path.ends_with(t))
    })
}

/// Beside everything else the bar and the screen can show, at every width: the
/// frame is the one without the name but for the name's own cells, which were
/// blank, on the bar and over its own column or marked at the bar's right end.
#[test]
fn nothing_else_changes_whatever_is_on_the_screen() {
    let press = |app: &mut App, c: char, held: crossterm::event::KeyModifiers| {
        let key = crossterm::event::KeyEvent::new(crossterm::event::KeyCode::Char(c), held);
        app.handle_key(key).unwrap();
    };
    let bare = crossterm::event::KeyModifiers::NONE;
    let there = "buildbox:/srv/app/releases/2026-12-29";
    type Dress<'a> = &'a dyn Fn(&mut App);
    // Each, and whether it is drawn over the bar and so may cover the name.
    let cases: [(&str, bool, Dress); 15] = [
        ("a long branch", false, &|app| {
            app.state.cur_mut().git.info = Some("feature/".repeat(6) + "*");
        }),
        ("a long session name", false, &|app| {
            app.state.session_name = Some("SAFFRON_CUMIN_".repeat(3));
        }),
        ("a filter", false, &|app| {
            app.state.cur_mut().temp_filter = Some("*.rs, *.toml".into());
        }),
        ("the keys on another host", false, &|app| {
            let side = app.state.focused_side();
            go(app, side, "gpu:/data/runs/17");
        }),
        ("a pending chord", false, &|app| {
            press(app, 'a', crossterm::event::KeyModifiers::CONTROL);
            let pending = app.state.resolver.pending_display();
            assert!(pending.is_some(), "premise: a chord is pending");
        }),
        ("an error", false, &|app| {
            app.state.flash_error("no such folder: ".repeat(9));
        }),
        ("the command line", false, &|app| {
            press(app, ':', bare);
            let asks = matches!(app.state.mode, crate::app::Mode::Prompting(_));
            assert!(asks, "premise: the command line is open");
        }),
        ("the bar at the bottom", false, &|app| {
            let layout = &mut app.state.active_project_mut().config.layout;
            layout.status_position = crate::config::StatusPosition::Bottom;
        }),
        ("dim columns", false, &|app| app.view.dim_inactive = true),
        ("the lesson of the menu", false, &|app| {
            app.state.learned.menu_seen = false;
        }),
        ("the overlay", false, &|app| {
            app.view.show_activity = true;
            // It shows how long spyc has run: a start still to come keeps that
            // at 0, where a second that ends between two frames changes it.
            app.view.started_at += std::time::Duration::from_secs(3600);
        }),
        ("help", true, &|app| {
            press(app, '?', bare);
            assert!(app.view.project().pager.is_some(), "premise: help is open");
        }),
        ("a question", true, &|app| {
            let kind = crate::app::PromptKind::DisconnectHost("gpu".into());
            let asks = crate::app::Prompt::simple(kind, "Disconnect gpu?");
            app.state.mode = crate::app::Mode::Prompting(asks);
        }),
        ("a zoom", false, &|app| {
            app.state.active_project_mut().pane.zoom = state::ZoomTarget::TopList;
        }),
        ("a full height", false, &|app| {
            let split = app.state.active_project_mut().vsplit.as_mut().unwrap();
            split.mode = state::VsplitMode::FullHeight;
        }),
    ];
    for (beside, covers, dress) in cases {
        for far in [Side::Left, Side::Right] {
            let (left, right) = match far {
                Side::Left => (there, HERE),
                Side::Right => (HERE, there),
            };
            columns(left, right, far.other(), |app| {
                dressed(app);
                dress(app);
                let mut seen = 0;
                for width in 20..=240 {
                    let Some(named) = name_in(app, far, there, width, beside) else {
                        continue;
                    };
                    seen += 1;
                    let Named {
                        text,
                        first,
                        before,
                    } = named;
                    if !covers {
                        let at = format!("{beside}, {far:?} at {width}, {first}: {text:?}");
                        assert!(is_cut_of(&text, there), "{at}");
                        assert_eq!(before, "  ", "{at}: it touches what is before it");
                        let full = beside == "a full height";
                        assert!(!(full && text.starts_with('<')), "{at}: marked");
                    }
                }
                let none = beside == "a zoom" || beside == "a full height" && far == Side::Right;
                // Help is over the whole screen.
                let right = covers || (seen == 0) == none;
                assert!(right, "{beside}, {far:?}: named {seen} times");
            });
        }
    }
}

/// A host's name is whole or not there, whatever is in it, and what doesn't show
/// in it is escaped: a cut or a hidden part could make it another host's.
#[test]
fn a_hosts_name_is_whole_whatever_it_holds() {
    let long = "a-host-with-a-name-of-sixty-letters-that-ends-in-its-number1";
    assert_eq!(long.len(), 60);
    for host in [long, "日本語の機械", "box\u{202e}nib", "box\u{1b}[31m", "b"] {
        for far in [Side::Left, Side::Right] {
            let there = format!("{host}:/srv/資料/app");
            let (left, right) = match far {
                Side::Left => (&*there, HERE),
                Side::Right => (HERE, &*there),
            };
            columns(left, right, far.other(), |app| {
                let mut seen = 0;
                for width in 20..=240 {
                    if let Some(named) = name_in(app, far, &there, width, host) {
                        seen += 1;
                        let text = named.text;
                        assert!(is_cut_of(&text, &there), "{far:?} at {width}: {text:?}");
                    }
                }
                assert!(seen > 0, "{host:?} is never named");
            });
        }
    }
}

/// It is the other column's host as that is now: with two hosts, the keys gone
/// across, a column that comes back here, one that closes and another project.
#[test]
fn it_names_the_other_columns_host_as_the_columns_change() {
    let named = |app: &mut App| {
        let buf = draw(app, 240);
        let text = added(app, &buf);
        text.iter()
            .map(|&x| buf[(x, 0)].symbol())
            .collect::<String>()
    };
    let keys = |app: &mut App, side| {
        let split = app.state.active_project_mut().vsplit.as_mut();
        split.unwrap().focus = side;
    };
    columns("gpu:/a", "buildbox:/b", Side::Left, |app| {
        assert_eq!(named(app), "buildbox:/b");
        keys(app, Side::Right);
        assert_eq!(named(app), "gpu:/a");
        go(app, Side::Left, "buildbox:/a");
        assert_eq!(named(app), "buildbox:/a", "one host in both");
        go(app, Side::Left, HERE);
        assert_eq!(named(app), "", "the other one came back here");
        keys(app, Side::Left);
        assert_eq!(named(app), "buildbox:/b");

        let home = tempfile::tempdir().unwrap();
        let first = app.state.active;
        let second = app.add_test_project(home.path());
        app.make_active(second);
        assert_eq!(named(app), "", "it is another project's");
        app.make_active(first);
        assert_eq!(named(app), "buildbox:/b");

        go(app, Side::Left, "gpu:/a");
        app.close_second_commander();
        assert_eq!(named(app), "", "the column is closed");
    });
}

/// The `A` overlay is over the screen's first rows: a bar at the bottom has its
/// whole row for the name.
#[test]
fn the_overlay_takes_no_room_from_a_bar_it_isnt_over() {
    let there = "buildbox:/srv/app/releases/2026-12-29";
    columns(HERE, there, Side::Left, |app| {
        let layout = &mut app.state.active_project_mut().config.layout;
        layout.status_position = crate::config::StatusPosition::Bottom;
        app.view.show_activity = true;
        let named = name_in(app, Side::Right, there, 100, "the overlay").unwrap();
        let area = ratatui::layout::Rect::new(0, 0, 100, 12);
        let (from, _) = app.activity_hud_span(area, 0).expect("it is drawn");
        let end = usize::from(named.first) + there.len();
        assert!(usize::from(from) < end, "premise: it is over that column");
        assert_eq!(named.text, there);
    });
}
