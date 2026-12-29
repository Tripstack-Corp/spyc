//! What [`crate::perf`] times of a git view: a large diff opened, and a frame
//! of it a row further down.

use std::path::Path;
use std::sync::Arc;

use super::loader::{BuildProgress, LoaderWords};
use super::{Built, GitView, GitViewContent, GitViewKind, GitViewPayload, PendingGitView};
use super::{colouring, git_view_widths};
use crate::app::App;
use crate::git::model::{DiffKind, DiffLine, DiffModel, FileDiff, FileStatus, Hunk, LineOrigin};
use crate::perf::test_terminal;
use crate::ui::diff_render::DiffLayout;

const FILES: usize = 500;

/// As many files as a review of a large branch has, each with three hunks.
fn large_diff() -> DiffModel {
    let line = |file: usize, i: usize| DiffLine {
        origin: match i % 8 {
            3 => LineOrigin::Remove,
            4 => LineOrigin::Add,
            _ => LineOrigin::Context,
        },
        text: format!("    let value_{i} = read(\"{file}\", {i}); // as it is read"),
        no_newline: false,
    };
    let hunk = |file: usize, h: u32| Hunk {
        old_start: 1 + h * 100,
        old_lines: 28,
        new_start: 1 + h * 100,
        new_lines: 28,
        lines: (0..32).map(|i| line(file, i)).collect(),
    };
    let file = |i: usize| {
        let path = Some(format!("src/part_{}/a_file_of_it_{i}.rs", i / 20));
        FileDiff {
            old_path: path.clone(),
            new_path: path,
            status: FileStatus::Modified,
            lang_hint: "rs".into(),
            kind: DiffKind::Text((0..3).map(|h| hunk(i, h)).collect()),
        }
    };
    DiffModel {
        files: (0..FILES).map(file).collect(),
        truncated: false,
    }
}

/// Lay `model` out as its worker does, and show it.
fn open(app: &mut App, model: DiffModel) {
    let ctx = app.render_ctx(false);
    let layout = DiffLayout::SideBySide;
    let view = GitView::new(GitViewContent::Diff(model));
    let (_, width) = git_view_widths(&view, &ctx);
    let look = colouring::look(&view.content, layout, width, &ctx);
    let laid = view.lay_out(look, &BuildProgress::default());
    let laid = laid.expect("no one stops it");
    let (tx, rx) = std::sync::mpsc::channel();
    let built = GitViewPayload::Built(Box::new(Built {
        title: None,
        view,
        laid,
    }));
    tx.send(built).expect("the receiver is here");
    app.runtime.project_mut().pending_git_view = Some(PendingGitView {
        id: 1,
        rx,
        title: "a large diff".into(),
        layout,
        progress: Arc::new(BuildProgress::default()),
        started: std::time::Instant::now(),
        words: LoaderWords::for_kind(&GitViewKind::Show {
            repo_root: std::path::PathBuf::new(),
            rev: String::new(),
        }),
        shown: None,
    });
    assert!(app.drain_pending_git_view(), "the view is shown");
}

/// From a built model to the first frame of it.
pub(in crate::app) fn open_500_files(dir: &Path) -> Box<dyn FnMut()> {
    let mut app = App::perf_app(dir);
    let mut terminal = test_terminal();
    let model = large_diff();
    Box::new(move || {
        open(&mut app, model.clone());
        terminal
            .draw(|frame| app.render(frame))
            .expect("a test backend never fails");
    })
}

/// A frame of it a row further down.
pub(in crate::app) fn scroll_500_files(dir: &Path) -> Box<dyn FnMut()> {
    let mut app = App::perf_app(dir);
    let mut terminal = test_terminal();
    open(&mut app, large_diff());
    // Its colours are in, so only the frame is timed.
    while app.runtime.cooking.any() {
        std::thread::yield_now();
    }
    while app.drain_pager_stream() {}
    Box::new(move || {
        let pager = app.view.project_mut().pager.as_mut().expect("the view");
        pager.scroll_by(1, crate::perf::ROWS - 6);
        terminal
            .draw(|frame| app.render(frame))
            .expect("a test backend never fails");
    })
}
