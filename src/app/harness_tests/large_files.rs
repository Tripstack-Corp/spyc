//! A large file opens at once and the rest of it lands behind: the loop never
//! reads it, and the view says what isn't in yet.

use super::*;
use crate::app::file_ops::PagerDest;
use crate::app::pager_history::{Room, with_room};
use crate::fs::read_watch::ReadWatch;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// An `App` in a folder of its own that holds `name`, a file of `bytes`.
fn with_file(name: &str, bytes: &[u8], test: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let mut app = App::test_app(dir);
        app.handle_resize(100, 40);
        test(&mut app, &path);
    });
}

fn open(app: &mut App, path: &Path) {
    let dest = PagerDest::Overlay { scroll: None };
    app.open_file_now(path, None, dest);
    draw(app);
}

/// The view of the file at `path`, whose start was read and whose disk then
/// stops: it is held at the read of the whole.
fn open_held(app: &mut App, path: &Path) -> ReadWatch {
    let found = app.file_seek(path, None).read(path).expect("its start");
    let watch = ReadWatch::holding(path);
    let dest = PagerDest::Overlay { scroll: None };
    assert!(app.show_file(path, found, dest).is_none());
    draw(app);
    watch.until_held();
    watch
}

fn draw(app: &mut App) -> String {
    let (w, h) = app.view.term_size;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    terminal.backend().to_string()
}

/// Take in all that is still to come, a file's colours too. They take many
/// times as long as its text, so the files of tests that don't look at them are
/// of a type that has none, `.unknown`.
fn land(app: &mut App) {
    let mut patience = crate::patience::Patience::new("the file to be in");
    loop {
        let cooking = app.runtime.cooking.any();
        let changed = app.drain_pager_stream();
        app.settle_closed_views();
        // A worker's last word is sent after it stops cooking.
        let all_in = app.runtime.project().file_loads.is_empty();
        if !cooking && !changed && all_in {
            break;
        }
        patience.tick(|| "the file is never all in".to_string());
        std::thread::sleep(Duration::from_millis(2));
    }
    draw(app);
}

fn pager(app: &App) -> &PagerView {
    app.view.project().pager.as_ref().expect("a pager is open")
}

fn press(app: &mut App, keys: &str) -> Vec<Effect> {
    let mut effects = Vec::new();
    for c in keys.chars() {
        let code = if c == '\n' {
            KeyCode::Enter
        } else {
            KeyCode::Char(c)
        };
        effects = app.handle_pager_key(KeyEvent::new(code, KeyModifiers::NONE));
        app.settle_closed_views();
    }
    draw(app);
    effects
}

fn flash(app: &App) -> &str {
    pager(app).flash.as_deref().unwrap_or("")
}

/// `n` lines of 30 bytes, each its own number.
fn numbered(n: usize) -> String {
    let lines: Vec<_> = (1..=n)
        .map(|i| format!("line {i:08} of a long file\n"))
        .collect();
    lines.concat()
}

/// `start`, a long word and `end`, again and again: just over what is read
/// behind, and little to lay out and colour for its size.
fn large(start: &str, end: &str) -> String {
    format!("{start}{}{end}", "x".repeat(200)).repeat(1_300)
}

fn text_of(view: &PagerView, line: usize) -> String {
    let spans = view.lines[line].spans.iter();
    spans.map(|s| s.content.as_ref()).collect()
}

/// A file past the 5 MB that used to be the most the pager showed is all there.
#[test]
fn a_file_of_7_mb_is_shown_whole() {
    const LINES: usize = 250_000;
    with_file("big.log", numbered(LINES).as_bytes(), |app, path| {
        open(app, path);
        land(app);
        let view = pager(app);
        assert_eq!(view.lines.len(), LINES);
        assert_eq!(text_of(view, LINES - 1), "line 00250000 of a long file");
        assert_eq!(view.title, "big.log");
        press(app, ":200000\n");
        assert_eq!(pager(app).scroll, 199_999);
    });
}

/// So is a file that is all one line, to its last word.
#[test]
fn a_one_line_file_of_6_mb_is_shown_whole() {
    let text = "let a=1;".repeat(750_000) + "needle";
    with_file("app.min.js", text.as_bytes(), |app, path| {
        open(app, path);
        land(app);
        assert_eq!(pager(app).lines.len(), 1);
        assert_eq!(text_of(pager(app), 0).len(), text.len());
        press(app, "/needle\n");
        assert!(draw(app).contains(";needle"), "the hit is on the screen");
        press(app, "g");
        press(app, "G");
        assert!(draw(app).contains(";needle"), "the end is on the screen");
    });
}

/// The loop reads none of a large file, so a slow disk holds up nothing.
#[test]
fn the_loop_never_reads_a_large_file() {
    for name in ["big.log", "big.rs", "big.md", "big.json"] {
        with_file(name, numbered(10_000).as_bytes(), |app, path| {
            let watch = ReadWatch::counting(path);
            let seek = app.file_seek(path, None);
            let dest = PagerDest::Overlay { scroll: None };
            let op = app.open_file(path, seek, dest, None).expect("a read");
            app.spawn_file_op(op);
            app.land_open_folders();
            land(app);
            assert!(watch.reads() > 0, "{name} is read");
            assert_eq!(watch.reads_on_this_thread(), 0, "{name}");
            let source = pager(app).source_yank_text(false);
            assert_eq!(source.lines().count(), 10_000, "{name}");
        });
    }
}

/// While the disk doesn't answer the pager is up, says so and closes.
#[test]
fn a_large_file_on_a_disk_that_does_not_answer_is_up_and_closes() {
    with_file("slow.unknown", numbered(20_000).as_bytes(), |app, path| {
        let watch = open_held(app, path);
        assert_eq!(pager(app).title, "slow.unknown");
        press(app, "y");
        assert_eq!(flash(app), "y waits: the rest is still loading");
        press(app, "G");
        assert_eq!(flash(app), "the end so far: the rest is still loading");
        watch.let_go();
        land(app);
        assert!(
            draw(app).contains("line 00020000"),
            "`G` went on to the end"
        );

        press(app, "q");
        let watch = open_held(app, path);
        press(app, "q");
        assert!(app.view.project().pager.is_none());
        watch.let_go();
        land(app);
        assert!(app.view.project().pager.is_none(), "it stays closed");
    });
}

/// A log that grows as it is read, and goes on growing after.
#[test]
fn a_log_that_is_being_written_to_shows_what_it_held() {
    with_file("live.unknown", numbered(20_000).as_bytes(), |app, path| {
        let watch = open_held(app, path);
        let more = |text: &str| {
            use std::io::Write as _;
            let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
            file.write_all(text.as_bytes()).unwrap();
        };
        more("written while it loads\n");
        watch.let_go();
        land(app);
        assert_eq!(pager(app).lines.len(), 20_001);
        assert_eq!(text_of(pager(app), 20_000), "written while it loads");
        more("written later\n");
        assert!(!app.drain_pager_stream());
        assert_eq!(pager(app).lines.len(), 20_001);
    });
}

/// Where the reader was, or the line `gF` names, is gone on to once it is in.
#[test]
fn a_large_file_opens_where_the_reader_was() {
    with_file("big.unknown", numbered(30_000).as_bytes(), |app, path| {
        open(app, path);
        land(app);
        press(app, ":25000\n");
        press(app, "q");
        open(app, path);
        land(app);
        assert_eq!(pager(app).scroll, 24_999);
        press(app, "q");
        let dest = PagerDest::Overlay {
            scroll: Some(14_999),
        };
        app.open_file_now(path, None, dest);
        land(app);
        assert_eq!(pager(app).scroll, 14_999);
    });
}

/// The views a file has beside its text come too, coloured.
#[test]
fn a_large_markdown_and_json_file_have_both_their_views() {
    let md = large("# A title\n\nSome *text*. ", "\n");
    let json = format!("[{{\"a\":1}},{}1]", large("{\"b\":\"", "\"},"));
    for (name, text, first, other) in [
        ("big.md", md, "A title", "# A title"),
        ("big.json", json, "[", "[{\"a\":1}"),
    ] {
        with_file(name, text.as_bytes(), |app, path| {
            open(app, path);
            land(app);
            let view = pager(app);
            assert!(view.markdown_rendered, "{name}");
            assert!(
                text_of(view, 0).ends_with(first),
                "{name}: {}",
                text_of(view, 0)
            );
            let ends = if name.ends_with("md") { "" } else { "\n" };
            assert_eq!(view.save_content(), text.clone() + ends);
            press(app, "m");
            assert!(text_of(pager(app), 0).starts_with(other), "{name}");
        });
    }
}

/// Source gets its colours, and they change no text.
#[test]
fn a_large_source_file_gets_its_colours() {
    let text = large("fn one() -> u32 { 1 } // ", "\n");
    with_file("big.rs", text.as_bytes(), |app, path| {
        open(app, path);
        land(app);
        let view = pager(app);
        assert!(view.lines.iter().all(|line| line.spans.len() > 1));
        assert_eq!(view.save_content(), text);
    });
}

/// A file closed while it loads is in the pager's history, and all there.
#[test]
fn a_file_closed_while_it_loads_is_whole_when_it_is_shown_again() {
    with_file("slow.unknown", numbered(20_000).as_bytes(), |app, path| {
        let watch = open_held(app, path);
        press(app, "q");
        assert!(app.view.project().pager.is_none());
        watch.let_go();
        land(app);
        let view = app.view.project_mut().pager_history.iter_mut().next();
        let view = view.expect("it is among the closed ones");
        assert_eq!(view.lines.len(), 20_000);
        assert!(view.loading.is_none() && !view.streaming);
    });
}

/// So is one whose help (`H`) covers it meanwhile.
#[test]
fn a_file_that_loads_under_its_help_is_whole_once_the_help_closes() {
    with_file("slow.unknown", numbered(20_000).as_bytes(), |app, path| {
        let watch = open_held(app, path);
        press(app, "H");
        assert!(pager(app).is_help());
        watch.let_go();
        land(app);
        press(app, "q");
        let view = pager(app);
        assert_eq!(
            (view.title.as_str(), view.lines.len()),
            ("slow.unknown", 20_000)
        );
        assert!(view.loading.is_none() && !view.streaming);
    });
}

/// And one that `[b` leaves for an older view, once `]b` is back at it.
#[test]
fn a_file_that_loads_behind_an_older_view_is_whole_on_the_way_back() {
    with_file("slow.unknown", numbered(20_000).as_bytes(), |app, path| {
        let older = PagerView::new_plain("older", vec!["a".to_owned()]);
        app.view.project_mut().pager_history.push(older);
        let watch = open_held(app, path);
        press(app, "[b");
        assert_eq!(pager(app).title, "older");
        watch.let_go();
        land(app);
        press(app, "]b");
        let view = pager(app);
        assert_eq!(
            (view.title.as_str(), view.lines.len()),
            ("slow.unknown", 20_000)
        );
        assert!(view.loading.is_none() && !view.streaming);
    });
}

/// What the closed views of the project hold together, and how many there are.
fn closed(app: &mut App) -> (usize, usize) {
    let history = &mut app.view.project_mut().pager_history;
    let held = history.iter_mut().map(|view| view.held());
    (held.sum(), history.back_len() + history.forward_len())
}

/// Room for one or two of the files these tests close.
const ROOM: Room = Room {
    all: 4_000_000,
    small: 100_000,
};

/// `n` files called `0.log` and up in the app's folder, opened and closed one
/// after the other, each at line 15,000.
fn open_and_close(app: &mut App, first: &Path, n: usize) {
    for i in 0..n {
        let path = first.with_file_name(format!("{i}.unknown"));
        std::fs::write(&path, numbered(20_000 + i)).unwrap();
        open(app, &path);
        land(app);
        press(app, ":15000\nW");
        press(app, "q");
    }
}

/// Large files that are closed don't stay in memory past the limit, and each
/// is still there for `[b`: whole, at its place and shown as it was.
#[test]
fn closed_files_past_the_limit_are_read_again_at_their_place() {
    with_file("first.log", b"first\n", |app, path| {
        with_room(ROOM, || {
            open(app, path);
            press(app, "q");
            open_and_close(app, path, 5);
            let (held, count) = closed(app);
            assert!(held <= ROOM.all, "{held} bytes");
            assert_eq!(count, 6);
            open(app, path);
            for i in (0..5).rev() {
                press(app, "[b");
                assert_eq!(flash(app), format!("buffer ←{} →{}", i + 1, 5 - i));
                land(app);
                let view = pager(app);
                assert_eq!(view.title, format!("{i}.unknown"));
                assert_eq!((view.lines.len(), view.scroll), (20_000 + i, 14_999));
                assert!(!view.wrap, "`W` holds");
                assert!(closed(app).0 <= ROOM.all);
            }
            // A small one is never let go of, nor read again.
            std::fs::remove_file(path).unwrap();
            press(app, "[b");
            assert_eq!(text_of(pager(app), 0), "first");
        });
    });
}

/// A file that changed since says so, and one that is gone says that, until it
/// is back.
#[test]
fn a_closed_file_that_changed_or_went_says_so() {
    with_file("first.log", b"first\n", |app, path| {
        with_room(
            Room {
                all: 0,
                small: 1000,
            },
            || {
                open_and_close(app, path, 2);
                let of = |i: usize| path.with_file_name(format!("{i}.unknown"));
                std::fs::write(of(1), numbered(17_000)).unwrap();
                std::fs::remove_file(of(0)).unwrap();
                app.dispatch_command("bprev");
                land(app);
                assert_eq!(
                    flash(app),
                    "buffer ←1 · the file has changed since it was closed"
                );
                assert_eq!(
                    (pager(app).lines.len(), pager(app).scroll),
                    (17_000, 14_999)
                );
                app.dispatch_command("bprev");
                land(app);
                assert_eq!(flash(app), "buffer ←0 →1 · it can't be read again");
                assert!(text_of(pager(app), 1).starts_with("[its text is gone"));
                std::fs::write(of(0), numbered(20_000)).unwrap();
                press(app, "]b");
                press(app, "[b");
                land(app);
                assert_eq!(pager(app).lines.len(), 20_000);
                assert_eq!(pager(app).scroll, 14_999, "its place is kept");
                // The row that says a file is gone is no place in that file.
                press(app, "q");
                std::fs::remove_file(of(0)).unwrap();
                app.dispatch_command("bprev");
                land(app);
                assert_eq!(flash(app), "buffer ←0 · it can't be read again");
                press(app, "q");
                std::fs::write(of(0), numbered(20_000)).unwrap();
                open(app, &of(0));
                land(app);
                assert_eq!(pager(app).scroll, 14_999, "nor is it kept as one");
            },
        );
    });
}

/// What has no file to be read from goes after every file, and says so.
#[test]
fn a_closed_view_of_no_file_goes_last_and_says_that_it_is_gone() {
    with_file("first.log", b"first\n", |app, path| {
        let output = || {
            let lines = numbered(10_000);
            let mut view = PagerView::new_plain("$ make", lines.lines().map(Into::into).collect());
            view.saveable = true;
            view
        };
        with_room(ROOM, || {
            app.set_pager(output());
            press(app, "q");
            open_and_close(app, path, 2);
            let kept = app.view.project_mut().pager_history.iter_mut().next();
            assert_eq!(kept.unwrap().lines.len(), 10_000, "the files go first");
            for _ in 0..3 {
                app.set_pager(output());
                press(app, "q");
            }
            assert!(closed(app).0 <= ROOM.all);
            let oldest = app.view.project_mut().pager_history.iter_mut().next();
            let oldest = oldest.unwrap();
            assert_eq!(oldest.title, "$ make");
            assert!(text_of(oldest, 1).contains("its text is gone"));
            assert!(
                !oldest.save_content().contains("gone"),
                "a copy has none of it"
            );
        });
    });
}

/// The text of a host's file isn't read again behind the user's back, so its
/// row says which keys do, and the file by the name `J` takes.
#[test]
fn a_closed_file_of_a_host_says_how_to_read_it_again() {
    use crate::app::pager_handler::{FarLook, build_far_view};
    with_file("here.log", b"here\n", |app, _| {
        let look = FarLook {
            production: false,
            theme: crate::ui::theme::Theme::default(),
            rendered: false,
            wrap: 80,
        };
        let named = ("buildbox", Path::new("/srv/a b.log"));
        let held = std::sync::Arc::new(());
        let wanted = std::sync::Arc::downgrade(&held);
        let text = numbered(20_000).into_bytes();
        let (mut view, left) = build_far_view(named, text, true, &look, &wanted).unwrap();
        app.lay_out_behind(&mut view, left.expect("a large one"));
        let room = Room {
            all: 0,
            small: 1000,
        };
        with_room(room, || {
            app.set_pager(view);
            press(app, "q");
            assert!(closed(app).0 < 1000, "premise: its text is let go of");
            app.dispatch_command("bprev");
            land(app);
            let row = text_of(pager(app), 1);
            assert!(
                row.contains("`J`") && row.contains("buildbox:/srv/a b.log]"),
                "{row}"
            );
            let effects = press(app, "v");
            assert!(effects.is_empty(), "an editor opens: {effects:?}");
            assert!(flash(app).contains("on buildbox"), "{}", flash(app));

            // What it says to do reads that file on that host.
            let (_, said) = row.split_once("type ").expect("it says what to type");
            let typed = said.trim_end_matches(']').to_owned();
            let hosts = &mut app.state.active_project_mut().config.remote.hosts;
            hosts.insert("buildbox".into(), "nowhere.invalid".into());
            press(app, "q");
            for effect in app.jump_to(&typed) {
                let Effect::FileOp(op) = effect else {
                    panic!("J asked for something else: {effect:?}");
                };
                app.spawn_file_op(op);
            }
            app.land_open_folders();
            let said = app.flash_text().unwrap_or_default();
            assert!(
                said.contains("not connected to buildbox"),
                "{typed}: {said}"
            );
        });
    });
}

/// A file closed while it loads goes past the limit only then, and is let go
/// of: its worker stops, and it opens where the reader was to be.
#[test]
fn a_file_that_outgrows_the_limit_once_closed_is_let_go_of() {
    with_file("slow.unknown", numbered(40_000).as_bytes(), |app, path| {
        with_room(ROOM, || {
            let found = app.file_seek(path, None).read(path).unwrap();
            let watch = ReadWatch::holding(path);
            let dest = PagerDest::Overlay {
                scroll: Some(29_999),
            };
            assert!(app.show_file(path, found, dest).is_none());
            draw(app);
            watch.until_held();
            press(app, "q");
            assert_eq!(app.runtime.project().file_loads.len(), 1);
            watch.let_go();
            land(app);
            assert!(closed(app).0 <= ROOM.all);
            assert!(app.runtime.project().file_loads.is_empty());
            app.dispatch_command("bprev");
            land(app);
            assert_eq!(
                (pager(app).lines.len(), pager(app).scroll),
                (40_000, 29_999)
            );
        });
    });
}

/// A file left on its source or on its other side is read again on that one,
/// and one that is a single long line at the row it was on.
#[test]
fn a_file_is_read_again_on_the_side_and_the_row_it_was_left_on() {
    let md = large("# A title\n\nSome *text*. ", "\n");
    let one = "let a=1;".repeat(40_000);
    for (name, text, keys) in [
        ("a.md", &md, "jjj"),
        ("a.md", &md, "mjjj"),
        ("a.log", &one, "jjjjj"),
    ] {
        with_file(name, text.as_bytes(), |app, path| {
            with_room(
                Room {
                    all: 0,
                    small: 1000,
                },
                || {
                    open(app, path);
                    land(app);
                    press(app, keys);
                    let before = draw(app);
                    let side = pager(app).markdown_rendered;
                    press(app, "q");
                    assert!(closed(app).0 < 1000, "premise");
                    app.dispatch_command("bprev");
                    land(app);
                    let view = app.view.project_mut().pager.as_mut().unwrap();
                    view.flash = None;
                    assert_eq!(view.markdown_rendered, side, "{name} {keys}");
                    assert_eq!(draw(app), before, "{name} {keys}");
                },
            );
        });
    }
}

/// The path of a file that can't be read.
fn unreadable(path: &Path) -> PathBuf {
    path.with_file_name("gone.log")
}

/// A file that can't be read says so and leaves no pager.
#[test]
fn a_file_that_is_gone_leaves_no_pager() {
    with_file("big.log", b"x", |app, path| {
        let dest = PagerDest::Overlay { scroll: None };
        app.open_file_now(&unreadable(path), None, dest);
        land(app);
        assert!(app.view.project().pager.is_none());
        assert!(app.flash_text().is_some());
    });
}
