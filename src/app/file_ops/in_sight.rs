//! What is in the way of a copy, a move or a put, as the user can find it: by its path
//! from the folder they are in and, when the list leaves it out, the key that shows it.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use super::super::App;
use super::{Side, Skips};
use crate::keymap::Action;
use crate::keymap::live_key::Place;
use crate::ui::{display_truncate_tail, display_width};

/// The columns of the line a message is made for.
const LINE: usize = 80;

/// The most columns that how to see something has: the line needs the others for its name.
const MOST_OF_HOW: usize = 38;

/// `path` with each `..` taken with the name before it, as the user reads it.
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => _ = out.pop(),
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}

impl App {
    /// Flash `e`, why a copy or a move failed. The event log has the whole path where the
    /// flash cuts it.
    pub(super) fn flash_refused(&mut self, e: &str, skips: &Skips) {
        let e = match &skips.in_the_way {
            Some(it) => {
                let hidden = self.how_hidden(&it.at);
                let said = |at: &str| it.shown_as(at, hidden.as_deref());
                let with = |at: &str| e.replacen(&it.to_string(), &said(at), 1);
                // What kind of thing it is comes last, and is what a narrow line cuts.
                let beside = display_width("error: ") + display_width(&said(""));
                let room = (LINE + display_width(it.kind)).saturating_sub(beside);
                let at = self.below_here(&it.at);
                if display_width(&at) > room {
                    self.state.note_event(&with(&at));
                    let end = display_truncate_tail(&at, room.saturating_sub(1));
                    with(&format!("…{end}"))
                } else {
                    with(&at)
                }
            }
            None => e.to_owned(),
        };
        self.state.flash_error(format!("error: {e:#}"));
    }

    /// `at` for a message, from the folder the user is in if it is below.
    fn below_here(&self, at: &Path) -> String {
        let at = plain(&self.shown_dest(at));
        let below = at.strip_prefix(&self.state.cur().listing.dir);
        let shown = below.map_or_else(
            |_| crate::paths::display_tilde(&at),
            |below| below.to_string_lossy().into_owned(),
        );
        spyc_jar::clean::shown_path(&shown, usize::MAX)
    }

    /// How to see what is at `at`, when a mask hides it or a folder on the way there from
    /// a column that is open. `None` when none does. A mask's key acts on the column with
    /// the keyboard, so another one that hides it is named.
    fn how_hidden(&self, at: &Path) -> Option<String> {
        self.how_hidden_past(at, false)
    }

    /// The same of what a put found in the folder it was asked in. The way there hides
    /// nothing from the user, who was in it, unless a column is on that way now.
    pub(in crate::app) fn how_a_put_is_hidden(&self, at: &Path) -> Option<String> {
        self.how_hidden_past(at, true)
    }

    fn how_hidden_past(&self, at: &Path, was_in_its_folder: bool) -> Option<String> {
        let at = plain(&self.shown_dest(at));
        let own = self.state.focused_side();
        // The column that shows the most of the way, the user's own of two alike.
        let above = (self.state.active_sides().chain([own]))
            .map(|side| (side, &self.state.col(side).listing.dir))
            .filter(|(_, dir)| at.starts_with(dir))
            .max_by_key(|(_, dir)| dir.components().count());
        let side = above.map_or(own, |(side, _)| side);
        let col = self.state.col(side);
        let seen: &Path = match at.parent() {
            Some(folder) if above.is_none() && was_in_its_folder => folder,
            _ => &col.listing.dir,
        };
        let shared = (at.components())
            .zip(seen.components())
            .take_while(|(a, b)| a == b)
            .count();
        // Each folder on the way has to show too.
        let hiding: BTreeSet<u8> = (at.components().skip(shared))
            .flat_map(|part| {
                let name = part.as_os_str().to_string_lossy();
                col.masks.hiding(&name).collect::<Vec<_>>()
            })
            .collect();
        if hiding.is_empty() {
            return None;
        }
        let elsewhere = (side != own).then_some(match side {
            Side::Left => "hidden in column a",
            Side::Right => "hidden in column b",
        });
        let keys = hiding.iter().map(|&n| {
            let default = if n == 1 { "a" } else { "o" };
            self.key_now(default, &Action::ToggleMask(n), Place::List)
        });
        let keys = keys.collect::<Option<Vec<_>>>();
        let how = match (elsewhere, keys.as_deref()) {
            (None, Some([key])) => format!("hidden (`{key}` shows it)"),
            (None, Some([one, other])) => format!("hidden (`{one}` and `{other}` show it)"),
            (Some(there), Some([key])) => format!("{there} (`{key}` there)"),
            (Some(there), Some([one, other])) => format!("{there} (`{one}` and `{other}` there)"),
            _ => String::new(),
        };
        if how.is_empty() || display_width(&how) > MOST_OF_HOW {
            return Some(elsewhere.unwrap_or("hidden by a mask").to_owned());
        }
        Some(how)
    }
}
