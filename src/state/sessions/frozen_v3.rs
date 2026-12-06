//! The session manifest's shapes as 3.0 writes and reads them (version 3,
//! at 3.0's code), frozen for the cross-version tests in
//! `saved_path_tests.rs`: whatever this build writes, a 3.0 spyc must still
//! read, and this build must read what 3.0 wrote. Never edited to follow a
//! later build. Leaf types this boundary doesn't touch (a project's id, the
//! HUD mode, a scope claim) are kept as JSON values.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub id: u64,
    pub epoch_secs: u64,
    #[serde(default)]
    pub saved_at: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_started: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_project: Option<Value>,
    pub projects: Vec<SavedProject>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope_claims: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed_projects: Vec<ClosedProject>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<SavedTask>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SavedTask {
    pub title: String,
    pub cmd_display: String,
    pub jar_socket: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClosedProject {
    pub closed_secs: u64,
    pub project: SavedProject,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedProject {
    pub id: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<PathBuf>,
    #[serde(default)]
    pub label: String,
    pub start_dir: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_cwd: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vsplit: Option<SavedVsplit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_column: Option<SavedColumn>,
    pub pane_height_pct: u16,
    #[serde(default)]
    pub pane_focused: bool,
    #[serde(default)]
    pub tabs: Vec<SavedTab>,
    #[serde(default)]
    pub active_tab: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_hud: Option<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedVsplit {
    pub width_pct: u16,
    pub full_height: bool,
    pub focus_right: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_cwd: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_column: Option<SavedColumn>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SavedColumn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub picks: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedTab {
    pub command: String,
    pub label: String,
    pub cwd: PathBuf,
    #[serde(default)]
    pub agent_kind: String,
    #[serde(
        default,
        alias = "claude_session_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub agent_session_id: Option<String>,
    #[serde(
        default,
        alias = "claude_session_name",
        skip_serializing_if = "Option::is_none"
    )]
    pub agent_session_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_home: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub codex_home_unresolved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_home: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub claim_owner: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pane_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_hint: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unopened: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jar_socket: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jar_process: Option<JarProcess>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jar_program: Option<JarProcess>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<SavedLive>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct JarProcess {
    pub pid: u32,
    pub started: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedLive {
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_on: Option<String>,
    pub left_ms: u64,
}
