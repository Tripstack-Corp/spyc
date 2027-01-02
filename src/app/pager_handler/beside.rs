//! A file being read for a view beside the one that has the keys (#2837): the
//! split's preview (`^s |`), whose list goes on, and the other side of a table
//! (`m`), whose table does. One of each at a time: another takes its place. `Esc`
//! gives it up, and what lands for one that has ended is dropped.

use std::path::{Path, PathBuf};
use std::time::Instant;

use crossterm::event::Event;

use super::PagerSlot;
use super::arriving::{FileSeek, waits_for};
use crate::app::route::InputSink;
use crate::app::state::folder::{Found, Seek};
use crate::app::state::{Focus, Side, VSplit};
use crate::app::vsplit::mode_label;
use crate::app::{App, Effect};
use crate::ui::pager::{Mount, PagerView};

/// A file being read for a place beside.
pub(in crate::app) struct Beside {
    /// Of the count that a column's openings are in.
    number: u64,
    path: PathBuf,
    pub asked: Instant,
    /// The prompt row, or the table, says so.
    pub shown: bool,
    pub to_download: Option<u64>,
    /// Keys and pastes typed for the split before it is there.
    typed: Vec<Event>,
    place: Place,
}

enum Place {
    /// The split, to be opened with this shape if none is. A restored one is
    /// there already, blank and without the keys, so that the programs beside
    /// it start at their size, and says nothing.
    Split {
        opens: Option<VSplit>,
        restored: bool,
    },
    /// The view of the file that shows a table, or the one that doesn't.
    Turned { to_table: bool },
}

impl Beside {
    pub(in crate::app) const fn is(&self, number: u64) -> bool {
        self.number == number
    }

    /// The split that is to open, and on what: a save keeps it.
    pub(in crate::app) fn split_to_open(&self) -> Option<(VSplit, &Path)> {
        match self.place {
            Place::Split { opens, .. } => Some((opens?, &self.path)),
            Place::Turned { .. } => None,
        }
    }

    /// Whether `view` is the one that is to turn.
    fn turns(&self, view: &PagerView) -> bool {
        let Place::Turned { to_table } = self.place else {
            return false;
        };
        view.source_path.as_deref() == Some(self.path.as_path()) && view.table.is_some() != to_table
    }

    /// What the prompt row says of it, once it has been a while.
    pub(in crate::app) fn notice(&self) -> Option<String> {
        self.shown.then(|| waits_for(&self.path, self.to_download))
    }
}

impl App {
    /// Read `path` for the split, which opens with the shape it `opens` with
    /// once the file is there.
    pub(in crate::app) fn ask_for_preview(&mut self, path: &Path, opens: Option<VSplit>) {
        self.ask_for_split(path, opens, false);
    }

    /// Put back a session's split of this `shape` on `path`.
    pub(in crate::app) fn restore_preview(&mut self, path: &Path, shape: VSplit) {
        self.state.active_project_mut().vsplit = Some(VSplit {
            focus: Side::Left,
            ..shape
        });
        self.ask_for_split(path, Some(shape), true);
    }

    fn ask_for_split(&mut self, path: &Path, opens: Option<VSplit>, restored: bool) {
        let shape = opens.or(self.state.active_project().vsplit);
        let seek = self.seek_for_split(path, self.right_width(shape));
        self.ask_beside(path, seek, Place::Split { opens, restored });
    }

    /// Whether another commander has the right column, or is to have it.
    fn split_is_taken(&self) -> bool {
        self.state.has_col(Side::Right) || self.view.project().before_b.is_some()
    }

    /// Close a restored split whose file isn't to come.
    pub(in crate::app) fn drop_blank_split(&mut self) {
        if !self.split_waits()
            && !self.split_is_taken()
            && self.view.project().right_pager.is_none()
        {
            self.state.active_project_mut().vsplit = None;
            self.view.needs_full_repaint = true;
        }
    }

    /// The split that is to open, whose own keys set it before it is there.
    pub(in crate::app) fn coming_split(&mut self) -> Option<&mut VSplit> {
        if self.split_is_taken() {
            return None;
        }
        match &mut self.view.project_mut().beside.as_mut()?.place {
            Place::Split { opens, .. } => opens.as_mut(),
            Place::Turned { .. } => None,
        }
    }

    /// Whether a split opens once its file is read.
    pub(in crate::app) fn split_is_coming(&self) -> bool {
        let beside = self.view.project().beside.as_ref();
        beside.is_some_and(|beside| beside.split_to_open().is_some()) && !self.split_is_taken()
    }

    /// Whether the split that is to open has the keys already (`^a l`).
    pub(in crate::app) fn coming_split_has_the_keys(&self) -> bool {
        let beside = self.view.project().beside.as_ref();
        beside.is_some_and(|beside| {
            matches!(beside.place, Place::Split { opens: Some(split), .. }
                if split.focus == Side::Right)
        }) && !self.split_is_taken()
    }

    /// Hold what is typed at a split that has the keys (`^a l`) but not its file
    /// yet. Whether it does.
    pub(in crate::app) fn held_for_split(&mut self, event: &Event) -> bool {
        if !self.coming_split_has_the_keys() {
            return false;
        }
        if let Some(beside) = self.view.project_mut().beside.as_mut() {
            beside.typed.push(event.clone());
        }
        true
    }

    /// Give the pane the keys it had before `beside`, which doesn't open, was to
    /// have them.
    fn back_from_split(&mut self, beside: &Beside) {
        let had_the_keys = matches!(beside.place,
            Place::Split { opens: Some(split), .. } if split.focus == Side::Right);
        let has_tabs = self.runtime.project().pane_tabs.is_some();
        let project = self.state.active_project_mut();
        if had_the_keys
            && has_tabs
            && project.focus == Focus::FileList
            && project.pane.vsplit_left_was_pane
        {
            project.focus = Focus::Pane;
            self.view.needs_full_repaint = true;
        }
    }

    /// Whether the split is waiting for `path`.
    pub(in crate::app) fn split_waits_for(&self, path: &Path) -> bool {
        let beside = self.view.project().beside.as_ref();
        beside.is_some_and(|beside| beside.path == path)
    }

    /// Have the open view of `path` give way to the file's text, or its table.
    pub(super) fn turn_to(&mut self, path: &Path, to_table: bool) {
        // The key again on a file still on its way: as it was.
        if self.is_turning() {
            self.give_up_turning();
            return;
        }
        let seek = self.file_seek(path, None).on_side(to_table);
        self.ask_beside(path, seek, Place::Turned { to_table });
    }

    fn ask_beside(&mut self, path: &Path, seek: FileSeek, place: Place) {
        let side = self.state.focused_side();
        let open = self
            .state
            .read_beside(side, path, Seek::File(Box::new(seek)));
        let turns = matches!(place, Place::Turned { .. });
        let beside = Some(Beside {
            number: open.number,
            path: path.to_path_buf(),
            asked: Instant::now(),
            shown: false,
            to_download: None,
            typed: Vec::new(),
            place,
        });
        let project = self.view.project_mut();
        let place = if turns {
            &mut project.turning
        } else {
            &mut project.beside
        };
        let before = std::mem::replace(place, beside);
        if before.is_some_and(|before| !before.typed.is_empty()) {
            self.say_dropped();
        }
        self.spawn_file_op(crate::app::file_ops::FileOp::OpenFolder(Box::new(open)));
    }

    /// Whether the view that has the keys is a table being turned.
    pub(super) fn is_turning(&self) -> bool {
        let turning = self.view.project().turning.as_ref();
        let view = self.active_pager_ref();
        turning
            .zip(view)
            .is_some_and(|(turning, view)| turning.turns(view))
    }

    /// Whether the split waits for a file.
    pub(in crate::app) fn split_waits(&self) -> bool {
        self.view.project().beside.is_some()
    }

    /// Leave the split as it is. The read may never end: what it lands is
    /// dropped.
    pub(in crate::app) fn give_up_beside(&mut self) {
        let given_up = self.view.project_mut().beside.take();
        self.drop_blank_split();
        if let Some(beside) = &given_up {
            self.back_from_split(beside);
        }
        self.say_given_up(given_up);
    }

    /// [`Self::give_up_beside`] for a table's other side.
    pub(super) fn give_up_turning(&mut self) {
        let given_up = self.view.project_mut().turning.take();
        self.say_given_up(given_up);
    }

    fn say_given_up(&mut self, given_up: Option<Beside>) {
        let Some(beside) = given_up else { return };
        let file = crate::paths::display_tilde(&beside.path);
        self.state.flash_info(format!("cancelled opening {file}"));
    }

    /// Land the read numbered `number`, if a place beside still waits for it.
    pub(in crate::app) fn land_beside(
        &mut self,
        number: u64,
        read: Result<Found, String>,
    ) -> Vec<Effect> {
        let project = self.view.project_mut();
        let its = |beside: &mut Beside| beside.is(number);
        let beside = project.beside.take_if(its);
        let Some(mut beside) = beside.or_else(|| project.turning.take_if(its)) else {
            return Vec::new();
        };
        if self.is_leaving() {
            return Vec::new();
        }
        self.view.needs_full_repaint = true;
        let found = match read {
            Ok(found) => found.file,
            // The file a session's split was on has gone: it says enough else.
            Err(_) if matches!(beside.place, Place::Split { restored: true, .. }) => None,
            Err(why) => {
                match beside.place {
                    Place::Split { .. } => self.state.flash_error(why),
                    Place::Turned { .. } => {
                        if let Some(view) = self.view_to_turn(&beside) {
                            view.flash = Some(why);
                        }
                    }
                }
                None
            }
        };
        let view = found.and_then(|found| self.view_of_found(&beside.path, *found));
        if let Some(view) = view {
            match beside.place {
                Place::Split { opens, restored } => {
                    self.show_preview(view, opens, restored);
                    let typed = std::mem::take(&mut beside.typed);
                    // The user may be in another pager by now.
                    if matches!(self.active_pager_slot(), PagerSlot::Right) {
                        self.type_ahead(self.state.focused_side(), typed, InputSink::PagerKey);
                    } else if !typed.is_empty() {
                        self.say_dropped();
                    }
                }
                Place::Turned { .. } => self.show_turned(&beside, view),
            }
        } else {
            self.back_from_split(&beside);
        }
        self.drop_blank_split();
        Vec::new()
    }

    fn show_preview(&mut self, mut view: PagerView, opens: Option<VSplit>, restored: bool) {
        view.mount = Mount::RightPane;
        view.no_history = true;
        // It is put back if `b` doesn't open.
        if let Some(before) = self.view.project_mut().before_b.as_mut() {
            before.keep_preview(view, opens);
            return;
        }
        // Another commander took the column, or the split was closed.
        if self.split_is_taken()
            || (opens.is_none() && self.state.active_project().vsplit.is_none())
        {
            return;
        }
        let name = view.source_path.as_deref().map(super::file_view::name_of);
        self.view.project_mut().right_pager = Some(view);
        let said = match opens {
            Some(mut shape) => {
                // Its height or width may have been set since.
                if let Some(now) = self.state.active_project().vsplit {
                    shape = VSplit {
                        focus: shape.focus,
                        ..now
                    };
                }
                self.state.active_project_mut().vsplit = Some(shape);
                let label = mode_label(shape.mode);
                format!("vsplit: {label} (^s f flips height)")
            }
            None => format!("preview: {}", name.unwrap_or_default()),
        };
        if !restored {
            self.state.flash_info(said);
        }
    }

    /// The view that waits for `turning`, wherever it is by now.
    fn view_to_turn(&mut self, turning: &Beside) -> Option<&mut PagerView> {
        if active_pager_mut!(self).is_some_and(|view| turning.turns(view)) {
            return active_pager_mut!(self);
        }
        let project = self.view.project_mut();
        [
            &mut project.pager,
            &mut project.pager_right,
            &mut project.right_pager,
        ]
        .into_iter()
        .flatten()
        .find(|view| turning.turns(view))
    }

    /// Put `new` where the view that waits for `turning` is, on the same line of
    /// the file.
    fn show_turned(&mut self, turning: &Beside, mut new: PagerView) {
        let Some(old) = self.view_to_turn(turning) else {
            return;
        };
        let line = old.reading_line();
        new.look_like(old);
        new.no_history = old.no_history;
        new.position_key.clone_from(&old.position_key);
        new.outline.look = old.outline.look;
        new.covered = old.covered.take();
        new.open_at(line);
        new.clamp_scroll_auto();
        *old = new;
    }

    /// Read `path` here and now, and show it in the split: for a test about what
    /// follows.
    #[cfg(test)]
    pub(crate) fn show_preview_now(&mut self, path: &Path) {
        let mut view = self.view_of_file_now(path, Some(self.right_preview_body_width()));
        view.mount = Mount::RightPane;
        view.no_history = true;
        self.view.project_mut().right_pager = Some(view);
    }

    /// Say in the table that its file is slow to be read, unless it says
    /// something else.
    pub(in crate::app) fn say_turning(&mut self) {
        let Some(turning) = self.view.project_mut().turning.take() else {
            return;
        };
        let words = waits_for(&turning.path, turning.to_download);
        if turning.shown
            && let Some(view) = self.view_to_turn(&turning)
        {
            let without_size = waits_for(&turning.path, None);
            let says = view.flash.get_or_insert_with(|| words.clone());
            if *says == without_size {
                *says = words;
            }
        }
        self.view.project_mut().turning = Some(turning);
    }
}
