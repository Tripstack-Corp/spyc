//! `GitViewStream`: the git-view (diff / show / blame) stream. PR 8b of the gix
//! migration built ONE bounded, owned model off-thread (via the gix builders in
//! [`crate::git::diff_model`] / [`crate::git::blame`]) and rendered it in-house
//! ([`crate::ui::diff_render`] / [`crate::ui::blame_render`]); this migrates that
//! onto the shared [`super::pager_stream`] abstraction.
//!
//! Unlike the streaming grep stream (batches, drop on completion) and the
//! one-shot transcript stream, `GitViewStream` RETAINS the built model
//! (`retain_after_finish` = true) so the unified⇄side-by-side `|` toggle, `f`
//! and a resize lay it out anew without re-touching gix. The loop lays out no
//! row: [`colouring`] does, off-thread, the rows plain and all at once and then
//! their colours, piece by piece.
//! The `GitViewKind` / `GitViewPayload` / `GitViewContent` enums + the off-thread
//! `build_payload` + the pure layout helpers live here too; the open entry
//! point (`open_git_view`, called from `git_state`) mounts through
//! `mount_stream_pager`.

use std::path::PathBuf;
use std::sync::Arc;

use crate::git::model::{BlameModel, CommitMeta, DiffModel};
use crate::pane::PaneWake;
use crate::ui::diff_render::DiffLayout;
use crate::ui::diff_render::pieces::Look;
use crate::ui::pager::{self, PagerView};

use super::App;
use super::cooking::Cooking;
use super::pager_stream::{DrainOutcome, PagerStream, PagerStreamCmd, PagerStreamMount, RenderCtx};

mod colouring;
mod loader;
pub(in crate::app) mod perf;

use colouring::{GitView, Laid, Run};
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

/// What a git view shows: the bounded model its worker built.
pub enum GitViewContent {
    Diff(DiffModel),
    /// Boxed (a `CommitMeta` plus a heap member) to keep the enum small
    /// (`large_enum_variant`).
    Show(Box<(CommitMeta, DiffModel)>),
    Blame(BlameModel),
}

/// A built view and its rows, plain, ready to mount.
pub struct Built {
    /// The title when the build decided it: a branch's diff names the commit
    /// it left its base at, which only the worker knows.
    title: Option<String>,
    view: GitView,
    laid: Laid,
}

/// The worker's result over `rx`.
pub enum GitViewPayload {
    Built(Box<Built>),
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

/// The width inside a git-view pager's borders in a terminal `cols` wide,
/// matching the render path: all of it when `full_width`, else the centred
/// overlay's body (90% − borders, via [`pager::centered_body_width`]).
const fn git_view_body_width(cols: u16, full_width: bool) -> u16 {
    if full_width {
        cols
    } else {
        pager::centered_body_width(cols)
    }
}

/// The columns the outline takes beside `view`, and those its text has. Sizing
/// the side-by-side columns to anything wider makes every row wrap.
fn git_view_widths(view: &GitView, ctx: &RenderCtx) -> (u16, usize) {
    let room = git_view_body_width(ctx.cols, ctx.full_width);
    let beside = view.beside(ctx.outline, room);
    (beside, usize::from(room - beside))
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

/// A [`PagerStream`] for a *mounted* git-view. The view is built and laid out
/// off-thread and the overlay is mounted (by `drain_pending_git_view`) only once
/// that arrives, so this stream always holds ready content. Its colours land
/// after, over `run`. The stream is RETAINED (`retain_after_finish`) so the `|`
/// layout toggle (`on_pager_command`) can lay out the held `view` anew.
pub struct GitViewStream {
    id: u32,
    /// Current layout for diff/show (ignored for blame).
    layout: DiffLayout,
    view: Arc<GitView>,
    /// What the pager shows, or will once `run` has landed its rows.
    look: Look,
    /// The layout or the colours still landing; `None` at rest.
    run: Option<Run>,
    /// What a run's workers wake the loop with, and count in.
    wake: PaneWake,
    cooking: Cooking,
}

impl GitViewStream {
    /// Lay the view out anew off-thread, unless it would come out as it is.
    /// The pager keeps the rows it has until the new ones land. Width must
    /// match the render path (depends on `full_width`), else the fixed-width
    /// side-by-side rows wrap into stray tinted bars.
    fn lay_out(&mut self, view: &mut PagerView, ctx: &RenderCtx) {
        let (beside, width) = git_view_widths(&self.view, ctx);
        view.diff_beside = beside;
        let look = colouring::look(&self.view.content, self.layout, width, ctx);
        if look != self.look {
            self.look = look;
            self.start_run(None, view.line_on_top());
        }
    }

    /// Start a run for `look`, ending the one before it; `laid` is that
    /// layout, when the pager shows it already.
    fn start_run(&mut self, laid: Option<Laid>, shown: usize) {
        self.run = None;
        let look = self.look.clone();
        let (cooking, wake) = (&self.cooking, &self.wake);
        self.run = Some(Run::start(&self.view, look, laid, shown, cooking, wake));
    }
}

impl Drop for GitViewStream {
    fn drop(&mut self) {
        let nothing = GitView::new(GitViewContent::Diff(DiffModel::default()));
        let view = std::mem::replace(&mut self.view, Arc::new(nothing));
        colouring::drop_off_loop(view);
    }
}

impl PagerStream for GitViewStream {
    fn id(&self) -> u32 {
        self.id
    }

    fn retain_after_finish(&self) -> bool {
        true
    }

    fn drain(&mut self, view: &mut PagerView, ctx: &RenderCtx) -> DrainOutcome {
        let Some(run) = self.run.as_mut() else {
            return DrainOutcome::Idle;
        };
        let (changed, over) = run.drain(view, ctx.dragging);
        if over {
            self.run = None;
        }
        if changed {
            DrainOutcome::Changed
        } else {
            DrainOutcome::Idle
        }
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
                if matches!(self.view.content, GitViewContent::Blame(_)) {
                    return false;
                }
                self.layout = match self.layout {
                    DiffLayout::Unified => DiffLayout::SideBySide,
                    DiffLayout::SideBySide => DiffLayout::Unified,
                };
                self.lay_out(view, ctx);
                true
            }
            PagerStreamCmd::Rerender => {
                // `f`, a resize or the outline changed the body width; re-bake
                // the fixed-width rows at the new one.
                self.lay_out(view, ctx);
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
        // SideBySide is the product default for diff/show.
        let layout = DiffLayout::SideBySide;
        let ctx = self.render_ctx(false);
        let thread = crate::threads::refusable(std::thread::Builder::new());
        let started = thread.spawn(move || {
            let look = |view: &GitView| {
                let (_, width) = git_view_widths(view, &ctx);
                colouring::look(&view.content, layout, width, &ctx)
            };
            let payload = build_payload(kind, look, &worker_progress);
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
            layout,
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
        if self.cancel_closed_git_view_loader() || self.help_covers_git_view_loader() {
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
        // Non-empty content → mount the overlay now, with the rows the worker
        // laid out; their colours follow.
        let pending = self
            .runtime
            .project_mut()
            .pending_git_view
            .take()
            .expect("the drain found a pending git view");
        let GitViewPayload::Built(built) = payload else {
            unreachable!("empty/error/cancelled handled above")
        };
        let Built {
            title,
            view,
            mut laid,
        } = *built;
        let title = title.unwrap_or(pending.title);
        if !loader {
            self.mount_stream_pager(
                PagerStreamMount::Overlay {
                    title: title.clone(),
                    line_count_hint: None,
                },
                pending.id,
            );
        }
        let full_width = self
            .view
            .project()
            .pager
            .as_ref()
            .is_some_and(|p| p.full_width);
        let ctx = self.render_ctx(full_width);
        let (beside, width) = git_view_widths(&view, &ctx);
        let look = colouring::look(&view.content, pending.layout, width, &ctx);
        if let Some(pager) = self.view.project_mut().pager.as_mut() {
            pager.diff_beside = beside;
            colouring::show_laid(pager, &mut laid);
            pager.streaming = false;
            pager.title = title;
        }
        let mut stream = GitViewStream {
            id: pending.id,
            layout: pending.layout,
            view: Arc::new(view),
            look,
            run: None,
            wake: self.make_pager_stream_wake(),
            cooking: self.runtime.cooking.share(),
        };
        // The terminal may have been resized since the rows were laid out.
        let laid = (laid.look == stream.look).then_some(laid);
        stream.start_run(laid, 0);
        self.runtime.project_mut().pager_stream = Some(Box::new(stream));
        self.view.needs_full_repaint = true;
    }
}

/// Build the worker payload off-thread: the gix model and its first, plain
/// layout, for the look `look` gives it. Pure of any `App`/OS-handle state — it
/// only touches the gix builders and the pure renderers, all of which take
/// owned inputs.
fn build_payload(
    kind: GitViewKind,
    look: impl FnOnce(&GitView) -> Look,
    progress: &BuildProgress,
) -> GitViewPayload {
    // A build reads the changes or the blame whole, with no stop of its own:
    // a loader closed before that starts, or while it runs, costs no more.
    if progress.cancelled() {
        return GitViewPayload::Cancelled;
    }
    let (title, content) = match build_content(kind) {
        Ok(built) => built,
        Err(Unbuilt::Empty) => return GitViewPayload::Empty,
        Err(Unbuilt::Error(why)) => return GitViewPayload::Error(why),
    };
    let view = GitView::new(content);
    let look = look(&view);
    match view.lay_out(look, progress) {
        Some(laid) => GitViewPayload::Built(Box::new(Built { title, view, laid })),
        None => GitViewPayload::Cancelled,
    }
}

/// Why there is nothing to show.
enum Unbuilt {
    Empty,
    Error(String),
}

/// Read what `kind` asks for, and the title it decides.
fn build_content(kind: GitViewKind) -> Result<(Option<String>, GitViewContent), Unbuilt> {
    use crate::git::{blame, diff_model, names};
    let some = |model: DiffModel| {
        if model.files.is_empty() {
            Err(Unbuilt::Empty)
        } else {
            Ok(model)
        }
    };
    let not = |why: &str| Unbuilt::Error(why.into());
    match kind {
        GitViewKind::Diff {
            repo_root,
            paths,
            scope,
        } => {
            let paths = names::in_index(&repo_root, paths);
            let model = match scope {
                DiffScope::Cached => diff_model::diff_cached(&repo_root, &paths),
                DiffScope::IndexToWorktree => {
                    diff_model::diff_index_to_worktree(&repo_root, &paths)
                }
                DiffScope::HeadToWorktree => diff_model::diff_head_to_worktree(&repo_root, &paths),
            };
            let model = model.ok_or_else(|| not("git diff: not a git repository"))?;
            Ok((None, GitViewContent::Diff(some(model)?)))
        }
        GitViewKind::SinceBase {
            repo_root,
            paths,
            base,
        } => {
            let paths = names::in_index(&repo_root, paths);
            let diff = diff_model::diff_since_base(&repo_root, base.as_deref(), &paths)
                .map_err(|e| Unbuilt::Error(format!("git diff: {e:#}")))?;
            let title = since_base_title(&diff.fork);
            Ok((Some(title), GitViewContent::Diff(some(diff.model)?)))
        }
        GitViewKind::Show { repo_root, rev } => {
            let (meta, model) = diff_model::show_model(&repo_root, &rev)
                .ok_or_else(|| Unbuilt::Error(format!("git show: bad revision {rev}")))?;
            let show = Box::new((meta, some(model)?));
            Ok((None, GitViewContent::Show(show)))
        }
        GitViewKind::Blame { repo_root, path } => {
            let path = names::one_in_index(&repo_root, path);
            let model = blame::blame(&repo_root, &path)
                .ok_or_else(|| not("git blame: not tracked at HEAD"))?;
            Ok((None, GitViewContent::Blame(model)))
        }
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

/// A worker's answer that shows `content`, side by side 72 columns wide.
#[cfg(test)]
fn built_for_test(title: Option<String>, content: GitViewContent) -> GitViewPayload {
    let look = Look {
        theme: crate::ui::theme::Theme::default(),
        layout: DiffLayout::SideBySide,
        width: 72,
        opts: crate::ui::diff_render::DiffOpts::default(),
    };
    let view = GitView::new(content);
    let laid = view.lay_out(look, &BuildProgress::default());
    let laid = laid.expect("not cancelled");
    GitViewPayload::Built(Box::new(Built { title, view, laid }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::diff_render::pieces::PIECE_UNITS;

    fn until(what: &str, done: impl FnMut() -> bool) {
        crate::patience::until(what, std::time::Duration::from_millis(1), done);
    }

    /// Take in what the view's workers land until they are through.
    fn settle(app: &mut App) {
        until("the view's workers to end", || {
            app.drain_pager_stream();
            !app.runtime.cooking.any()
        });
        app.drain_pager_stream();
    }

    /// A modified `name` whose one hunk adds `lines` lines of Rust.
    fn rust_file(name: &str, lines: usize) -> crate::git::model::FileDiff {
        use crate::git::model::{DiffKind, DiffLine, FileDiff, FileStatus, Hunk, LineOrigin};
        let added = (0..lines).map(|i| DiffLine {
            origin: LineOrigin::Add,
            text: format!("let v{i} = \"/* {name} */\"; // {i}"),
            no_newline: false,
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
                    no_newline: false,
                })
                .chain(added)
                .collect(),
            }]),
        }
    }

    fn rust_files(files: usize, lines: usize) -> GitView {
        let file = |i| rust_file(&format!("f{i}.rs"), lines);
        GitView::new(GitViewContent::Diff(DiffModel {
            files: (0..files).map(file).collect(),
            truncated: false,
        }))
    }

    fn body_width(cols: u16) -> usize {
        usize::from(git_view_body_width(cols, false))
    }

    fn a_look() -> Look {
        Look {
            theme: crate::ui::theme::Theme::default(),
            layout: DiffLayout::Unified,
            width: 0,
            opts: crate::ui::diff_render::DiffOpts::default(),
        }
    }

    /// A cancelled layout stops and yields nothing.
    #[test]
    fn a_cancelled_layout_yields_nothing() {
        let view = rust_files(64, 50);
        let progress = BuildProgress::default();
        progress.cancel();
        assert!(view.lay_out(a_look(), &progress).is_none());
        assert!(view.lay_out(a_look(), &BuildProgress::default()).is_some());
    }

    /// Closing a view, or laying it out anew, ends its workers with most of it
    /// still to colour. The wake they fire at their first piece holds them
    /// until the view is gone.
    #[test]
    fn a_closed_view_ends_its_workers() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc::channel;
        let view = Arc::new(rust_files(1, 20_000));
        let cooking = Cooking::default();
        let woken = Arc::new(AtomicUsize::new(0));
        let (first_tx, first) = channel();
        let (go, held) = channel::<()>();
        let held = std::sync::Mutex::new(held);
        let wake: PaneWake = {
            let woken = Arc::clone(&woken);
            Arc::new(move || {
                woken.fetch_add(1, Ordering::Relaxed);
                let _ = first_tx.send(());
                let _ = held.lock().unwrap().recv();
            })
        };
        let laid = view.lay_out(a_look(), &BuildProgress::default());
        let run = Run::start(&view, a_look(), laid, 0, &cooking, &wake);
        first.recv().unwrap();
        drop(run);
        drop(go);
        until("the workers to end", || !cooking.any());
        // One wake for the piece, and one for the worker's end.
        assert!(woken.load(Ordering::Relaxed) <= 2, "no second piece");
    }

    /// The colours leave the loop half of the cores, so it never waits for one:
    /// a view of many files is coloured by at most as many workers.
    #[test]
    fn half_of_the_cores_are_left_to_the_loop() {
        use std::collections::HashSet;
        use std::sync::Mutex;
        let view = Arc::new(rust_files(64, 400));
        let cooking = Cooking::default();
        let workers = Arc::new(Mutex::new(HashSet::new()));
        let wake: PaneWake = {
            let workers = Arc::clone(&workers);
            Arc::new(move || {
                let me = std::thread::current().id();
                workers.lock().unwrap().insert(me);
            })
        };
        let laid = view.lay_out(a_look(), &BuildProgress::default());
        let run = Run::start(&view, a_look(), laid, 0, &cooking, &wake);
        until("the colours to be found", || !cooking.any());
        drop(run);
        let cores = std::thread::available_parallelism().unwrap().get();
        let workers = workers.lock().unwrap().len();
        assert!(workers >= 1);
        assert!(workers <= (cores / 2).max(1), "{workers} of {cores} cores");
    }

    /// What landed while the loop was elsewhere goes in over several passes,
    /// each asking for the next, and only rows on the screen ask for a frame.
    #[test]
    fn a_backlog_is_taken_in_over_several_passes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let view = Arc::new(rust_files(1, 10_000));
        let cooking = Cooking::default();
        let woken = Arc::new(AtomicUsize::new(0));
        let wake: PaneWake = {
            let woken = Arc::clone(&woken);
            Arc::new(move || {
                woken.fetch_add(1, Ordering::Relaxed);
            })
        };
        let mut pager = PagerView::new_plain("a view", Vec::<String>::new());
        pager.last_viewport_h.set(10);
        let mut laid = view.lay_out(a_look(), &BuildProgress::default()).unwrap();
        colouring::show_laid(&mut pager, &mut laid);
        let plain = pager.lines.clone();
        let mut run = Run::start(&view, a_look(), Some(laid), 0, &cooking, &wake);
        // One wake for each piece, a hunk header and a context line in the
        // first, and one for the worker's end.
        let wakes = 10_002_usize.div_ceil(PIECE_UNITS) + 1;
        until("every piece to land", || {
            woken.load(Ordering::Relaxed) >= wakes
        });
        let coloured = |pager: &PagerView| {
            let rows = pager.lines.iter().zip(&plain);
            rows.filter(|(now, was)| now != was).count()
        };
        let mut before = 0;
        for pass in 0.. {
            woken.store(0, Ordering::Relaxed);
            let (changed, over) = run.drain(&mut pager, false);
            assert_eq!(changed, pass == 0, "the screen is at the top");
            let now = coloured(&pager);
            assert!(now - before <= 1_200, "{} rows in a pass", now - before);
            before = now;
            assert_eq!(woken.load(Ordering::Relaxed), usize::from(!over));
            if over {
                break;
            }
        }
        assert!(before >= 10_000, "{before} rows are coloured");
    }

    /// Syntect failing on a line leaves its file plain, the rows it had coloured
    /// by then too: they are laid out again, from the first.
    #[test]
    fn a_file_whose_syntax_fails_is_plain_from_its_first_row() {
        use crate::git::model::DiffKind;
        let mut file = rust_file("f.rs", PIECE_UNITS * 4);
        let DiffKind::Text(hunks) = &mut file.kind else {
            unreachable!("it is text")
        };
        let text = &mut hunks[0].lines[PIECE_UNITS * 2 + 10].text;
        text.push_str(crate::ui::syntax::FAILS);
        let view = Arc::new(GitView::new(GitViewContent::Diff(DiffModel {
            files: vec![file],
            truncated: false,
        })));
        let mut pager = PagerView::new_plain("a view", Vec::<String>::new());
        let mut laid = view.lay_out(a_look(), &BuildProgress::default()).unwrap();
        colouring::show_laid(&mut pager, &mut laid);
        let plain = pager.lines.clone();
        let (cooking, wake): (_, PaneWake) = (Cooking::default(), Arc::new(|| {}));
        let mut run = Run::start(&view, a_look(), Some(laid), 0, &cooking, &wake);
        until("the run to end", || run.drain(&mut pager, false).1);
        let off = pager.lines.iter().zip(&plain).position(|(a, b)| a != b);
        assert_eq!(off, None, "the first row left in colour");
    }

    /// A run that is over is let go, and a resize or `f` that would lay the
    /// view out as it is starts none.
    #[test]
    fn a_view_at_rest_has_no_run_and_the_same_look_starts_none() {
        let mut ctx = RenderCtx {
            theme: crate::ui::theme::Theme::default(),
            full_width: false,
            cols: 80,
            outline: crate::ui::pager::panel::Look::default(),
            tab_width: 4,
            intraline: crate::config::Intraline::default(),
            dragging: false,
        };
        let view = Arc::new(rust_files(2, 300));
        let (layout, width) = (DiffLayout::SideBySide, body_width(80));
        let mut stream = GitViewStream {
            id: 1,
            layout,
            look: colouring::look(&view.content, layout, width, &ctx),
            view,
            run: None,
            wake: Arc::new(|| {}),
            cooking: Cooking::default(),
        };
        let mut pager = PagerView::new_plain("a view", Vec::<String>::new());
        stream.start_run(None, 0);
        until("the run's workers to end", || !stream.cooking.any());
        for _ in 0..50 {
            stream.drain(&mut pager, &ctx);
        }
        assert!(pager.lines.len() >= 600, "premise: the rows landed");
        assert!(stream.run.is_none(), "it is over");

        stream.on_pager_command(PagerStreamCmd::Rerender, &mut pager, &ctx);
        assert!(stream.run.is_none(), "nothing changed");
        ctx.theme = ctx.theme.toggled();
        stream.on_pager_command(PagerStreamCmd::Rerender, &mut pager, &ctx);
        assert!(stream.run.is_some(), "another theme is another look");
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
        let look = |_: &GitView| a_look();
        assert!(matches!(
            build_payload(blame(), look, &BuildProgress::default()),
            GitViewPayload::Built(_)
        ));
        let progress = BuildProgress::default();
        progress.cancel();
        assert!(matches!(
            build_payload(blame(), look, &progress),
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
            let content = GitViewContent::Diff(DiffModel::default());
            tx.send(built_for_test(None, content)).unwrap();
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

    /// Mount `files` with rows the worker laid out `width` columns wide.
    fn mount_laid_at(app: &mut App, files: Vec<crate::git::model::FileDiff>, width: usize) {
        let ctx = app.render_ctx(false);
        let truncated = false;
        let view = GitView::new(GitViewContent::Diff(DiffModel { files, truncated }));
        let look = colouring::look(&view.content, DiffLayout::SideBySide, width, &ctx);
        let laid = view.lay_out(look, &BuildProgress::default()).unwrap();
        let title = None;
        let built = GitViewPayload::Built(Box::new(Built { title, view, laid }));
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(built).unwrap();
        app.runtime.project_mut().pending_git_view = Some(PendingGitView::for_test(1, rx));
        assert!(app.drain_pending_git_view());
    }

    fn pager(app: &mut App) -> &mut PagerView {
        app.view.project_mut().pager.as_mut().expect("a view")
    }

    /// The terminal was resized between the worker's layout and the mount: the
    /// rows are laid out anew for the width there is.
    #[test]
    fn rows_laid_out_for_another_width_are_laid_out_anew() {
        with_app(|app| {
            let split_rows = |app: &mut App| -> Vec<usize> {
                let rows = pager(app).lines.iter().map(ToString::to_string);
                let rows = rows.filter(|row| row.contains('\u{2502}'));
                rows.map(|row| crate::ui::display_width(&row)).collect()
            };
            let both = |width: usize| (width - 3) / 2 * 2 + 3;
            let width = body_width(app.view.term_size.0);
            assert_ne!(both(width), both(60), "premise: another width");
            mount_laid_at(app, vec![rust_file("f.rs", 30)], 60);
            assert!(split_rows(app).iter().all(|w| *w == both(60)));
            settle(app);
            let now = split_rows(app);
            assert!(
                now.len() > 30 && now.iter().all(|w| *w == both(width)),
                "{now:?}"
            );
        });
    }

    /// Unified has a row for each side of a changed line, side by side one for
    /// both: a place near unified's end is past the other's, which would show
    /// nothing.
    #[test]
    fn a_shorter_layout_keeps_the_scroll_within_it() {
        use crate::git::model::{DiffKind, LineOrigin};
        with_app(|app| {
            let mut file = rust_file("f.rs", 400);
            let DiffKind::Text(hunks) = &mut file.kind else {
                unreachable!("it is text")
            };
            for (i, line) in hunks[0].lines.iter_mut().enumerate().skip(1) {
                line.text = format!("line {i}");
                if i <= 200 {
                    line.origin = LineOrigin::Remove;
                }
            }
            mount_laid_at(app, vec![file], body_width(app.view.term_size.0));
            settle(app);
            let split = pager(app).lines.len();
            app.dispatch_pager_command(PagerStreamCmd::ToggleLayout);
            settle(app);
            let end = pager(app).lines.len() - 1;
            assert!(end > split, "premise: unified is longer");
            pager(app).scroll = end;
            app.dispatch_pager_command(PagerStreamCmd::ToggleLayout);
            settle(app);
            let view = pager(app);
            assert_eq!(view.lines.len(), split);
            assert!(view.scroll <= view.scroll_max(40), "{}", view.scroll);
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
                            no_newline: false,
                        },
                        DiffLine {
                            origin: LineOrigin::Add,
                            text: "new".into(),
                            no_newline: false,
                        },
                    ],
                }]),
            }],
            truncated: false,
        };
        with_app(|app| {
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(built_for_test(None, GitViewContent::Diff(content)))
                .unwrap();
            app.runtime.project_mut().pending_git_view = Some(PendingGitView::for_test(9, rx));
            assert!(app.drain_pending_git_view());
            settle(app);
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
            settle(app);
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
        with_app(|app| {
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(built_for_test(None, GitViewContent::Blame(model)))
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
            settle(app);
            assert!(
                body(app).contains("fn main() {}"),
                "blame re-renders from the cached highlight"
            );
        });
    }
}
