//! Back/forward stack of recently-closed pager views, for
//! `:bprev`/`:bnext` (and the `[b`/`]b` pager chord). Works like a
//! browser history stack.
//!
//! The closed views of every project together hold no more than [`Room::all`]
//! bytes. Each pass of the loop counts those that came or grew
//! ([`App::settle_closed_views`]), so a view may go in from anywhere. Past the
//! limit the one closed longest ago lets go of its text: a file's keeps its row
//! and is read again when that is shown (`pager_handler::closed`), and one that
//! can't be read again goes only when no file's is left to go, and says so.
//!
//! `pop_back()` is here so the field can stay private.

use super::App;
use super::view_state::ViewState;
use crate::ui::pager::PagerView;

const MAX_PAGER_HISTORY: usize = 10;

/// What closed views may hold.
#[derive(Clone, Copy)]
pub(in crate::app) struct Room {
    /// The bytes they hold together.
    pub all: usize,
    /// A view that holds no more than this is kept: ten of them are no matter,
    /// and one large file closed after them shouldn't cost them all.
    pub small: usize,
}

impl Room {
    /// Room for ten files of a few thousand lines in colour, or for a log of
    /// some 60 MB.
    const ALL: Self = Self {
        all: 128 * 1024 * 1024,
        small: 1024 * 1024,
    };

    #[cfg_attr(
        not(test),
        expect(clippy::missing_const_for_fn, reason = "a test's isn't")
    )]
    fn current() -> Self {
        #[cfg(test)]
        if let Some(room) = TEST_ROOM.get() {
            return room;
        }
        Self::ALL
    }
}

#[cfg(test)]
thread_local! {
    static TEST_ROOM: std::cell::Cell<Option<Room>> = const { std::cell::Cell::new(None) };
}

/// Run `body` with other `room` for closed views, so that a test needs no large
/// ones.
#[cfg(test)]
pub(in crate::app) fn with_room<T>(room: Room, body: impl FnOnce() -> T) -> T {
    let before = TEST_ROOM.replace(Some(room));
    let done = body();
    TEST_ROOM.set(before);
    done
}

/// A closed view, and what it held when it was last counted.
struct Closed {
    view: PagerView,
    held: Option<Held>,
}

#[derive(Clone, Copy)]
struct Held {
    bytes: usize,
    /// How many views were closed before it.
    order: u64,
    /// The lines it had, if they were still coming.
    lines: Option<usize>,
}

impl Closed {
    const fn new(mut view: PagerView) -> Self {
        // Its stream is another view's from here on.
        view.diff_kept = view.has_diff();
        Self { view, held: None }
    }

    /// Whether more may come into it: from a worker, or a capture's program.
    const fn is_filling(&self) -> bool {
        self.view.loading.is_some() || self.view.output.is_some()
    }

    /// Whether it has to be counted, now or again. One still filling is once it
    /// has half as many lines again, so that counting it costs no more than its
    /// lines a few times over, and once it is full.
    fn is_uncounted(&self) -> bool {
        self.held.is_none_or(|held| {
            held.lines.is_some_and(|lines| {
                !self.is_filling() || self.view.line_count() > lines + lines / 2
            })
        })
    }

    fn count(&mut self, next: &mut u64) {
        let order = self.held.map_or(*next, |held| held.order);
        *next = (*next).max(order + 1);
        let lines = self.is_filling().then_some(self.view.line_count());
        self.held = Some(Held {
            bytes: self.view.held(),
            order,
            lines,
        });
    }

    fn weight(&self) -> Weight {
        let held = self.held;
        Weight {
            bytes: held.map_or(0, |held| held.bytes),
            order: held.map_or(0, |held| held.order),
            again: self.view.can_be_read_again(),
        }
    }
}

/// A closed view, for [`to_let_go`].
#[derive(Debug, Clone, Copy)]
struct Weight {
    bytes: usize,
    order: u64,
    /// It can be read again.
    again: bool,
}

/// Which of `views` let go of their text for the rest to fit in `room`: those
/// that can be read again first, the one closed longest ago before the others.
fn to_let_go(views: &[Weight], room: Room) -> Vec<usize> {
    let mut held: usize = views.iter().map(|view| view.bytes).sum();
    let mut large: Vec<_> = (0..views.len())
        .filter(|&i| views[i].bytes > room.small)
        .collect();
    large.sort_by_key(|&i| (!views[i].again, views[i].order));
    large.retain(|&i| {
        let goes = held > room.all;
        if goes {
            held -= views[i].bytes;
        }
        goes
    });
    large
}

impl ViewState {
    /// Let go of the text of closed views past their limit. Gives what they
    /// held, to be dropped.
    fn let_closed_views_go(&mut self) -> Vec<PagerView> {
        let histories = self.projects.values_mut().map(|p| &mut p.pager_history);
        let mut closed: Vec<_> = histories
            .flat_map(|h| h.back.iter_mut().chain(h.forward.iter_mut().rev()))
            .collect();
        let mut uncounted = false;
        for view in &mut closed {
            if view.is_uncounted() {
                view.count(&mut self.next_closed);
                uncounted = true;
            }
        }
        if !uncounted {
            return Vec::new();
        }
        let weights: Vec<_> = closed.iter().map(|view| view.weight()).collect();
        let gone = to_let_go(&weights, Room::current()).into_iter().map(|i| {
            let text = closed[i].view.let_go();
            closed[i].count(&mut self.next_closed);
            text
        });
        gone.collect()
    }
}

impl App {
    /// Keep the closed views within their limit. What they let go of is dropped
    /// off the loop, as each line is an allocation or two of its own.
    pub(super) fn settle_closed_views(&mut self) {
        let mut gone = self.view.let_closed_views_go();
        gone.append(&mut self.view.texts_let_go);
        if !gone.is_empty() {
            // Refused a thread, it drops them here.
            let thread = crate::threads::refusable(std::thread::Builder::new());
            let _ = thread.spawn(move || drop(gone));
        }
    }
}

pub struct PagerHistory {
    back: Vec<Closed>,
    forward: Vec<Closed>,
}

impl PagerHistory {
    pub const fn new() -> Self {
        Self {
            back: Vec::new(),
            forward: Vec::new(),
        }
    }

    /// Save a closed pager view. Skips views flagged `no_history`
    /// (e.g. the help overlay) so accidentally hitting `[b` doesn't
    /// surface stale chrome. Clears the forward stack.
    pub fn push(&mut self, view: PagerView) {
        if view.no_history {
            return;
        }
        self.back.push(Closed::new(view));
        self.forward.clear();
        if self.back.len() > MAX_PAGER_HISTORY {
            self.back.remove(0);
        }
    }

    /// Pop the most-recent back entry directly (no forward-stack dance)
    /// — for callers that already own the current view and just want
    /// the previous buffer. Was an inline `pager_history.back.pop()`
    /// before the extraction.
    pub fn pop_back(&mut self) -> Option<PagerView> {
        self.back.pop().map(|closed| closed.view)
    }

    /// Go back. On success returns the prior view and tucks `current`
    /// onto the forward stack. On failure (back stack empty) hands
    /// `current` back unchanged so the caller can keep it on screen --
    /// hitting `[b` at the start of history shouldn't close the pager.
    /// PagerView is ~232B so clippy flags the Err variant size; the
    /// alternative (Box on Err only) buys nothing on an in-process,
    /// cold-path call.
    #[allow(clippy::result_large_err)]
    pub fn go_back(&mut self, current: PagerView) -> Result<PagerView, PagerView> {
        match self.back.pop() {
            Some(prev) => {
                self.forward.push(Closed::new(current));
                Ok(prev.view)
            }
            None => Err(current),
        }
    }

    /// Go forward. Same edge semantics as `go_back`.
    #[allow(clippy::result_large_err)]
    pub fn go_forward(&mut self, current: PagerView) -> Result<PagerView, PagerView> {
        match self.forward.pop() {
            Some(next) => {
                self.back.push(Closed::new(current));
                Ok(next.view)
            }
            None => Err(current),
        }
    }

    /// Drop every picker's pager ([`PagerView::picker`]) from both stacks.
    pub fn drop_pickers(&mut self) {
        self.back.retain(|closed| closed.view.picker.is_none());
        self.forward.retain(|closed| closed.view.picker.is_none());
    }

    /// Every view kept, to be changed where it is.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut PagerView> {
        let closed = self.back.iter_mut().chain(&mut self.forward);
        closed.map(|closed| &mut closed.view)
    }

    pub const fn back_len(&self) -> usize {
        self.back.len()
    }

    pub const fn forward_len(&self) -> usize {
        self.forward.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Room = Room { all: 100, small: 9 };

    fn views(of: &[(usize, bool)]) -> Vec<Weight> {
        let views = of.iter().enumerate();
        let view = |(i, &(bytes, again))| Weight {
            bytes,
            order: i as u64,
            again,
        };
        views.map(view).collect()
    }

    /// The oldest file goes first and no more than needed, what can't be read
    /// again after every file, and a small view never.
    #[test]
    fn the_oldest_file_goes_first_and_a_small_view_never() {
        for (of, gone) in [
            (&[(50, true), (50, true)][..], &[][..]),
            (&[(50, true), (50, true), (1, true)], &[0]),
            (&[(9, true), (50, true), (50, true)], &[1]),
            (&[(60, false), (50, true), (30, true)], &[1]),
            (&[(60, false), (50, true), (90, false)], &[1, 0]),
            (&[(300, true)], &[0]),
            (&[(300, false)], &[0]),
        ] {
            assert_eq!(to_let_go(&views(of), ROOM), gone, "{of:?}");
        }
        let mut newest_first = views(&[(60, true), (60, true)]);
        newest_first[0].order = 7;
        assert_eq!(to_let_go(&newest_first, ROOM), [1]);
    }
}
