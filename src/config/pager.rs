//! `[pager]`: how spyc's pager shows what it shows.

use serde::Deserialize;

/// Pager / viewer knobs.
#[derive(Debug, Clone)]
pub struct PagerConfig {
    /// How many columns a tab character expands to in the pager (and
    /// the `^a v` scrollback). Default 4. `w` reveals each expanded tab
    /// with a `→` marker; with `w` off the tab is plain indentation.
    /// Clamped to at least 1 on load (a 0-width tab would vanish).
    pub tab_width: usize,
    /// Whether the `^a v` scrollback opens with line numbers. Default off;
    /// `l` still toggles it once open.
    pub scrollback_line_numbers: bool,
}

impl Default for PagerConfig {
    fn default() -> Self {
        Self {
            tab_width: 4,
            scrollback_line_numbers: false,
        }
    }
}

/// On-disk shape of `[pager]`. `Option` for the same "didn't set"
/// distinguishability as the other tables.
#[derive(Debug, Default, Deserialize)]
pub(super) struct FilePager {
    #[serde(default)]
    pub(super) tab_width: Option<usize>,
    #[serde(default)]
    pub(super) scrollback_line_numbers: Option<bool>,
}
