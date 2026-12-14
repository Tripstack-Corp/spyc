//! `^a R` on an agent's tab (#1608): the agent starts again in its slot and
//! picks its conversation back up, so updating an agent in a running tab is one
//! key. The conversation is the one a session save records for the tab, and the
//! command the one `spyc -r` rebuilds from that record, so a restart and a
//! restore agree on both. A shell running an agent restarts as its shell: the
//! agent's conversation isn't the shell's to resume.

use super::session::{ConversationClaims, claimed_saved_tab};
use super::{App, TabEntry, state};
use crate::agent::ResumeAction;
use crate::pane::tabs::{AgentActivity, PendingResumeSend};
use crate::state::sessions::{AgentKind, SavedTab};

/// What restarting a tab starts.
pub(super) struct Restart {
    /// The command, carrying any resume an agent takes as a flag.
    pub command: String,
    /// The conversation claude is handed by typing `/resume` once it has drawn.
    pub claude_resume: Option<String>,
    /// Whether the tab runs an agent of its own.
    pub agent: bool,
    /// Whether that agent picks a conversation back up.
    pub resumes: bool,
    /// Why an agent that has a conversation starts fresh anyway.
    pub fresh_because: Option<String>,
}

impl Restart {
    /// The flash once the tab has restarted, `command` its command before.
    pub(super) fn note(&self, command: &str) -> String {
        let cmd = spyc_jar::clean::shown_name(command);
        match (self.agent, self.resumes, &self.fresh_because) {
            (true, true, _) => format!("pane: restarted {cmd}, resuming its conversation"),
            (true, false, Some(why)) => format!("pane: restarted {cmd}, fresh: {why}"),
            (true, false, None) => {
                format!(
                    "pane: restarted {cmd}; it has no conversation of its own to resume, so it starts fresh"
                )
            }
            (false, ..) => format!("pane: restarted {cmd}"),
        }
    }
}

impl App {
    /// The confirm for restarting the running active tab, `shown` as its
    /// label shows: what `y` does to its conversation, and that it loses a
    /// turn in progress.
    pub(super) fn restart_question(&mut self, shown: &str) -> String {
        let Some((idx, working)) = self.runtime.project().pane_tabs.as_ref().map(|tabs| {
            (
                tabs.active_index(),
                tabs.active_info().activity == AgentActivity::Working,
            )
        }) else {
            return format!("restart running tab '{shown}'? [y/N] ");
        };
        match self.restart_of(idx) {
            Ok(restart) if restart.resumes && working => {
                format!("'{shown}' is working: restart it and resume its conversation? [y/N] ")
            }
            Ok(restart) if restart.resumes => {
                format!("restart '{shown}' and resume its conversation? [y/N] ")
            }
            _ => format!("restart running tab '{shown}'? [y/N] "),
        }
    }

    /// `:hooks on!`, once claude is wired: **restart the claude tab `tab_id`**
    /// (fresh env + hooks present from launch) and auto-`/resume` its
    /// conversation. The forceful escape hatch for when a live reload doesn't
    /// take. Resumes the conversation `^a R` would (`pane_restart.rs`); falls
    /// back to a fresh claude + "type /resume" when the tab has none. A tab that closed while the install ran restarts nothing.
    pub(super) fn restart_claude_tab(&mut self, tab_id: &str) {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let Some(tab_idx) = tabs.and_then(|t| t.tabs().iter().position(|e| e.info.id == tab_id))
        else {
            return;
        };
        let Some((cwd, kind, in_shell, owner, built)) = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .and_then(|t| t.tabs().get(tab_idx))
            .map(|entry| {
                let info = &entry.info;
                (
                    info.cwd.clone(),
                    info.agent().kind(),
                    info.launched_agent().kind() != info.agent().kind(),
                    info.claim_owner.clone(),
                    info.built_by_spyc,
                )
            })
        else {
            return;
        };
        if kind != crate::state::sessions::AgentKind::Claude {
            return;
        }
        // Restarting the tab would restart its shell, not claude, and type
        // `/resume` into that. Claude reloads its hooks live.
        if in_shell {
            self.state.flash_info(
                "claude runs in a shell here, so it isn't restarted; it picks the hooks up on its next turn",
            );
            return;
        }

        // The tab's own conversation, as `^a R` finds it: never the newest in
        // its directory, which may be another tab's.
        let restart = match self.restart_of(tab_idx) {
            Ok(restart) => restart,
            Err(why) => {
                self.state.flash_info(format!("restart: {why}"));
                return;
            }
        };
        let sid = restart.claude_resume;
        let resumed = sid.is_some();

        if self.refuses_restart_beside_its_jar(tab_idx) {
            return;
        }
        // A program in a jar is ended there by the start, once nothing
        // refuses the restart (#1792).
        if self.held_jar_of(tab_idx).is_none()
            && let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut()
            && let Some(entry) = tabs.tabs_mut().get_mut(tab_idx)
        {
            entry.pane.end_for_restart();
        }
        if self.spawn_agent_into_tab(tab_idx, &restart.command, &cwd, sid.clone()) {
            if let Some(entry) = self
                .runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .and_then(|tabs| tabs.tabs_mut().get_mut(tab_idx))
            {
                entry.info.built_by_spyc = built;
            }
            if let Some((sid, entry)) = sid.zip(
                self.runtime
                    .project_mut()
                    .pane_tabs
                    .as_mut()
                    .and_then(|tabs| tabs.tabs_mut().get_mut(tab_idx)),
            ) {
                // Back in its conversation, which still holds its scope claims.
                entry.info.live_session_id = Some(sid);
                entry.info.claim_owner = owner;
            }
            self.state.active_project_mut().focus = state::Focus::Pane;
            let note = if resumed {
                "restarting claude + resuming…"
            } else {
                "fresh claude (no session found; type /resume)"
            };
            // A stand-in's restart is said once it has started its program; a
            // start refused in the tab's place started nothing (#1825).
            let tabs = self.runtime.project_mut().pane_tabs.as_mut();
            match tabs.and_then(|tabs| tabs.tabs_mut().get_mut(tab_idx)) {
                Some(e) if e.pane.starting() => e.info.when_started.push((note.into(), true)),
                Some(e) if e.pane.process_id().is_none() => {}
                _ => self.state.flash_info(note),
            }
        }
    }

    /// What restarting the active project's tab at `idx` starts. `Err` when the
    /// tab is gone.
    pub(super) fn restart_of(&mut self, idx: usize) -> Result<Restart, String> {
        let info = &self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .and_then(|tabs| tabs.tabs().get(idx))
            .ok_or("that tab is gone")?
            .info;
        let (command, wraps) = (info.command.clone(), info.wraps_agent());
        // A tab a copy held back starts its saved command exactly, argument
        // for argument (#1848): spyc rewrites nobody's command.
        if info.copy_of.is_some() {
            return Ok(Restart {
                command,
                claude_resume: None,
                agent: false,
                resumes: false,
                fresh_because: None,
            });
        }
        let kind = info.launched_agent().kind();
        if kind == AgentKind::Other || kind != info.agent().kind() {
            return Ok(Restart {
                command,
                claude_resume: None,
                agent: false,
                resumes: false,
                fresh_because: None,
            });
        }
        let saved = self.saved_as_a_save_would(idx).ok_or("that tab is gone")?;
        let own_home = self.own_claude_home();
        let plan =
            crate::agent::resume::reconstruct_saved_tab(&saved, &saved.cwd, own_home.as_deref());
        Ok(match plan.resume {
            // What a restore keeps unopened, a restart starts as it always has:
            // its own command, fresh.
            ResumeAction::Refuse { reason } => Restart {
                command,
                claude_resume: None,
                agent: true,
                resumes: false,
                fresh_because: Some(
                    if saved.codex_home_unresolved && saved.codex_home.is_none() {
                        "its Codex home isn't known yet".into()
                    } else {
                        reason
                    },
                ),
            },
            ResumeAction::ClaudeStdin { session_id } => Restart {
                command: plan.command,
                claude_resume: Some(session_id),
                agent: true,
                resumes: true,
                fresh_because: None,
            },
            ResumeAction::None => {
                let resumes = plan.command != crate::agent::resume::fresh_command(&saved);
                Restart {
                    command: plan.command,
                    claude_resume: None,
                    agent: true,
                    resumes,
                    fresh_because: (!resumes && wraps).then(|| {
                        "it runs through its own command, which spyc adds no resume to".into()
                    }),
                }
            }
        })
    }

    /// The tab at `idx` as a session save would record it now: the save gives
    /// each conversation to the first tab that runs it, in switcher order across
    /// the open projects, so the tabs before this one claim theirs first.
    fn saved_as_a_save_would(&mut self, idx: usize) -> Option<SavedTab> {
        let here = self.state.active;
        let mut claims = ConversationClaims::new();
        for project in self.open_project_ids() {
            if project == here {
                break;
            }
            self.in_project(project, |app| {
                let own = app.own_claude_home();
                for tab in app
                    .runtime
                    .project()
                    .pane_tabs
                    .iter()
                    .flat_map(crate::pane::PaneTabs::tabs)
                {
                    claimed_saved_tab(tab, &mut claims, own.as_deref());
                }
            });
        }
        let own = self.own_claude_home();
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        let tab = tabs.tabs().get(idx)?;
        for earlier in &tabs.tabs()[..idx] {
            claimed_saved_tab(earlier, &mut claims, own.as_deref());
        }
        Some(claimed_saved_tab(tab, &mut claims, own.as_deref()))
    }
}

/// Pin `sid` to the restarted claude tab `entry`, so its next save records it,
/// and type `/resume <sid>` once claude has drawn. Not into a pane taken back
/// from a jar, whose agent is still in its conversation: typing there would
/// queue a prompt.
pub(super) fn hand_back(entry: &mut TabEntry, sid: String) {
    entry.info.live_session_id = Some(sid.clone());
    if !entry.pane.adopted() && !entry.pane.detached() {
        entry.info.pending_resume_send = Some(PendingResumeSend::Text {
            sid,
            after: std::time::Instant::now() + super::RESTORE_BANNER_SETTLE,
        });
    }
}

impl App {
    /// A tab running `cmd`, a command spyc built itself (#1848), which a copy
    /// of the session starts fresh: `Action::ResumePane`'s.
    pub fn open_built_pane_tab(&mut self, cmd: &str) {
        if self.open_pane_tab(cmd)
            && let Some(entry) = self
                .runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .and_then(|tabs| tabs.tabs_mut().last_mut())
        {
            entry.info.built_by_spyc = true;
        }
    }
}
