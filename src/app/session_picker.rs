//! The `-r` picker's rows: a saved session as one line. Every part of a row
//! came off disk, so each is cleaned and cut by the one cleaner, and one
//! hostile session's row can't push the others out of view (#1868).

use crate::state::sessions::{AgentKind, Manifest, SavedProject};

/// The most columns of a `-r` picker row's session name, project path, tab
/// labels and conversations, and of a several-project row's list: one hostile
/// saved session's row stays one line on a wide terminal and leaves the
/// others in view (#1868).
const ROW_NAME_COLS: usize = 40;
const ROW_PATH_COLS: usize = 50;
const ROW_LIST_COLS: usize = 30;
const ROW_PROJECTS_COLS: usize = 110;

/// One `-r` picker row. With one project it reads as a session always has: the
/// project's path, its tab labels and its agents' conversations. With several,
/// the projects take the path's place. `running_column` makes room for the
/// `running` mark when any row carries it.
pub(super) fn picker_row(
    index: usize,
    manifest: &Manifest,
    running: bool,
    running_column: bool,
) -> String {
    let age = crate::state::sessions::format_relative_time(manifest.epoch_secs);
    // A session's name and what it holds came off disk: each part cleaned
    // and cut by the one cleaner (#1868).
    let name = if manifest.name.is_empty() {
        "(unnamed)".to_owned()
    } else {
        spyc_jar::clean::shown(&manifest.name, ROW_NAME_COLS)
    };
    let status = if running_column {
        format!("{:<9}", if running { "running" } else { "" })
    } else {
        String::new()
    };
    let place = match manifest.projects.as_slice() {
        [project] => project_row(project),
        projects => spyc_jar::clean::shown(
            &crate::state::sessions::project_list_label(projects),
            ROW_PROJECTS_COLS,
        ),
    };
    let row = format!("  [{}]  {name:<22} {status}{age:<14} {place}", index + 1);
    match manifest.saved_where() {
        Some(saved) => format!("{row} — {saved}; spyc can't see whether it still runs there"),
        None => row,
    }
}

/// A one-project row's place: the project's path, its tab labels, and the
/// conversations its agents were in.
fn project_row(project: &SavedProject) -> String {
    use crate::state::sessions;
    let tab_count = project.tabs.len();
    let names: Vec<&str> = project.tabs.iter().map(|t| t.label.as_str()).collect();
    // Show agent session info (claude/codex) for tabs that have it.
    // Picker tooltips group by kind so a session with mixed
    // claude+codex panes is legible at a glance.
    let agent_info: Vec<String> = project
        .tabs
        .iter()
        .filter_map(|t| {
            let sid = t.agent_session_id.as_deref()?;
            let short_id = sessions::short_id(sid);
            let kind = t.effective_kind();
            if kind == AgentKind::Other {
                return None;
            }
            Some(
                crate::agent::profile_for(kind)
                    .picker_label(&short_id, t.agent_session_name.as_deref()),
            )
        })
        .collect();
    let tab_info = if tab_count == 0 {
        String::new()
    } else {
        format!(
            "  [{}]",
            spyc_jar::clean::shown(&names.join(", "), ROW_LIST_COLS)
        )
    };
    let agent_suffix = if agent_info.is_empty() {
        String::new()
    } else {
        format!(
            "  {}",
            spyc_jar::clean::shown(&agent_info.join(", "), ROW_LIST_COLS)
        )
    };
    let path = spyc_jar::clean::shown_path(&project.anchor().display().to_string(), ROW_PATH_COLS);
    format!("{path}{tab_info}{agent_suffix}")
}
