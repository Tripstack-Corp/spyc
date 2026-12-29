//! A Claude tab's vim prompt, as a handover saves it for the `Esc` guard
//! (`app::esc_guard`): Claude's status line says the mode only when it next
//! runs, and its hooks say that the turn runs only at its next tool. Only the
//! save that hands a session over has it, and only while `/vim` is on.
//!
//! The guard fails open, so whatever of it can't be read is not known.

use serde::{Deserialize, Deserializer, Serialize};

use crate::agent::claude_statusline::{VimMode, known_vim_mode};

/// A Claude tab's vim prompt (`SavedTab::vim`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedVim {
    /// The prompt's mode. One this spyc doesn't know reads as none.
    #[serde(
        default,
        deserialize_with = "known_vim_mode",
        skip_serializing_if = "Option::is_none"
    )]
    pub mode: Option<VimMode>,
    /// Its turn runs, though its last report of that may have run out.
    #[serde(default, deserialize_with = "super::manifest::only_true")]
    pub turn_open: bool,
}

/// A tab's `vim` record: a value of another shape is none, never a file that
/// doesn't load.
pub(super) fn record<'de, D: Deserializer<'de>>(d: D) -> Result<Option<SavedVim>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).ok())
}
