//! A large file opens at once and the rest of it lands behind: the loop never
//! reads it, and the view says what isn't in yet.

use super::*;
use crate::app::file_ops::PagerDest;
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
    assert!(app.plan_pager_open(path, None, dest).is_none());
    draw(app);
}

fn draw(app: &mut App) -> String {
    let (w, h) = app.view.term_size;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    terminal.backend().to_string()
}

/// Take in all that is still to come.
fn land(app: &mut App) {
    let mut patience = crate::patience::Patience::new("the file to be in");
    loop {
        let cooking = app.runtime.cooking.any();
        let changed = app.drain_pager_stream();
        if !cooking && !changed {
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
            open(app, path);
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
    with_file("slow.log", numbered(20_000).as_bytes(), |app, path| {
        let watch = ReadWatch::holding(path);
        open(app, path);
        watch.until_held();
        assert_eq!(pager(app).title, "slow.log");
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
        let watch = ReadWatch::holding(path);
        open(app, path);
        watch.until_held();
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
    with_file("live.log", numbered(20_000).as_bytes(), |app, path| {
        let watch = ReadWatch::holding(path);
        open(app, path);
        watch.until_held();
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
    with_file("big.log", numbered(30_000).as_bytes(), |app, path| {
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
        assert!(app.plan_pager_open(path, None, dest).is_none());
        land(app);
        assert_eq!(pager(app).scroll, 14_999);
    });
}

/// The views a file has beside its text come too, coloured.
#[test]
fn a_large_markdown_and_json_file_have_both_their_views() {
    let md = "# A title\n\nSome *text*.\n".repeat(20_000);
    let json = format!("[{}1]", "{\"a\":1},".repeat(50_000));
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
    let text = "fn one() -> u32 { 1 }\n".repeat(20_000);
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
    with_file("slow.log", numbered(20_000).as_bytes(), |app, path| {
        let watch = ReadWatch::holding(path);
        open(app, path);
        watch.until_held();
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
    with_file("slow.log", numbered(20_000).as_bytes(), |app, path| {
        let watch = ReadWatch::holding(path);
        open(app, path);
        watch.until_held();
        press(app, "H");
        assert!(pager(app).is_help());
        watch.let_go();
        land(app);
        press(app, "q");
        let view = pager(app);
        assert_eq!(
            (view.title.as_str(), view.lines.len()),
            ("slow.log", 20_000)
        );
        assert!(view.loading.is_none() && !view.streaming);
    });
}

/// And one that `[b` leaves for an older view, once `]b` is back at it.
#[test]
fn a_file_that_loads_behind_an_older_view_is_whole_on_the_way_back() {
    with_file("slow.log", numbered(20_000).as_bytes(), |app, path| {
        let older = PagerView::new_plain("older", vec!["a".to_owned()]);
        app.view.project_mut().pager_history.push(older);
        let watch = ReadWatch::holding(path);
        open(app, path);
        watch.until_held();
        press(app, "[b");
        assert_eq!(pager(app).title, "older");
        watch.let_go();
        land(app);
        press(app, "]b");
        let view = pager(app);
        assert_eq!(
            (view.title.as_str(), view.lines.len()),
            ("slow.log", 20_000)
        );
        assert!(view.loading.is_none() && !view.streaming);
    });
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
        app.plan_pager_open(&unreadable(path), None, dest);
        land(app);
        assert!(app.view.project().pager.is_none());
        assert!(app.flash_text().is_some());
    });
}
