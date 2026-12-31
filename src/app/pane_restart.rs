//! `^a R` on an agent's tab (#1608): the agent starts again in its slot and
//! picks its conversation back up, so updating an agent in a running tab is one
//! key. The conversation is the one a session save records for the tab, and the
//! command the one `spyc -r` rebuilds from that record, so a restart and a
//! restore agree on both: a codex or zot tab whose conversation spyc never
//! learned starts fresh by either (#2680), and so does one that a restore left ended
//! and whose conversation another spyc has by now. A shell running an agent restarts as
//! its shell: the agent's conversation isn't the shell's to resume.

use super::pane_starts::Record;
use super::pane_tabs::{TabSlot, between_read_and_start};
use super::session::{ConversationClaims, claimed_saved_tab};
use super::session_restore::plans::splits_anothers;
use super::{App, TabEntry, TabInfo, state};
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

/// `command`, a codex tab's that spyc can't rebuild whole, without the
/// `resume --last` a person typed for its first start: by now the last
/// conversation may be another tab's (#2680). `Err` when it can't go.
fn not_the_last(command: String) -> Result<String, String> {
    use crate::agent::codex_command::only_a_prompt_says_last;
    use crate::agent::resume::{command_without_codex_resume, has_word};
    if !has_word(&command, "--last") || only_a_prompt_says_last(&command) {
        return Ok(command);
    }
    let fresh = command_without_codex_resume(&command);
    if has_word(&fresh, "--last") {
        let why = "its command goes on in codex's last conversation, which may be \
                   another tab's by now; start codex in a new tab";
        return Err(why.into());
    }
    Ok(fresh)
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

    /// The confirm for starting the active tab, which a restore left
    /// unstarted, when its command may give its agent a prompt it had already.
    /// One left ended is asked about where its agent starts fresh.
    pub(super) fn question_of_a_held_prompt(&mut self) -> Option<String> {
        let idx = self.runtime.project().pane_tabs.as_ref()?.active_index();
        let ended = self.left_ended(idx);
        let info = self.active_tab_info().filter(|info| info.held() || ended)?;
        let held = info.held();
        let sends = info.held_for_its_prompt
            || crate::agent::behind_a_shell::command_gives_a_prompt(&info.command);
        let shown = info.shown_label();
        let fresh = |app: &mut Self| app.restart_of(idx).is_ok_and(|r| r.agent && !r.resumes);
        let sends = sends && (held || fresh(self));
        (sends && matches!(self.state.mode, super::Mode::Normal))
            .then(|| format!("start '{shown}', which sends any prompt again? [y/N] "))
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
        let Some((cwd, kind, in_shell, owner, built, held)) = self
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
                    info.held(),
                )
            })
        else {
            return;
        };
        // A tab a restore held starts only by `^a R` (#1848, #2478), and reads
        // the hooks when it does.
        if kind != crate::state::sessions::AgentKind::Claude || held {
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

        if self.leaves_the_hooks_to_its_start(tab_idx)
            || self.refuses_restart_beside_its_jar(tab_idx)
            || self.has_no_room_to_restart(tab_idx)
        {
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
        // The user may have gone on with it in another spyc since it ended.
        if self.left_ended(idx) && splits_anothers(&plan, &saved) {
            return Ok(Restart {
                command: crate::agent::resume::fresh_command(&saved),
                claude_resume: None,
                agent: true,
                resumes: false,
                fresh_because: Some("another spyc has its conversation".into()),
            });
        }
        Ok(match plan.resume {
            // What a restore keeps unopened, a restart starts by its own
            // command, fresh.
            ResumeAction::Refuse { reason } => Restart {
                command: not_the_last(command)?,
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
            ResumeAction::Unlearned => Restart {
                command: plan.command,
                claude_resume: None,
                agent: true,
                resumes: false,
                fresh_because: Some(crate::agent::unlearned::why(kind)),
            },
            ResumeAction::None => {
                let fresh = crate::agent::resume::fresh_command(&saved);
                let resumes = plan.command != fresh;
                let fresh_because = (!resumes && wraps)
                    .then_some("it runs through its own command, which spyc adds no resume to");
                Restart {
                    command: if resumes { plan.command } else { fresh },
                    claude_resume: None,
                    agent: true,
                    resumes,
                    fresh_because: fresh_because.map(Into::into),
                }
            }
        })
    }

    /// Whether a restore left the tab at `idx` ended, and nothing has started it.
    fn left_ended(&self, idx: usize) -> bool {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        (tabs.and_then(|tabs| tabs.tabs().get(idx))).is_some_and(TabEntry::came_back_ended)
    }

    /// Why a restart of the tab at `idx` starts nothing: it is one a copy
    /// holds, and the original's program, or what that left, still runs, or
    /// may (#2476). Its start would refuse too, but offer a `kill` for what is
    /// the original's.
    pub(super) fn beside_its_original(&self, idx: usize) -> Option<String> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        tabs.tabs().get(idx)?.info.copy_of.as_ref()?;
        let beside = self.earlier_of(idx).shown_ended().err()?;
        let what = match beside.program {
            Some(program) if crate::pane::jar::runs(program) => {
                format!("the original's program still runs (pid {})", program.pid)
            }
            // Its pid may be another's by now, so nothing is named.
            Some(_) => "something the original's program left may still run".to_owned(),
            None => "nothing shows whether the original's program has ended".to_owned(),
        };
        Some(format!(
            "restart: nothing was started; this tab is a copy, and {what}: quit, then `spyc -r` \
             takes the original session back"
        ))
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

    /// Whether the active project's tab at `tab_idx` runs codex whose launch
    /// home isn't known yet.
    fn codex_home_unknown(&self, tab_idx: usize) -> bool {
        self.runtime
            .project()
            .pane_tabs
            .as_ref()
            .and_then(|tabs| tabs.tabs().get(tab_idx))
            .is_some_and(|entry| {
                entry.info.agent().kind() == crate::state::sessions::AgentKind::Codex
                    && entry.info.codex_home.is_none()
            })
    }

    /// Respawn `cmd` (an agent) into the tab at `tab_idx`, replacing whatever
    /// is there, with the agent env (`SPYC_MCP_SOCK` + `SPYC_PANE_ID`) injected
    /// so the fresh process can report status — the same env `open_pane_tab_in`
    /// gives a launched agent. The CALLER kills a prior child on a PTY of
    /// spyc's first; one in a jar the start ends there (#1792). When
    /// `resume_sid` is `Some`, arms the `/resume <sid>` stdin injection (shared
    /// with session restore) so a Claude conversation is recovered after the
    /// banner settles. Returns whether the spawn succeeded; prunes any orphaned
    /// scrollback stream left by the replaced entry.
    pub(super) fn spawn_agent_into_tab(
        &mut self,
        tab_idx: usize,
        cmd: &str,
        cwd: &std::path::Path,
        resume_sid: Option<String>,
    ) -> bool {
        if self.codex_home_unknown(tab_idx) {
            self.state
                .flash_info("restart: Codex launch home is not identified yet");
            return false;
        }
        let wake = self.make_pane_wake();
        let mut info = TabInfo::new(cmd, cwd);
        if let Some(entry) = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .and_then(|tabs| tabs.tabs().get(tab_idx))
        {
            info.agent_hint = entry.info.agent_hint;
            info.claude_home.clone_from(&entry.info.claude_home);
            info.start_env.clone_from(&entry.info.start_env);
        }
        let kind = info.agent().kind();
        info.status_hooks_at_spawn = super::wiring::hooks_present(kind);
        info.conversation_saved = resume_sid.is_some();
        let (rows, cols) = self.tab_start_size(kind, info.feeds_strip());
        if let Some(sid) = resume_sid {
            info.pending_resume_send = Some(crate::pane::tabs::PendingResumeSend::Text {
                sid,
                after: std::time::Instant::now() + super::RESTORE_BANNER_SETTLE,
            });
        }
        // Owned locals so the `&str` env slice outlives the spawn call. No
        // state dir means no socket to advertise (see the fresh-spawn path).
        let sock_str = crate::mcp::socket_path().map(|p| p.to_string_lossy().into_owned());
        let pane_id = info.id.clone();
        let home = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .and_then(|tabs| tabs.tabs().get(tab_idx))
            .and_then(|entry| entry.info.codex_home.clone());
        let mut extra_env = vec![("SPYC_PANE_ID", pane_id.as_str())];
        if let Some(sock) = sock_str.as_deref() {
            extra_env.push(("SPYC_MCP_SOCK", sock));
        }
        if let Some(home) = home.as_deref() {
            let Some(home) = home.to_str() else {
                self.state
                    .flash_error("pane: Codex home cannot be represented in the child environment");
                return false;
            };
            extra_env.push(("CODEX_HOME", home));
        }
        let command = self.spawn_command(cmd).into_owned();
        let context_path = self.view.project().context_path.clone();
        let ssh_agent = self.tab_ssh_agent(&pane_id);
        let (project_env, shell) = self.start_env_of(&info.start_env);
        let (forget, ids) = self.forget_in(TabSlot::Replace(tab_idx), &pane_id);
        let launch = crate::pane::Launch {
            command: &command,
            rows,
            cols,
            cwd,
            context_path: &context_path,
            extra_env: &extra_env,
            project_env: &project_env,
            shell: shell.as_deref(),
            ssh_agent: ssh_agent.as_deref(),
            jar: None,
            earlier: self.earlier_of(tab_idx),
            forget,
        };
        let replaced = self.held_jar_of(tab_idx);
        let lost = self.lost_jar_of(tab_idx);
        between_read_and_start(replaced.as_ref().map(|(s, _)| s.as_path()));
        let record = Record::replacing(replaced.as_ref(), lost.as_ref());
        match self.launch_tab_pane(launch, &pane_id, record, wake) {
            Ok(p) => {
                self.runtime.started(&p, ids);
                super::pane_starts::note_codex_launch(&mut info, home, &p, cmd, cwd);
                self.put_in_slot(TabEntry::new(p, info), TabSlot::Replace(tab_idx));
                // The replaced entry (and any stashed scrollback pager) was
                // dropped; reclaim its parked stream so it doesn't leak.
                self.prune_orphaned_pager_streams();
                true
            }
            Err(e) => {
                self.state
                    .flash_error(format!("pane respawn failed: {e:#}"));
                false
            }
        }
    }
}
