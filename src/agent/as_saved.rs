//! What a saved command does with a conversation when it starts as it is, for a
//! copy's held tab to say before `^a R` does it.

use super::codex_command;
use super::resume::{fresh_command, goes_to_a_session, is_wrapper};

/// What `tab`'s command, started exactly as saved, does with a conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsSaved {
    /// It starts a new one.
    Afresh,
    /// It goes on in one it names, or in the last.
    GoesOn,
    /// spyc can't tell, or it goes to a session that may still run.
    Unknown,
}

/// What `tab`'s command does when `^a R` starts it as saved, in a copy.
pub fn as_saved(tab: &crate::state::sessions::SavedTab) -> AsSaved {
    let command = &tab.command;
    let is_codex = tab.effective_kind() == crate::state::sessions::AgentKind::Codex;
    let goes_on = if is_codex {
        codex_command::resume_selector(command).is_some()
    } else {
        fresh_command(tab) != *command
    };
    if is_wrapper(tab)
        || goes_to_a_session(tab)
        || (is_codex && codex_command::baseline(command).is_err())
    {
        AsSaved::Unknown
    } else if goes_on {
        AsSaved::GoesOn
    } else {
        AsSaved::Afresh
    }
}
