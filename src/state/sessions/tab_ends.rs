//! What a quit says of a tab saved mid-start (#2605). A quit saves the session
//! before it ends the tabs' programs, so a tab still starting is saved as
//! one, and a restore never starts such a tab again: nothing names what its
//! start may have run. The start lands before spyc goes, and what it landed
//! with is then written in the start's place.

use std::path::PathBuf;

use super::{JarProcess, Manifest, SavedProgramState, SavedTab, parse_manifest, save_session};

/// What the quit knows of the program of the tab `tab` (its pane id), once
/// its start has landed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabEnd {
    pub tab: String,
    pub state: SavedProgramState,
    /// The jar that program ran in, that jar as a process, and the program;
    /// `None` keeps what the save says of them.
    pub ran_in: Option<(PathBuf, Option<JarProcess>, Option<JarProcess>)>,
}

/// Write each of `ends` in the session saved under `id`, the rest of it as
/// saved. Only a tab saved mid-start changes.
pub fn say_how_tabs_ended(id: u64, ends: &[TabEnd]) -> std::io::Result<()> {
    let Some(path) = super::sessions_dir().map(|d| d.join(super::session_file_name(id))) else {
        return Ok(());
    };
    let text = match crate::state::private::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        text => text?,
    };
    let saved = serde_json::from_str(&text).map_err(std::io::Error::other)?;
    let Some(mut manifest) = parse_manifest(saved) else {
        return Err(std::io::Error::other("not a session this spyc reads"));
    };
    if !name(&mut manifest, ends) {
        return Ok(());
    }
    save_session(&manifest)
}

/// `manifest` with `ends`; whether any of its tabs changed.
fn name(manifest: &mut Manifest, ends: &[TabEnd]) -> bool {
    let mut changed = false;
    for tab in manifest.projects.iter_mut().flat_map(|p| &mut p.tabs) {
        let end = ends.iter().find(|e| e.tab == tab.pane_id);
        if let Some(end) = end.filter(|_| mid_start(tab)) {
            tab.program_state = end.state;
            if let Some((socket, process, program)) = &end.ran_in {
                tab.jar_socket = Some(socket.clone());
                tab.jar_process = *process;
                tab.jar_program = *program;
            }
            changed = true;
        }
    }
    changed
}

const fn mid_start(tab: &SavedTab) -> bool {
    matches!(
        tab.program_state,
        SavedProgramState::Starting | SavedProgramState::StartingTold
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32) -> JarProcess {
        JarProcess {
            pid,
            started: 5,
            exact: crate::proc_group::Exact::NONE,
        }
    }

    /// A tab saved mid-start takes what its start landed with; one saved
    /// running, and one no start landed for, keep what the save says.
    #[test]
    fn only_a_tab_saved_mid_start_takes_what_its_start_landed_with() {
        let tab = |id: &str, state: &str| {
            serde_json::json!({
                "command": "cat", "label": "cat", "cwd": "/w", "pane_id": id,
                "jar_socket": format!("/j/{id}.sock"), "program_state": state,
            })
        };
        let mut session = parse_manifest(serde_json::json!({
            "id": 7, "epoch_secs": 100, "saved_at": "then", "cwd": "/w",
            "tabs": [
                tab("a", "starting"), tab("b", "running"), tab("c", "starting"),
                tab("d", "starting_told"),
            ],
            "active_tab": 0, "pane_height_pct": 45, "pane_focused": true,
        }))
        .expect("a session");
        let end = |id: &str, state, ran_in| TabEnd {
            tab: id.into(),
            state,
            ran_in,
        };
        let jar = Some(("/k/a.sock".into(), Some(process(1)), Some(process(2))));
        let ends = [
            end("a", SavedProgramState::Running, jar),
            end("b", SavedProgramState::Ended, None),
            end("d", SavedProgramState::Ended, None),
        ];
        assert!(name(&mut session, &ends));
        let said: Vec<_> = (session.projects[0].tabs.iter())
            .map(|t| {
                let socket = t.jar_socket.as_ref().map(|s| s.display().to_string());
                (
                    t.program_state,
                    socket.unwrap(),
                    t.jar_program.map(|p| p.pid),
                )
            })
            .collect();
        let kept = |id: &str| format!("/j/{id}.sock");
        assert_eq!(
            said,
            [
                (SavedProgramState::Running, "/k/a.sock".into(), Some(2)),
                (SavedProgramState::Running, kept("b"), None),
                (SavedProgramState::Starting, kept("c"), None),
                (SavedProgramState::Ended, kept("d"), None),
            ]
        );
        assert!(!name(&mut session, &ends[..1]), "said once");
    }
}
