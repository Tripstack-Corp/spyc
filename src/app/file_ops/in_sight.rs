//! What is in the way of a copy, a move, a put or a restore, as the user can find it: by
//! its path from the folder they are in and, when the list leaves it out, the key that
//! shows it.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use super::super::{App, View};
use super::{Side, Skips};
use crate::fs::ops::InTheWay;
use crate::keymap::Action;
use crate::keymap::live_key::Place;
use crate::state::graveyard::NotBack;
use crate::ui::{display_truncate_tail, display_width};

/// The columns of the line a message is made for.
const LINE: usize = 80;

/// The most columns that how to see something has: the line needs the others for its name.
const MOST_OF_HOW: usize = 38;

/// The columns that the path of a skipped file has at least.
const LEAST_OF_PATH: usize = 8;

/// `path` with each `..` taken with the name before it, as the user reads it.
pub(in crate::app) fn plain(path: &Path) -> PathBuf {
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
    /// Flash `done`, what a copy or a move did, with what its copies couldn't keep. When
    /// it failed, flash why: what they couldn't keep is in the event log.
    pub(super) fn flash_brought(
        &mut self,
        result: Result<(), String>,
        skips: &Skips,
        done: String,
    ) {
        let not_kept = skips.not_kept.in_words();
        match (result, not_kept) {
            (Ok(()), None) => self.state.flash_info(done),
            (Ok(()), Some(not_kept)) => self.state.flash_info(format!("{done}; {not_kept}")),
            (Err(e), not_kept) => {
                if let Some(not_kept) = not_kept {
                    self.state.note_event(&not_kept);
                }
                self.flash_refused(&e, skips);
            }
        }
    }

    /// Flash `e`, why a copy or a move failed. The event log has the whole path where the
    /// flash cuts it.
    fn flash_refused(&mut self, e: &str, skips: &Skips) {
        let e = match &skips.in_the_way {
            Some(it) => {
                let hidden = self.how_hidden(&it.at);
                self.with_place(e, it, hidden.as_deref(), "error: ")
            }
            None => self.with_places(e, skips),
        };
        self.state.flash_error(format!("error: {e:#}"));
    }

    /// `e`, which says what is in the way as `it` does, with that one's place as the user
    /// knows it and `hidden`, how to see it. The path is cut so that this is on the line
    /// that starts with `before`, and then the event log has the whole of it.
    fn with_place(&mut self, e: &str, it: &InTheWay, hidden: Option<&str>, before: &str) -> String {
        let said = |at: &str| it.shown_as(at, hidden);
        let with = |at: &str| e.replacen(&it.to_string(), &said(at), 1);
        // What kind of thing it is comes last, and is what a narrow line cuts.
        let beside = display_width(before) + display_width(&said(""));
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

    /// `said`, of the restore that `e` stopped, with what is in its way as the user knows it
    /// and how to see that where the list leaves it out.
    pub(in crate::app) fn restore_in_sight(&mut self, said: String, e: &NotBack) -> String {
        let NotBack::Failed(e) = e else {
            return said;
        };
        let Some(it) = InTheWay::in_error(e) else {
            return said;
        };
        let Some(before) = said.find(&it.to_string()) else {
            return said;
        };
        let hidden = self.how_a_put_is_hidden(&it.at);
        self.with_place(&said, it, hidden.as_deref(), &said[..before])
    }

    /// `e`, which says what was skipped, with how to see what has each place where the list
    /// leaves that out. The first path gives way to the key.
    fn with_places(&mut self, e: &str, skips: &Skips) -> String {
        let (mut said, mut whole) = (e.to_owned(), e.to_owned());
        let mut cut = false;
        for (n, (one, there, was)) in skips.places().enumerate() {
            let Some((before, how)) = said.find(&was).zip(self.how_hidden(there)) else {
                continue;
            };
            let why = format!("{}, {how}", one.why());
            let mut at = self.below_here(&one.at);
            whole = whole.replacen(&was, &Skips::with_why(&at, &why), 1);
            let beside = format!("error: {}{}", &said[..before], Skips::with_why("", &why));
            let room = LINE.saturating_sub(display_width(&beside));
            let room = room.max(LEAST_OF_PATH);
            if n == 0 && display_width(&at) > room {
                cut = true;
                at = format!("…{}", display_truncate_tail(&at, room - 1));
            }
            said = said.replacen(&was, &Skips::with_why(&at, &why), 1);
        }
        if cut {
            self.state.note_event(&whole);
        }
        said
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

    /// How to see what is at `at`, when a mask or a filter hides it or a folder on the way
    /// there from a column that is open. `None` when none does. A mask's key acts on the
    /// column with the keyboard, so another one that hides it is named. No key is where it
    /// shows nothing: a filter hides it still, or the column has the inventory or the
    /// graveyard in place of its list.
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
        // A filter ends when its column goes to another folder.
        let mut rest = at.components().skip(shared);
        let filtered = above.is_some()
            && rest.next().is_some_and(|first| {
                let first = col.listing.dir.join(first);
                (self.state).filter_leaves_out(side, &first, rest.next().is_some())
            });
        if hiding.is_empty() && !filtered {
            return None;
        }
        if filtered || col.view != View::Dir {
            return Some(self.hidden_past_a_key(side, filtered, !hiding.is_empty()));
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

    /// The same where a mask's key shows nothing: what hides it in the column `side`, a
    /// filter, a mask or both.
    fn hidden_past_a_key(&self, side: Side, filtered: bool, masked: bool) -> String {
        let column = (side != self.state.focused_side()).then_some(match side {
            Side::Left => "column a",
            Side::Right => "column b",
        });
        let by = if filtered { "the filter" } else { "a mask" };
        let too = if masked { " and a mask" } else { "" };
        match (column, self.state.col(side).view == View::Dir) {
            (None, true) => format!("hidden by {by}{too}"),
            (Some(column), true) => format!("hidden by {column}'s filter{too}"),
            (None, false) => format!("hidden in the list by {by}"),
            (Some(column), false) => format!("hidden in {column}'s list"),
        }
    }
}
