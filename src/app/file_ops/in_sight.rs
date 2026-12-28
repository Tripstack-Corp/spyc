//! What is in the way of a copy, a move or a put, as the user can find it: by its path
//! from the folder they are in and, when the list leaves it out, the key that shows it.

use std::path::{Component, Path, PathBuf};

use super::super::App;
use super::Skips;
use crate::keymap::Action;
use crate::keymap::live_key::Place;
use crate::ui::{display_truncate_tail, display_width};

/// The most columns of a path that a line of 80 has room for beside the key.
const BESIDE_A_KEY: usize = 27;

/// The same with no key to name.
const ALONE: usize = 43;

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
                let room = if hidden.is_some() {
                    BESIDE_A_KEY
                } else {
                    ALONE
                };
                let mut at = self.below_here(&it.at);
                if display_width(&at) > room {
                    at = format!("…{}", display_truncate_tail(&at, room - 1));
                    self.state.note_event(e);
                }
                e.replacen(&it.to_string(), &it.shown_as(&at, hidden.as_deref()), 1)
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
    /// a column that is open. `None` when none does.
    fn how_hidden(&self, at: &Path) -> Option<String> {
        let at = plain(&self.shown_dest(at));
        // The column that shows the most of the way, the user's own of two alike.
        let others = self.state.active_sides().map(|side| self.state.col(side));
        let above = others
            .chain([self.state.cur()])
            .filter(|col| at.starts_with(&col.listing.dir))
            .max_by_key(|col| col.listing.dir.components().count());
        let col = above.unwrap_or_else(|| self.state.cur());
        let shared = (at.components())
            .zip(col.listing.dir.components())
            .take_while(|(a, b)| a == b)
            .count();
        let hiding = at.components().skip(shared).find_map(|part| {
            let name = part.as_os_str().to_string_lossy();
            let hiding: Vec<u8> = col.masks.hiding(&name).collect();
            (!hiding.is_empty()).then_some(hiding)
        })?;
        self.how_to_show(&hiding)
    }

    /// The same of `name`, in the folder the user is in.
    pub(in crate::app) fn how_hidden_here(&self, name: &str) -> Option<String> {
        let hiding: Vec<u8> = self.state.cur().masks.hiding(name).collect();
        self.how_to_show(&hiding)
    }

    /// The keys that turn the masks `hiding` off, in words. `None` for no mask.
    fn how_to_show(&self, hiding: &[u8]) -> Option<String> {
        if hiding.is_empty() {
            return None;
        }
        let keys = hiding.iter().map(|&n| {
            let default = if n == 1 { "a" } else { "o" };
            self.key_now(default, &Action::ToggleMask(n), Place::List)
        });
        Some(match keys.collect::<Option<Vec<_>>>().as_deref() {
            Some([key]) => format!("hidden (`{key}` shows it)"),
            Some([one, other]) => format!("hidden (`{one}` and `{other}` show it)"),
            _ => "hidden by a mask".to_owned(),
        })
    }
}
