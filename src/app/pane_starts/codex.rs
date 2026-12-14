//! A codex tab's launch: what its pane runs, and the home and conversation
//! its launch tells.

use super::{App, Pane};

impl App {
    /// What a pane actually runs for `cmd`: a codex pane gets `--no-daemon`
    /// (`agent::codex_without_daemon`) unless `[pane] codex_daemon` lets it
    /// join codex's shared server. The tab keeps `cmd` itself.
    pub(in crate::app) fn spawn_command<'a>(&self, cmd: &'a str) -> std::borrow::Cow<'a, str> {
        let codex = crate::agent::detect(cmd).kind() == crate::state::sessions::AgentKind::Codex;
        if codex && !self.state.active_project().config.pane.codex_daemon {
            crate::agent::codex_without_daemon(cmd)
        } else {
            std::borrow::Cow::Borrowed(cmd)
        }
    }
}

/// A respawned codex tab's launch home and conversation, as its command and
/// its launch tell them: `home` is the one its last launch had.
pub(in crate::app) fn note_codex_launch(
    info: &mut crate::pane::tabs::TabInfo,
    home: Option<std::path::PathBuf>,
    pane: &Pane,
    cmd: &str,
    cwd: &std::path::Path,
) {
    if info.launched_agent().kind() == crate::state::sessions::AgentKind::Codex {
        info.codex_home = home.or_else(|| {
            pane.host
                .launch_environment()
                .and_then(|env| crate::agent::codex_home::from_launch(&env, cwd))
        });
        info.codex_session_id = crate::state::codex_transcript::resume_uuid_from_command(cmd);
    }
}
