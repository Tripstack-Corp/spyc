//! An orphan's jar as a saved session would name it, for a restore to take back.

use std::path::PathBuf;

use crate::pane::jar::orphans::Orphan;
use crate::state::sessions::{AgentKind, SavedTab};

/// A tab to restore around an orphan's jar, as a saved session would have it.
pub(super) fn saved_tab(o: Orphan) -> SavedTab {
    let command = if o.command.is_empty() {
        o.label.clone()
    } else {
        o.command
    };
    let cwd = [o.cwd.as_str(), o.project_home.as_str()]
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    SavedTab {
        label: if o.label.is_empty() {
            command.clone()
        } else {
            o.label
        },
        command,
        cwd,
        agent_kind: agent_kind(&o.agent),
        agent_session_id: None,
        agent_session_name: None,
        codex_home: None,
        codex_home_unresolved: false,
        claude_home: None,
        claim_owner: String::new(),
        pane_id: if o.pane_id.is_empty() {
            uuid::Uuid::now_v7().to_string()
        } else {
            o.pane_id
        },
        agent_hint: None,
        unopened: false,
        live: None,
        jar_process: None,
        jar_program: None,
        jar_socket: Some(o.socket),
        program_state: crate::state::sessions::SavedProgramState::Running,
        copy_of: None,
        built_by_spyc: false,
        remote: None,
        vim: None,
    }
}

/// An agent by the name the jar was told.
fn agent_kind(name: &str) -> AgentKind {
    match name {
        "claude" => AgentKind::Claude,
        "codex" => AgentKind::Codex,
        "agy" => AgentKind::Agy,
        "zot" => AgentKind::Zot,
        _ => AgentKind::Other,
    }
}
