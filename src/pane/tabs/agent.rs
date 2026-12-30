//! Which agent a tab runs, as itself or behind a wrapper, and whether a
//! restore left it unstarted.

use super::{TabEntry, TabInfo};

impl TabEntry {
    /// Whether a restore left this tab ended, as its command isn't run again
    /// (#2788) or as a handover left it: on a stand-in, or its jar taken back
    /// with the end. It is the user's to start, as one [`TabInfo::held`] is.
    pub fn came_back_ended(&self) -> bool {
        let (info, pane) = (&self.info, &self.pane);
        let ended = || pane.exit_status().is_some() && !pane.starting() && !pane.detached();
        let may_run_there = || info.far.as_ref().is_some_and(|far| far.jar().may_run());
        info.came_back_ended
            || info.left_if_ended
                && ended()
                && (!pane.adopted() || pane.host.ended_away())
                && !may_run_there()
    }
}

impl TabInfo {
    /// Whether a restore left this tab unstarted, for the user alone to start: `^a R`
    /// or `:start-held`.
    pub const fn held(&self) -> bool {
        self.copy_of.is_some() || self.held_for_its_prompt
    }

    /// The agent this tab runs now: the one detected in a shell tab's
    /// foreground, else the one its launch command names. Every question about
    /// an existing tab's agent (its dot, reports, resume, transcript, paste and
    /// scroll keys) asks here. A command about to be spawned has no tab yet and
    /// goes to `agent::detect` directly.
    pub fn agent(&self) -> &'static dyn crate::agent::AgentProfile {
        match self.running {
            Some(running) if !running.backgrounded => crate::agent::profile_for(running.kind),
            _ => self.launched_agent(),
        }
    }

    /// The agent the tab was launched as: its `agent_hint`, else the one its
    /// command names. What restore and restart bring back, so a shell tab
    /// running an agent is saved as its shell.
    ///
    /// A tab on another host has none here: its agent's files, hooks and
    /// conversations are that host's.
    pub fn launched_agent(&self) -> &'static dyn crate::agent::AgentProfile {
        if self.far.is_some() {
            return crate::agent::profile_for(crate::state::sessions::AgentKind::Other);
        }
        self.named_agent()
    }

    /// The agent the tab's command names, on whichever host it runs. Of one on
    /// another that says only which keys it takes, nothing of its files.
    pub fn named_agent(&self) -> &'static dyn crate::agent::AgentProfile {
        self.agent_hint.map_or_else(
            || crate::agent::detect(&self.command),
            crate::agent::profile_for,
        )
    }

    /// What the tab's program says of its own turn, where spyc knows no agent
    /// of it here: the live report of one on another host, which came through
    /// that tab's own door, else what it wrote to its terminal (OSC 7501).
    pub fn said_activity(&self) -> Option<super::AgentActivity> {
        let report = self.reported.as_ref().filter(|_| self.far.is_some());
        report
            .map(|report| report.status)
            .or_else(|| self.program.activity())
    }

    /// Whether the tab's command wraps its agent: a hint the command doesn't
    /// name itself (`npx @openai/codex` as codex). spyc adds nothing to such a
    /// command: no resume or fork flags, no `--no-daemon`.
    pub fn wraps_agent(&self) -> bool {
        self.agent_hint
            .is_some_and(|kind| crate::agent::detect(&self.command).kind() != kind)
    }
}
