//! A git view's rows and their colours, laid out off the loop.
//!
//! A [`Run`] is one layout of a [`GitView`] on its way into the pager: its
//! rows, all at once and plain, then the colours piece by piece over those
//! rows, the ones on the screen first. Each run has a channel of its own, so
//! what an earlier one still sends lands nowhere. A piece has as many rows with its colours as without
//! ([`crate::ui::diff_render::pieces`]), so it moves nothing.
//!
//! Colours are found from a file's first line on, a step at a time, and kept on
//! the view: a run a new width or layout replaced leaves them to the next.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, PoisonError};

use ratatui::text::Line;

use super::loader::BuildProgress;
use super::{GitViewContent, effective_layout};
use crate::app::cooking::Cooking;
use crate::app::landing::spawn_worker;
use crate::app::pager_stream::RenderCtx;
use crate::fs::WakingSender;
use crate::pane::PaneWake;
use crate::ui::blame_render::{self, BlameColours};
use crate::ui::diff_outline::{Entries, Map};
use crate::ui::diff_render::pieces::{self, FileColours, FilePlan, Look, PIECE_UNITS};
use crate::ui::diff_render::{self, DiffLayout, DiffOpts};
use crate::ui::pager::PagerView;
use crate::ui::pager::diff::Laid as LaidDiff;
use crate::ui::pager::panel;

/// The most rows one pass of the loop puts into the view, so that a backlog, as
/// of a project that was out of view, is taken in over several.
const ROWS_PER_PASS: usize = 1_000;

/// A built diff, show or blame, and the colours found for it so far.
pub struct GitView {
    pub content: GitViewContent,
    /// By file, a blame being one; `None` before its first piece.
    colours: Vec<Mutex<Option<Colours>>>,
    /// The files and hunks of a diff or a show.
    entries: Option<Arc<Entries>>,
}

enum Colours {
    Diff(Box<FileColours>),
    Blame(Box<BlameColours>),
}

/// The rows of a view for one [`Look`], and which piece has which.
pub struct Laid {
    pub look: Look,
    files: Vec<Plan>,
    rows: VecDeque<Line<'static>>,
    /// Where a diff's files and hunks are in those, until they are shown.
    diff: Option<LaidDiff>,
}

enum Plan {
    Diff(FilePlan),
    Blame(Vec<Piece>),
}

/// A piece of a blame: its rows are its lines.
struct Piece {
    rows: Range<usize>,
    coloured: bool,
}

impl Plan {
    const fn pieces(&self) -> usize {
        match self {
            Self::Diff(plan) => plan.pieces.len(),
            Self::Blame(pieces) => pieces.len(),
        }
    }

    /// Piece `at`'s rows, and whether it was laid out in its colours.
    fn piece(&self, at: usize) -> (Range<usize>, bool) {
        match self {
            Self::Diff(plan) => (plan.pieces[at].rows.clone(), plan.pieces[at].coloured),
            Self::Blame(pieces) => (pieces[at].rows.clone(), pieces[at].coloured),
        }
    }
}

/// How the pager shows a layout. Only a blame has its line numbers: a diff's
/// rows carry their own. Side-by-side rows and a blame's gutter are as wide as
/// they are; a unified diff's long lines wrap rather than clip.
#[derive(Clone, Copy)]
struct Manner {
    line_numbers: bool,
    wrap: bool,
}

impl Laid {
    fn manner(&self) -> Manner {
        let blame = matches!(self.files[..], [Plan::Blame(_)]);
        Manner {
            line_numbers: blame,
            wrap: !blame && self.look.layout == DiffLayout::Unified,
        }
    }
}

/// What a view would be laid out for in `ctx` at `width`.
pub fn look(content: &GitViewContent, layout: DiffLayout, width: usize, ctx: &RenderCtx) -> Look {
    let layout = match content {
        GitViewContent::Blame(_) => DiffLayout::Unified,
        _ => effective_layout(layout, width),
    };
    Look {
        theme: ctx.theme.clone(),
        layout,
        // The other layouts are the same at every width.
        width: match layout {
            DiffLayout::SideBySide => width,
            DiffLayout::Unified => 0,
        },
        opts: DiffOpts {
            tab_width: ctx.tab_width,
            intraline: ctx.intraline,
        },
    }
}

// A file's colours stay locked while its rows are laid out from them.
#[allow(clippy::significant_drop_tightening)]
impl GitView {
    pub fn new(content: GitViewContent) -> Self {
        let model = match &content {
            GitViewContent::Diff(model) => Some(model),
            GitViewContent::Show(show) => Some(&show.1),
            GitViewContent::Blame(_) => None,
        };
        let files = model.map_or(1, |model| model.files.len());
        let entries = model.map(|model| Arc::new(Entries::of(model)));
        Self {
            content,
            entries,
            colours: std::iter::repeat_with(Mutex::default).take(files).collect(),
        }
    }

    /// The columns the outline takes beside the view in a pager `room` wide.
    pub fn beside(&self, outline: panel::Look, room: u16) -> u16 {
        let entries = self.entries.as_ref();
        let lists = entries.is_some_and(|entries| entries.are_worth_a_list());
        let width = outline.width(room).filter(|_| lists);
        width.unwrap_or(0)
    }

    /// Lay the whole view out for `look`, plain but for the pieces whose
    /// colours are all known. Each file counts in `progress`; `None` once that
    /// is cancelled.
    pub fn lay_out(&self, look: Look, progress: &BuildProgress) -> Option<Laid> {
        progress.begin_laying_out(self.colours.len());
        let mut rows = Vec::new();
        let files = match &self.content {
            GitViewContent::Diff(model) => self.lay_out_diff(model, &look, progress, &mut rows)?,
            GitViewContent::Show(show) => {
                rows = diff_render::commit_header(&show.0, &look.theme);
                self.lay_out_diff(&show.1, &look, progress, &mut rows)?
            }
            GitViewContent::Blame(model) => {
                let mut pieces = Vec::new();
                let known = self.colours_of(0);
                for from in (0..model.lines.len()).step_by(PIECE_UNITS) {
                    if progress.cancelled() {
                        return None;
                    }
                    let piece = from..model.lines.len().min(from + PIECE_UNITS);
                    let known = match known.as_ref() {
                        Some(Colours::Blame(c)) if c.reach(piece.end) => Some(&**c),
                        _ => None,
                    };
                    rows.extend(blame_render::blame_rows(
                        model,
                        piece.clone(),
                        known,
                        &look.theme,
                    ));
                    pieces.push(Piece {
                        rows: piece,
                        coloured: known.is_some(),
                    });
                }
                rows.extend(blame_render::blame_note(model, &look.theme));
                vec![Plan::Blame(pieces)]
            }
        };
        let diff = self.entries.as_ref().map(|entries| LaidDiff {
            entries: Arc::clone(entries),
            map: Map::of(files.iter().filter_map(|plan| match plan {
                Plan::Diff(plan) => Some(plan),
                Plan::Blame(_) => None,
            })),
            marker: look.theme.diff_meta_style(),
        });
        Some(Laid {
            look,
            files,
            rows: rows.into(),
            diff,
        })
    }

    fn lay_out_diff(
        &self,
        model: &crate::git::model::DiffModel,
        look: &Look,
        progress: &BuildProgress,
        rows: &mut Vec<Line<'static>>,
    ) -> Option<Vec<Plan>> {
        let plans = diff_render::lay_out_diff(model, &look.theme, rows, |i, file, rows| {
            let mut known = self.colours_of(i);
            let known = match known.as_mut() {
                Some(Colours::Diff(c)) => {
                    c.at(look.opts.intraline);
                    Some(&**c)
                }
                _ => None,
            };
            let plan = pieces::lay_out_file(file, known, look, || progress.cancelled(), rows)?;
            progress.laid_out_one();
            Some(plan)
        })?;
        Some(plans.into_iter().map(Plan::Diff).collect())
    }

    fn colours_of(&self, file: usize) -> std::sync::MutexGuard<'_, Option<Colours>> {
        let colours = &self.colours[file];
        colours.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The rows of `file`'s piece `at` in their colours. `None` when syntect
    /// failed on the way, which leaves the file's earlier pieces to be laid
    /// out again, or once `stopped`.
    fn colour(
        &self,
        laid: &Laid,
        file: usize,
        at: usize,
        stopped: &dyn Fn() -> bool,
    ) -> Option<Vec<Line<'static>>> {
        let mut colours = self.colours_of(file);
        let look = &laid.look;
        let model = match &self.content {
            GitViewContent::Diff(model) => model,
            GitViewContent::Show(show) => &show.1,
            GitViewContent::Blame(model) => {
                let colours = colours
                    .get_or_insert_with(|| Colours::Blame(Box::new(BlameColours::new(model))));
                let (Colours::Blame(colours), Plan::Blame(pieces)) = (colours, &laid.files[file])
                else {
                    unreachable!("a blame's colours and plan are a blame's")
                };
                let rows = pieces[at].rows.clone();
                return colours
                    .advance(model, rows.end, stopped)
                    .then(|| blame_render::blame_rows(model, rows, Some(&**colours), &look.theme));
            }
        };
        let diff = &model.files[file];
        let intraline = look.opts.intraline;
        let colours = colours
            .get_or_insert_with(|| Colours::Diff(Box::new(FileColours::new(diff, intraline))));
        let (Colours::Diff(colours), Plan::Diff(plan)) = (colours, &laid.files[file]) else {
            unreachable!("a diff's colours and plans are a diff's")
        };
        colours.at(intraline);
        pieces::colour_piece(diff, plan, at, colours, look, stopped)
    }
}

/// Which piece is coloured next, among workers that take one each.
struct Queue {
    files: Vec<Queued>,
}

struct Queued {
    pieces: usize,
    /// The row after its last piece.
    end: usize,
    /// Its first piece yet to be coloured: they go in order.
    next: usize,
    /// A worker has it.
    taken: bool,
}

impl Queue {
    fn new(laid: &Laid) -> Self {
        let files = laid.files.iter().map(|plan| {
            let pieces = plan.pieces();
            Queued {
                pieces,
                end: pieces.checked_sub(1).map_or(0, |at| plan.piece(at).0.end),
                next: (0..pieces).take_while(|&at| plan.piece(at).1).count(),
                taken: false,
            }
        });
        Self {
            files: files.collect(),
        }
    }

    /// Take the next piece of the file nearest to the row `shown` at the top of
    /// the screen: the file there, then those below it, then those above.
    fn take(&mut self, shown: usize) -> Option<(usize, usize)> {
        let waiting = |&at: &usize| !self.files[at].taken && self.files[at].left();
        let files = || (0..self.files.len()).filter(waiting);
        let file = files()
            .find(|&at| self.files[at].end > shown)
            .or_else(|| files().next_back())?;
        self.files[file].taken = true;
        Some((file, self.files[file].next))
    }

    /// Give back `file`, whose next piece is now `next`.
    fn give_back(&mut self, file: usize, next: usize) {
        self.files[file].taken = false;
        self.files[file].next = next;
    }

    /// How many files have pieces to colour.
    fn waiting(&self) -> usize {
        self.files.iter().filter(|f| f.left()).count()
    }
}

impl Queued {
    const fn left(&self) -> bool {
        self.next < self.pieces
    }
}

enum Landed {
    /// All the view's rows, and where a diff's files are in them.
    Rows(Manner, Option<LaidDiff>, VecDeque<Line<'static>>),
    /// The rows from `at` on, in their colours.
    Piece { at: usize, rows: Vec<Line<'static>> },
    /// The worker is through, or was stopped.
    Done,
    /// The worker panicked, or could not be started.
    Failed(String),
}

/// A layout on its way into the pager.
pub struct Run {
    landed: Receiver<Landed>,
    /// What landed and has yet to go into the view.
    backlog: VecDeque<Landed>,
    progress: Arc<BuildProgress>,
    /// The row at the top of the screen, folds aside, as of the last pass.
    shown: Arc<AtomicUsize>,
    wake: PaneWake,
}

impl Run {
    /// Lay `view` out for `look` and colour it, on workers of its own. `laid`
    /// is the layout the pager shows already, when that is one for `look`.
    pub fn start(
        view: &Arc<GitView>,
        look: Look,
        laid: Option<Laid>,
        shown: usize,
        cooking: &Cooking,
        wake: &PaneWake,
    ) -> Self {
        let (tx, landed) = mpsc::channel();
        let progress = Arc::new(BuildProgress::default());
        let shown = Arc::new(AtomicUsize::new(shown));
        let parts = WakingSender::new(tx.clone(), Arc::clone(wake));
        let guard = cooking.start();
        let work = {
            let view = Arc::clone(view);
            let (progress, shown) = (Arc::clone(&progress), Arc::clone(&shown));
            move || {
                let _cooking = guard;
                let laid = laid.or_else(|| {
                    let mut laid = view.lay_out(look, &progress)?;
                    let rows = std::mem::take(&mut laid.rows);
                    let landed = Landed::Rows(laid.manner(), laid.diff.take(), rows);
                    parts.send(landed).ok()?;
                    Some(laid)
                });
                if let Some(laid) = laid {
                    colour(&view, &laid, &progress, &shown, &parts);
                }
                Landed::Done
            }
        };
        let done = WakingSender::new(tx, Arc::clone(wake));
        spawn_worker(done, work, Landed::Failed);
        Self {
            landed,
            backlog: VecDeque::new(),
            progress,
            shown,
            wake: Arc::clone(wake),
        }
    }

    /// Put what landed into `view`. Whether that shows, and whether the run is
    /// over. New rows wait while the user marks some of those there (with the
    /// mouse if `dragging`), since a selection goes by its rows' places: the
    /// key or the button that ends it is followed by the next drain.
    pub fn drain(&mut self, view: &mut PagerView, dragging: bool) -> (bool, bool) {
        self.shown.store(view.line_on_top(), Ordering::Relaxed);
        self.backlog.extend(self.landed.try_iter());
        let (mut changed, mut room) = (false, ROWS_PER_PASS);
        while let Some(landed) = self.backlog.pop_front() {
            match landed {
                rows @ Landed::Rows(..) if view.is_marking(dragging) => {
                    self.backlog.push_front(rows);
                    break;
                }
                Landed::Rows(manner, diff, rows) => {
                    // A drag that is over, whose rows are gone.
                    view.cancel_visual();
                    show(view, manner, diff, rows);
                    changed = true;
                }
                Landed::Piece { at, rows } => {
                    room = room.saturating_sub(rows.len());
                    changed |= view.put_diff_rows(at, rows);
                }
                Landed::Done => return (changed, true),
                Landed::Failed(why) => {
                    crate::spyc_debug!("git view: its layout stopped: {why}");
                    return (changed, true);
                }
            }
            if room == 0 && !self.backlog.is_empty() {
                (self.wake)();
                break;
            }
        }
        (changed, false)
    }
}

impl Drop for Run {
    /// A view closed, or laid out anew: the workers stop at their next line.
    fn drop(&mut self) {
        self.progress.cancel();
        let landed = std::mem::replace(&mut self.landed, mpsc::channel().1);
        drop_off_loop((landed, std::mem::take(&mut self.backlog)));
    }
}

/// Show `laid` in `view`, taking its rows.
pub fn show_laid(view: &mut PagerView, laid: &mut Laid) {
    let rows = std::mem::take(&mut laid.rows);
    show(view, laid.manner(), laid.diff.take(), rows);
}

fn show(
    view: &mut PagerView,
    manner: Manner,
    diff: Option<LaidDiff>,
    rows: VecDeque<Line<'static>>,
) {
    view.show_line_numbers = manner.line_numbers;
    drop_off_loop(view.show_rows(diff, rows, manner.wrap));
}

/// Free `value` on a thread of its own: a large view's rows and model take the
/// loop longer to free than a frame to draw.
pub fn drop_off_loop<T: Send + 'static>(value: T) {
    // With no thread to be had it is freed here.
    let _ = std::thread::Builder::new().spawn(move || drop(value));
}

/// How many workers colour `files` files: half of the cores at most. The loop
/// shares the cores with them, and with only one left it still waited up to
/// 30 ms for its turn, a key pressed meanwhile with it.
fn workers(files: usize) -> usize {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    (cores / 2).max(1).min(files)
}

/// Colour what `laid` left plain, on several cores, until it is done or stopped.
fn colour(
    view: &GitView,
    laid: &Laid,
    progress: &BuildProgress,
    shown: &AtomicUsize,
    parts: &WakingSender<Landed>,
) {
    let queue = Queue::new(laid);
    let workers = workers(queue.waiting());
    let queue = Mutex::new(queue);
    let locked = || queue.lock().unwrap_or_else(PoisonError::into_inner);
    let work = || {
        while !progress.cancelled() {
            let taken = locked().take(shown.load(Ordering::Relaxed));
            // The worker that has a file takes its next piece too.
            let Some((file, at)) = taken else { break };
            let next = match view.colour(laid, file, at, &|| progress.cancelled()) {
                Some(rows) => {
                    let at_row = laid.files[file].piece(at).0.start;
                    if parts.send(Landed::Piece { at: at_row, rows }).is_err() {
                        break;
                    }
                    at + 1
                }
                None => 0,
            };
            locked().give_back(file, next);
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..workers {
            // One that can't be started leaves its share to the others.
            let _ = std::thread::Builder::new().spawn_scoped(scope, work);
        }
        if workers > 0 {
            work();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(files: &[(usize, usize)]) -> Queue {
        let queued = |&(pieces, end)| Queued {
            pieces,
            end,
            next: 0,
            taken: false,
        };
        Queue {
            files: files.iter().map(queued).collect(),
        }
    }

    /// What a view leaves behind is freed on another thread than the loop's.
    #[test]
    fn a_views_leavings_are_freed_off_the_loop() {
        use std::thread::ThreadId;
        struct Told(mpsc::Sender<ThreadId>);
        impl Drop for Told {
            fn drop(&mut self) {
                let _ = self.0.send(std::thread::current().id());
            }
        }
        let (tx, freed_on) = mpsc::channel();
        drop_off_loop(Told(tx));
        assert_ne!(freed_on.recv().unwrap(), std::thread::current().id());
    }

    /// The file on the screen goes first, whichever that is by the time a
    /// worker is free, then those below it, then the nearest above.
    #[test]
    fn the_shown_file_is_coloured_first() {
        let mut queue = queue(&[(2, 100), (1, 200), (3, 300), (1, 400)]);
        assert_eq!(queue.take(210), Some((2, 0)));
        assert_eq!(queue.take(210), Some((3, 0)), "another has the one shown");
        queue.give_back(2, 1);
        assert_eq!(queue.take(210), Some((2, 1)));
        queue.give_back(2, 2);
        assert_eq!(queue.take(0), Some((0, 0)), "they went to the top");
        queue.give_back(3, 1);
        assert_eq!(queue.take(350), Some((2, 2)), "all above: the nearest");
        assert_eq!(queue.take(350), Some((1, 0)));
        assert_eq!(queue.take(350), None, "the rest are taken or done");
        queue.give_back(0, 1);
        assert_eq!(queue.waiting(), 3);
    }
}
