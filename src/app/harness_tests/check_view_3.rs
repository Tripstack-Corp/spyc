//! A checker's probes of a git view whose colours land beside the loop.

use super::*;
use crate::app::git_view_session::{DiffScope, GitViewKind};
use crate::git::{blame, diff_model, test_support::run_git};
use crate::ui::diff_render::{
    DiffLayout, DiffOpts, commit_header, highlight_diff, render_diff_highlighted,
};
use crate::ui::pager::centered_body_width;

use ratatui::text::Line;
use std::path::Path;

/// A small generator, so that a run is told by its seed.
struct Dice(u64);

impl Dice {
    const fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below as u64) as usize
    }
}

fn source(file: usize, version: usize, lines: usize) -> String {
    let line = |i: usize| {
        let v = if i % 7 < 3 { version } else { 0 };
        match (i + file) % 11 {
            0 => format!("/// Part {i} of {file}, version {v}.\n"),
            1 => format!("fn part_{i}_{v}(a: &str) -> usize {{\n"),
            2 => format!("\t\tlet s{v} = \"日本語 e\u{301} {i} words {v}\";\n"),
            3 => format!("    /* open {v} \"\n"),
            4 => "    still a comment ' */ let c = 'x';\r\n".to_owned(),
            5 => format!("    let a = {i}; // was {v}\r\n"),
            6 if version == 1 => String::new(),
            6 => "    only_here_before();\n".to_owned(),
            7 => "\n".to_owned(),
            8 => format!("    let long = \"{}{v}\";\n", "word ".repeat(i % 60)),
            9 if version == 1 => "    new_one();\n    and_another();\n".to_owned(),
            _ => "}\n".to_owned(),
        }
    };
    let mut out: String = (0..lines).map(line).collect();
    if file.is_multiple_of(2) {
        out.pop();
    }
    out
}

fn repo(root: &Path) {
    run_git(root, &["init", "-q", "--initial-branch=main"]);
    for version in [0, 1] {
        for file in 0..12 {
            let ext = ["rs", "py", "nothing"][file % 3];
            let lines = [1_100, 30, 260, 7][file % 4];
            let name = root.join(format!("f{file:02}.{ext}"));
            std::fs::write(name, source(file, version, lines)).unwrap();
        }
        let bytes = [0u8, 1, 2, u8::try_from(version).unwrap()];
        std::fs::write(root.join("b.bin"), bytes).unwrap();
        if version == 0 {
            run_git(root, &["add", "."]);
            run_git(root, &["commit", "-q", "-m", "one"]);
        }
    }
}

fn with_repo(test: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&root).unwrap();
        repo(&root);
        run_git(&root, &["branch", "before"]);
        test(&mut App::test_app(root.clone()), &root);
    });
}

fn pager(app: &App) -> &PagerView {
    app.view.project().pager.as_ref().expect("a pager is open")
}

fn plain(lines: &[Line<'_>]) -> Vec<String> {
    let line = |l: &Line<'_>| l.spans.iter().map(|s| s.content.as_ref()).collect();
    lines.iter().map(line).collect()
}

fn shown(app: &App) -> Vec<Line<'static>> {
    pager(app).lines.iter().cloned().collect()
}

/// The body of a view in the window the app was last told of.
fn width(app: &App, full: bool) -> usize {
    let (cols, _) = app.view.term_size;
    let cols = if full {
        cols
    } else {
        centered_body_width(cols)
    };
    usize::from(cols)
}

fn step(app: &mut App) -> bool {
    app.drain_pending_git_view() | app.drain_pager_stream()
}

fn finish(app: &mut App) {
    crate::patience::until(
        "the colours to land",
        std::time::Duration::from_millis(1),
        || {
            let cooking = app.runtime.cooking.any();
            !step(app) && !cooking
        },
    );
    for _ in 0..50 {
        step(app);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum What {
    Diff,
    Show,
    Blame,
}

fn open(app: &mut App, root: &Path, what: What) {
    let repo_root = root.to_path_buf();
    let kind = match what {
        What::Diff => GitViewKind::Diff {
            repo_root,
            paths: Vec::new(),
            scope: DiffScope::HeadToWorktree,
        },
        What::Show => GitViewKind::Show {
            repo_root,
            rev: "HEAD".into(),
        },
        What::Blame => GitViewKind::Blame {
            repo_root,
            path: "f00.rs".into(),
        },
    };
    app.open_git_view(kind, "a view".into());
    crate::patience::until(
        "the view to land",
        std::time::Duration::from_millis(1),
        || app.drain_pending_git_view(),
    );
    assert!(
        app.view.project().pager.is_some(),
        "no view: {:?}",
        app.state.flash.as_ref().map(|f| &f.text)
    );
}

/// What the whole view is when it is laid out and coloured at once.
fn whole(app: &App, root: &Path, what: What, split: bool, full: bool) -> Vec<Line<'static>> {
    let theme = app.view.theme.clone();
    let config = &app.state.active_project().config;
    let opts = DiffOpts {
        tab_width: config.pager.tab_width,
        intraline: config.diff.intraline,
    };
    let layout = if split {
        DiffLayout::SideBySide
    } else {
        DiffLayout::Unified
    };
    let diff = |model: &crate::git::model::DiffModel| {
        render_diff_highlighted(
            model,
            &highlight_diff(model),
            &theme,
            layout,
            width(app, full),
            opts,
        )
    };
    match what {
        What::Diff => diff(&diff_model::diff_head_to_worktree(root, &[]).unwrap()),
        What::Show => {
            let (meta, model) = diff_model::show_model(root, "HEAD").expect("HEAD is there");
            let mut out = commit_header(&meta, &theme);
            out.extend(diff(&model));
            out
        }
        What::Blame => {
            let model = blame::blame(root, "f00.rs").unwrap();
            crate::ui::blame_render::render_blame(&model, &theme)
        }
    }
}

/// The windows the random keys run in: the one at first, one a key makes and
/// one each round ends in. Side-by-side rows differ in each.
const WINDOWS: [u16; 3] = [80, 100, 120];

/// Random keys while pieces land: the rows are at all times one layout's, whole
/// and in order, and in the end they are what laying out at once for the last
/// window gives.
#[test]
fn check_view_3_random_keys_leave_the_view_whole() {
    with_repo(|app, root| {
        let kinds = [What::Diff, What::Show, What::Blame];
        let mut texts = std::collections::HashMap::new();
        for cols in WINDOWS.into_iter().rev() {
            app.view.term_size = (cols, 30);
            for (k, what) in kinds.into_iter().enumerate() {
                for (split, full) in [(true, true), (true, false), (false, true), (false, false)] {
                    let rows = plain(&whole(app, root, what, split, full));
                    texts.insert((k, split, full, cols), rows);
                }
            }
        }
        for full in [true, false] {
            let [a, b, c] = WINDOWS.map(|cols| &texts[&(0, true, full, cols)]);
            assert!(a != b && b != c && a != c, "premise: a width tells");
        }
        let (mut steps, mut views) = (0, 0);
        for seed in 1..=60u64 {
            let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let k = dice.next(3);
            open(app, root, kinds[k]);
            views += 1;
            let (mut split, mut full) = (true, false);
            for _ in 0..dice.next(40) {
                let c = "||fjkGgndJHVRTwI".chars().nth(dice.next(16)).unwrap();
                match c {
                    '|' => split = !split,
                    'f' => full = !full,
                    _ => {}
                }
                match c {
                    'J' => {
                        for c in "/words".chars() {
                            app.handle_key(key(c)).unwrap();
                        }
                        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
                        app.handle_key(enter).unwrap();
                    }
                    'H' => {
                        app.handle_key(key('H')).unwrap();
                        step(app);
                        std::thread::sleep(std::time::Duration::from_micros(300));
                        step(app);
                        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
                        app.handle_key(esc).unwrap();
                    }
                    'V' => {
                        for c in "VVjjy".chars() {
                            app.handle_key(key(c)).unwrap();
                        }
                    }
                    'R' => app.handle_resize(WINDOWS[1], 30),
                    // A theme change: the next layout takes it up.
                    'T' => app.view.theme = app.view.theme.toggled(),
                    // And another `[diff] intraline`.
                    'I' => {
                        use crate::config::Intraline;
                        let mode = &mut app.state.active_project_mut().config.diff.intraline;
                        *mode = match *mode {
                            Intraline::Char => Intraline::Word,
                            Intraline::Word => Intraline::Char,
                        };
                    }
                    c => {
                        app.handle_key(key(c)).unwrap();
                    }
                }
                std::thread::sleep(std::time::Duration::from_micros(dice.next(1500) as u64));
                step(app);
                steps += 1;
                let now = plain(&shown(app));
                assert!(
                    texts.iter().any(|(at, rows)| at.0 == k && *rows == now),
                    "seed {seed}, after {c:?}: the rows are no layout's, {} of them",
                    now.len()
                );
            }
            if app.view.theme.mono {
                app.view.theme = app.view.theme.toggled();
            }
            app.handle_resize(WINDOWS[2], 30);
            finish(app);
            let now = shown(app);
            assert!(
                plain(&now) == texts[&(k, split, full, WINDOWS[2])],
                "seed {seed}: the text"
            );
            let want = whole(app, root, kinds[k], split, full);
            let off = now.iter().zip(&want).position(|(a, b)| a != b);
            assert_eq!(off, None, "seed {seed}: the first row in other colours");
            app.handle_key(key('q')).unwrap();
            assert!(app.view.project().pager.is_none());
        }
        assert!(views == 60 && steps > 600, "{views} views, {steps} steps");
    });
}

/// Views opened over each other while the first still lands: each its own.
#[test]
fn check_view_3_one_view_after_another_is_never_mixed() {
    with_repo(|app, root| {
        let kinds = [What::Diff, What::Blame, What::Show];
        let whole: Vec<_> = kinds.map(|w| whole(app, root, w, true, false)).into();
        for turn in 0..30 {
            let at = turn % 3;
            open(app, root, kinds[at]);
            std::thread::sleep(std::time::Duration::from_micros(turn as u64 * 200));
            step(app);
            assert!(
                plain(&shown(app)) == plain(&whole[at]),
                "turn {turn}: the text"
            );
            if turn % 4 == 3 {
                app.handle_key(key('q')).unwrap();
            }
        }
        open(app, root, What::Diff);
        finish(app);
        assert_eq!(shown(app), whole[0]);
        assert!(app.runtime.project().pager_stream.is_some());
        assert!(!app.runtime.cooking.any(), "nothing works at rest");
    });
}
