//! What a quit takes out of its saved session (#2045): the tasks it ended,
//! and the session itself once nothing in it would come back (#2501).

use std::path::PathBuf;

use super::{Manifest, parse_manifest, remove_session, save_session, session_file_name};

/// Take the tasks whose jars are `gone` out of the session saved under
/// `id`, the rest of it as saved: a quit saves before it ends them. A session
/// left with nothing to restore is removed, so `spyc -r` never lists it, and
/// this returns `true`.
pub fn forget_tasks(id: u64, gone: &[PathBuf]) -> std::io::Result<bool> {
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
    if manifest.brings_nothing_back() {
        return remove_session(id).map(|()| true);
    }
    save_session(&manifest).map(|()| false)
}

impl Manifest {
    /// Whether a restore would find nothing to bring back: what spyc asks
    /// before it makes a session's file (`App::has_restorable_state`), and no
    /// closed project to reopen.
    fn brings_nothing_back(&self) -> bool {
        self.tasks.is_empty()
            && self.scope_claims.is_empty()
            && self.closed_projects.is_empty()
            && (self.projects.iter())
                .all(|p| p.tabs.is_empty() && p.vsplit.is_none() && p.env.is_empty())
    }
}
