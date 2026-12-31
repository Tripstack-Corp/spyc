//! `^a F` — fork the active tab: its conversation carries on in a new tab as a
//! branch, and the original line of inquiry stays where it was.
//!
//! What a fork is depends on the agent ([`ForkMode`]). claude and codex branch
//! into a new session that starts from the old one's history, which each agent
//! replays on screen and which `^a v` reads back. A tab with no conversation,
//! such as a shell, forks into a copy. agy and zot can resume a conversation but
//! not branch one, so `^a F` says so instead of opening the same one twice.

use std::collections::HashSet;
use std::path::PathBuf;

use super::App;
use crate::agent::ForkMode;
use crate::agent::behind_a_shell::command_gives_a_prompt;
use crate::keymap::Fork;
use crate::pane::TabInfo;
use crate::state::sessions::AgentKind;

/// The command a fork is built from, and the directory it starts in: the tab's
/// own command and cwd when it launched the agent it runs, or the agent's own
/// program and the shell's directory when a shell is running it (#544), so the
/// fork opens as a tab of that agent rather than a shell handed its flags. An
/// agent finds its sessions by the directory it started in, which a shell
/// keeps while the agent runs.
fn fork_base(info: &TabInfo, live_cwd: PathBuf) -> (String, PathBuf) {
    let agent = info.agent();
    if info.launched_agent().kind() == agent.kind() {
        (info.command.clone(), info.cwd.clone())
    } else {
        (agent.binary().to_string(), live_cwd)
    }
}

/// The command a copy runs and the directory it starts in: where its program is
/// now, or for a line only a shell can run where the tab started, since a `cd`
/// in it goes from there.
fn copy_base(info: &TabInfo, live_cwd: PathBuf) -> (String, PathBuf) {
    let command = info.command.clone();
    let moves_itself =
        !command.trim().is_empty() && !crate::shell::assignments::is_one_program(&command);
    let cwd = if moves_itself {
        info.cwd.clone()
    } else {
        live_cwd
    };
    (command, cwd)
}

/// Whether `^a F` forks a tab running what `info` names at all: the kinds
/// [`App::fork_active_tab`] refuses before it looks for a conversation.
pub(super) fn forks(info: &TabInfo) -> bool {
    match info.agent().fork_mode() {
        ForkMode::Branch(_) => !info.wraps_agent(),
        ForkMode::Duplicate => true,
        ForkMode::Unsupported => false,
    }
}

/// What `^a F` makes of a tab running what `info` names, for its popup's row.
/// Another copy of one on another host isn't sent its prompt again
/// ([`App::forks_far`]).
pub(super) fn fork_of(info: &TabInfo) -> Fork {
    let sent_again = info.far.is_some() && command_gives_a_prompt(&info.command);
    if sent_again || !forks(info) {
        return Fork::Nothing;
    }
    match info.agent().fork_mode() {
        ForkMode::Duplicate => Fork::Copy,
        ForkMode::Branch(_) | ForkMode::Unsupported => Fork::Conversation,
    }
}

/// Whether the app holds what `^a F` forks `info`'s tab from, read without
/// the agent's files: a tab that branches a conversation needs one pinned to
/// it, and codex its launch home too, or [`App::fork_active_tab`] refuses.
/// Without a pin, the fork itself may still find one in the agent's own
/// records; the menu, which reads no files, leaves the row out.
pub(super) fn fork_source_known(info: &TabInfo) -> bool {
    let agent = info.agent();
    match agent.fork_mode() {
        ForkMode::Branch(_) => {
            info.pinned_session_id().is_some()
                && (agent.kind() != AgentKind::Codex || info.codex_home.is_some())
        }
        ForkMode::Duplicate | ForkMode::Unsupported => true,
    }
}

impl App {
    pub fn fork_active_tab(&mut self) {
        if self.forks_far() {
            return;
        }
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return;
        };
        let active = tabs.active_index();
        let entry = &tabs.tabs()[active];
        // A tab a restore held starts only by `^a R` (#1848, #2478).
        if entry.info.held() {
            self.state
                .flash_info("fork: this tab hasn't started: press ^a R first");
            return;
        }
        let start = entry.info.start_env.clone();
        let profile = entry.info.agent();
        let home = entry.info.codex_home.clone();
        let built = entry.info.built_by_spyc;
        let claude = self.claude_home_lookup(entry);
        if profile.kind() == crate::state::sessions::AgentKind::Codex && home.is_none() {
            self.state
                .flash_info("fork: Codex launch home is not identified yet");
            return;
        }
        let (command, cwd) = match profile.fork_mode() {
            ForkMode::Branch(_) if entry.info.wraps_agent() => {
                self.state.flash_info(format!(
                    "fork: this tab runs {} through its own command, and spyc adds no flags to a wrapper",
                    profile.name()
                ));
                return;
            }
            ForkMode::Branch(fork) => {
                // The other tabs' conversations are theirs, so the resolver's
                // fallbacks must not hand this fork one of them. This tab's own
                // pin stays usable when another tab runs it too.
                let own = entry.info.pinned_session_id();
                let claimed: HashSet<String> = tabs
                    .tabs()
                    .iter()
                    .filter(|t| t.info.codex_home == home)
                    .filter_map(|t| t.info.pinned_session_id())
                    .filter(|&id| Some(id) != own)
                    .map(str::to_owned)
                    .collect();
                let claude_home = claude.resolve();
                let (Some(sid), _) =
                    super::session::tab_conversation(entry, &claimed, claude_home.as_deref())
                else {
                    self.state.flash_info(format!(
                        "fork: nothing to branch yet — this {} tab has no saved conversation",
                        profile.name()
                    ));
                    return;
                };
                let (base, cwd) = fork_base(&entry.info, entry.live_cwd());
                let command = match fork(&base, &sid) {
                    Ok(command) => command,
                    Err(error) => {
                        self.state.flash_error(format!("fork: {error:#}"));
                        return;
                    }
                };
                (command, cwd)
            }
            ForkMode::Duplicate => copy_base(&entry.info, entry.live_cwd()),
            ForkMode::Unsupported => {
                self.state.flash_info(format!(
                    "fork: {} can't branch a conversation, only resume it in place",
                    profile.name()
                ));
                return;
            }
        };
        // The fork reuses its tab's home, and starts in the environment its
        // tab did (#1848).
        let (slot, record) = (
            super::pane_tabs::TabSlot::Append,
            super::pane_starts::Record::None,
        );
        if self.spawn_tab_for(&command, &cwd, slot, home.as_deref(), record, None, start) {
            // The fork runs the same command, so the same Claude home.
            if let Some(fork) = self
                .runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .and_then(|tabs| tabs.tabs_mut().last_mut())
            {
                fork.info.claude_home = claude.reported;
                fork.info.built_by_spyc = built;
            }
            let forked = self
                .runtime
                .project()
                .pane_tabs
                .as_ref()
                .map_or(0, |tabs| tabs.tabs().len());
            self.state
                .flash_info(format!("forked tab {} into tab {forked}", active + 1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fork_base;
    use crate::pane::{RunningAgent, TabInfo};
    use crate::state::sessions::AgentKind;
    use std::path::PathBuf;

    const fn running(kind: AgentKind) -> RunningAgent {
        RunningAgent {
            kind,
            pid: 1,
            started_epoch_secs: 1,
            backgrounded: false,
            on_shared_daemon: false,
        }
    }

    /// A tab launched as its agent forks from its own command, in its own cwd.
    #[test]
    fn a_launched_agent_forks_from_its_command() {
        let info = TabInfo::new("claude --model opus", "/w/app");
        assert_eq!(
            fork_base(&info, PathBuf::from("/elsewhere")),
            ("claude --model opus".to_string(), PathBuf::from("/w/app"))
        );
    }

    /// A shell running an agent forks into that agent, from its own program
    /// and the directory it started in; the shell's command would have been
    /// handed `--resume … --fork-session` (`zsh --resume …`).
    #[test]
    fn a_shell_running_an_agent_forks_into_that_agent() {
        let mut info = TabInfo::new("zsh", "/w");
        info.running = Some(running(AgentKind::Claude));
        assert_eq!(
            fork_base(&info, PathBuf::from("/w/app")),
            ("claude".to_string(), PathBuf::from("/w/app"))
        );
        info.running = Some(running(AgentKind::Codex));
        assert_eq!(fork_base(&info, PathBuf::from("/w/app")).0, "codex");
    }
}
