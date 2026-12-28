//! Bottom-pane / tab lifecycle: create / hide / close / restart tabs,
//! directional focus, and the `:dump-scrollback` diagnostic. Resize + zoom and
//! the pane/overlay sizing helpers live in the sibling `pane_resize.rs`. The
//! methods here are called from sibling modules (`actions`, `key_dispatch`,
//! `commands`, `tasks`, `render`, `pager_handler`, `loop_steps`, `session`,
//! `session_restore`), so they're `pub` (or `pub(super)` for those only a
//! sibling needs).

use super::pane_starts::Record;
use super::{App, Effect, Mode, PaneTabs, Prompt, PromptKind, TabEntry, TabInfo, state};
use crate::pane::tabs::{AsGiven, StartEnv};

/// Where a freshly-spawned tab lands. `Replace` keeps the restarted tab's
/// number: appending after a close is what shifted every later tab left (#151).
#[derive(Clone, Copy)]
pub(super) enum TabSlot {
    Append,
    Replace(usize),
}

/// The bits `needs_live_child_confirm` decides on, snapshotted off the tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TabConfirmSnapshot {
    /// The pty reader saw EOF — the tab shows `[exited N]`.
    pub pane_closed: bool,
    /// An exit status was reaped, so the child is gone even if EOF was missed.
    pub exit_reaped: bool,
    /// `Mode::Normal`. A confirm can only be raised from the base mode; any
    /// other mode already owns the keyboard, so asking there would strand it.
    pub mode_normal: bool,
}

/// Whether a destructive tab-lifecycle action (`^a x` close, `^a R` restart)
/// must confirm first: only when a live child stands to be lost. An exited tab
/// prompting is pure friction.
pub(super) const fn needs_live_child_confirm(s: TabConfirmSnapshot) -> bool {
    !s.pane_closed && !s.exit_reaped && s.mode_normal
}

/// Whether `info`'s command launches Codex whose launch home isn't known, so
/// that starting it again could leave the home it was using. On another host
/// spyc sets no home.
pub(super) fn lacks_its_codex_home(info: &TabInfo) -> bool {
    let cmd = &info.command;
    let codex = crate::state::sessions::AgentKind::Codex;
    info.far.is_none() && info.codex_home.is_none() && crate::agent::detect(cmd).kind() == codex
}

/// What needs a tab says when the pane has none.
pub(super) const NO_PANE: &str = "no pane open (^a c opens one)";

impl App {
    /// [`needs_live_child_confirm`] over a snapshot of the active tab. False
    /// when there is no pane at all.
    fn needs_active_tab_confirm(&self) -> bool {
        self.runtime
            .project()
            .pane_tabs
            .as_ref()
            .is_some_and(|tabs| {
                let p = tabs.active();
                needs_live_child_confirm(TabConfirmSnapshot {
                    pane_closed: p.is_closed(),
                    exit_reaped: p.exit_status().is_some(),
                    mode_normal: matches!(self.state.mode, Mode::Normal),
                })
            })
    }

    /// The active tab's info, or `None` with no pane open — the
    /// `self.runtime.project().pane_tabs.as_ref().map(PaneTabs::active_info)`
    /// shape, named once for the sibling modules that need just this.
    pub(super) fn active_tab_info(&self) -> Option<&TabInfo> {
        self.runtime
            .project()
            .pane_tabs
            .as_ref()
            .map(PaneTabs::active_info)
    }

    /// How many pane tabs are open in every project, for the activity HUD's
    /// `panes:` cell.
    pub(super) fn pane_tab_count(&self) -> usize {
        self.runtime
            .every_tab_set()
            .map(|(_, tabs)| tabs.tabs().len())
            .sum()
    }

    /// `(is_shell, suspended)` for the active tab, with no pane open treated
    /// as a shell (so `^z` is forwarded rather than toggling a suspend that
    /// has nothing to act on — see `pane_suspend_key_action`).
    /// The `pane_toggle_suspend` action: what `^z` does on a tab that isn't a
    /// shell. A shell keeps `^z` for its own job control, so it is left running
    /// and the flash says so.
    pub(super) fn toggle_suspend_action(&mut self) -> Vec<Effect> {
        if self.runtime.project().pane_tabs.is_none() {
            self.state.flash_info("no pane tab to suspend");
            return Vec::new();
        }
        if self.active_tab_shell_and_suspended().0 {
            self.state
                .flash_info("a shell tab keeps ^z for its own jobs: type ^z in the shell");
            return Vec::new();
        }
        self.toggle_pane_suspend()
    }

    pub(super) fn active_tab_shell_and_suspended(&self) -> (bool, bool) {
        self.runtime
            .project()
            .pane_tabs
            .as_ref()
            .map_or((true, false), |t| {
                let info = t.active_info();
                (
                    crate::shell::command_is_shell(&info.command),
                    info.suspended,
                )
            })
    }

    /// What a key typed to the active tab, which has exited, flashes. A restart
    /// is refused beside a program whose end wasn't seen while it may run
    /// (#1851), so it is promised outright only once that end was, and not at
    /// all when neither a program nor a jar is there to look for (#2571).
    pub(super) fn exited_hint(&self) -> &'static str {
        use crate::pane::earlier::Earlier;
        let tabs = self.runtime.project().pane_tabs.as_ref();
        match tabs.map(|t| t.active().earlier()) {
            None | Some(Earlier::None | Earlier::Ended) => {
                "pane exited — `^a R` to restart, `^a x` to close"
            }
            Some(Earlier::Unknown { .. } | Earlier::Starting { .. })
                if tabs.is_some_and(|t| self.held_jar_of(t.active_index()).is_none()) =>
            {
                "pane exited — it can't be restarted: nothing names the program it had; `^a x` closes it"
            }
            Some(_) => {
                "pane exited — `^a R` restarts it once its program has ended, `^a x` closes it"
            }
        }
    }

    /// The active tab's label, so a confirm can name what it is about to kill.
    /// What a focus hint calls the pane: its active tab, or `pane`.
    fn focus_label(&self) -> String {
        self.runtime
            .project()
            .pane_tabs
            .as_ref()
            .map_or_else(|| "pane".to_string(), |t| t.active_info().shown_label())
    }

    pub(super) fn active_tab_label(&self) -> String {
        self.runtime
            .project()
            .pane_tabs
            .as_ref()
            .map_or_else(String::new, |t| t.active_info().shown_label())
    }

    /// Go to another tab, `pick` moving the active one, and give it the
    /// keyboard: switching tabs means "I want to interact with this tab".
    /// From a fullscreen list (`TopList` zoom) it fullscreens the chosen tab
    /// instead (`fullscreen_tab_if_list_zoomed`), as `^a c` does.
    pub(super) fn go_to_tab(&mut self, pick: impl FnOnce(&mut PaneTabs)) {
        self.stash_scrollback_pager_to_active_tab();
        let held = self.held_before_a_switch();
        if let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() {
            pick(tabs);
            self.state.active_project_mut().focus = state::Focus::Pane;
        }
        self.fullscreen_tab_if_list_zoomed();
        self.restore_active_tab_scrollback_pager();
        self.say_held_after_a_switch(held);
        self.view.needs_full_repaint = true;
    }

    /// `^a-\` / F10 — toggle the bottom pane. Three states:
    ///   1. No tabs yet (`pane_tabs.is_none()`): spawn the default
    ///      command.
    ///   2. Tabs exist and visible: flip `pane_hidden = true`. The
    ///      child ptys keep running; render skips the pane area;
    ///      `pane_focused` parks at false so keystrokes go to the
    ///      file list. SIGWINCH is held off — the next show pass
    ///      restores the prior pane geometry.
    ///   3. Tabs exist and hidden: flip `pane_hidden = false`,
    ///      restore focus to the pane. Children pick up wherever
    ///      they left off.
    ///
    /// Hide, don't kill: the ptys keep running, so toggling for a few seconds
    /// doesn't lose an in-flight conversation. Killing is explicit — `^a-x`
    /// (`PaneCloseTab`) per tab, never a side effect of this toggle.
    pub fn toggle_pane(&mut self) {
        if self.runtime.project().pane_tabs.is_some() {
            let hidden = self.state.active_project().pane.pane_hidden;
            self.state.active_project_mut().pane.pane_hidden = !hidden;
            self.view.needs_full_repaint = true;
            if self.state.active_project().pane.pane_hidden {
                // Park focus on the list while hidden. Keystrokes
                // can't drive an off-screen pane sensibly. Zoom is
                // mutually exclusive with hidden — clear it so a
                // re-show doesn't try to render zoomed onto a
                // newly-resized area.
                self.state.active_project_mut().focus = state::Focus::FileList;
                self.state.active_project_mut().pane.zoom = state::ZoomTarget::None;
                self.state.flash_info("pane hidden — F10/^a-\\ to show");
            } else {
                // Re-show: focus the pane so the next keystroke
                // lands in the child. Matches the "I'm opening this
                // because I want to interact with it" intent.
                self.state.active_project_mut().focus = state::Focus::Pane;
                self.state.flash_info("pane shown");
            }
            return;
        }
        // No pane container exists — `^a-\` is a pure hide/show
        // toggle, not a create binding. Previously this silently
        // spawned the default command ($SPYC_PANE_CMD or `claude`),
        // which surprised users expecting a no-op (reported by
        // Justin: "I see ^a-c defaults to claude, but POLA"). Point
        // the user at the explicit creation binding instead.
        self.state.flash_info("no pane — ^a-c to create one");
    }

    /// Spawn a new pane tab. If no tabs exist, creates the container.
    /// Default cwd follows `[pane] new_tab_cwd` (`default_pane_cwd`):
    /// `PROJECT_HOME` by default (a new pane anchors to the project, not
    /// wherever the file list has wandered), or the focused column's listing
    /// dir under `browse_dir`. `^a-c` pre-fills the same value into its cwd
    /// prompt, so the prompted and bare-spawn paths stay in lockstep.
    ///
    /// Users who want a one-off anchor should use `^a-c` and edit the prompt,
    /// or invoke `:project` to move PROJECT_HOME. Whether the tab opened, as
    /// [`Self::open_pane_tab_in`] says.
    pub fn open_pane_tab(&mut self, cmd: &str) -> bool {
        let cwd = self.state.default_pane_cwd();
        self.open_pane_tab_in(cmd, &cwd)
    }

    /// Spawn a pane tab running `cmd` in `cwd`. Returns `true` iff the pty
    /// actually spawned and a tab was pushed — callers that arm follow-up
    /// state on "the tab we just added" (restart flash, restore `/resume`
    /// injection) MUST gate on this, or they act on the wrong tab when the
    /// spawn fails. On failure this flashes the error and returns `false`.
    pub fn open_pane_tab_in(&mut self, cmd: &str, cwd: &std::path::Path) -> bool {
        self.open_pane_tab_into(cmd, cwd, TabSlot::Append, Record::None)
    }

    /// [`Self::open_pane_tab_in`], with control over which slot the new tab
    /// takes — `TabSlot::Replace` is the `^a R` restart-in-place path.
    pub(super) fn open_pane_tab_into(
        &mut self,
        cmd: &str,
        cwd: &std::path::Path,
        slot: TabSlot,
        record: Record,
    ) -> bool {
        let (home, hint, claude_home, built, start) = match slot {
            TabSlot::Append => (None, None, None, false, StartEnv::Project),
            TabSlot::Replace(idx) => self
                .runtime
                .project()
                .pane_tabs
                .as_ref()
                .and_then(|tabs| tabs.tabs().get(idx))
                .map_or((None, None, None, false, StartEnv::Project), |entry| {
                    (
                        entry.info.codex_home.clone(),
                        entry.info.agent_hint,
                        entry.info.claude_home.clone(),
                        entry.info.built_by_spyc,
                        entry.info.start_env.clone(),
                    )
                }),
        };
        // A tab starts again in the environment it first had (#1848).
        let spawned = self.spawn_tab_for(cmd, cwd, slot, home.as_deref(), record, hint, start);
        // The same command again, so the same Claude home until it reports,
        // and built by whoever built it before (#1848).
        if spawned
            && let TabSlot::Replace(idx) = slot
            && let Some(entry) = self
                .runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .and_then(|tabs| tabs.tabs_mut().get_mut(idx))
        {
            entry.info.claude_home = claude_home;
            entry.info.built_by_spyc = built;
        }
        spawned
    }

    /// A startup tab: [`Self::open_pane_tab_in`], as the agent `hint` names
    /// when its command is a wrapper spyc can't see the agent in.
    pub(super) fn open_pane_tab_as(
        &mut self,
        cmd: &str,
        cwd: &std::path::Path,
        hint: Option<crate::state::sessions::AgentKind>,
    ) -> bool {
        self.spawn_pane_tab(cmd, cwd, TabSlot::Append, None, None, hint)
    }

    /// A tab with a source pane's `home` instead of current overrides, in its
    /// project's environment: how tests open one.
    #[cfg(test)]
    pub(super) fn open_pane_tab_in_home(
        &mut self,
        cmd: &str,
        cwd: &std::path::Path,
        home: Option<&std::path::Path>,
    ) -> bool {
        self.spawn_pane_tab(cmd, cwd, TabSlot::Append, home, None, None)
    }

    /// [`Self::spawn_pane_tab`], asking first the jar `record` names, in the
    /// environment `start` names (#1848,
    /// `session_restore::shell_tab::start_env`). The tab keeps it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_tab_for(
        &mut self,
        cmd: &str,
        cwd: &std::path::Path,
        slot: TabSlot,
        home: Option<&std::path::Path>,
        record: Record,
        hint: Option<crate::state::sessions::AgentKind>,
        start: StartEnv,
    ) -> bool {
        // A new pane is meant to be used — if the file list is zoomed (the
        // pane is collapsed to its tab bar), reveal the split so the pane
        // isn't created behind a fullscreen list and silently lost. The
        // pane-zoom case already shows the pane, so leave it. (Cleared before
        // `tab_start_size` so the pty spawns at the real split size, not 0.)
        if self.state.active_project().pane.zoom == state::ZoomTarget::TopList {
            self.state.active_project_mut().pane.zoom = state::ZoomTarget::None;
        }
        let wake = self.make_pane_wake();
        // The tab's agent: the hint's for a wrapper, else the command's. It
        // decides the env and the wiring; the command still runs as written.
        let kind = hint.unwrap_or_else(|| crate::agent::detect(cmd).kind());
        let shell = crate::shell::command_is_shell(cmd);
        // Build the tab metadata up front so its stable id is available to
        // inject as `SPYC_PANE_ID` (below). Option B: a `codex resume <uuid>`
        // pane knows its session id immediately — pin it now so `^a v` is exact
        // from the first keypress (the spawn-time scan handles fresh codex panes).
        let mut info = TabInfo::new(cmd, cwd);
        let restoring = record.restoring().is_some();
        if let Some(saved) = record.restoring() {
            info.id.clone_from(&saved.pane_id);
        }
        info.agent_hint = hint;
        info.start_env = start;
        info.status_hooks_at_spawn = super::wiring::hooks_present(kind);
        let is_agent = kind != crate::state::sessions::AgentKind::Other;
        match kind {
            crate::state::sessions::AgentKind::Codex => {
                info.codex_session_id =
                    crate::state::codex_transcript::resume_uuid_from_command(cmd);
            }
            // A hook report replaces it if the user switches conversation.
            crate::state::sessions::AgentKind::Agy => {
                info.live_session_id = crate::agent::resume::agy_conversation_in_command(cmd);
            }
            _ => {}
        }
        info.conversation_saved =
            (record.restoring()).is_some_and(|s| s.agent_session_id.is_some());
        let (rows, cols) = self.tab_start_size(kind, info.feeds_strip());
        // Agent and shell panes get SPYC_MCP_SOCK + SPYC_PANE_ID in their env so
        // the `report_status` hook (a child of the agent, inheriting its env) can
        // reach this spyc instance's socket and target THIS tab by id; a shell's
        // agents inherit it from the shell. Owned
        // locals so the `&str` env slice outlives the spawn call; `info` is then
        // free to move into the `TabEntry`.
        // No state dir (neither XDG_STATE_HOME nor HOME) means no socket, so
        // there is nothing to point the hook at — spawn without it.
        let sock_str = crate::mcp::socket_path().map(|p| p.to_string_lossy().into_owned());
        let pane_id = info.id.clone();
        let mut extra_env: Vec<(&str, &str)> = match (is_agent || shell, sock_str.as_deref()) {
            (true, Some(sock)) => vec![("SPYC_MCP_SOCK", sock), ("SPYC_PANE_ID", pane_id.as_str())],
            (true, None) => vec![("SPYC_PANE_ID", pane_id.as_str())],
            (false, _) => Vec::new(),
        };
        if let Some(home) = home {
            let Some(home) = home.to_str() else {
                self.state
                    .flash_error("pane: Codex home cannot be represented in the child environment");
                return false;
            };
            extra_env.push(("CODEX_HOME", home));
        }
        let jars = self.state.active_project().config.pane.jars;
        let command = self.spawn_command(cmd).into_owned();
        let context_path = self.view.project().context_path.clone();
        let ssh_agent = self.tab_ssh_agent(&pane_id);
        let (project_env, wrapper) = self.start_env_of(&info.start_env);
        let (forget, replaced) = self.forget_in(slot, &pane_id);
        let launch = crate::pane::Launch {
            command: &command,
            rows,
            cols,
            cwd,
            context_path: &context_path,
            extra_env: &extra_env,
            project_env: &project_env,
            shell: wrapper.as_deref(),
            ssh_agent: ssh_agent.as_deref(),
            jar: None,
            record: None,
            record_process: None,
            earlier: self.earlier_in(slot, record),
            forget,
        };
        match self.launch_tab_pane(launch, jars, &pane_id, record, wake) {
            Ok(p) => {
                self.runtime.started(&p, replaced);
                if kind == crate::state::sessions::AgentKind::Codex {
                    info.codex_home = home.map(std::path::Path::to_path_buf).or_else(|| {
                        p.host
                            .launch_environment()
                            .and_then(|env| crate::agent::codex_home::from_launch(&env, cwd))
                    });
                }
                self.state.active_project_mut().focus = state::Focus::Pane;
                self.state.flash_hint(format!(
                    "pane: {} (^W k for list)",
                    super::capture_starts::at_quit::shown(cmd)
                ));
                self.put_in_slot(TabEntry::new(p, info), slot);
                self.note_tab_start(&pane_id, cmd, restoring);
                // The first launch of an agent asks whether to wire it. After
                // the tab exists, so the prompt doesn't cover a missing pane.
                self.offer_wiring(kind);
                true
            }
            Err(e) => {
                self.state.flash_error(format!("pane spawn failed: {e:#}"));
                false
            }
        }
    }

    /// Give the active project the tab `entry`, in `slot`.
    pub(super) fn put_in_slot(&mut self, entry: TabEntry, slot: TabSlot) {
        let closes = self.closes().clone();
        let mut held = 0;
        match (self.runtime.project_mut().pane_tabs.as_mut(), slot) {
            (Some(tabs), TabSlot::Replace(idx)) => {
                if let Some(old) = tabs.tabs().get(idx) {
                    let posts = &mut self.state.board_posts;
                    posts.renamed(&old.info.id, &entry.info.id);
                }
                held = tabs.tabs().get(idx).map_or(0, |e| e.pane.held_bytes());
                tabs.replace_at(idx, entry, &closes);
            }
            (Some(tabs), TabSlot::Append) => tabs.push(entry),
            (None, _) => self.runtime.project_mut().pane_tabs = Some(PaneTabs::new(entry)),
        }
        self.say_never_sent(held);
    }

    /// `^z` toggle for the active bottom pane: suspend it with `SIGSTOP` or
    /// resume it with `SIGCONT`. spyc manages the suspend itself (rather than
    /// forwarding `^z` for the child to self-suspend — a raw-mode TUI has
    /// `ISIG` off and discards the byte, and Claude, which does catch
    /// `^z`/SIGTSTP, has a handler that trips the macOS false-exit), so the tab
    /// tracks the state deterministically and the divider shows 💤. The
    /// `suspended` flip + flash are pure state here; only the signal is the
    /// `Effect` (`SignalPane`, which uses the uncatchable `SIGSTOP`, and
    /// undoes the flip if it can't be sent). A shell
    /// tab's `^z` is forwarded for its own job control and never reaches this.
    /// No-op (flash) on a non-unix build.
    pub(super) fn toggle_pane_suspend(&mut self) -> Vec<Effect> {
        #[cfg(unix)]
        {
            let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() else {
                return Vec::new();
            };
            // The pty's foreground process group — the command itself, since a
            // pane execs it (direct child / session leader, no wrapper shell).
            // This is exactly the group a real `^z` would signal.
            // Fall back to the child pid if `tcgetpgrp` is somehow unavailable.
            let active = tabs.active();
            if !active.jarred()
                && active
                    .foreground_pgrp()
                    .or_else(|| active.process_id())
                    .is_none()
            {
                self.state.flash_error("pane: no process group to suspend");
                return Vec::new();
            }
            let info = tabs.active_info_mut();
            // Currently suspended → this press RESUMES (SIGCONT); else suspends.
            let resume = info.suspended;
            info.suspended = !resume;
            let label = info.shown_label();
            if resume {
                self.state.flash_info(format!("resumed {label}"));
            } else {
                self.state
                    .flash_info(format!("suspended {label} — ^z to resume"));
            }
            // The frozen/woken child won't repaint the pane itself; force a
            // redraw so the 💤 marker (and, on resume, fresh output) lands.
            self.view.needs_full_repaint = true;
            vec![Effect::SignalPane {
                tab: info.id.clone(),
                resume,
            }]
        }
        #[cfg(not(unix))]
        {
            self.state.flash_error("pane suspend is unix-only");
            Vec::new()
        }
    }

    /// `^a c` (`ask_cwd` false): the command, then a tab in `[pane]
    /// new_tab_cwd`. `^a C`: the command, then the directory.
    pub fn start_new_tab_prompt(&mut self, ask_cwd: bool) {
        // Precedence: $SPYC_PANE_CMD > [pane] default_command in
        // .spycrc.toml > "claude" fallback. Env var wins so a user
        // can override on the fly per shell without editing config.
        let default_cmd = crate::envset::var("SPYC_PANE_CMD")
            .or_else(|| {
                self.state
                    .active_project()
                    .config
                    .pane
                    .default_command
                    .clone()
            })
            .unwrap_or_else(|| "claude".to_string());
        let mut p = Prompt::shell(PromptKind::PaneNewTabCmd { ask_cwd }, "pane command: ");
        p.buffer.clone_from(&default_cmd);
        if let Some(ed) = p.editor.as_mut() {
            ed.set_content(&default_cmd);
        }
        self.state.mode = Mode::Prompting(p);
    }

    /// A new tab's last step: start the command its first step took, in the
    /// directory `^a C`'s `prompt` names, or `[pane] new_tab_cwd` after
    /// `^a c`'s, with `%` expanded to the selection as named from there.
    pub(super) fn open_prompted_pane_tab(&mut self, prompt: &Prompt) -> Vec<Effect> {
        let Some(cmd) = self.state.pending_new_tab_cmd.take() else {
            return Vec::new();
        };
        let cwd = match prompt.kind {
            PromptKind::PaneNewTabCwd => prompt.buffer.trim(),
            _ => "",
        };
        // Empty = the user cleared the pre-fill; fall back to the configured
        // default cwd (so clearing it agrees with what the prompt was
        // pre-filled with under either mode).
        let cwd_path = if cwd.is_empty() {
            self.state.default_pane_cwd()
        } else if cwd.starts_with('~') {
            let home = std::env::var("HOME").unwrap_or_default();
            std::path::PathBuf::from(cwd.replacen('~', &home, 1))
        } else {
            self.state.as_typed(std::path::PathBuf::from(cwd))
        };
        match self.state.expand_selection_percent_in(&cmd, &cwd_path) {
            Ok(cmd) => {
                self.open_pane_tab_in(&cmd, &cwd_path);
            }
            Err(e) => self.state.flash_error(e.to_string()),
        }
        Vec::new()
    }

    /// ^W x — close the active pane tab. If its child is still running (a live
    /// claude, a shell mid-task), confirm first — closing it loses that
    /// session. An already-exited tab closes silently, unless its program's end
    /// wasn't seen and it may run (`unseen_ends`), or it is on a production host.
    pub fn close_active_tab(&mut self) {
        if self.needs_active_tab_confirm() {
            let label = self.active_tab_label();
            let question = self.naming_held_lines(format!("close running tab '{label}'? [y/N] "));
            self.ask_of_active_tab(Prompt::simple(PromptKind::ClosePane, question));
            return;
        }
        if self.asked_to_end_unseen()
            || self.asked_to_end_far()
            || self.asked_as_production(PromptKind::ClosePane, "close")
        {
            return;
        }
        self.close_active_tab_now();
    }

    /// Ask `prompt` about the active tab.
    pub(super) fn ask_of_active_tab(&mut self, prompt: Prompt) {
        let prompt = self.naming_production(prompt);
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let id = tabs.map(|tabs| tabs.active_info().id.clone());
        self.state.ask_of_tab(prompt, id);
    }

    /// Close the question on screen. Whether the active tab is the one it asked
    /// about, which may have gone since.
    pub(super) fn end_question_of_tab(&mut self) -> bool {
        let prompt = std::mem::replace(&mut self.state.mode, Mode::Normal);
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let active = tabs.map(|tabs| tabs.active_info().id.as_str());
        let Mode::Prompting(prompt) = prompt else {
            return false;
        };
        let asked = prompt.asked_on.as_ref().and_then(|on| on.of_tab());
        asked.is_some() && asked == active
    }

    /// Close the active pane tab unconditionally — the shared body reached
    /// directly for an exited tab, or after the running-tab confirm. Its
    /// program ends, and its SSH-agent link goes with it.
    pub(crate) fn close_active_tab_now(&mut self) {
        if let Some(id) = self.drop_active_tab() {
            self.remove_tab_link(&id);
        }
    }

    /// Close the active pane tab, its program ending with it unless its jar
    /// was severed first, as a tab moved to another session's is: the
    /// closed tab's id.
    pub(super) fn drop_active_tab(&mut self) -> Option<String> {
        // Capture the closing tab's scope-claim owner key *before* it's
        // removed, so we can auto-release its claims — a closed tab never holds
        // a stale one. `claim_owner` is unique per tab, so this drops exactly
        // its claims, not a sibling's.
        let closing_id = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .map(|tabs| tabs.active_info().id.clone());
        let closing_owner = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .map(|t| t.active_info().claim_owner.clone());
        // A restart that has sent its kill starts nothing once its tab
        // closes, and the close says so, naming the jar.
        let told = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .and_then(|t| t.active().restart_told_to_end());
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let held = tabs.map_or(0, |t| t.active().held_bytes());
        let closes = self.closes().clone();
        if let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut()
            && !tabs.close_active(&closes)
        {
            // Last tab removed.
            self.runtime.project_mut().pane_tabs = None;
            self.state.active_project_mut().focus = state::Focus::FileList;
            self.view.needs_full_repaint = true;
            self.state.flash_info("pane: last tab closed");
        }
        self.say_never_sent(held);
        if let Some(socket) = told {
            self.state.flash_info(format!(
                "pane: tab closed: {}",
                crate::pane::jar::ToldToEnd(socket)
            ));
        }
        if let Some(owner) = closing_owner {
            self.state.scope_registry.retain(|c| c.owner != owner);
        }
        if let Some(id) = &closing_id {
            self.state
                .active_project_mut()
                .pane
                .pending_images
                .remove(id);
            self.state
                .active_project_mut()
                .pane
                .image_capture_epochs
                .remove(id);
        }
        // The closed tab may have had a stashed scrollback pager whose stream is
        // parked by id; reclaim it now that the tab is gone.
        self.prune_orphaned_pager_streams();
        closing_id
    }

    /// ^a R — restart the active tab's command. Confirms first when its child is
    /// still running: a restart kills that session exactly as `^a x` would, and
    /// `R` sits one shift away from `r` (rename). So does a tab held unstarted
    /// whose start sends a prompt again, and any tab on a production host. Any
    /// other exited tab restarts silently.
    pub fn restart_active_tab(&mut self) {
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return;
        };
        if self.leaves_a_restart_to_its_start(tabs.active_index())
            || self.asked_to_restart_beside_its_jar()
        {
            return;
        }
        if self.needs_active_tab_confirm() {
            let label = self.active_tab_label();
            let question = self.restart_question(&label);
            let question = self.naming_held_lines(question);
            self.ask_of_active_tab(Prompt::simple(PromptKind::RestartPane, question));
            return;
        }
        if let Some(question) = self.question_of_a_held_prompt() {
            let question = Prompt::simple(PromptKind::RestartPane, question);
            self.ask_of_active_tab(question.answered_once_drawn());
            return;
        }
        if self.asked_as_production(PromptKind::RestartPane, "restart") {
            return;
        }
        self.restart_active_tab_now();
    }

    /// Restart the active tab unconditionally — the shared body reached directly
    /// for an exited tab, or after the running-tab confirm.
    ///
    /// Respawns **into the tab's own slot** rather than closing and appending:
    /// a close shifts every later tab's number down one and lands the
    /// replacement last, which is the numbering drift users see (#151).
    pub(crate) fn restart_active_tab_now(&mut self) {
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return;
        };
        if lacks_its_codex_home(tabs.active_info()) {
            self.state
                .flash_info("restart: Codex launch home is not identified yet");
            return;
        }
        self.restart_tab_now(tabs.active_index());
    }

    /// Restart the active project's tab at `idx`, in its own slot.
    pub(super) fn restart_tab_now(&mut self, idx: usize) {
        if self.leaves_a_restart_to_its_start(idx) {
            return;
        }
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let Some(info) = tabs.and_then(|t| t.tabs().get(idx)).map(|e| &e.info) else {
            return;
        };
        if let Some(why) = self.beside_its_original(idx) {
            self.state.flash_error(why);
            return;
        }
        let cmd = info.command.clone();
        let cwd = info.cwd.clone();
        let label = info.label.as_given(AsGiven::RestartKeepsName).to_owned();
        let owner = info.claim_owner.clone();
        // SPYC-TRAP(remote-never-local): before anything of a local tab's.
        if self.restarts_far(idx, &label) {
            return;
        }
        let restart = match self.restart_of(idx) {
            Ok(restart) => restart,
            Err(why) => {
                self.state.flash_info(format!("restart: {why}"));
                return;
            }
        };
        let last = self.last_program_of(idx);
        let replaced = self.held_jar_of(idx);
        let lost = self.lost_jar_of(idx);
        between_read_and_start(replaced.as_ref().map(|(s, _)| s.as_path()));
        // Kill the outgoing child before its replacement spawns, so two agents
        // never briefly share the cwd; `replace_at` reaps the rest of the tree.
        // A program in a jar is ended there by the start, over the tab's own
        // connection, once nothing refuses the restart (#1792).
        if replaced.is_none()
            && let Some(entry) = self
                .runtime
                .project_mut()
                .pane_tabs
                .as_mut()
                .and_then(|tabs| tabs.tabs_mut().get_mut(idx))
        {
            entry.pane.end_for_restart();
        }
        // A failed spawn leaves the existing tab in place — keep
        // `open_pane_tab_into`'s error flash rather than claiming success.
        let record = Record::replacing(replaced.as_ref(), lost.as_ref());
        if !self.open_pane_tab_into(&restart.command, &cwd, TabSlot::Replace(idx), record) {
            return;
        }
        if let Some(entry) = self
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .and_then(|tabs| tabs.tabs_mut().get_mut(idx))
        {
            // The fresh `TabInfo` re-derives the label from the command; restore
            // a `^a r` rename so a restart doesn't silently undo it. Strip the
            // `[exited N]` annotation first — it's runtime display state, and
            // `mark_exited` skips any label already carrying one, so restoring
            // it verbatim leaves a live tab tagged "exited 0" for good.
            entry
                .info
                .relabel(&crate::pane::tabs::strip_exit_suffix(&label));
            if let Some(sid) = restart.claude_resume.clone() {
                super::pane_restart::hand_back(entry, sid);
            }
            // An agent back in its conversation still holds its scope claims,
            // so it keeps their owner, as a restore does.
            if restart.resumes {
                entry.info.claim_owner.clone_from(&owner);
            }
        }
        // Otherwise the replacement carries a fresh `claim_owner`, so the old
        // child's scope claims can never be released by it — drop them now
        // (mirrors `close_active_tab_now`) instead of orphaning them.
        if !restart.resumes {
            self.state.scope_registry.retain(|c| c.owner != owner);
        }
        // Reclaim the replaced tab's parked scrollback stream, if it had one.
        self.prune_orphaned_pager_streams();
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let tab = (tabs.and_then(|tabs| tabs.tabs().get(idx))).map(|e| e.info.id.clone());
        let origin = tab.as_deref().map(|id| self.tab_origin(id));
        let shown = spyc_jar::clean::shown_name(&crate::shell::assignments::without_values(&cmd));
        let note = restart.note(&shown);
        let entry = self.runtime.project_mut().pane_tabs.as_mut();
        match entry.and_then(|tabs| tabs.tabs_mut().get_mut(idx)) {
            // A stand-in's restart is said once it has started its program.
            Some(e) if e.pane.starting() => {
                e.info.when_started.push((note, true));
                e.info.last_program = last;
            }
            Some(e) if e.pane.process_id().is_none() => {}
            _ => {
                if let Some((last, tab)) = last.zip(tab) {
                    self.look_for_what_it_left(last, &tab, &note);
                }
                self.noting_from(origin, |app| app.state.flash_info(note));
            }
        }
    }

    /// ^W j / ^W k — set keyboard focus directionally (no wrap).
    pub fn set_pane_focus(&mut self, want_pane: bool) {
        // While zoomed, focus is pinned to the zoomed region: the other
        // region is collapsed/off-screen, so moving focus there is exactly the
        // confusing case. Refuse with a hint (mirrors `resize_pane`).
        if self.state.active_project().pane.zoom != state::ZoomTarget::None {
            self.state.flash_info("zoomed (^a z to exit)");
            return;
        }
        // From the right split column, `^a j` descends to the bottom pane (when
        // one's open) but *keeps* `vsplit.focus` on the right — so `^a k` from
        // the pane climbs back to the right column it came from, not the left
        // list (the generic path below restores it via `right_column_focused`).
        // `^a k` has nothing above the top-right column → no-op.
        if self.right_column_focused() {
            if want_pane && self.runtime.project().pane_tabs.is_some() {
                self.state.active_project_mut().focus = state::Focus::Pane;
                let label = self.focus_label();
                self.state.flash_hint(format!("focus: {label}"));
                self.view.needs_full_repaint = true;
            }
            return;
        }
        if self.runtime.project().pane_tabs.is_none() {
            return;
        }
        if self.state.pane_focused() == want_pane {
            return; // already there — no-op
        }
        // The focus decision is a pure fn of these two bits (see
        // `super::focus::decide_focus`); the branch-order contract — every
        // non-Pane arm collapses to `pane_focused() == false` — is pinned by
        // tests there.
        self.state.active_project_mut().focus = super::focus::decide_focus(
            super::focus::FocusSnapshot {
                has_top_overlay: self.focused_col_has_overlay(),
                pager_mount: self.focused_top_pager_mount(),
            },
            want_pane,
        );
        if self.state.pane_focused() {
            let label = self.focus_label();
            self.state.flash_hint(format!("focus: {label}"));
        } else if self.column_focused(state::Side::Right) {
            // The right column owns the keyboard — its list, preview, or its own
            // `V`/`D` overlay (any surface in `b`).
            self.state.flash_hint("focus: b (right)");
        } else {
            // When a `;cmd` overlay is showing the spyc-list slot, the
            // "non-pane" side is the overlay subprocess, not the file
            // list. Label accordingly so the user can read what just
            // got focus instead of guessing.
            let label = if self.runtime.project().top_overlay.is_some() {
                "overlay"
            } else {
                "spyc"
            };
            self.state.flash_hint(format!("focus: {label}"));
        }
    }

    /// Re-derive `state.focus` from the live surfaces, preserving the current
    /// pane-vs-not intent.
    ///
    /// The pane-intent (is the bottom region focused?) is the stable bit set by
    /// `set_pane_focus` / pane opens / scrollback; the *non-pane* variant
    /// (`Overlay` / `Pager` / `FileList`) is simply whichever surface is
    /// front-most right now, derived by the same pure [`super::focus::decide_focus`]
    /// `set_pane_focus` uses. Called at the loop top (and on surface close) so
    /// `state.focus` always reflects reality with **no per-open-site
    /// bookkeeping** — most pager opens (`:grep`, git-view, help, …) never touch
    /// focus, and closes left a stale `Overlay`/`Pager` behind. The non-`Pane`
    /// discriminant is what routes a key to the editor or to a modal pager
    /// drawn over it.
    pub(super) fn recompute_focus(&mut self) {
        let want_pane = matches!(self.state.active_project().focus, state::Focus::Pane);
        self.state.active_project_mut().focus = super::focus::decide_focus(
            super::focus::FocusSnapshot {
                has_top_overlay: self.focused_col_has_overlay(),
                pager_mount: self.focused_top_pager_mount(),
            },
            want_pane,
        );
    }

    /// Does the FOCUSED vsplit column host a `V`/`D`/`;cmd` overlay PTY? Reads
    /// that column's own slot (`b` → `top_overlay_right`, else `top_overlay`), so
    /// an overlay open only in the OTHER column reads `false` — focus then
    /// belongs to the focused column's list, and `^a l`/`^a h` can move to the
    /// commander beside an open editor/pager.
    pub(super) fn focused_col_has_overlay(&self) -> bool {
        match self.focused_side() {
            state::Side::Right => self.runtime.project().top_overlay_right.is_some(),
            state::Side::Left => self.runtime.project().top_overlay.is_some(),
        }
    }

    /// The top-region pager mount that currently owns focus: a full-frame modal
    /// (grep / git-view / help / `;cmd` output) regardless of column, else the
    /// focused column's own `D` pager (`b` → `pager_right`, else `pager`). `None`
    /// when the focused column has no top pager. The right-column *preview* is
    /// deliberately excluded — it routes via `right_preview_focused`, keeping
    /// `Focus::FileList`.
    pub(super) fn focused_top_pager_mount(&self) -> Option<crate::ui::pager::Mount> {
        use crate::ui::pager::Mount;
        if matches!(
            self.view.project().pager.as_ref().map(|v| v.mount),
            Some(Mount::Overlay)
        ) {
            return Some(Mount::Overlay);
        }
        match self.focused_side() {
            state::Side::Right => self.view.project().pager_right.as_ref().map(|v| v.mount),
            state::Side::Left => self.view.project().pager.as_ref().map(|v| v.mount),
        }
    }
}

/// What a test lists for the jar at a socket, run once where a restart has
/// read that jar and its start hasn't yet looked: the window in which a jar can
/// go (#1792).
#[cfg(test)]
pub(super) static BETWEEN_READ_AND_START: std::sync::Mutex<Vec<(std::path::PathBuf, Between)>> =
    std::sync::Mutex::new(Vec::new());

/// What a test runs in that window.
#[cfg(test)]
pub(super) type Between = Box<dyn FnOnce() + Send>;

/// Run what a test listed for the jar at `socket`, once.
#[cfg(test)]
pub(super) fn between_read_and_start(socket: Option<&std::path::Path>) {
    let Some(socket) = socket else {
        return;
    };
    let listed = {
        let mut at = BETWEEN_READ_AND_START
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        at.iter()
            .position(|(s, _)| s == socket)
            .map(|i| at.remove(i).1)
    };
    if let Some(run) = listed {
        run();
    }
}

#[cfg(not(test))]
pub(super) const fn between_read_and_start(_: Option<&std::path::Path>) {}

#[cfg(test)]
mod confirm_tests {
    use super::{TabConfirmSnapshot, needs_live_child_confirm};

    const LIVE: TabConfirmSnapshot = TabConfirmSnapshot {
        pane_closed: false,
        exit_reaped: false,
        mode_normal: true,
    };

    /// The live child is the whole reason the confirm exists — `^a x` / `^a R`
    /// on it destroys a session.
    #[test]
    fn a_live_child_needs_confirming() {
        assert!(needs_live_child_confirm(LIVE));
    }

    /// An `[exited N]` tab has nothing left to lose, so it must NOT prompt.
    /// Either liveness signal alone settles it: pty EOF, or a reaped exit
    /// status when EOF was missed.
    #[test]
    fn an_exited_child_skips_the_confirm() {
        for s in [
            TabConfirmSnapshot {
                pane_closed: true,
                ..LIVE
            },
            TabConfirmSnapshot {
                exit_reaped: true,
                ..LIVE
            },
            TabConfirmSnapshot {
                pane_closed: true,
                exit_reaped: true,
                ..LIVE
            },
        ] {
            assert!(!needs_live_child_confirm(s), "{s:?} must restart silently");
        }
    }

    /// Outside `Mode::Normal` another modal owns the keyboard, so the action
    /// proceeds rather than stranding a prompt nothing can route a key to.
    #[test]
    fn a_non_normal_mode_skips_the_confirm() {
        assert!(!needs_live_child_confirm(TabConfirmSnapshot {
            mode_normal: false,
            ..LIVE
        }));
    }
}

/// `pane_toggle_suspend` is what `^z` does on a non-shell tab, as an action a
/// menu can fire and a user can bind.
#[cfg(test)]
mod suspend_action_tests {
    use crate::app::App;
    use crate::app::tasks::menu_action_tests::{bind, key};
    use crate::pane::jar::test_dir::TestDir;

    fn app_with_tab(tmp: &TestDir, cmd: &str) -> App {
        let dir = tmp.join("work");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app_in_jars(dir, tmp);
        app.open_landed_tab(cmd);
        app.set_pane_focus(false);
        bind(&mut app, "map X pane_toggle_suspend");
        app
    }

    fn suspended(app: &App) -> bool {
        app.runtime
            .project()
            .pane_tabs
            .as_ref()
            .expect("a pane tab")
            .active_info()
            .suspended
    }

    #[test]
    fn a_key_bound_to_pane_toggle_suspend_suspends_then_resumes_the_tab() {
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = app_with_tab(&tmp, "tail -f /dev/null");

            let fx = app.handle_key(key('X')).unwrap();
            assert!(suspended(&app), "the tab is suspended");
            assert!(
                fx.iter()
                    .any(|e| matches!(e, crate::app::Effect::SignalPane { resume: false, .. })),
                "and its process group is stopped: {fx:?}"
            );

            app.handle_key(key('X')).unwrap();
            assert!(!suspended(&app), "a second press resumes it");
        });
    }

    /// A shell tab keeps `^z` for its own job control, so the action leaves it
    /// running and says why.
    #[test]
    fn pane_toggle_suspend_leaves_a_shell_tab_running() {
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let mut app = app_with_tab(&tmp, "sh");

            app.handle_key(key('X')).unwrap();

            assert!(!suspended(&app), "the shell keeps running");
            let flash = app.state.flash.as_ref().map_or_default(|f| f.text.clone());
            assert!(flash.contains("shell"), "the refusal says why: {flash:?}");
        });
    }
}
