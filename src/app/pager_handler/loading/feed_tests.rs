//! A file that loads behind its view: the pieces of a
//! load are handed to the loop one at a time, with keys between them, so what
//! a user does while the rest lands happens at the same place each run.

use std::collections::{BTreeSet, VecDeque};
use std::sync::mpsc::Sender;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use super::*;
use crate::app::Effect;

#[cfg(test)]
mod gone_back_to;
mod tables;
mod waiting_copies;

const BIG: Limits = Limits {
    bytes: 1 << 30,
    lines: 1 << 30,
    table: 1 << 30,
};

/// A load whose pieces wait to be handed over.
struct Feed {
    tx: Sender<Piece>,
    pieces: VecDeque<Piece>,
    request: Request,
}

impl Feed {
    /// The view of the same file, read at once.
    fn whole(&self) -> PagerView {
        load_whole(&self.request).unwrap()
    }

    /// Hand the next piece to the loop. `false` when there is none.
    fn next(&mut self, app: &mut App) -> bool {
        let Some(piece) = self.pieces.pop_front() else {
            return false;
        };
        // The load is dropped once nothing holds its view.
        let _ = self.tx.send(piece);
        app.drain_file_loads();
        draw(app);
        true
    }
}

fn request(path: &Path, limits: Limits) -> Request {
    Request {
        path: path.to_path_buf(),
        theme: Theme::default(),
        other_side: opens_on_its_other_side(path, true),
        width: 80,
        outline: crate::ui::pager::panel::Look::default(),
        limits,
    }
}

/// `bytes` in a file called `name`, its empty view open and its load, read
/// `part` bytes at a time, waiting.
fn with_feed(
    name: &str,
    bytes: &[u8],
    part: usize,
    limits: Limits,
    test: impl FnOnce(&mut App, &mut Feed),
) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let request = request(&path, limits);
        let mut pieces = VecDeque::new();
        let wanted = Arc::new(());
        let still_wanted = Arc::downgrade(&wanted);
        load(&request, part, &still_wanted, &mut |piece| {
            pieces.push_back(piece);
            true
        })
        .unwrap();
        pieces.push_back(Piece::Done);
        let mut app = App::test_app(tmp.path().to_path_buf());
        app.handle_resize(100, 30);
        let (tx, rx) = std::sync::mpsc::channel();
        app.set_pager(empty_view(&path, 7, request.other_side));
        app.runtime.project_mut().file_loads.push(FileLoad {
            id: 7,
            pieces: rx,
            _wanted: wanted,
        });
        draw(&mut app);
        let mut feed = Feed {
            tx,
            pieces,
            request,
        };
        test(&mut app, &mut feed);
    });
}

fn draw(app: &mut App) {
    let (w, h) = app.view.term_size;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
}

fn key(app: &mut App, code: KeyCode) -> Vec<Effect> {
    let effects = app.handle_pager_key(KeyEvent::new(code, KeyModifiers::NONE));
    draw(app);
    effects
}

fn keys(app: &mut App, keys: &str) -> Vec<Effect> {
    let mut effects = Vec::new();
    for c in keys.chars() {
        effects.extend(key(
            app,
            match c {
                '\n' => KeyCode::Enter,
                '\u{1b}' => KeyCode::Esc,
                c => KeyCode::Char(c),
            },
        ));
    }
    effects
}

fn pager(app: &App) -> &PagerView {
    app.view.project().pager.as_ref().expect("a pager is open")
}

fn flash(app: &App) -> &str {
    pager(app).flash.as_deref().unwrap_or("")
}

fn copied(effects: &[Effect]) -> Option<&str> {
    effects.iter().find_map(|effect| match effect {
        Effect::CopyToPagerClipboard { text, .. } => Some(text.as_str()),
        _ => None,
    })
}

fn numbered(n: usize) -> String {
    let lines: Vec<_> = (1..=n)
        .map(|i| format!("line {i:08} of a file\n"))
        .collect();
    lines.concat()
}

/// The lines of the file's own text and of its other side.
fn sides(view: &PagerView) -> (Vec<Line<'static>>, Option<Vec<Line<'static>>>) {
    let lines: Vec<_> = view.lines.iter().cloned().collect();
    match &view.alt_lines {
        Some(alt) if view.markdown_rendered => (alt.clone(), Some(lines)),
        alt => (lines, alt.clone()),
    }
}

/// A mouse drag over the last line in, which is only the start of one, copies
/// no cut line, as `V` and `y` don't.
#[test]
fn a_drag_over_the_last_line_in_copies_no_cut_line() {
    let text = numbered(20_000);
    with_feed("a.log", text.as_bytes(), NEXT, BIG, |app, feed| {
        feed.next(app);
        keys(app, "G");
        let last = pager(app).lines.back().unwrap().to_string();
        assert!(
            !text.contains(&(last + "\n")),
            "premise: the last line is cut"
        );
        let area = pager(app).last_content_area.get();
        crate::set_mouse_capture_for_test(true);
        let mut mouse = |kind, column, row| {
            app.handle_mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            })
        };
        let (left, bottom) = (MouseButton::Left, area.y + area.height - 1);
        mouse(MouseEventKind::Down(left), area.x + 8, bottom - 1);
        mouse(MouseEventKind::Drag(left), area.x + area.width - 1, bottom);
        let effects = mouse(MouseEventKind::Up(left), area.x + area.width - 1, bottom);
        crate::set_mouse_capture_for_test(false);
        assert!(effects.is_empty(), "a cut line was copied");
        assert_eq!(flash(app), "the copy waits: the rest is still loading");
        while feed.next(app) {}
        let effects = app.take_due_copy();
        let copy = copied(&effects).expect("the copy is made");
        let lines: Vec<_> = copy.lines().collect();
        assert_eq!(lines.len(), 2, "{copy:?}");
        let end = format!("{}\n", lines[1]);
        assert!(text.contains(&end) && end.starts_with("line"), "{end:?}");
        assert!(pager(app).is_visual(), "a drag's selection stays");
    });
}

/// What each kind of change to a file halfway through its read leaves on the
/// screen: the lines of one version, or a word that they aren't. A log that
/// grew has no such word.
#[test]
fn a_file_changed_halfway_through_its_read_is_one_version_or_says_so() {
    let old = numbered(20_000);
    let new = old.replace("line", "LINE");
    let mut wrong = Vec::new();
    for what in ["cut", "deleted", "replaced", "written over", "appended to"] {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.log");
        std::fs::write(&path, &old).unwrap();
        let mut view = empty_view(&path, 0, false);
        let mut first = true;
        let held = Arc::new(());
        let (request, wanted) = (request(&path, BIG), Arc::downgrade(&held));
        let read = load(&request, 64 * 1024, &wanted, &mut |piece| {
            take_in(&mut view, piece);
            if std::mem::take(&mut first) {
                match what {
                    "cut" => std::fs::write(&path, &old[..100]).unwrap(),
                    "deleted" => std::fs::remove_file(&path).unwrap(),
                    "replaced" => {
                        std::fs::write(tmp.path().join("b"), &new).unwrap();
                        std::fs::rename(tmp.path().join("b"), &path).unwrap();
                    }
                    "written over" => std::fs::write(&path, &new).unwrap(),
                    _ => {
                        use std::io::Write as _;
                        let file = std::fs::OpenOptions::new().append(true).open(&path);
                        file.unwrap().write_all(b"more\n").unwrap();
                    }
                }
            }
            true
        });
        read.unwrap();
        let text = view.save_content();
        let one = text == old || text == new || text == format!("{old}more\n");
        let said = view.title.ends_with("changed as it was read")
            && view
                .flash
                .is_some_and(|flash| flash.contains("open it again"));
        if one == said {
            wrong.push(what);
        }
    }
    assert!(
        wrong.is_empty(),
        "a mix that isn't said, or a word of none: {wrong:?}"
    );
}

/// The place, seen from outside: the line on top and the byte in it.
fn place(app: &App) -> (usize, usize) {
    pager(app).top_place()
}

/// The places `n` goes round, and the most it may take.
fn round(app: &mut App) -> BTreeSet<(Option<usize>, (usize, usize))> {
    let mut seen = BTreeSet::new();
    for _ in 0..600 {
        keys(app, "n");
        if !seen.insert((pager(app).current_match_line(), place(app))) && seen.len() > 1 {
            break;
        }
    }
    seen
}

fn dice(seed: &mut u64, sides: usize) -> usize {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    usize::try_from(*seed % sides as u64).unwrap()
}

fn files() -> Vec<(&'static str, Vec<u8>)> {
    let words = [
        "alpha",
        "漢字",
        "\tb",
        "e\u{301}x",
        "😀",
        "\u{200b}z",
        "end ",
        "q",
    ];
    let mut seed = 99;
    let mut line = |most: usize| {
        let n = dice(&mut seed, most);
        (0..n)
            .map(|_| words[dice(&mut seed, 8)])
            .collect::<String>()
    };
    let mixed: Vec<_> = (0..400).map(|i| format!("{i} {}\n", line(30))).collect();
    let mixed = mixed.concat();
    let crlf = mixed.replace('\n', "\r\n");
    let one = line(6000);
    let tall = format!("first\n{}\nmiddle\n{}\nlast", line(4000), line(3000));
    let rust: Vec<_> = (0..300)
        .map(|i| format!("fn f{i}() {{ /* {} */ {i} }}\r\n", line(6)))
        .collect();
    let json = format!("[{}1]", "{\"alpha\":[1,\"漢字\"]},".repeat(200));
    let md = "# alpha\n\nSome *text* q end.\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n- q\n".repeat(40);
    let mut bad = mixed.clone().into_bytes();
    bad.extend_from_slice(b"caf\xe9 alpha\n\xf0\x9f\nend");
    vec![
        ("a.log", mixed.into_bytes()),
        ("crlf.log", crlf.into_bytes()),
        ("one.log", one.into_bytes()),
        ("tall.log", tall.into_bytes()),
        ("a.rs", rust.concat().into_bytes()),
        ("a.json", json.into_bytes()),
        ("a.md", md.into_bytes()),
        ("bad.log", bad),
    ]
}

/// One random run: `None` when all held.
#[expect(clippy::too_many_lines, reason = "one run, told in order")]
fn run(name: &str, bytes: &[u8], seed: u64) -> Option<String> {
    let mut d = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let part = 20 + dice(&mut d, bytes.len() / 3);
    let limits = match dice(&mut d, 5) {
        0 => Limits {
            bytes: (bytes.len() / 2 + dice(&mut d, 9)) as u64,
            ..BIG
        },
        1 => Limits { lines: 90, ..BIG },
        _ => BIG,
    };
    let mut fault = None;
    with_feed(name, bytes, part, limits, |app, feed| {
        let whole = feed.whole();
        let (source, other) = sides(&whole);
        let texts: Vec<_> = source.iter().map(ToString::to_string).collect();
        let saved_whole = whole.save_content();
        let shown = other.as_ref().map(|side| {
            let side: Vec<_> = side.iter().map(ToString::to_string).collect();
            format!("\n{}\n", side.join("\n"))
        });
        let around = format!("\n{saved_whole}");
        // Whether the view was told to go somewhere it isn't yet.
        let mut going = true;
        let mut did = String::new();
        let mut at = place(app);
        let mut say = |did: &str, what: String| {
            fault.get_or_insert(format!("{name} seed {seed} part {part} {did}: {what}"));
        };
        loop {
            for _ in 0..dice(&mut d, 3) {
                let line = dice(&mut d, texts.len() + 9) + 1;
                let k = match dice(&mut d, 22) {
                    0 | 1 => "G".to_string(),
                    2 => "g".to_string(),
                    3 | 4 => format!(":{line}\n"),
                    5 => "VVjj y".to_string(),
                    6 => "VVGy".to_string(),
                    7 => "VV\u{1b}".to_string(),
                    8 => "/alpha\n".to_string(),
                    9 => "?q\n".to_string(),
                    10 => "nn".to_string(),
                    11 => "N".to_string(),
                    12 => "m".to_string(),
                    13 => "W".to_string(),
                    14 => "l".to_string(),
                    15 => "Hjjq".to_string(),
                    16 => "jj".to_string(),
                    17 => " ".to_string(),
                    18 => "b".to_string(),
                    19 => "y".to_string(),
                    20 => "RESIZE".to_string(),
                    _ => "HISTORY".to_string(),
                };
                did.extend(["[", &k, "]"]);
                // A mode left open takes the next keys as its own.
                while pager(app).is_visual() || pager(app).is_placement() {
                    keys(app, "\u{1b}");
                    going = false;
                }
                // `V` does nothing in an empty view, and then `Esc` closes it.
                if k.starts_with("VV") && pager(app).lines.is_empty() {
                    continue;
                }
                let before = place(app);
                let effects = match k.as_str() {
                    "RESIZE" => {
                        let (w, h) = (40 + dice(&mut d, 120), 12 + dice(&mut d, 40));
                        app.handle_resize(w as u16, h as u16);
                        draw(app);
                        Vec::new()
                    }
                    "HISTORY" => {
                        // A selection begun after `:N` holds `q` back too.
                        if pager(app).holds_keys() {
                            keys(app, "\u{1b}");
                        }
                        keys(app, "q");
                        app.set_pager(PagerView::new_plain("other", vec!["x".into()]));
                        draw(app);
                        feed.next(app);
                        keys(app, "[b");
                        if pager(app).title == "other" {
                            say(&did, "`[b` didn't give the file back".into());
                            return;
                        }
                        Vec::new()
                    }
                    k => keys(app, k),
                };
                // Any of these ends a wait, and so does whatever moved the view.
                let acts = ["g", "jj", " ", "b", "VVjj y", "VV\u{1b}"];
                going = match k.as_str() {
                    "G" => true,
                    // The selection goes on to the end, and is copied there.
                    "VVGy" => pager(app).more_below(),
                    k if k.starts_with(':') => true,
                    "RESIZE" | "HISTORY" => going,
                    k => going && !acts.contains(&k) && place(app) == before,
                };
                if let Some(text) = copied(&effects) {
                    // Its first line and the empty one after it are the title.
                    let text = text.split_once("\n\n").map_or(text, |(_, text)| text);
                    let inside = format!("\n{text}\n");
                    let of_other = shown.as_ref().is_some_and(|t| t.contains(&inside));
                    if !around.contains(&inside) && !of_other {
                        say(&did, format!("a copy the file hasn't: {text:?}"));
                    }
                }
                at = place(app);
            }
            going |= pager(app).holds_keys();
            if !feed.next(app) {
                break;
            }
            app.take_due_copy();
            let now = place(app);
            if now != at && !going {
                say(
                    &did,
                    format!("the place went from {at:?} to {now:?} by itself"),
                );
            }
            at = now;
            let (lines, _) = sides(pager(app));
            let n = lines.len();
            for (i, line) in lines.iter().enumerate() {
                let (have, want) = (line.to_string(), texts.get(i));
                let right = if i + 1 == n && pager(app).more_below() {
                    {
                        // Past the limit a line that is only begun shows until the
                        // next piece takes it away.
                        limits.lines == i
                            || want.is_some_and(|w| w.starts_with(have.trim_end_matches('\r')))
                    }
                } else {
                    want == Some(&have)
                };
                // The two last lines of a cut file say where it ends.
                if !right {
                    say(&did, format!("line {i} is {have:?}, not {want:?}"));
                    return;
                }
            }
        }
        let view = pager(app);
        if view.streaming || view.loading.is_some() {
            say(&did, "it says it still loads".into());
        }
        if sides(view) != (source, other) {
            say(
                &did,
                "the lines or the colours aren't those of a view read whole".into(),
            );
        }
        if view.save_content() != saved_whole {
            say(&did, "a save isn't the file".into());
        }
    });
    fault
}

/// The tests that share the kinds of file out, to run side by side.
const SHARES: usize = 4;

/// Whatever is pressed while the rest lands, no line is missing, twice or cut,
/// a copy has the file's own lines, and the place moves only when told to: for
/// this `share` of the files.
fn keys_between_the_pieces(share: usize) {
    let mut faults = Vec::new();
    let mut runs = 0;
    for (name, bytes) in files().into_iter().skip(share).step_by(SHARES) {
        for seed in 1..=60 {
            runs += 1;
            let ran = std::panic::catch_unwind(|| run(name, &bytes, seed));
            match ran {
                Ok(None) => {}
                Ok(Some(fault)) => faults.push(fault),
                Err(_) => faults.push(format!("{name} seed {seed}: a panic")),
            }
        }
    }
    for fault in &faults {
        eprintln!("PROBE FAULT {fault}");
    }
    eprintln!("PROBE {runs} runs, {} faults", faults.len());
    assert!(faults.is_empty(), "{} of {runs} runs", faults.len());
    assert!(runs > 0, "premise: a share has files");
}

#[test]
fn keys_between_the_pieces_change_no_line_and_no_place_1() {
    keys_between_the_pieces(0);
}

#[test]
fn keys_between_the_pieces_change_no_line_and_no_place_2() {
    keys_between_the_pieces(1);
}

#[test]
fn keys_between_the_pieces_change_no_line_and_no_place_3() {
    keys_between_the_pieces(2);
}

#[test]
fn keys_between_the_pieces_change_no_line_and_no_place_4() {
    keys_between_the_pieces(3);
}

/// A search begun on the first part finds, by the end, what one begun then
/// does.
#[test]
fn a_search_begun_early_ends_with_every_hit() {
    let mut faults = Vec::new();
    for (name, bytes) in files() {
        if ["a.md", "a.json"].contains(&name) {
            continue;
        }
        for part in [97, 700, 3001] {
            with_feed(name, &bytes, part, BIG, |app, feed| {
                feed.next(app);
                feed.next(app);
                keys(app, "/alpha\n");
                if flash(app).starts_with("no matches") {
                    return;
                }
                while feed.next(app) {}
                let early = round(app);
                keys(app, "g/alpha\n");
                let late = round(app);
                if early.len() != late.len() {
                    let (a, b) = (early.len(), late.len());
                    faults.push(format!("{name} in parts of {part}: {a} hits, then {b}"));
                }
            });
        }
    }
    assert!(faults.is_empty(), "{faults:#?}");
}

/// A search that finds nothing in the part that is in goes to its first hit
/// once that is: with `?`, the last one there is.
#[test]
fn a_search_with_no_hit_yet_goes_on_in_the_rest() {
    let part = numbered(9_000);
    let text = format!("{part}needle\n{part}needle\n{part}");
    for (search, line) in [("/needle\n", 9_000), ("?needle\n", 18_001)] {
        with_feed("a.log", text.as_bytes(), 64 * 1024, BIG, |app, feed| {
            feed.next(app);
            keys(app, search);
            assert_eq!(flash(app), "no matches so far: the rest is still loading");
            while feed.next(app) {}
            let view = pager(app);
            assert_eq!(view.current_match_line(), Some(line), "{search}");
            assert!(view.scroll <= line && line < view.scroll + 30, "{search}");
            assert_eq!(flash(app), "", "{search}");
        });
    }
}

/// A user who moved on meanwhile stays there, and `n` goes to the nearest hit.
#[test]
fn a_search_with_no_hit_yet_moves_no_one_who_went_elsewhere() {
    let part = numbered(9_000);
    let text = format!("{part}needle\n{part}needle\n{part}");
    for early in [false, true] {
        with_feed("a.log", text.as_bytes(), 64 * 1024, BIG, |app, feed| {
            feed.next(app);
            keys(app, "/needle\njj");
            let at = place(app);
            while pager(app).lines.len() < 9_001 && feed.next(app) {}
            if early {
                keys(app, "n");
                assert_eq!(pager(app).current_match_line(), Some(9_000));
            }
            let at = if early { place(app) } else { at };
            while feed.next(app) {}
            assert_eq!(place(app), at);
            keys(app, "n");
            let next = if early { 18_001 } else { 9_000 };
            assert_eq!(pager(app).current_match_line(), Some(next));
        });
    }
}

/// With no hit in all of the file, it says so once the last of it is in.
#[test]
fn a_search_with_no_hit_at_all_says_so_at_the_end() {
    let text = numbered(20_000);
    with_feed("a.log", text.as_bytes(), NEXT, BIG, |app, feed| {
        feed.next(app);
        keys(app, "/needle\n");
        while feed.next(app) {}
        assert_eq!(flash(app), "no matches");
        assert!(!pager(app).is_typing_search());
        assert_eq!(pager(app).current_match_line(), None);
    });
}

/// The text a due copy has, without the title's two lines.
fn due(app: &mut App) -> Option<String> {
    let effects = app.take_due_copy();
    let copy = copied(&effects)?;
    Some(copy.split_once("\n\n").expect("a title").1.to_owned())
}

/// `VVG` selects to the end, whether `y` comes before the rest is in or after.
#[test]
fn a_selection_to_the_end_goes_on_to_it() {
    let text = numbered(20_000);
    for early in [false, true] {
        for select in ["VVG", "V\u{1b}VVG"] {
            with_feed("a.log", text.as_bytes(), 64 * 1024, BIG, |app, feed| {
                feed.next(app);
                keys(app, select);
                assert_eq!(flash(app), "the end so far: the rest is still loading");
                if early {
                    feed.next(app);
                    assert!(keys(app, "y").is_empty());
                    assert_eq!(flash(app), "y waits: the rest is still loading");
                }
                while feed.next(app) {}
                let copy = if early {
                    due(app)
                } else {
                    let effects = keys(app, "y");
                    copied(&effects).map(|copy| copy.split_once("\n\n").unwrap().1.to_owned())
                };
                assert_eq!(copy.as_deref(), Some(text.trim_end()), "early {early}");
            });
        }
    }
}

/// One moved up again after `G` ends where it was moved to.
#[test]
fn a_selection_moved_after_g_ends_where_the_user_put_it() {
    let text = numbered(20_000);
    with_feed("a.log", text.as_bytes(), 64 * 1024, BIG, |app, feed| {
        feed.next(app);
        keys(app, "VVGk");
        let sel = pager(app).visual.unwrap();
        while feed.next(app) {}
        let now = pager(app).visual.unwrap();
        assert_eq!((now.anchor, now.cursor), (sel.anchor, sel.cursor));
    });
}

/// `y` and `Y` pressed while the file loads copy it once it is all in, as they
/// do then, and only once.
#[test]
fn a_copy_asked_for_early_is_made_once_the_rest_is_in() {
    let text = numbered(20_000);
    for key in ["y", "Y"] {
        with_feed("a.log", text.as_bytes(), NEXT, BIG, |app, feed| {
            feed.next(app);
            assert!(keys(app, key).is_empty());
            assert_eq!(
                flash(app),
                format!("{key} waits: the rest is still loading")
            );
            keys(app, "jj");
            assert!(app.take_due_copy().is_empty(), "not all of it is in");
            while feed.next(app) {}
            let early = due(app);
            assert_eq!(due(app), None, "one copy for one key");
            let effects = keys(app, key);
            let late = copied(&effects).unwrap().split_once("\n\n").unwrap().1;
            assert_eq!(early.as_deref(), Some(late));
        });
    }
}

/// A view that the user has left copies nothing, and says so when it is back.
#[test]
fn a_copy_asked_for_early_is_not_made_behind_the_users_back() {
    let text = numbered(20_000);
    with_feed("a.log", text.as_bytes(), NEXT, BIG, |app, feed| {
        feed.next(app);
        keys(app, "yH");
        while feed.next(app) {}
        assert!(app.take_due_copy().is_empty());
        keys(app, "q");
        assert_eq!(flash(app), "nothing was copied: press y again");
        assert!(app.take_due_copy().is_empty());
    });
}

/// JSON that goes past its room only as it gets its colours, once its other
/// side is on the screen, or both: it is plain text again, all of it, and the
/// reader is in it.
#[test]
fn colours_past_the_room_leave_plain_text() {
    let (mut on_the_side, mut on_the_source) = (0, 0);
    for depth in (4..60).step_by(8) {
        let deep = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        let rows = vec![deep; 30_000 / (2 * depth)];
        let text = format!("[{}]\n", rows.join(",\n"));
        with_feed("a.json", text.as_bytes(), NEXT, BIG, |app, feed| {
            let is_side = |piece: &Piece| matches!(piece, Piece::Side(Some(_)));
            let has_side = feed.pieces.iter().any(is_side);
            let source = |piece: &Piece| matches!(piece, Piece::Colours { other: false, .. });
            let coloured = feed.pieces.iter().any(source);
            let whole = feed.whole();
            if !has_side || !whole.title.contains("plain text") {
                return;
            }
            let kind = if coloured {
                &mut on_the_source
            } else {
                &mut on_the_side
            };
            *kind += 1;
            while !pager(app).markdown_rendered {
                assert!(feed.next(app), "premise: it is laid out");
            }
            keys(app, "GVVk/[\n");
            while feed.next(app) {}
            let view = pager(app);
            assert_eq!(view.title, whole.title, "{depth} deep");
            assert!(!view.markdown_rendered && view.alt_lines.is_none());
            assert!(view.save_content() == text, "{depth} deep: not its text");
            assert!(view.lines.iter().all(|line| line.spans.len() < 2));
            assert!(view.scroll < view.lines.len(), "{depth} deep");
            assert!(!view.is_visual(), "what was selected isn't there");
            assert_eq!(view.lines, whole.lines, "{depth} deep");
            keys(app, "m");
            assert!(pager(app).save_content() == text, "there is no other side");
        });
    }
    assert!(
        on_the_side > 0 && on_the_source > 0,
        "premise: {on_the_side} went past it on the one side, {on_the_source} on the other"
    );
}

/// Laid-out JSON whose text has room but whose lines don't is refused before
/// one of them is made: only the plain text comes.
#[test]
fn json_whose_lines_have_no_room_is_never_laid_out() {
    let deep = format!("{}{}", "[".repeat(100), "]".repeat(100));
    let text = format!("[{}]\n", vec![deep; 2_000].join(","));
    let mut room = Room::for_file(text.len());
    let laid_out = json_laid_out(Path::new("a.json"), &text, &mut room);
    assert!(
        matches!(laid_out, Ok(Some(_))),
        "premise: its text has room"
    );
    with_feed("a.json", text.as_bytes(), NEXT, BIG, |app, feed| {
        let is_side = |piece: &Piece| matches!(piece, Piece::Side(Some(_)));
        assert!(!feed.pieces.iter().any(is_side), "it was laid out first");
        while feed.next(app) {}
        assert!(pager(app).title.contains("plain text"));
        assert!(pager(app).save_content() == text, "not its text");
    });
}

/// A file whose view is dropped isn't laid out to its end, however much of that
/// is one piece: its load holds what the worker looks at.
#[test]
fn a_file_nobody_wants_is_laid_out_no_further() {
    let page = "Some *words* of `a page`.\n\n".repeat(20_000);
    let json = format!("[{}1]", "1, ".repeat(100_000));
    for (name, text) in [("a.md", &page), ("a.json", &json)] {
        let (_, left) = ToLayOut::plain(request(Path::new(name), BIG), text.clone());
        let mut held = Some(Arc::new(()));
        let wanted = Arc::downgrade(held.as_ref().unwrap());
        let mut sent = 0;
        left.send(&wanted, &mut |_| {
            drop(held.take());
            sent += 1;
            true
        });
        assert_eq!(sent, 1, "{name}, dropped at its first piece");
        left.send(&wanted, &mut |_| panic!("{name}: a piece, though dropped"));
    }

    let mut app = App::test_app(std::env::temp_dir());
    let (mut view, left) = ToLayOut::plain(request(Path::new("a.md"), BIG), page);
    app.lay_out_behind(&mut view, left);
    let FileLoad { _wanted: held, .. } = &app.runtime.project().file_loads[0];
    let wanted = Arc::downgrade(held);
    app.set_pager(view);
    assert_eq!(wanted.strong_count(), 1, "it shows");
    app.clear_pager();
    app.drain_file_loads();
    assert_eq!(wanted.strong_count(), 0, "it is gone");
}
