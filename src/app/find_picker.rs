//! `F` project-wide fuzzy filename picker. The walk runs in a worker
//! thread streaming batches of paths through `walk_rx`; the picker is
//! interactive immediately and the candidate list grows live as the
//! walker progresses. A keystroke ranks every candidate so far and a
//! fresh batch only its own (cheap: ~1us per candidate).
//!
//! Fields are `pub` (built via a struct literal). The `F` open / render /
//! key-handler `impl App` methods live here too (`pub`, called from `actions` /
//! `key_dispatch` / the run loop).
//!
//! Key handling splits the `route.rs` / `focus.rs` way: the pure
//! [`decide_find_picker_key`] maps a `Copy` snapshot + key to a
//! [`FindPickerAction`], and `handle_find_picker_key` only applies it. Every
//! bound (list ends, empty query, the CONTROL/ALT chord guard) is decided in
//! the pure half, so the key matrix is table-testable without a live walk.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::ui::pager;

use super::App;
use super::state::folder::{Seek, Want};

mod far;
use far::FarFind;

/// The picker state [`decide_find_picker_key`] reads. `Copy` so tests construct
/// one inline.
#[derive(Debug, Clone, Copy)]
struct FindPickerSnapshot {
    /// Cursor index into the ranked results.
    selected: usize,
    /// How many results the current query matched.
    filtered_len: usize,
    /// Whether the query buffer has anything left to delete.
    query_is_empty: bool,
    /// Another host may still say more names.
    awaits_host: bool,
}

/// What a key does to the open `F` picker. Each variant is a complete
/// instruction — the bounds live in [`decide_find_picker_key`], so the applier
/// never re-guards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FindPickerAction {
    /// Swallow it; the picker owns every key while open.
    Ignore,
    /// `Esc`, or `Enter` with nothing to accept and no host still looking — close
    /// without navigating.
    Close,
    /// `Enter` on a result — close, then land on the selected path.
    Accept,
    MoveUp,
    MoveDown,
    /// `Backspace` against a non-empty query.
    Backspace,
    /// A printable char — append to the query and re-rank.
    Insert(char),
}

/// Decide what a key does to the `F` picker. **Pure** (the `route.rs` /
/// `focus.rs` template), so every branch is unit-testable without a live walk.
///
/// Takes the whole [`KeyEvent`]: the printable-char arm has to read modifiers
/// so a `^n` / `⌥f` doesn't get typed into the query as an `n` / `f`.
const fn decide_find_picker_key(snap: FindPickerSnapshot, key: KeyEvent) -> FindPickerAction {
    match key.code {
        // `Enter` navigates only when the cursor is over a real result; against
        // an empty result set it merely dismisses, exactly like `Esc`.
        KeyCode::Enter if snap.selected < snap.filtered_len => FindPickerAction::Accept,
        // A host's first names take a while, and a name is typed sooner.
        KeyCode::Enter if snap.awaits_host => FindPickerAction::Ignore,
        KeyCode::Esc | KeyCode::Enter => FindPickerAction::Close,
        KeyCode::Up if snap.selected > 0 => FindPickerAction::MoveUp,
        KeyCode::Down if snap.selected + 1 < snap.filtered_len => FindPickerAction::MoveDown,
        KeyCode::Backspace if !snap.query_is_empty => FindPickerAction::Backspace,
        KeyCode::Char(c)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            FindPickerAction::Insert(c)
        }
        _ => FindPickerAction::Ignore,
    }
}

pub struct FindPicker {
    /// Repo-relative paths accumulated from the walk so far.
    /// Append-only during the walk; never modified by the user.
    pub candidates: Vec<PathBuf>,
    /// Absolute root the walk started from. Used to construct the
    /// final absolute path on Enter.
    pub root: PathBuf,
    /// User's current input.
    pub query: String,
    /// Current ranked subset (paths only; scores discarded after
    /// sort). Re-built on keystroke or new-batch arrival.
    pub filtered: Vec<PathBuf>,
    /// Index into `filtered`. 0 when query just changed; arrows
    /// move it within `[0, filtered.len())`.
    pub selected: usize,
    /// Cap on rendered results so a 100K-file repo doesn't blow up
    /// the pager Line vec on first paint.
    pub limit: usize,
    /// Receiver for streaming candidate batches from the walker
    /// thread. Set to `None` once the walk completes (channel
    /// disconnects when the worker drops its sender).
    pub walk_rx: Option<std::sync::mpsc::Receiver<Vec<PathBuf>>>,
    /// True once the walker thread has finished. Drives the title
    /// suffix ("scanning..." vs final count).
    pub walk_complete: bool,
    /// The folders that aren't on this Mac, and so weren't gone into.
    pub passed: crate::fs::Tally,
    /// The host the names come from, for a list on one.
    pub there: Option<FarFind>,
    /// The ranking `filtered` is made from, kept so that a batch costs its own
    /// candidates and not every one before it.
    pub top: crate::fs::finder::TopK,
}

impl FindPicker {
    fn new(root: PathBuf, passed: crate::fs::Tally, there: Option<FarFind>) -> Self {
        Self {
            candidates: Vec::new(),
            root,
            query: String::new(),
            filtered: Vec::new(),
            selected: 0,
            limit: 200,
            walk_rx: None,
            walk_complete: false,
            passed,
            there,
            top: crate::fs::finder::TopK::default(),
        }
    }

    /// Re-rank `candidates` against the current `query` and store in
    /// `filtered`, keeping the cursor on the same path if it survives the
    /// re-rank. The walker streams candidates in batches and re-ranks on
    /// each; resetting `selected` to 0 every batch would yank the cursor back
    /// to the top under the user, so a batch arriving just before Enter would
    /// open the wrong file. On a query change the previously selected path
    /// usually isn't in the new results, so it falls back to 0. Returns whether
    /// `filtered` changed.
    pub fn refilter(&mut self) -> bool {
        if !self.top.rank(&self.candidates, &self.query, self.limit) {
            return false;
        }
        let prev = self.filtered.get(self.selected).cloned();
        self.filtered = self.top.paths(&self.candidates);
        self.selected = prev
            .and_then(|p| self.filtered.iter().position(|q| *q == p))
            .unwrap_or(0);
        true
    }

    fn title(&self) -> String {
        let total = self.candidates.len();
        let shown = self.filtered.len();
        let pos = if shown == 0 { 0 } else { self.selected + 1 };
        let scan_suffix = if self.walk_complete {
            ""
        } else {
            " — scanning…"
        };
        let far = self.there.as_ref();
        let whose = far.map_or_default(FarFind::whose);
        let missing = self.passed.so_far().words();
        let missing = missing.or_else(|| far?.words());
        let missing = missing.map_or_default(|words| format!(" — {words}"));
        format!(
            "find{whose} — \"{}\" — {pos}/{shown} of {total}{scan_suffix}{missing}",
            self.query
        )
    }

    fn rows(&self) -> Vec<String> {
        let rows = self.filtered.iter();
        if self.there.is_some() {
            return rows.map(|p| far::row(p)).collect();
        }
        rows.map(|p| p.to_string_lossy().into_owned()).collect()
    }

    /// Put the title, count and cursor on `view`, the cursor's row in sight.
    fn mark(&self, view: &mut pager::PagerView) {
        view.title = self.title();
        view.picker_cursor = (!self.filtered.is_empty()).then_some(self.selected);
        // While the walker is still streaming, suppress [EOF] /
        // tilde markers since the candidate list is still growing.
        view.streaming = !self.walk_complete;
        view.picker_move(0, view.last_viewport_h.get());
    }

    /// Drain any batches that have arrived since the last tick.
    /// Returns true when new candidates were appended OR when the
    /// walk completed (caller should re-render either way: title
    /// changes from "scanning..." to a final count).
    pub fn drain_walk(&mut self) -> bool {
        let Some(rx) = self.walk_rx.as_ref() else {
            return false;
        };
        let mut got_any = false;
        loop {
            match rx.try_recv() {
                Ok(batch) => {
                    self.candidates.extend(batch);
                    got_any = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.walk_rx = None;
                    self.walk_complete = true;
                    if let Some(far) = &mut self.there {
                        far.settle();
                    }
                    got_any = true;
                    break;
                }
            }
        }
        got_any
    }
}

impl App {
    /// Open the F-finder. Spawns the walker on a worker thread so
    /// the picker is interactive immediately (typing filters the
    /// already-arrived candidates while the walker keeps streaming
    /// in the background). Closing the picker drops the receiver,
    /// which makes the walker exit on its next `tx.send`. In a list on another
    /// host the names are that host's.
    pub fn open_find_picker(&mut self) {
        if let Some((host, folder)) = self.state.far_folder() {
            self.open_far_finder(host, folder);
            return;
        }
        let root = self.state.tool_root(self.state.focused_side());
        let walk_root = root.clone();
        let passed = crate::fs::Tally::default();
        let passed_by = passed.clone();
        self.start_finder(FindPicker::new(root, passed, None), move |tx| {
            let git = crate::fs::GitFolders::Searched;
            crate::fs::finder::walk_streaming(&walk_root, tx, git, &passed_by);
        });
    }

    /// Show `picker` and run `look`, which finds its names, on a worker.
    fn start_finder(
        &mut self,
        mut picker: FindPicker,
        look: impl FnOnce(crate::fs::WakingSender<Vec<PathBuf>>) + Send + 'static,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        // Wake the loop on each candidate batch (via WakingSender) and once
        // more after the walk returns — that final wake drives the last
        // drain_walk, which sees the rx disconnect and flips `walk_complete`
        // (title → final count).
        let wake = self.make_find_wake();
        let final_wake = std::sync::Arc::clone(&wake);
        let tx = crate::fs::WakingSender::new(tx, wake);
        let cooking = self.start_cooking();
        let thread = crate::threads::refusable(std::thread::Builder::new());
        let started = thread.spawn(move || {
            look(tx);
            drop(cooking);
            final_wake();
        });
        if let Err(e) = started {
            let why = crate::threads::refused(&e);
            self.state.flash_error(format!("find: {why}"));
            return;
        }
        picker.walk_rx = Some(rx);
        picker.refilter();
        self.runtime.find_picker = Some(picker);
        self.render_find_picker();
        self.view.needs_full_repaint = true;
    }

    /// Take in the batches the walker has sent, and show them. Returns whether
    /// one came or the walk ended.
    pub(super) fn drain_find_picker(&mut self) -> bool {
        let Some(picker) = self.runtime.find_picker.as_mut() else {
            return false;
        };
        if !picker.drain_walk() {
            return false;
        }
        // With no name to choose there is only the reason to show.
        let failed = picker.there.as_ref().and_then(FarFind::failed);
        if let Some(why) = failed.filter(|_| picker.candidates.is_empty()) {
            let why = format!("find: {why}");
            if self.finder_is_in_front() {
                self.close_find_picker();
            } else {
                self.runtime.find_picker = None;
            }
            self.state.flash_error(why);
            return true;
        }
        let new_rows = picker.refilter();
        self.update_find_picker(new_rows);
        true
    }

    /// Whether the shared slot holds the picker's own pager, and none that landed
    /// over it.
    fn finder_is_in_front(&self) -> bool {
        let pager = self.view.project().pager.as_ref();
        pager.is_some_and(|view| view.picker == Some(pager::PickerKind::Finder))
    }

    /// Show the picker's cursor and count, and its rows if they are new, on the
    /// pager it already has: the view stays where it is scrolled to. A pager
    /// that landed over it (a long list's, say) is not written on: the finder has
    /// the keys, so its own goes in front again.
    fn update_find_picker(&mut self, new_rows: bool) {
        let kind = Some(pager::PickerKind::Finder);
        let pager = self.view.project_mut().pager.as_mut();
        let own = pager.filter(|view| view.picker == kind);
        let (Some(picker), Some(view)) = (self.runtime.find_picker.as_ref(), own) else {
            self.render_find_picker();
            return;
        };
        if new_rows {
            let rows = picker.rows().into_iter();
            view.lines = rows.map(crate::ui::plain_line).collect();
        }
        picker.mark(view);
    }

    /// Build the pager view from current `find_picker` state, from its first
    /// row. Called on open and after each keystroke that mutates the query.
    pub fn render_find_picker(&mut self) {
        let Some(picker) = self.runtime.find_picker.as_ref() else {
            return;
        };
        let mut view = pager::PagerView::new_plain("", picker.rows());
        view.picker = Some(pager::PickerKind::Finder);
        view.show_line_numbers = false;
        view.no_history = true;
        // Picker rows must map 1:1 to source lines so the cursor +
        // selection math stays correct -- wrap would split a long
        // path across multiple visual rows and break that.
        view.wrap = false;
        // The height is known before a frame is drawn, so the cursor's row is too.
        if let Some(shown) = self.view.project().pager.as_ref() {
            view.last_viewport_h.set(shown.last_viewport_h.get());
        }
        picker.mark(&mut view);
        self.set_pager(view);
    }

    /// Handle a key while the F-finder is open. The picker owns all input in
    /// this state — `route_input` routes here via `InputSink::FindPicker` and
    /// the caller returns unconditionally — so every key is swallowed and there
    /// is nothing to report back. Esc closes; Enter chdirs to the matched
    /// file's parent and places the cursor on it; Up/Down move selection;
    /// printable chars + Backspace edit the query and re-rank.
    pub fn handle_find_picker_key(&mut self, key: KeyEvent) {
        let Some(picker) = self.runtime.find_picker.as_ref() else {
            return;
        };
        let snap = FindPickerSnapshot {
            selected: picker.selected,
            filtered_len: picker.filtered.len(),
            query_is_empty: picker.query.is_empty(),
            awaits_host: picker.there.is_some() && !picker.walk_complete,
        };

        match decide_find_picker_key(snap, key) {
            FindPickerAction::Ignore => {}
            FindPickerAction::Close => self.close_find_picker(),
            FindPickerAction::Accept => {
                let found = |p: &FindPicker| {
                    let abs = p.root.join(p.filtered.get(p.selected)?);
                    Some((abs, p.there.is_some()))
                };
                let target = self.runtime.find_picker.as_ref().and_then(found);
                self.close_find_picker();
                match target {
                    Some((abs, true)) => self.land_on_found_there(&abs),
                    Some((abs, false)) => self.land_on_found_path(abs),
                    None => {}
                }
            }
            FindPickerAction::MoveUp => {
                if let Some(picker) = self.runtime.find_picker.as_mut() {
                    picker.selected = picker.selected.saturating_sub(1);
                }
                self.update_find_picker(false);
            }
            FindPickerAction::MoveDown => {
                if let Some(picker) = self.runtime.find_picker.as_mut() {
                    picker.selected += 1;
                }
                self.update_find_picker(false);
            }
            FindPickerAction::Backspace => {
                if let Some(picker) = self.runtime.find_picker.as_mut() {
                    picker.query.pop();
                    picker.refilter();
                }
                self.render_find_picker();
            }
            FindPickerAction::Insert(c) => {
                if let Some(picker) = self.runtime.find_picker.as_mut() {
                    picker.query.push(c);
                    picker.refilter();
                }
                self.render_find_picker();
            }
        }
    }

    /// Tear down the picker together with the pager view it renders into.
    fn close_find_picker(&mut self) {
        self.runtime.find_picker = None;
        self.clear_pager();
        self.view.needs_full_repaint = true;
    }

    /// Cursor-land on `abs`: open its folder with the cursor on the file
    /// itself, leaving the verb to the user — the same semantics as a harpoon
    /// jump.
    fn land_on_found_path(&mut self, abs: PathBuf) {
        let Some(parent) = abs.parent().map(Path::to_path_buf) else {
            return;
        };
        self.open_folder(Want {
            focus: Some(abs),
            ..Want::new(parent, Seek::Folder, "chdir")
        });
    }
}

#[cfg(test)]
mod tests {
    use super::FindPicker;
    use std::path::PathBuf;

    fn picker(candidates: &[&str]) -> FindPicker {
        FindPicker {
            candidates: candidates.iter().map(PathBuf::from).collect(),
            root: PathBuf::from("/"),
            query: String::new(),
            filtered: Vec::new(),
            selected: 0,
            limit: 200,
            walk_rx: None,
            walk_complete: false,
            passed: crate::fs::Tally::default(),
            there: None,
            top: crate::fs::finder::TopK::default(),
        }
    }

    #[test]
    fn refilter_preserves_selection_across_streaming_batches() {
        let mut p = picker(&["a.rs", "b.rs", "c.rs"]);
        p.refilter();
        // Park the cursor on the second result.
        p.selected = 1;
        let target = p.filtered[1].clone();
        // A new batch streams in (drain_walk appends, then refilters).
        p.candidates.push(PathBuf::from("d.rs"));
        p.refilter();
        // Cursor still on the same path — not yanked back to the top.
        assert_eq!(p.filtered[p.selected], target);
    }

    #[test]
    fn refilter_resets_to_top_when_selected_path_is_filtered_out() {
        let mut p = picker(&["alpha.rs", "beta.rs"]);
        p.refilter();
        p.selected = p
            .filtered
            .iter()
            .position(|x| x.ends_with("beta.rs"))
            .unwrap();
        // A query change that excludes the previously-selected path.
        p.query = "alpha".to_string();
        p.refilter();
        assert_eq!(p.selected, 0);
    }

    #[test]
    fn streaming_batches_score_each_candidate_once_and_match_full_rank() {
        let mut p = picker(&[]);
        p.query = "mod42".to_string();
        let batches = 40;
        let batch_size = 256;
        let scored = crate::fs::finder::scored_during(|| {
            for batch in 0..batches {
                let paths = (0..batch_size).map(|i| {
                    PathBuf::from(format!(
                        "src/dir_{batch:03}/module_{:05}.rs",
                        batch * batch_size + i
                    ))
                });
                p.candidates.extend(paths);
                p.refilter();
            }
        });
        assert_eq!(
            scored,
            batches * batch_size,
            "streaming refilter must score each candidate once, not quadratically across batches"
        );
        let expected: Vec<PathBuf> = crate::fs::finder::rank(&p.candidates, &p.query, p.limit)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        assert_eq!(p.filtered, expected);
    }

    #[test]
    fn query_change_and_empty_query_streaming_match_full_rank() {
        let mut p = picker(&[]);
        p.limit = 10;
        for batch in 0..4 {
            let paths = (0..20).map(|i| PathBuf::from(format!("src/b{batch}/f{i:02}.rs")));
            p.candidates.extend(paths);
            let changed = p.refilter();
            assert_eq!(changed, batch == 0, "empty query stops changing once full");
        }
        let expected_empty: Vec<PathBuf> = crate::fs::finder::rank(&p.candidates, "", p.limit)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        assert_eq!(p.filtered, expected_empty);

        for q in ["f05", "b2/f05", "f05", ""] {
            p.query = q.to_string();
            p.refilter();
            let expected: Vec<PathBuf> = crate::fs::finder::rank(&p.candidates, q, p.limit)
                .into_iter()
                .map(|(path, _)| path)
                .collect();
            assert_eq!(p.filtered, expected, "query={q:?}");
        }
    }

    #[test]
    fn cursor_move_updates_pager_in_place_without_rebuilding_lines() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = crate::app::App::test_app(tmp.path().to_path_buf());
            let mut p = picker(&["a.rs", "b.rs", "c.rs"]);
            p.walk_complete = true;
            p.refilter();
            app.runtime.find_picker = Some(p);
            app.render_find_picker();
            let before_ptr = app
                .view
                .project()
                .pager
                .as_ref()
                .unwrap()
                .lines
                .as_slices()
                .0
                .as_ptr();

            app.handle_find_picker_key(crossterm::event::KeyEvent::from(
                crossterm::event::KeyCode::Down,
            ));
            let view = app.view.project().pager.as_ref().unwrap();
            assert_eq!(view.picker_cursor, Some(1));
            assert!(view.title.contains("2/3"), "title={}", view.title);
            assert_eq!(
                view.lines.as_slices().0.as_ptr(),
                before_ptr,
                "MoveDown must mutate picker_cursor in place without rebuilding pager lines"
            );
        });
    }
}

#[cfg(test)]
mod picker_key_tests {
    use super::{FindPickerAction, FindPickerSnapshot, decide_find_picker_key};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// A picker showing `filtered_len` results with the cursor at `selected`
    /// and an empty query.
    const fn snap(selected: usize, filtered_len: usize) -> FindPickerSnapshot {
        FindPickerSnapshot {
            selected,
            filtered_len,
            query_is_empty: true,
            awaits_host: false,
        }
    }

    /// Same, but with something typed to delete.
    const fn typed(selected: usize, filtered_len: usize) -> FindPickerSnapshot {
        FindPickerSnapshot {
            selected,
            filtered_len,
            query_is_empty: false,
            awaits_host: false,
        }
    }

    fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    fn decide(s: FindPickerSnapshot, code: KeyCode) -> FindPickerAction {
        decide_find_picker_key(s, key(code, KeyModifiers::NONE))
    }

    #[test]
    fn esc_closes() {
        assert_eq!(decide(snap(0, 5), KeyCode::Esc), FindPickerAction::Close);
    }

    #[test]
    fn enter_accepts_the_selected_result() {
        assert_eq!(decide(snap(0, 5), KeyCode::Enter), FindPickerAction::Accept);
        assert_eq!(decide(snap(4, 5), KeyCode::Enter), FindPickerAction::Accept);
    }

    #[test]
    fn enter_on_no_results_closes_without_navigating() {
        // A query matching nothing still dismisses the picker — it just has no
        // path to land on.
        assert_eq!(decide(snap(0, 0), KeyCode::Enter), FindPickerAction::Close);
        // Defensive: a cursor somehow past the results is not a valid accept.
        assert_eq!(decide(snap(9, 5), KeyCode::Enter), FindPickerAction::Close);
    }

    #[test]
    fn enter_on_no_results_waits_for_a_host_that_still_looks() {
        let far = |s| FindPickerSnapshot {
            awaits_host: true,
            ..s
        };
        let ignored = FindPickerAction::Ignore;
        assert_eq!(decide(far(typed(0, 0)), KeyCode::Enter), ignored);
        assert_eq!(
            decide(far(typed(0, 1)), KeyCode::Enter),
            FindPickerAction::Accept
        );
        assert_eq!(
            decide(far(typed(0, 0)), KeyCode::Esc),
            FindPickerAction::Close
        );
    }

    #[test]
    fn up_and_down_move_within_the_results() {
        assert_eq!(decide(snap(1, 5), KeyCode::Up), FindPickerAction::MoveUp);
        assert_eq!(
            decide(snap(1, 5), KeyCode::Down),
            FindPickerAction::MoveDown
        );
    }

    #[test]
    fn up_and_down_are_inert_at_the_ends() {
        // Neither may run off the list: `Up` at the top would underflow
        // `selected`, `Down` at the bottom would index past `filtered`.
        assert_eq!(decide(snap(0, 5), KeyCode::Up), FindPickerAction::Ignore);
        assert_eq!(decide(snap(4, 5), KeyCode::Down), FindPickerAction::Ignore);
        assert_eq!(decide(snap(0, 0), KeyCode::Up), FindPickerAction::Ignore);
        assert_eq!(decide(snap(0, 0), KeyCode::Down), FindPickerAction::Ignore);
    }

    #[test]
    fn backspace_edits_only_a_non_empty_query() {
        assert_eq!(
            decide(typed(0, 5), KeyCode::Backspace),
            FindPickerAction::Backspace
        );
        assert_eq!(
            decide(snap(0, 5), KeyCode::Backspace),
            FindPickerAction::Ignore
        );
    }

    #[test]
    fn printable_chars_type_into_the_query() {
        assert_eq!(
            decide(snap(0, 5), KeyCode::Char('a')),
            FindPickerAction::Insert('a')
        );
        // Punctuation and digits are query text too — paths contain both.
        assert_eq!(
            decide(snap(0, 5), KeyCode::Char('.')),
            FindPickerAction::Insert('.')
        );
        assert_eq!(
            decide(snap(0, 5), KeyCode::Char('7')),
            FindPickerAction::Insert('7')
        );
    }

    #[test]
    fn shifted_letters_still_type() {
        // Uppercase must reach the query — the modifier guard rejects CONTROL
        // and ALT only, never SHIFT.
        assert_eq!(
            decide_find_picker_key(snap(0, 5), key(KeyCode::Char('R'), KeyModifiers::SHIFT)),
            FindPickerAction::Insert('R')
        );
    }

    #[test]
    fn control_and_alt_chords_do_not_type_their_letter() {
        // The regression this guard exists for: `^c` must not append a literal
        // `c` to the query (and `⌥f` must not append an `f`).
        assert_eq!(
            decide_find_picker_key(snap(0, 5), key(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            FindPickerAction::Ignore
        );
        assert_eq!(
            decide_find_picker_key(snap(0, 5), key(KeyCode::Char('f'), KeyModifiers::ALT)),
            FindPickerAction::Ignore
        );
    }

    #[test]
    fn unbound_keys_are_swallowed_not_leaked() {
        // The picker owns all input while open — nothing falls through to the
        // resolver behind it.
        for code in [
            KeyCode::Tab,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Home,
            KeyCode::End,
            KeyCode::Delete,
            KeyCode::F(1),
        ] {
            assert_eq!(
                decide(snap(1, 5), code),
                FindPickerAction::Ignore,
                "{code:?} must be swallowed"
            );
        }
    }
}
