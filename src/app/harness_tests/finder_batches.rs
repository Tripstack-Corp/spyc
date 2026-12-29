//! The `F` finder as a walk's batches arrive: what it ranks is what a ranking
//! of everything found so far gives, and what it draws is its own.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

use super::*;
use crate::app::file_ops::FileOp;

/// Numbers that look random, the same in each run.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 16).unwrap() % n
    }
}

/// The finder open in an empty folder, its walk the batches sent.
fn in_finder(test: impl FnOnce(&mut App, Sender<Vec<PathBuf>>)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir);
        let walk = open(&mut app);
        test(&mut app, walk);
    });
}

fn open(app: &mut App) -> Sender<Vec<PathBuf>> {
    app.open_find_picker();
    let (walk, rx) = std::sync::mpsc::channel();
    let picker = app.runtime.find_picker.as_mut().unwrap();
    picker.walk_rx = Some(rx);
    picker.walk_complete = false;
    walk
}

fn batch(from: usize, n: usize) -> Vec<PathBuf> {
    (from..from + n)
        .map(|i| PathBuf::from(format!("src/dir/module_{i:05}.rs")))
        .collect()
}

fn draw(app: &mut App) -> Buffer {
    draw_at(app, 30)
}

fn draw_at(app: &mut App, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(100, height)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    terminal.backend().buffer().clone()
}

fn text(buf: &Buffer) -> String {
    let rows = (0..buf.area.height).map(|y| {
        let cells = (0..buf.area.width).map(|x| buf.cell((x, y)).unwrap().symbol());
        cells.collect::<String>()
    });
    rows.collect::<Vec<_>>().join("\n")
}

fn pager_lines(app: &App) -> Vec<String> {
    let pager = app.view.project().pager.as_ref().unwrap();
    pager.lines.iter().map(ToString::to_string).collect()
}

fn found(app: &App) -> Vec<String> {
    let picker = app.runtime.find_picker.as_ref().unwrap();
    let shown = |p: &PathBuf| p.to_string_lossy().into_owned();
    picker.filtered.iter().map(shown).collect()
}

/// The best `limit` of `paths`, ranked whole, by none of the finder's own code:
/// the best score first, then the shorter path, then the one found first.
fn ranked(paths: &[PathBuf], query: &str, limit: usize) -> Vec<PathBuf> {
    use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
    use nucleo_matcher::{Config, Matcher, Utf32Str};
    if query.is_empty() {
        return paths.iter().take(limit).cloned().collect();
    }
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut scored = Vec::new();
    for path in paths {
        let mut buf = Vec::new();
        let name = path.to_string_lossy();
        if let Some(score) = pattern.score(Utf32Str::new(&name, &mut buf), &mut matcher) {
            scored.push((std::cmp::Reverse(score), path.as_os_str().len(), path));
        }
    }
    scored.sort_by_key(|&(score, len, _)| (score, len));
    scored.truncate(limit);
    scored.into_iter().map(|(.., path)| path.clone()).collect()
}

fn a_path(dice: &mut Dice) -> PathBuf {
    use std::os::unix::ffi::OsStringExt as _;
    let mut name = Vec::new();
    for part in 0..=dice.below(4) {
        if part > 0 {
            name.push(b'/');
        }
        for _ in 0..=dice.below(5) {
            name.push(b"abAB_.-0"[dice.below(8)]);
        }
        if dice.below(12) == 0 {
            name.extend([0xff, 0xc3]);
        }
        if dice.below(12) == 0 {
            name.extend("éß".bytes());
        }
    }
    PathBuf::from(std::ffi::OsString::from_vec(name))
}

/// Batches of any size, empty ones too, ties, names that aren't UTF-8 and a
/// query typed, taken back and typed again: the list is a whole ranking's, and
/// the cursor stays on its file while that is listed.
#[test]
fn each_batch_leaves_the_list_a_whole_ranking_gives() {
    in_finder(|app, walk| {
        drop(walk);
        let queries = ["", "a", "ab", "b/a", "A", "ab a", "!a", "^a", "é", "zz"];
        for seed in 1..=400u64 {
            let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let walk = open(app);
            let picker = app.runtime.find_picker.as_mut().unwrap();
            picker.candidates.clear();
            picker.limit = [1, 2, 7, 50, 200][dice.below(5)];
            for step in 0..14 {
                let before = picker.filtered.get(picker.selected).cloned();
                let asked = picker.query.clone();
                if dice.below(3) == 0 {
                    picker.query = queries[dice.below(queries.len())].into();
                }
                for _ in 0..dice.below(3) {
                    let size = [0, 1, 3, 40, 256][dice.below(5)];
                    let paths = (0..size).map(|_| a_path(&mut dice)).collect();
                    walk.send(paths).unwrap();
                }
                picker.drain_walk();
                picker.refilter();
                let whole = ranked(&picker.candidates, &picker.query, picker.limit);
                assert_eq!(
                    picker.filtered, whole,
                    "seed {seed} step {step} {:?}",
                    picker.query
                );
                if let Some(at) = before.filter(|at| asked == picker.query && whole.contains(at)) {
                    assert_eq!(
                        picker.filtered[picker.selected], at,
                        "seed {seed} step {step}"
                    );
                }
                assert!(picker.selected < whole.len().max(1));
                if !whole.is_empty() {
                    picker.selected = dice.below(whole.len());
                }
            }
        }
    });
}

/// As many files as a walk ever sends, in its batches, a query changed midway.
#[test]
fn a_walk_that_reaches_the_cap_is_ranked_whole() {
    in_finder(|app, walk| {
        let picker = app.runtime.find_picker.as_mut().unwrap();
        picker.query = "mod42".into();
        for from in (0..100_000).step_by(256) {
            if from == 256 * 200 {
                picker.query = "mod4".into();
            }
            walk.send(batch(from, 256.min(100_000 - from))).unwrap();
            picker.drain_walk();
            picker.refilter();
        }
        drop(walk);
        picker.drain_walk();
        picker.refilter();
        assert_eq!(picker.candidates.len(), 100_000);
        assert_eq!(picker.filtered, ranked(&picker.candidates, "mod4", 200));
    });
}

/// Batches that change nothing in the list, then the walk's end: the frame is
/// one drawn anew's, count, `scanning` and the marks past the end.
#[test]
fn what_changes_no_row_draws_what_a_new_pager_does() {
    in_finder(|app, walk| {
        app.runtime.find_picker.as_mut().unwrap().query = "module_00003".into();
        walk.send(batch(0, 10)).unwrap();
        app.drain_find_picker();
        assert!(text(&draw(app)).contains("1/1 of 10 — scanning"));
        let same = |app: &mut App, says: &str, not: &str| {
            assert!(app.drain_find_picker());
            let kept = draw(app);
            assert!(text(&kept).contains(says), "{}", text(&kept));
            assert!(!text(&kept).contains(not), "{}", text(&kept));
            app.render_find_picker();
            assert_eq!(kept, draw(app));
        };
        walk.send(batch(20_000, 256)).unwrap();
        same(app, "1/1 of 266 — scanning", "EOF");
        drop(walk);
        same(app, "1/1 of 266", "scanning");
        assert!(text(&draw(app)).contains("EOF"), "{}", text(&draw(app)));
    });
}

/// The cursor moved down and up the first screen: each frame is a new pager's.
#[test]
fn a_moved_cursor_draws_what_a_new_pager_does() {
    in_finder(|app, walk| {
        walk.send(batch(0, 150)).unwrap();
        app.drain_find_picker();
        draw(app);
        for (key, at) in [(KeyCode::Down, "2/150"), (KeyCode::Up, "1/150")] {
            app.handle_find_picker_key(KeyEvent::from(key));
            let kept = draw(app);
            assert!(text(&kept).contains(at), "{}", text(&kept));
            app.render_find_picker();
            assert_eq!(kept, draw(app));
        }
    });
}

fn draws_its_cursor(app: &mut App) -> bool {
    let picker = app.runtime.find_picker.as_ref().unwrap();
    let on = picker.filtered[picker.selected]
        .to_string_lossy()
        .into_owned();
    text(&draw(app)).contains(&on)
}

/// The cursor moved past the last row drawn is drawn.
#[test]
fn the_cursor_past_the_first_screen_is_drawn() {
    in_finder(|app, walk| {
        walk.send(batch(0, 150)).unwrap();
        app.drain_find_picker();
        draw(app);
        for _ in 0..60 {
            app.handle_find_picker_key(KeyEvent::from(KeyCode::Down));
            draw(app);
        }
        assert!(draws_its_cursor(app), "{}", text(&draw(app)));
    });
}

/// And stays drawn as a batch adds rows.
#[test]
fn a_batch_that_adds_rows_leaves_the_cursor_drawn() {
    in_finder(|app, walk| {
        walk.send(batch(0, 100)).unwrap();
        app.drain_find_picker();
        draw(app);
        for _ in 0..60 {
            app.handle_find_picker_key(KeyEvent::from(KeyCode::Down));
            draw(app);
        }
        assert!(draws_its_cursor(app), "premise: drawn before the batch");
        walk.send(batch(100, 50)).unwrap();
        app.drain_find_picker();
        assert!(draws_its_cursor(app), "{}", text(&draw(app)));
    });
}

/// And as a letter typed keeps its file further down than the first screen.
#[test]
fn a_letter_that_keeps_the_cursors_file_leaves_it_drawn() {
    in_finder(|app, walk| {
        walk.send(batch(0, 100)).unwrap();
        app.drain_find_picker();
        draw(app);
        for _ in 0..60 {
            app.handle_find_picker_key(KeyEvent::from(KeyCode::Down));
        }
        app.handle_find_picker_key(KeyEvent::from(KeyCode::Char('m')));
        let picker = app.runtime.find_picker.as_ref().unwrap();
        assert_eq!(picker.selected, 60, "premise: every file still matches");
        assert!(draws_its_cursor(app), "{}", text(&draw(app)));
    });
}

/// A long list asked for before `F`, landing over the finder's pager.
fn a_list_lands_over_the_finder(app: &mut App, dir: &Path) {
    app.spawn_file_op(FileOp::LongList {
        paths: vec![dir.to_path_buf()],
        title: "a long list".into(),
    });
    let mut patience = crate::patience::Patience::new("the long list");
    while !app.apply_file_outcomes().0 {
        patience.tick(String::new);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let pager = app.view.project().pager.as_ref().unwrap();
    assert_eq!(pager.title, "a long list", "premise: it is in front");
    assert!(
        app.runtime.find_picker.is_some(),
        "premise: `F` has the keys"
    );
}

/// The finder has the keys, so its next batch puts its own rows in front again,
/// not its title on another pager's.
#[test]
fn a_batch_never_writes_on_another_pager() {
    in_finder(|app, walk| {
        walk.send(batch(0, 256)).unwrap();
        app.drain_find_picker();
        let dir = app.state.cur().listing.dir.clone();
        a_list_lands_over_the_finder(app, &dir);
        walk.send(batch(256, 256)).unwrap();
        app.drain_find_picker();
        let title = app.view.project().pager.as_ref().unwrap().title.clone();
        assert!(title.starts_with("find"), "{title}");
        assert_eq!(pager_lines(app), found(app), "under {title:?}");
    });
}

/// So does a key that moves its cursor.
#[test]
fn a_cursor_key_never_writes_on_another_pager() {
    in_finder(|app, walk| {
        walk.send(batch(0, 256)).unwrap();
        app.drain_find_picker();
        let dir = app.state.cur().listing.dir.clone();
        a_list_lands_over_the_finder(app, &dir);
        app.handle_find_picker_key(KeyEvent::from(KeyCode::Down));
        let title = app.view.project().pager.as_ref().unwrap().title.clone();
        assert_eq!(pager_lines(app), found(app), "under {title:?}");
    });
}

/// A query nothing matches yet has no cursor, and its first match, in a short
/// batch, is drawn as a new pager draws it.
#[test]
fn the_first_match_of_a_query_gets_the_cursor() {
    in_finder(|app, walk| {
        app.handle_find_picker_key(KeyEvent::from(KeyCode::Char('7')));
        walk.send(batch(0, 5)).unwrap();
        app.drain_find_picker();
        assert!(text(&draw(app)).contains("0/0 of 5"));
        app.handle_find_picker_key(KeyEvent::from(KeyCode::Down));
        walk.send(batch(5, 3)).unwrap();
        app.drain_find_picker();
        let kept = draw(app);
        assert!(text(&kept).contains("1/1 of 8"), "{}", text(&kept));
        app.render_find_picker();
        assert_eq!(kept, draw(app));
    });
}

/// The screen made smaller with the cursor near its foot: the next batch has
/// the cursor's row in sight again.
#[test]
fn a_batch_after_the_screen_shrank_leaves_the_cursor_drawn() {
    in_finder(|app, walk| {
        walk.send(batch(0, 150)).unwrap();
        app.drain_find_picker();
        draw(app);
        for _ in 0..20 {
            app.handle_find_picker_key(KeyEvent::from(KeyCode::Down));
        }
        draw_at(app, 12);
        walk.send(batch(150, 50)).unwrap();
        app.drain_find_picker();
        let small = text(&draw_at(app, 12));
        assert!(small.contains("module_00020"), "{small}");
    });
}

/// Closed and opened again with a walk still out: the old walk is told to stop
/// and nothing it found is in the new list.
#[test]
fn a_walk_the_finder_was_closed_on_reaches_no_later_one() {
    in_finder(|app, old| {
        old.send(batch(0, 10)).unwrap();
        app.handle_find_picker_key(KeyEvent::from(KeyCode::Esc));
        let new = open(app);
        assert!(old.send(batch(10, 10)).is_err(), "it walks on");
        new.send(batch(500, 3)).unwrap();
        app.drain_find_picker();
        let paths = batch(500, 3);
        assert_eq!(app.runtime.find_picker.as_ref().unwrap().candidates, paths);
        assert_eq!(pager_lines(app), found(app));
    });
}

/// Another project comes in view under the finder: a walk that ends there with
/// nothing new puts the finder's rows in front, not its title on theirs.
#[test]
fn a_walk_that_ends_after_a_project_switch_shows_the_finders_rows() {
    in_finder(|app, walk| {
        walk.send(batch(0, 10)).unwrap();
        app.drain_find_picker();
        let home = app.state.cur().listing.dir.with_file_name("other");
        std::fs::create_dir(&home).unwrap();
        let other = app.add_test_project(&home);
        app.switch_project(other);
        app.set_pager(PagerView::new_plain("theirs", vec!["a line".into()]));
        drop(walk);
        app.drain_find_picker();
        let title = app.view.project().pager.as_ref().unwrap().title.clone();
        assert!(title.starts_with("find"), "{title}");
        assert_eq!(pager_lines(app), found(app));
    });
}
