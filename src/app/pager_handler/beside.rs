//! A file being read for a view beside the one that has the keys (#2837): the
//! split's preview (`^s |`), whose list goes on, and the other side of a table
//! (`m`), whose table does. One at a time: another takes its place. `Esc` gives
//! it up, and what lands for one that has ended is dropped.

use std::path::{Path, PathBuf};
use std::time::Instant;

use super::arriving::{FileSeek, waits_for};
use crate::app::state::folder::{Found, Seek};
use crate::app::state::{Side, VSplit};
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

    const fn is_split(&self) -> bool {
        matches!(self.place, Place::Split { .. })
    }

    /// What the prompt row says of it, once it has been a while.
    pub(in crate::app) fn notice(&self) -> Option<String> {
        (self.shown && self.is_split()).then(|| waits_for(&self.path, self.to_download))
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

    /// Close a restored split whose file didn't come.
    fn drop_blank_split(&mut self) {
        if !self.split_is_taken() && self.view.project().right_pager.is_none() {
            self.state.active_project_mut().vsplit = None;
            self.view.needs_full_repaint = true;
        }
    }

    /// Whether the split is waiting for `path`.
    pub(in crate::app) fn split_waits_for(&self, path: &Path) -> bool {
        let beside = self.view.project().beside.as_ref();
        beside.is_some_and(|beside| beside.is_split() && beside.path == path)
    }

    /// Have the open view of `path` give way to the file's text, or its table.
    pub(super) fn turn_to(&mut self, path: &Path, to_table: bool) {
        if self.is_turning() {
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
        self.view.project_mut().beside = Some(Beside {
            number: open.number,
            path: path.to_path_buf(),
            asked: Instant::now(),
            shown: false,
            to_download: None,
            place,
        });
        self.spawn_file_op(crate::app::file_ops::FileOp::OpenFolder(Box::new(open)));
    }

    /// Whether a table is being turned.
    pub(super) fn is_turning(&self) -> bool {
        let beside = self.view.project().beside.as_ref();
        beside.is_some_and(|beside| !beside.is_split())
    }

    /// Whether the split waits for a file.
    pub(in crate::app) fn split_waits(&self) -> bool {
        let beside = self.view.project().beside.as_ref();
        beside.is_some_and(Beside::is_split)
    }

    /// Leave what is beside as it is. The read may never end: what it lands is
    /// dropped.
    pub(in crate::app) fn give_up_beside(&mut self) {
        let Some(beside) = self.view.project_mut().beside.take() else {
            return;
        };
        self.drop_blank_split();
        let file = crate::paths::display_tilde(&beside.path);
        self.state.flash_info(format!("gave up opening {file}"));
    }

    /// Land the read numbered `number`, if a place beside still waits for it.
    pub(in crate::app) fn land_beside(
        &mut self,
        number: u64,
        read: Result<Found, String>,
    ) -> Vec<Effect> {
        let waiting = &mut self.view.project_mut().beside;
        let Some(beside) = waiting.take_if(|beside| beside.is(number)) else {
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
                self.state.flash_error(why);
                None
            }
        };
        let view = found.and_then(|found| self.view_of_found(&beside.path, *found));
        if let Some(view) = view {
            match beside.place {
                Place::Split { opens, restored } => self.show_preview(view, opens, restored),
                Place::Turned { to_table } => self.show_turned(&beside.path, view, to_table),
            }
        }
        self.drop_blank_split();
        Vec::new()
    }

    fn show_preview(&mut self, mut view: PagerView, opens: Option<VSplit>, restored: bool) {
        // Another commander took the column, or the split was closed.
        if self.split_is_taken()
            || (opens.is_none() && self.state.active_project().vsplit.is_none())
        {
            return;
        }
        view.mount = Mount::RightPane;
        view.no_history = true;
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

    /// Put `new` where the view of `path` is, on the same line of the file.
    fn show_turned(&mut self, path: &Path, mut new: PagerView, to_table: bool) {
        let is_it = |view: &PagerView| {
            view.source_path.as_deref() == Some(path) && view.table.is_some() != to_table
        };
        let active = active_pager_mut!(self).is_some_and(|view| is_it(view));
        let old = if active {
            active_pager_mut!(self)
        } else {
            let project = self.view.project_mut();
            [
                &mut project.pager,
                &mut project.pager_right,
                &mut project.right_pager,
            ]
            .into_iter()
            .flatten()
            .find(|view| is_it(view))
        };
        let Some(old) = old else { return };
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

    /// Say in the table that its file is slow to be read.
    pub(in crate::app) fn say_turning(&mut self) {
        let project = self.view.project();
        let Some(beside) = project.beside.as_ref().filter(|b| b.shown && !b.is_split()) else {
            return;
        };
        let words = waits_for(&beside.path, beside.to_download);
        if let Some(view) = active_pager_mut!(self) {
            view.flash = Some(words);
        }
    }
}
