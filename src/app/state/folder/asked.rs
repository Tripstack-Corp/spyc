//! What a prompt was opened on (#60). A folder an agent opens, a refresh or an
//! agent's picks may change the list while the user types, and the answer is
//! for what they saw as the prompt opened. So each prompt keeps that, and while
//! it is answered [`AppState::selection_paths`], [`AppState::asked_dir`] and
//! the like give it in place of the list as it is now. With no prompt being
//! answered they give the list.

use std::path::{Path, PathBuf};

use crate::app::state::{AppState, Side};
use crate::app::{Mode, Prompt, RowData};
use crate::fs::EntryKind;
use crate::fs::entry::Seen;
use crate::shell::PanePath;

/// The focused column as a prompt was opened on it.
#[derive(Debug, Clone)]
pub struct AskedOn {
    side: Side,
    dir: PathBuf,
    /// The folder here that stands for `dir` ([`Commander::local_dir`]).
    ///
    /// [`Commander::local_dir`]: crate::app::state::Commander::local_dir
    local_dir: PathBuf,
    selection: Vec<PanePath>,
    /// What the list showed at the paths of the selection.
    seen: Seen,
    row: Option<AskedRow>,
    repo_root: Option<PathBuf>,
    /// The id of the tab a question is about.
    of_tab: Option<String>,
}

/// The entry under the cursor.
#[derive(Debug, Clone)]
pub struct AskedRow {
    pub path: PathBuf,
    pub display: String,
    pub kind: EntryKind,
    pub deleted: bool,
}

impl AskedOn {
    pub const fn seen(&self) -> &Seen {
        &self.seen
    }

    pub fn of_tab(&self) -> Option<&str> {
        self.of_tab.as_deref()
    }
}

impl From<&RowData> for AskedRow {
    fn from(row: &RowData) -> Self {
        Self {
            path: row.path.clone(),
            display: row.display.clone(),
            kind: row.kind,
            deleted: row.deleted,
        }
    }
}

impl AppState {
    fn row_now(&self) -> Option<AskedRow> {
        let col = self.cur();
        col.rows.get(col.cursor.index).map(AskedRow::from)
    }

    /// What the user works on now, or in the prompt being answered.
    pub(in crate::app) fn list_now(&self) -> AskedOn {
        AskedOn {
            side: self.asked_side(),
            dir: self.asked_dir().to_path_buf(),
            local_dir: self.asked_local_dir().to_path_buf(),
            selection: self.selection_pane_paths(),
            seen: self.seen_at(self.selection_paths().into_iter()),
            row: self.asked_row(),
            repo_root: self.asked_repo_root(),
            of_tab: None,
        }
    }

    /// Whether the list shows another folder than `on`, or has other files
    /// under the cursor or picked.
    pub(in crate::app) fn is_not_the_list(&self, on: &AskedOn) -> bool {
        let now = self.row_now();
        on.dir != self.cur().listing.dir
            || on.row.as_ref().map(|row| &row.path) != now.as_ref().map(|row| &row.path)
            || !(on.selection.iter().map(|p| p.path.as_path())).eq(self.selection_now())
    }

    /// [`Self::is_not_the_list`], of what the prompt being answered was opened
    /// on.
    pub(in crate::app) fn list_has_changed(&self) -> bool {
        let on = self.folders.answering.as_ref();
        on.is_some_and(|on| self.is_not_the_list(on))
    }

    /// Have the prompt on screen keep what it was opened on, if it is new. One
    /// that another's answer opened is on what the first was.
    pub(in crate::app) fn note_asked_on(&mut self) {
        if !matches!(&self.mode, Mode::Prompting(prompt) if prompt.asked_on.is_none()) {
            return;
        }
        let answering = self.folders.answering.clone();
        let on = answering.unwrap_or_else(|| Box::new(self.list_now()));
        if let Mode::Prompting(prompt) = &mut self.mode {
            prompt.asked_on = Some(on);
        }
    }

    /// Ask `prompt`, about the tab `id`.
    pub(in crate::app) fn ask_of_tab(&mut self, prompt: Prompt, id: Option<String>) {
        self.mode = Mode::Prompting(prompt);
        self.note_asked_on();
        if let Mode::Prompting(prompt) = &mut self.mode
            && let Some(on) = prompt.asked_on.as_mut()
        {
            on.of_tab = id;
        }
    }

    /// The row the cursor was on as a prompt was opened: `then`, unless its file
    /// is on another now.
    pub(in crate::app) fn row_of(&self, on: Option<&AskedOn>, then: usize) -> usize {
        let rows = &self.cur().rows;
        let Some(asked) = on.and_then(|on| on.row.as_ref()) else {
            return then;
        };
        if rows.get(then).is_some_and(|row| row.path == asked.path) {
            return then;
        }
        let now = rows.iter().position(|row| row.path == asked.path);
        now.unwrap_or(then)
    }

    /// The selection of the prompt being answered.
    pub(in crate::app::state) fn asked_selection(&self) -> Option<&[PanePath]> {
        let on = self.folders.answering.as_ref();
        on.map(|on| on.selection.as_slice())
    }

    /// The column the user works in: the focused one, or the one the prompt
    /// being answered was opened on, if it is still open.
    pub(in crate::app) fn asked_side(&self) -> Side {
        self.side_of(self.folders.answering.as_deref())
    }

    fn side_of(&self, on: Option<&AskedOn>) -> Side {
        on.map(|on| on.side)
            .filter(|side| self.get_col(*side).is_some())
            .unwrap_or_else(|| self.focused_side())
    }

    /// The column the question on screen was asked in.
    pub(in crate::app) fn side_of_question(&self) -> Side {
        match &self.mode {
            Mode::Prompting(prompt) => self.side_of(prompt.asked_on.as_deref()),
            Mode::Normal => self.focused_side(),
        }
    }

    /// The folder the user works in: the focused column's, or the one the
    /// prompt being answered was opened on.
    pub(in crate::app) fn asked_dir(&self) -> &Path {
        let on = self.folders.answering.as_ref();
        on.map_or(self.cur().listing.dir.as_path(), |on| on.dir.as_path())
    }

    /// The folder here that stands for [`Self::asked_dir`]: that one, or while it
    /// is on another host the last one here the column was in.
    pub(in crate::app) fn asked_local_dir(&self) -> &Path {
        let on = self.folders.answering.as_ref();
        on.map_or_else(|| self.cur().local_dir(), |on| on.local_dir.as_path())
    }

    /// The root of the repository [`Self::asked_dir`] is in.
    pub(in crate::app) fn asked_repo_root(&self) -> Option<PathBuf> {
        match &self.folders.answering {
            Some(on) => on.repo_root.clone(),
            None => self.cur().git_cache.current_repo_root.clone(),
        }
    }

    /// The root a search walks, as [`Self::tool_root`] gives a column's.
    pub(in crate::app) fn asked_tool_root(&self) -> PathBuf {
        self.asked_repo_root()
            .or_else(|| self.active_project().home.clone())
            .unwrap_or_else(|| self.asked_dir().to_path_buf())
    }

    /// The entry the user works on.
    pub(in crate::app) fn asked_row(&self) -> Option<AskedRow> {
        match &self.folders.answering {
            Some(on) => on.row.clone(),
            None => self.row_now(),
        }
    }

    /// Whether the list has gone to another folder since the prompt being
    /// answered was opened.
    pub(in crate::app) fn list_has_moved(&self) -> bool {
        self.asked_dir() != self.cur().listing.dir
    }

    /// `path` as typed at the prompt being answered: once the list has left the
    /// folder it was typed in, a relative one says which that was.
    pub(in crate::app) fn as_typed(&self, path: PathBuf) -> PathBuf {
        if self.list_has_moved() {
            self.asked_dir().join(path)
        } else {
            path
        }
    }
}
