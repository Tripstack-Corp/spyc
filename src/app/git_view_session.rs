//! `GitViewStream`: the git-view (diff / show / blame) stream. PR 8b of the gix
//! migration built ONE bounded, owned model off-thread (via the gix builders in
//! [`crate::git::diff_model`] / [`crate::git::blame`]) and rendered it in-house
//! ([`crate::ui::diff_render`] / [`crate::ui::blame_render`]); this migrates that
//! onto the shared [`super::pager_stream`] abstraction.
//!
//! Unlike the streaming grep stream (batches, drop on completion) and the
//! one-shot transcript stream, `GitViewStream` RETAINS the built model
//! (`retain_after_finish` = true) so the unified⇄side-by-side `|` toggle
//! (`on_pager_command`) re-renders instantly without re-touching gix. The
//! `GitViewKind` / `GitViewPayload` / `GitViewContent` enums + the off-thread
//! `build_payload` (which also runs syntect, off the main thread) + the pure
//! layout helpers live here too; the open entry
//! point (`open_git_view`, called from `git_state`) mounts via
//! `spawn_pager_stream`.

use std::path::PathBuf;

use ratatui::text::Line;

use crate::git::model::{BlameModel, CommitMeta, DiffModel};
use crate::ui::diff_render::{self, DiffHighlight, DiffLayout, FileHighlight};
use crate::ui::pager::{self, PagerView};
use crate::ui::{blame_render, theme::Theme};

use super::App;
use super::pager_stream::{DrainOutcome, PagerStream, PagerStreamCmd, PagerStreamMount, RenderCtx};

mod loader;

use loader::{BuildProgress, LoaderWords};

/// Which two sides a `git diff` view compares — the three diff keys (`gd` /
/// `gD` / `gu`) each pick one. Maps 1:1 to a `diff_model` builder. `gm`'s
/// fourth, since the branch left a base, carries the base, so it is a
/// [`GitViewKind`] of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffScope {
    /// `gd` / `git diff HEAD`: `HEAD` vs the working tree (staged + unstaged +
    /// untracked).
    HeadToWorktree,
    /// `gD` / `git diff --cached`: `HEAD` tree vs the index (staged only — what
    /// would commit).
    Cached,
    /// `gu` / `git diff`: the index vs the working tree (unstaged only — what
    /// changed since you staged).
    IndexToWorktree,
}

/// What the worker thread should build. Carries owned, `Send` inputs only.
pub enum GitViewKind {
    /// `git diff` over `paths`, at the given [`DiffScope`].
    Diff {
        /// Repository workdir root.
        repo_root: PathBuf,
        /// Repo-relative paths to restrict the diff to.
        paths: Vec<String>,
        /// Which two sides to compare.
        scope: DiffScope,
    },
    /// `git diff` since the branch left `base` (the repo's default base when
    /// `None`), over `paths`.
    SinceBase {
        /// Repository workdir root.
        repo_root: PathBuf,
        /// Repo-relative paths to restrict the diff to.
        paths: Vec<String>,
        /// The base the branch left, as the user named it.
        base: Option<String>,
    },
    /// `git show <rev>`.
    Show {
        /// Repository workdir root.
        repo_root: PathBuf,
        /// The revision to show.
        rev: String,
    },
    /// `git blame <path>`.
    Blame {
        /// Repository workdir root.
        repo_root: PathBuf,
        /// Repo-relative path to blame.
        path: String,
    },
}

/// A built git-view ready to render: the bounded model bundled with its
/// precomputed syntax highlight. BOTH are produced off-thread in
/// [`build_payload`] so the main thread never runs syntect — the `|` / `f` /
/// resize re-renders only re-lay-out from the cached highlight. Diff and show
/// share the [`DiffHighlight`] cache; blame carries one styled line per file
/// line (`None` when syntect doesn't recognize the language). Bundling model +
/// highlight in one variant makes a model/highlight mismatch unrepresentable.
pub enum GitViewContent {
    /// A diff model and its highlight.
    Diff(DiffModel, DiffHighlight),
    /// A `show` commit-meta + diff + highlight triple. Boxed (a `CommitMeta`
    /// plus two heap members) to keep the enum small (`large_enum_variant`).
    Show(Box<(CommitMeta, DiffModel, DiffHighlight)>),
    /// A blame model and its per-line highlight.
    Blame(BlameModel, Option<Vec<Line<'static>>>),
}

/// The worker's result over `rx`. All variants are `Send` (owned `String`s /
/// numbers / `Line<'static>`).
pub enum GitViewPayload {
    /// A built view (model + highlight), ready to mount and render.
    Built(GitViewContent),
    /// A built view whose title the build decided: a branch's diff names the
    /// commit it left its base at, which only the worker knows.
    Titled(String, GitViewContent),
    /// The diff/show produced no changes.
    Empty,
    /// The build failed (bad rev, not tracked, not a repo, …).
    Error(String),
    /// The loader was closed before the build finished, so it stopped.
    Cancelled,
}

/// Below this per-column width the side-by-side layout is unreadable, so the
/// renderer falls back to unified for that render (without mutating the
/// session's stored layout). See [`split_too_narrow`].
const MIN_SPLIT_COL_W: usize = 24;

/// Decide whether a side-by-side render at total `width` would be too narrow
/// to be readable, given the column separator overhead. Pure + testable.
const fn split_too_narrow(width: usize) -> bool {
    width.saturating_sub(3) / 2 < MIN_SPLIT_COL_W
}

/// The effective render layout: fall back to unified when side-by-side would
/// be too narrow at this `width`. Does NOT mutate the stored layout.
const fn effective_layout(layout: DiffLayout, width: usize) -> DiffLayout {
    if matches!(layout, DiffLayout::SideBySide) && split_too_narrow(width) {
        DiffLayout::Unified
    } else {
        layout
    }
}

/// What rendering a model produced: the styled lines, whether the pager should
/// show its line-number gutter (off for diff/show — they carry their own; on
/// for blame), and whether the pager should wrap long lines (off for the
/// fixed-width side-by-side rows + blame gutter; on for unified, where long
/// source lines should wrap rather than clip).
struct Rendered {
    lines: Vec<ratatui::text::Line<'static>>,
    line_numbers: bool,
    wrap: bool,
}

/// Render built content at the given `width`/`layout`, reusing its precomputed
/// highlight so a re-render — `|`, `f`, or a resize — never re-runs syntect. The
/// side-by-side rows are sized to exactly `width`, so `width` MUST be the pager's
/// true text-body width (see [`git_view_body_width`]) or the rows wrap into
/// stray tinted bars.
fn render_model(
    content: &GitViewContent,
    theme: &Theme,
    layout: DiffLayout,
    width: usize,
    opts: diff_render::DiffOpts,
) -> Rendered {
    match content {
        GitViewContent::Diff(m, hl) => {
            let eff = effective_layout(layout, width);
            Rendered {
                lines: diff_render::render_diff_highlighted(m, hl, theme, eff, width, opts),
                line_numbers: false,
                wrap: matches!(eff, DiffLayout::Unified),
            }
        }
        GitViewContent::Show(b) => {
            let eff = effective_layout(layout, width);
            Rendered {
                lines: diff_render::render_show_highlighted(
                    &b.0, &b.1, &b.2, theme, eff, width, opts,
                ),
                line_numbers: false,
                wrap: matches!(eff, DiffLayout::Unified),
            }
        }
        GitViewContent::Blame(m, hl) => Rendered {
            lines: blame_render::render_blame_highlighted(m, hl.as_deref(), theme),
            line_numbers: true,
            wrap: false,
        },
    }
}

/// The pager's true text-body width for a git-view, matching the render path:
/// the full terminal width when `full_width`, else the centred overlay's body
/// (90% − borders, via [`pager::centered_body_width`]). Sizing the side-by-side
/// columns to anything wider makes every row wrap.
fn git_view_body_width(full_width: bool) -> usize {
    let (cols, _) = crossterm::terminal::size().unwrap_or((80, 24));
    let w = if full_width {
        cols
    } else {
        pager::centered_body_width(cols)
    };
    w as usize
}

/// In-flight git-view: the worker is building the model off-thread. A build
/// that finishes within the cooking grace mounts its overlay only when a
/// non-empty model arrives, and an empty one just flashes "no changes" (so `gd`
/// over a clean path doesn't pop an overlay up and instantly tear it back
/// down). A longer one shows a loader in the overlay
/// ([`App::settle_git_view_loader`]) that the result then replaces. Held on its
/// project's `ProjectRuntime` until the worker reports, so it mounts in that
/// project's pager.
pub struct PendingGitView {
    id: u32,
    rx: std::sync::mpsc::Receiver<GitViewPayload>,
    /// The pager title once mounted.
    title: String,
    /// Initial layout for diff/show (ignored for blame).
    layout: DiffLayout,
    /// How far the worker has got; also how the loader stops it.
    progress: std::sync::Arc<BuildProgress>,
    /// When the build began.
    started: std::time::Instant,
    /// What the loader says the build is doing.
    words: LoaderWords,
    /// What the loader last drew, `None` until it is shown.
    shown: Option<loader::Drawn>,
}

#[cfg(test)]
impl PendingGitView {
    /// A `git diff HEAD` building since now, its result to come over `rx`.
    fn for_test(id: u32, rx: std::sync::mpsc::Receiver<GitViewPayload>) -> Self {
        Self {
            id,
            rx,
            title: "git diff HEAD".into(),
            layout: DiffLayout::SideBySide,
            progress: std::sync::Arc::new(BuildProgress::default()),
            started: std::time::Instant::now(),
            words: LoaderWords::for_kind(&GitViewKind::Show {
                repo_root: PathBuf::new(),
                rev: String::new(),
            }),
            shown: None,
        }
    }
}

/// A [`PagerStream`] for a *mounted* git-view. The content (model + highlight) is
/// built off-thread and the overlay is mounted (by `drain_pending_git_view`) only
/// once it arrives, so this stream always holds ready content — `drain` is a
/// no-op. The stream is RETAINED (`retain_after_finish`) purely so the `|` layout
/// toggle (`on_pager_command`) can re-render from the held `content` without
/// re-touching gix or syntect.
pub struct GitViewStream {
    id: u32,
    /// Current layout for diff/show (ignored for blame).
    layout: DiffLayout,
    /// The built model bundled with its syntax highlight, both computed once at
    /// build time (off the main thread) and reused for every re-render (`|`,
    /// `f`, resize) — see [`render_model`].
    content: GitViewContent,
    /// The pager title.
    title: String,
}

impl GitViewStream {
    /// Render the held content into `view` at the pager's true body width.
    /// Width must match the render path (depends on `full_width`), else the
    /// fixed-width side-by-side rows wrap into stray tinted bars.
    fn render_into(&self, view: &mut PagerView, ctx: &RenderCtx) {
        let width = git_view_body_width(ctx.full_width);
        let rendered = render_model(
            &self.content,
            &ctx.theme,
            self.layout,
            width,
            diff_render::DiffOpts {
                tab_width: ctx.tab_width,
                intraline: ctx.intraline,
            },
        );
        view.lines = rendered.lines.into();
        view.show_line_numbers = rendered.line_numbers;
        view.wrap = rendered.wrap;
        view.streaming = false;
        view.title.clone_from(&self.title);
        // The `|` toggle swaps unified↔side-by-side, which changes the line
        // count. A `scroll` left deep into the old layout would point past
        // the new end and blank the viewport — clamp it to the new content.
        view.clamp_scroll_auto();
    }
}

impl PagerStream for GitViewStream {
    fn id(&self) -> u32 {
        self.id
    }

    fn retain_after_finish(&self) -> bool {
        true
    }

    fn drain(&mut self, _view: &mut PagerView, _ctx: &RenderCtx) -> DrainOutcome {
        // The model was rendered at mount time; the stream lives only to back
        // the `|` toggle. Nothing to drain.
        DrainOutcome::Idle
    }

    fn on_pager_command(
        &mut self,
        cmd: PagerStreamCmd,
        view: &mut PagerView,
        ctx: &RenderCtx,
    ) -> bool {
        match cmd {
            PagerStreamCmd::ToggleLayout => {
                // Only meaningful for diff/show (blame has no layout).
                if !matches!(
                    self.content,
                    GitViewContent::Diff(..) | GitViewContent::Show(_)
                ) {
                    return false;
                }
                self.layout = match self.layout {
                    DiffLayout::Unified => DiffLayout::SideBySide,
                    DiffLayout::SideBySide => DiffLayout::Unified,
                };
                self.render_into(view, ctx);
                true
            }
            PagerStreamCmd::Rerender => {
                // `f` toggled the body width; re-bake the fixed-width rows at
                // the new width (`ctx.full_width` already reflects the toggle).
                self.render_into(view, ctx);
                true
            }
            PagerStreamCmd::Deeper
            | PagerStreamCmd::Shallower
            | PagerStreamCmd::OpenAll
            | PagerStreamCmd::CloseAll
            | PagerStreamCmd::ToggleFold => false,
        }
    }
}

impl App {
    /// Spawn a git-view worker off-thread, but DON'T mount an overlay yet — the
    /// pager is mounted by [`Self::drain_pending_git_view`] when a non-empty
    /// model arrives, or by [`Self::settle_git_view_loader`] as a loader once
    /// the build outruns the cooking grace. An empty result (`gd` over a path
    /// with no changes) just flashes "no changes", so a quick one never pops an
    /// overlay up and tears it back down. (Deferring keeps the build off the
    /// input thread — large repos don't freeze it — while giving git-like "no
    /// changes" feedback for clean paths.)
    pub fn open_git_view(&mut self, kind: GitViewKind, title: String) {
        let id = self.runtime.next_stream_id;
        self.runtime.next_stream_id = self.runtime.next_stream_id.wrapping_add(1);
        let (tx, rx) = std::sync::mpsc::channel::<GitViewPayload>();
        // Wake the loop on the worker's send and once more after it returns —
        // the final wake drives the drain that observes the rx (mirrors
        // `spawn_pager_stream`).
        let wake = self.make_pager_stream_wake();
        let final_wake = std::sync::Arc::clone(&wake);
        let tx = crate::fs::WakingSender::new(tx, wake);
        let words = LoaderWords::for_kind(&kind);
        let progress = std::sync::Arc::new(BuildProgress::default());
        let worker_progress = std::sync::Arc::clone(&progress);
        let cooking = self.start_cooking();
        let thread = crate::threads::refusable(std::thread::Builder::new());
        let started = thread.spawn(move || {
            let payload = build_payload(kind, &worker_progress);
            drop(cooking);
            let _ = tx.send(payload);
            final_wake();
        });
        if let Err(e) = started {
            let why = crate::threads::refused(&e);
            self.state.flash_error(format!("git: {why}"));
            return;
        }
        self.runtime.project_mut().pending_git_view = Some(PendingGitView {
            id,
            rx,
            title,
            // SideBySide is the product default for diff/show.
            layout: DiffLayout::SideBySide,
            progress,
            started: std::time::Instant::now(),
            words,
            shown: None,
        });
    }

    /// Whether project `project`'s git view worker has answered, its answer
    /// left for the next drain: what settles, for a test, that nothing more
    /// will come of it in another project (#1564).
    #[cfg(test)]
    pub(crate) fn git_view_worker_answered(&mut self, project: super::state::ProjectId) -> bool {
        self.in_project(project, |app| {
            let Some(pending) = app.runtime.project_mut().pending_git_view.as_mut() else {
                return false;
            };
            match pending.rx.try_recv() {
                Ok(payload) => {
                    let (tx, rx) = std::sync::mpsc::channel();
                    let _ = tx.send(payload);
                    pending.rx = rx;
                    true
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => true,
            }
        })
    }

    /// Poll the active project's in-flight git-view (if any); another
    /// project's waits until that project is in view. On a non-empty model,
    /// mount the overlay now and render it; on an empty result, flash "no
    /// changes" (no overlay); on error / dead worker, flash the error. Called
    /// every tick from the run loop alongside `drain_pager_stream`. Returns
    /// true when something changed so the caller can redraw.
    pub(crate) fn drain_pending_git_view(&mut self) -> bool {
        if self.cancel_closed_git_view_loader() {
            return false;
        }
        // Peek the worker's result without holding the borrow across the mutate.
        let (result, loader) = {
            let Some(pending) = self.runtime.project().pending_git_view.as_ref() else {
                return false;
            };
            (pending.rx.try_recv(), pending.shown.is_some())
        };
        let ended = match result {
            Ok(GitViewPayload::Empty) => Ok("no changes".to_string()),
            Ok(GitViewPayload::Error(msg)) => Err(msg),
            Ok(GitViewPayload::Cancelled) => {
                self.runtime.project_mut().pending_git_view = None;
                return false;
            }
            Ok(payload) => {
                self.mount_git_view(payload, loader);
                return true;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("git: worker failed".to_string())
            }
        };
        self.runtime.project_mut().pending_git_view = None;
        if loader {
            self.close_stream_pager(false);
        }
        match ended {
            Ok(info) => self.state.flash_info(info),
            Err(error) => self.state.flash_error(error),
        }
        true
    }

    /// Show a built `payload`: in the loader's overlay when one is up, else in
    /// a new one.
    fn mount_git_view(&mut self, payload: GitViewPayload, loader: bool) {
        // Non-empty content → mount the overlay now and render it. The model +
        // highlight were both built off-thread (in `build_payload`); the main
        // thread only lays them out.
        let pending = self
            .runtime
            .project_mut()
            .pending_git_view
            .take()
            .expect("the drain found a pending git view");
        let (content, title) = match payload {
            GitViewPayload::Built(c) => (c, pending.title),
            GitViewPayload::Titled(title, c) => (c, title),
            GitViewPayload::Empty | GitViewPayload::Error(_) | GitViewPayload::Cancelled => {
                unreachable!("empty/error/cancelled handled above")
            }
        };
        if !loader {
            self.mount_stream_pager(
                PagerStreamMount::Overlay {
                    title: title.clone(),
                    line_count_hint: None,
                },
                pending.id,
            );
        }
        let stream = GitViewStream {
            id: pending.id,
            layout: pending.layout,
            content,
            title,
        };
        let full_width = self
            .view
            .project()
            .pager
            .as_ref()
            .is_some_and(|p| p.full_width);
        let ctx = RenderCtx {
            theme: self.view.theme.clone(),
            full_width,
            tab_width: self.state.active_project().config.pager.tab_width,
            intraline: self.state.active_project().config.diff.intraline,
        };
        if let Some(view) = self.view.project_mut().pager.as_mut() {
            stream.render_into(view, &ctx);
        }
        self.runtime.project_mut().pager_stream = Some(Box::new(stream));
        self.view.needs_full_repaint = true;
    }
}

/// Build the worker payload off-thread: the gix model AND its syntax highlight,
/// so the main thread never runs syntect (the expensive part). Pure of any
/// `App`/OS-handle state — it only touches the gix builders and the pure
/// highlighters, all of which take owned inputs.
fn build_payload(kind: GitViewKind, progress: &BuildProgress) -> GitViewPayload {
    use crate::git::{blame, diff_model};
    // A build reads the changes or the blame whole, with no stop of its own:
    // a loader closed before that starts, or while it runs, costs no more.
    if progress.cancelled() {
        return GitViewPayload::Cancelled;
    }
    match kind {
        GitViewKind::Diff {
            repo_root,
            paths,
            scope,
        } => {
            let m = match scope {
                DiffScope::Cached => diff_model::diff_cached(&repo_root, &paths),
                DiffScope::IndexToWorktree => {
                    diff_model::diff_index_to_worktree(&repo_root, &paths)
                }
                DiffScope::HeadToWorktree => diff_model::diff_head_to_worktree(&repo_root, &paths),
            };
            match m {
                Some(model) if model.files.is_empty() => GitViewPayload::Empty,
                Some(model) => match highlight_parallel(&model, progress) {
                    Some(hl) => GitViewPayload::Built(GitViewContent::Diff(model, hl)),
                    None => GitViewPayload::Cancelled,
                },
                None => GitViewPayload::Error("git diff: not a git repository".into()),
            }
        }
        GitViewKind::SinceBase {
            repo_root,
            paths,
            base,
        } => match diff_model::diff_since_base(&repo_root, base.as_deref(), &paths) {
            Ok(diff) if diff.model.files.is_empty() => GitViewPayload::Empty,
            Ok(diff) => match highlight_parallel(&diff.model, progress) {
                Some(hl) => GitViewPayload::Titled(
                    since_base_title(&diff.fork),
                    GitViewContent::Diff(diff.model, hl),
                ),
                None => GitViewPayload::Cancelled,
            },
            Err(e) => GitViewPayload::Error(format!("git diff: {e:#}")),
        },
        GitViewKind::Show { repo_root, rev } => match diff_model::show_model(&repo_root, &rev) {
            Some(pair) if pair.1.files.is_empty() => GitViewPayload::Empty,
            Some((meta, model)) => match highlight_parallel(&model, progress) {
                Some(hl) => {
                    GitViewPayload::Built(GitViewContent::Show(Box::new((meta, model, hl))))
                }
                None => GitViewPayload::Cancelled,
            },
            None => GitViewPayload::Error(format!("git show: bad revision {rev}")),
        },
        GitViewKind::Blame { repo_root, path } => match blame::blame(&repo_root, &path) {
            Some(_) if progress.cancelled() => GitViewPayload::Cancelled,
            Some(model) => {
                let hl = blame_render::highlight_blame(&model);
                GitViewPayload::Built(GitViewContent::Blame(model, hl))
            }
            None => GitViewPayload::Error("git blame: not tracked at HEAD".into()),
        },
    }
}

/// Highlight `model`'s files on every core: syntect is nearly all of a large
/// diff's build, and each file highlights on its own. The longest files go
/// first, so a big one doesn't start last and finish alone. Each file counts
/// in `progress`; `None` when the loader was closed, which stops every worker
/// at its next file.
fn highlight_parallel(model: &DiffModel, progress: &BuildProgress) -> Option<DiffHighlight> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let files = &model.files;
    progress.begin_highlighting(files.len());
    let mut order: Vec<usize> = (0..files.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(diff_line_count(&files[i])));
    let workers = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(files.len());
    let next = AtomicUsize::new(0);
    let mut slots: Vec<Option<FileHighlight>> =
        std::iter::repeat_with(|| None).take(files.len()).collect();
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            handles.push(scope.spawn(|| {
                let mut done = Vec::new();
                while !progress.cancelled()
                    && let Some(&i) = order.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    done.push((i, diff_render::highlight_file(&files[i])));
                    progress.highlighted_one();
                }
                done
            }));
        }
        for handle in handles {
            match handle.join() {
                Ok(done) => {
                    for (i, hl) in done {
                        slots[i] = Some(hl);
                    }
                }
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
    });
    if progress.cancelled() {
        return None;
    }
    Some(DiffHighlight::from_files(
        slots
            .into_iter()
            .map(|hl| hl.expect("each file index is taken by exactly one worker"))
            .collect(),
    ))
}

/// How many diff lines `file` carries: its highlighting cost.
fn diff_line_count(file: &crate::git::model::FileDiff) -> usize {
    match &file.kind {
        crate::git::model::DiffKind::Text(hunks) => hunks.iter().map(|h| h.lines.len()).sum(),
        _ => 0,
    }
}

/// A branch diff's title: the base, the commit the branch left it at, and
/// that uncommitted work is in, as `gd`'s `(+ new)` says.
fn since_base_title(fork: &crate::git::branch::ForkPoint) -> String {
    let short = fork.commit.to_hex_with_len(7);
    format!(
        "git diff {}\u{2026} (since {short}, + uncommitted)",
        fork.base
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A modified `name` whose one hunk adds `lines` lines of Rust.
    fn rust_file(name: &str, lines: usize) -> crate::git::model::FileDiff {
        use crate::git::model::{DiffKind, DiffLine, FileDiff, FileStatus, Hunk, LineOrigin};
        let added = (0..lines).map(|i| DiffLine {
            origin: LineOrigin::Add,
            text: format!("let v{i} = \"/* {name} */\"; // {i}"),
        });
        FileDiff {
            old_path: Some(name.into()),
            new_path: Some(name.into()),
            status: FileStatus::Modified,
            lang_hint: "rs".into(),
            kind: DiffKind::Text(vec![Hunk {
                old_start: 1,
                old_lines: 1,
                new_start: 1,
                new_lines: u32::try_from(lines + 1).unwrap(),
                lines: std::iter::once(DiffLine {
                    origin: LineOrigin::Context,
                    text: "/* a comment that".into(),
                })
                .chain(added)
                .collect(),
            }]),
        }
    }

    /// Highlighting on every core lays out exactly as highlighting one file
    /// after another: each file keeps its own highlight, whatever order the
    /// workers finished in.
    #[test]
    fn a_parallel_highlight_renders_as_a_sequential_one() {
        let model = DiffModel {
            files: [3, 400, 1, 57, 0, 1200, 9, 220]
                .iter()
                .enumerate()
                .map(|(i, &n)| rust_file(&format!("f{i}.rs"), n))
                .collect(),
            truncated: false,
        };
        let render = |hl: &DiffHighlight| {
            diff_render::render_diff_highlighted(
                &model,
                hl,
                &Theme::default(),
                DiffLayout::Unified,
                120,
                diff_render::DiffOpts {
                    tab_width: 4,
                    intraline: crate::config::Intraline::default(),
                },
            )
        };
        let sequential = render(&diff_render::highlight_diff(&model));
        let progress = BuildProgress::default();
        let parallel = highlight_parallel(&model, &progress).expect("not cancelled");
        assert_eq!(render(&parallel), sequential);
        let empty = DiffModel {
            files: Vec::new(),
            truncated: false,
        };
        let none = highlight_parallel(&empty, &BuildProgress::default());
        assert!(none.expect("not cancelled").is_empty());
    }

    /// A cancelled build highlights nothing more and yields nothing.
    #[test]
    fn a_cancelled_highlight_stops_and_yields_nothing() {
        let model = DiffModel {
            files: (0..64)
                .map(|i| rust_file(&format!("f{i}.rs"), 50))
                .collect(),
            truncated: false,
        };
        let progress = BuildProgress::default();
        progress.cancel();
        assert!(highlight_parallel(&model, &progress).is_none());
        let finished = BuildProgress::default();
        assert!(highlight_parallel(&model, &finished).is_some());
    }

    /// Closing the loader stops a build that hasn't got to its files: a blame
    /// whose loader was closed builds nothing.
    #[test]
    fn a_cancelled_blame_builds_nothing() {
        use crate::git::test_support::run_git;
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        run_git(&root, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
        run_git(&root, &["add", "a.txt"]);
        run_git(&root, &["commit", "-q", "-m", "a"]);
        let blame = || GitViewKind::Blame {
            repo_root: root.clone(),
            path: "a.txt".into(),
        };
        assert!(matches!(
            build_payload(blame(), &BuildProgress::default()),
            GitViewPayload::Built(_)
        ));
        let progress = BuildProgress::default();
        progress.cancel();
        assert!(matches!(
            build_payload(blame(), &progress),
            GitViewPayload::Cancelled
        ));
    }

    #[test]
    fn split_too_narrow_below_threshold() {
        // Per-column width = (width - 3) / 2; threshold is 24.
        // width 50 → (47)/2 = 23 < 24 → too narrow.
        assert!(split_too_narrow(50));
        // width 51 → (48)/2 = 24 → wide enough.
        assert!(!split_too_narrow(51));
        // Tiny terminals are always too narrow.
        assert!(split_too_narrow(0));
        assert!(split_too_narrow(10));
        // A roomy terminal is fine.
        assert!(!split_too_narrow(120));
    }

    fn with_app(f: impl FnOnce(&mut App)) {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            f(&mut app);
        });
    }

    /// `gd` over a path with no changes: the worker reports `Empty`, and that
    /// must just flash "no changes" — NEVER mount an overlay that pops up and
    /// instantly tears itself back down.
    #[test]
    fn pending_git_view_empty_flashes_without_mounting() {
        with_app(|app| {
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(GitViewPayload::Empty).unwrap();
            app.runtime.project_mut().pending_git_view = Some(PendingGitView::for_test(1, rx));
            assert!(app.drain_pending_git_view());
            assert!(
                app.view.project().pager.is_none(),
                "an empty result must not mount an overlay"
            );
            assert!(app.runtime.project().pager_stream.is_none());
            assert!(app.runtime.project().pending_git_view.is_none());
            assert_eq!(app.flash_text(), Some("no changes"));
        });
    }

    /// A non-empty result mounts the overlay (tagged with the pending id) and
    /// installs the retained stream that backs the `|` toggle.
    #[test]
    fn pending_git_view_content_mounts_overlay() {
        with_app(|app| {
            let (tx, rx) = std::sync::mpsc::channel();
            let model = DiffModel {
                files: Vec::new(),
                truncated: false,
            };
            let hl = diff_render::highlight_diff(&model);
            tx.send(GitViewPayload::Built(GitViewContent::Diff(model, hl)))
                .unwrap();
            app.runtime.project_mut().pending_git_view = Some(PendingGitView::for_test(7, rx));
            assert!(app.drain_pending_git_view());
            let pager = app
                .view
                .project()
                .pager
                .as_ref()
                .expect("content mounts the overlay");
            assert_eq!(pager.stream_id, Some(7));
            assert!(
                app.runtime.project().pager_stream.is_some(),
                "retained stream installed for the `|` toggle"
            );
            assert!(app.runtime.project().pending_git_view.is_none());
        });
    }

    /// No in-flight git-view → a no-op (doesn't touch the pager).
    #[test]
    fn pending_git_view_noop_when_none() {
        with_app(|app| {
            assert!(!app.drain_pending_git_view());
        });
    }

    /// `f` (full-width toggle) on a git-view diff must re-bake the fixed-width
    /// side-by-side rows at the new (wider) body width — not leave them sized
    /// for the old, narrower centred overlay.
    #[test]
    fn full_width_toggle_rerenders_git_view_diff() {
        use crate::git::model::{
            DiffKind, DiffLine, DiffModel, FileDiff, FileStatus, Hunk, LineOrigin,
        };
        let content = DiffModel {
            files: vec![FileDiff {
                old_path: Some("f.txt".into()),
                new_path: Some("f.txt".into()),
                status: FileStatus::Modified,
                lang_hint: "txt".into(),
                kind: DiffKind::Text(vec![Hunk {
                    old_start: 1,
                    old_lines: 1,
                    new_start: 1,
                    new_lines: 1,
                    lines: vec![
                        DiffLine {
                            origin: LineOrigin::Remove,
                            text: "old".into(),
                        },
                        DiffLine {
                            origin: LineOrigin::Add,
                            text: "new".into(),
                        },
                    ],
                }]),
            }],
            truncated: false,
        };
        with_app(|app| {
            let (tx, rx) = std::sync::mpsc::channel();
            let hl = diff_render::highlight_diff(&content);
            tx.send(GitViewPayload::Built(GitViewContent::Diff(content, hl)))
                .unwrap();
            app.runtime.project_mut().pending_git_view = Some(PendingGitView::for_test(9, rx));
            assert!(app.drain_pending_git_view());
            let widest = |app: &App| {
                app.view
                    .project()
                    .pager
                    .as_ref()
                    .unwrap()
                    .lines
                    .iter()
                    .map(|l| {
                        l.spans
                            .iter()
                            .map(|s| crate::ui::display_width(s.content.as_ref()))
                            .sum::<usize>()
                    })
                    .max()
                    .unwrap_or(0)
            };
            let before = widest(app);
            // Exactly what the `f` key arm does: toggle full-width, re-render.
            app.view
                .project_mut()
                .pager
                .as_mut()
                .unwrap()
                .toggle_full_width();
            assert!(app.dispatch_pager_command(PagerStreamCmd::Rerender));
            let after = widest(app);
            assert!(
                after > before,
                "full-width re-render must widen the diff rows: {before} → {after}"
            );
        });
    }

    #[test]
    fn effective_layout_falls_back_when_narrow() {
        // Side-by-side downgrades to unified on a narrow viewport.
        assert_eq!(
            effective_layout(DiffLayout::SideBySide, 40),
            DiffLayout::Unified
        );
        // Side-by-side survives on a wide viewport.
        assert_eq!(
            effective_layout(DiffLayout::SideBySide, 120),
            DiffLayout::SideBySide
        );
        // Unified is never upgraded, regardless of width.
        assert_eq!(
            effective_layout(DiffLayout::Unified, 120),
            DiffLayout::Unified
        );
        assert_eq!(
            effective_layout(DiffLayout::Unified, 40),
            DiffLayout::Unified
        );
    }

    /// A blame view carries its highlight in the retained stream (built
    /// off-thread) and re-renders from it: mounting shows the file content, and
    /// an `f` re-render reproduces it without re-touching gix/syntect.
    #[test]
    fn blame_view_mounts_and_rerenders_from_cached_highlight() {
        use crate::git::model::{BlameLine, BlameModel};
        let model = BlameModel {
            path: "f.rs".into(),
            lines: vec![BlameLine {
                short_id: "abc1234".into(),
                author: "Ada".into(),
                date: "2026-01-02".into(),
                lineno: 1,
                text: "fn main() {}".into(),
            }],
            truncated: false,
        };
        let hl = blame_render::highlight_blame(&model);
        with_app(|app| {
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(GitViewPayload::Built(GitViewContent::Blame(model, hl)))
                .unwrap();
            let mut pending = PendingGitView::for_test(3, rx);
            pending.title = "git blame f.rs".into();
            app.runtime.project_mut().pending_git_view = Some(pending);
            assert!(app.drain_pending_git_view());
            let body = |app: &App| -> String {
                app.view
                    .project()
                    .pager
                    .as_ref()
                    .unwrap()
                    .lines
                    .iter()
                    .map(|l| {
                        l.spans
                            .iter()
                            .map(|s| s.content.as_ref())
                            .collect::<String>()
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            assert!(body(app).contains("fn main() {}"), "blame content rendered");
            // `f` re-render path: must reproduce the content from the cache.
            assert!(app.dispatch_pager_command(PagerStreamCmd::Rerender));
            assert!(
                body(app).contains("fn main() {}"),
                "blame re-renders from the cached highlight"
            );
        });
    }
}
