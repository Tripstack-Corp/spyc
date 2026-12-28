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
    /// Whether a markdown file opens with its outline beside it. Default on;
    /// `O` shows and hides it.
    pub outline: bool,
    /// How wide the outline is, in percent of the pager. Default 30; from 5 to
    /// 60, and never under 24 columns.
    pub outline_width: u16,
}

impl Default for PagerConfig {
    fn default() -> Self {
        Self {
            tab_width: 4,
            scrollback_line_numbers: false,
            outline: true,
            outline_width: crate::ui::pager::panel::PERCENT,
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
    #[serde(default)]
    pub(super) outline: Option<bool>,
    #[serde(default)]
    pub(super) outline_width: Option<u16>,
}
