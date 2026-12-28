//! The keys of a CSV or TSV file shown as a table, and `m`, which turns to the
//! file as written and back.
//!
//! The two are separate views of the file, each read when it is asked for: a
//! table of 200 MB beside the same text would take three times the memory. `m`
//! puts the reader on the same line of the file in the other one.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, Effect, Wake};
use crate::ui::pager::PagerView;
use crate::ui::pager::table::Table;
use crate::ui::pager::table::rows::is_table_path;

const SELECTS_TEXT: &str = "a table has no lines to select: m shows the file as written";
const MARKS_TEXT: &str = "a table marks no whitespace: m shows the file as written";
const WRAPS_TEXT: &str = "a table wraps no lines: m shows the file as written";

/// What worker `id` came to, which went on with a long search in a table.
pub struct TableFound {
    id: u32,
    /// The record and the field in it, or why there is no answer.
    found: Result<Option<(usize, usize)>, String>,
}

impl App {
    /// Take what the long searches in tables found to their views, and start a
    /// worker for each that waits for one. Whether the screen changed. The
    /// answer to a search that has ended, by a key or with its view, is dropped.
    pub(crate) fn settle_table_searches(&mut self) -> bool {
        let mut changed = false;
        for TableFound { id, found } in self.runtime.table_finds.drain() {
            self.view.each_pager(|view| {
                if view.is_sought_by(id) {
                    match &found {
                        Ok(found) => view.land_table_search(*found),
                        Err(why) => view.table_search_failed(why.clone()),
                    }
                    changed = true;
                }
            });
        }
        let mut next = self.runtime.next_stream_id;
        let mut work = Vec::new();
        self.view.each_pager(|view| {
            if let Some(search) = view.table_search_work(next) {
                work.push((next, search));
                next = next.wrapping_add(1);
            }
        });
        self.runtime.next_stream_id = next;
        for (id, search) in work {
            let results = self
                .runtime
                .table_finds
                .sender(self.runtime.pane_wake_tx.clone(), Wake::PagerStream);
            let cooking = self.start_cooking();
            crate::app::landing::spawn_worker(
                results,
                move || {
                    let _cooking = cooking;
                    let found = Ok(search.run());
                    TableFound { id, found }
                },
                move |message| TableFound {
                    id,
                    found: Err(format!("the search stopped: {message}")),
                },
            );
        }
        changed
    }

    /// The keys a table has of its own. `None` for one that does here what it
    /// does in any pager: close, help, `f`, `v`, `p`, `:N`, a search begun and
    /// the `[` and `]` chords.
    pub(super) fn handle_pager_table(
        &mut self,
        key: KeyEvent,
        viewport: u16,
    ) -> Option<Vec<Effect>> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let view = active_pager_mut!(self)?;
        if key.code == KeyCode::Char('m') && !ctrl && is_table_file(view) {
            self.turn_table_and_text();
            return Some(Vec::new());
        }
        let table = view.table.as_mut()?;
        if moved(table, key, viewport) {
            return Some(Vec::new());
        }
        match key.code {
            KeyCode::Char('v' | 'V') if ctrl || key.code == KeyCode::Char('V') => {
                view.flash = Some(SELECTS_TEXT.to_owned());
            }
            KeyCode::Char('w') if !ctrl => view.flash = Some(MARKS_TEXT.to_owned()),
            KeyCode::Char('W') => view.flash = Some(WRAPS_TEXT.to_owned()),
            KeyCode::Char('G') | KeyCode::End => {
                table.go_to_last_row();
                view.say_if_more_below();
            }
            KeyCode::Enter => table.turn(),
            KeyCode::Esc if table.is_on_its_side() => table.turn(),
            KeyCode::Char('n') => view.repeat_table_search(false),
            KeyCode::Char('N') => view.repeat_table_search(true),
            KeyCode::Char(c @ ('y' | 'Y')) => {
                let (text, what) = if c == 'y' {
                    (table.field(), "field")
                } else {
                    (table.row_as_written().to_owned(), "row as written")
                };
                return Some(vec![Effect::CopyToPagerClipboard {
                    ok_msg: view.copied(&text, &format!("yanked the {what} to clipboard")),
                    text,
                }]);
            }
            KeyCode::Char('q' | 'Q' | 'H' | 'f' | 'v' | 'p' | ':' | '/' | '?' | '[' | ']')
            | KeyCode::Esc
            | KeyCode::F(1) => return None,
            _ => {}
        }
        Some(Vec::new())
    }

    /// `m`: the file as written in place of its table, or the other way round,
    /// on the same line of it.
    fn turn_table_and_text(&mut self) {
        let Some(view) = active_pager_mut!(self) else {
            return;
        };
        let to_table = view.table.is_none();
        let line = view.reading_line();
        let Some(path) = view.source_path.clone() else {
            return;
        };
        match self.view_of_file(&path, None, to_table) {
            Ok(mut new) => {
                if let Some(old) = active_pager_mut!(self) {
                    new.look_like(old);
                    new.no_history = old.no_history;
                    new.position_key.clone_from(&old.position_key);
                    new.outline.look = old.outline.look;
                    new.covered = old.covered.take();
                    new.open_at(line);
                    new.clamp_scroll_auto();
                    *old = new;
                }
            }
            Err(e) => self.state.flash_error(e),
        }
    }
}

/// Whether `view` shows a file that can be a table, as a table or as text.
pub(super) fn is_table_file(view: &PagerView) -> bool {
    let named = view.source_path.as_deref().is_some_and(is_table_path);
    view.table.is_some() || (named && view.stream_id.is_none())
}

/// Do what `key` does to the reader's place in `table`, on a screen `height`
/// rows high. Whether it is a key that moves.
fn moved(table: &mut Table, key: KeyEvent, height: u16) -> bool {
    let (page, height) = (isize::try_from(height).unwrap_or(1), usize::from(height));
    let half = (page / 2).max(1);
    // On its side a record's fields go down the screen and the rows across.
    let side = table.is_on_its_side();
    let pages = |table: &mut Table, by: isize| {
        if side {
            table.move_columns(by);
        } else {
            table.page(by);
        }
    };
    let across = |table: &mut Table, by: isize| {
        if side {
            table.move_rows(by);
        } else {
            table.move_columns(by);
        }
    };
    let down = |table: &mut Table, by: isize| {
        if side {
            table.next_line_of_the_record(by > 0, height);
        } else {
            table.move_rows(by);
        }
    };
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        match key.code {
            KeyCode::Char('d') => pages(table, half),
            KeyCode::Char('u') => pages(table, -half),
            KeyCode::Char('f') => pages(table, page),
            KeyCode::Char('b') => pages(table, -page),
            _ => return false,
        }
        return true;
    }
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => down(table, 1),
        KeyCode::Char('k') | KeyCode::Up => down(table, -1),
        KeyCode::Char('l') | KeyCode::Right => across(table, 1),
        KeyCode::Char('h') | KeyCode::Left => across(table, -1),
        KeyCode::Char(' ') | KeyCode::PageDown => pages(table, page),
        KeyCode::Char('b') | KeyCode::PageUp => pages(table, -page),
        KeyCode::Char('g') | KeyCode::Home if side => table.move_columns(isize::MIN),
        KeyCode::Char('G') | KeyCode::End if side => table.go_to_last_column(),
        KeyCode::Char('g') | KeyCode::Home => table.move_rows(isize::MIN),
        KeyCode::Char('0') => table.move_columns(isize::MIN),
        KeyCode::Char('$') => table.go_to_last_column(),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests;
