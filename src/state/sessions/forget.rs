//! What a quit takes out of its saved session (#2045): the tasks it ended,
//! and the session itself where they (#2501), or ones that ended before it
//! (#2619), are all it ever had to restore.

use std::path::PathBuf;

use super::{Manifest, parse_manifest, remove_session, save_session, session_file_name};

/// Take the tasks whose jars are `gone` out of the session saved under
/// `id`, the rest of it as saved: a quit saves before it ends them. Without
/// `keep` (`AppState::keeps_session`), a session left with no task is removed,
/// so `spyc -r` never lists it, and this returns `true`.
pub fn forget_tasks(id: u64, gone: &[PathBuf], keep: bool) -> std::io::Result<bool> {
    let Some(path) = super::sessions_dir().map(|d| d.join(session_file_name(id))) else {
        return Ok(false);
    };
    let text = match crate::state::private::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        text => text?,
    };
    let saved = serde_json::from_str(&text).map_err(std::io::Error::other)?;
    let Some(mut manifest) = parse_manifest(saved) else {
        return Err(std::io::Error::other("not a session this spyc reads"));
    };
    let listed = manifest.tasks.len();
    manifest.tasks.retain(|t| !gone.contains(&t.jar_socket));
    if manifest.tasks.len() == listed {
        return Ok(false);
    }
    if !keep && manifest.tasks.is_empty() {
        return remove_session(id).map(|()| true);
    }
    save_session(&manifest).map(|()| false)
}

/// Remove the session saved under `id` where its file, as last saved, holds
/// nothing or only tasks. Whether it did: one it couldn't remove stays, for
/// the save to go over.
pub fn forget_if_only_tasks(id: u64) -> bool {
    super::sessions_dir()
        .map(|dir| dir.join(session_file_name(id)))
        .is_some_and(|path| super::prune::only_tasks(&path))
        && remove_session(id).is_ok()
}

impl Manifest {
    /// Whether a restore would bring back anything of the user's besides the
    /// tasks. Where the cursor was isn't counted, since it is always on some
    /// file, nor the pane's height, which only an open tab lets anyone change.
    pub fn holds_more_than_tasks(&self) -> bool {
        self.holds_more_than_tasks_and_a_directory()
            || (self.projects.iter()).any(|p| p.left_cwd.as_ref() != Some(&p.start_dir))
    }

    /// [`Self::holds_more_than_tasks`], where the user went aside: spyc makes
    /// no session's file for that alone.
    pub fn holds_more_than_tasks_and_a_directory(&self) -> bool {
        let [project] = self.projects.as_slice() else {
            return true;
        };
        let column = project.left_column.as_ref();
        !self.scope_claims.is_empty()
            || !self.closed_projects.is_empty()
            || !project.tabs.is_empty()
            || project.vsplit.is_some()
            || !project.env.is_empty()
            || project.agent_hud.is_some()
            || !project.remote_hosts.is_empty()
            || column.is_some_and(|c| !c.picks.is_empty() || c.filter.is_some())
    }
}
