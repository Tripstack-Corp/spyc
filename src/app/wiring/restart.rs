//! The offer to restart an agent that was running when it was connected
//! (#2726). An agent finds new MCP tools only as it starts, and codex and agy
//! read their hooks only then. So each tab that ran the agent as its wiring
//! landed is offered a restart, once, while it is in front; the user says.
//!
//! An agent typed into a shell is not offered one, since a restart would start
//! the shell again: the note of the install says it needs one.

use std::path::Path;

use super::{App, Mode, Prompt, PromptKind, Status, wiring};
use crate::app::pane_tabs::lacks_its_codex_home;
use crate::pane::TabEntry;
use crate::pane::tabs::AgentActivity;
use crate::state::sessions::AgentKind;

/// What of its wiring an agent finds only as it starts.
#[derive(Clone, Copy)]
pub(super) struct Finds {
    pub tools: bool,
    pub hooks: bool,
}

/// A tab to offer a restart.
pub(super) struct ToRestart {
    tab: String,
    pub(super) agent: AgentKind,
    finds: Finds,
}

/// Whether `tab`'s program runs, and spyc has it.
const fn runs(tab: &TabEntry) -> bool {
    let pane = &tab.pane;
    !(pane.is_closed()
        || pane.exit_status().is_some()
        || pane.starting()
        || pane.detached()
        || tab.info.held())
}

/// Whether a restart now would end a turn, or what one left running.
const fn in_a_turn(activity: AgentActivity) -> bool {
    matches!(
        activity,
        AgentActivity::Working | AgentActivity::Blocked | AgentActivity::Waiting
    )
}

/// Whether `tab`'s agent reads its configuration in `home`, as far as spyc
/// knows.
fn reads_in(tab: &TabEntry, agent: AgentKind, home: Option<&Path>) -> bool {
    let its = match agent {
        AgentKind::Claude => tab.info.claude_home.as_deref(),
        AgentKind::Codex => tab.info.codex_home.as_deref(),
        _ => None,
    };
    let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    its.zip(home)
        .is_none_or(|(its, home)| its == home || real(its) == real(home))
}

impl App {
    /// `agent`'s wiring landed as `after`, with what `finds` says new in it:
    /// offer each tab running it a restart, but `but`, which restarts anyway.
    /// Whether one also runs in a shell, which is only told.
    pub(super) fn restarts_to_offer(
        &mut self,
        agent: AgentKind,
        finds: Finds,
        after: &Status,
        but: Option<&str>,
    ) -> bool {
        let home = after.hooks_file.parent();
        let mut in_a_shell = false;
        let mut found = Vec::new();
        for tab in (self.runtime.every_tab_set()).flat_map(|(_, tabs)| tabs.tabs()) {
            let info = &tab.info;
            if info.agent().kind() != agent
                || but == Some(info.id.as_str())
                || !runs(tab)
                || !reads_in(tab, agent, home)
            {
                continue;
            }
            if info.launched_agent().kind() == agent {
                found.push(info.id.clone());
            } else {
                in_a_shell = true;
            }
        }
        let waiting = &mut self.runtime.wiring.to_restart;
        waiting.retain(|w| !found.contains(&w.tab));
        waiting.extend(found.into_iter().map(|tab| ToRestart { tab, agent, finds }));
        in_a_shell
    }

    /// Offer the tab in front its restart, when one waits for it and nothing
    /// is asked. Whether it asked.
    pub(super) fn offer_wired_restart(&mut self) -> bool {
        if self.runtime.wiring.to_restart.is_empty() || !matches!(self.state.mode, Mode::Normal) {
            return false;
        }
        let there: Vec<&str> = (self.runtime.every_tab_set())
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|tab| !tab.pane.is_closed())
            .map(|tab| tab.info.id.as_str())
            .collect();
        let gone: Vec<String> = (self.runtime.wiring.to_restart.iter())
            .filter(|w| !there.contains(&w.tab.as_str()))
            .map(|w| w.tab.clone())
            .collect();
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let front = tabs.map(|tabs| &tabs.tabs()[tabs.active_index()]);
        // A codex whose home isn't known yet would be refused its restart.
        let ready = |tab: &&TabEntry| runs(tab) && !lacks_its_codex_home(&tab.info);
        let front = front.filter(ready).map(|tab| tab.info.id.clone());
        let waiting = &mut self.runtime.wiring.to_restart;
        waiting.retain(|w| !gone.contains(&w.tab));
        let Some(at) = waiting
            .iter()
            .position(|w| Some(w.tab.as_str()) == front.as_deref())
        else {
            return false;
        };
        let offer = waiting.remove(at);
        self.ask_to_restart_wired(offer.agent, offer.finds);
        true
    }

    /// Whether the agent in front is in a turn.
    fn front_in_a_turn(&self) -> bool {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        tabs.is_some_and(|tabs| in_a_turn(tabs.active_info().activity))
    }

    fn ask_to_restart_wired(&mut self, agent: AgentKind, finds: Finds) {
        let name = wiring::name(agent);
        let working = self.front_in_a_turn();
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let idx = tabs.map(crate::pane::PaneTabs::active_index);
        let restart = idx.and_then(|idx| self.restart_of(idx).ok());
        let what = if finds.tools {
            "spyc's tools"
        } else {
            "its status hooks"
        };
        let approve = if finds.hooks && agent == AgentKind::Codex {
            " Approve the hooks in /hooks afterwards."
        } else {
            ""
        };
        // An agent not connected until now has reported nothing, so that it is
        // idle is a guess from its screen.
        let turn = if working {
            format!("{name} is working, and a restart ends its turn.")
        } else {
            "A restart ends any turn it is in.".to_string()
        };
        let ask = match restart.map(|restart| (restart.resumes, restart.fresh_because)) {
            Some((true, _)) => "Restart it now and resume its conversation?".to_string(),
            Some((false, Some(why))) => format!("Restart it now? It starts fresh: {why}."),
            _ => {
                "Restart it now? It has no conversation to resume, so it starts fresh.".to_string()
            }
        };
        let question = format!("{name} finds {what} only as it starts.{approve} {turn} {ask}");
        let kind = PromptKind::RestartWired {
            agent,
            tools: finds.tools,
            hooks: finds.hooks,
            working,
        };
        self.ask_of_active_tab(Prompt::simple(kind, question).answered_once_drawn());
    }

    /// The offer's answer, `yes` or not. An agent that began a turn since it
    /// was offered as idle is asked about again.
    pub(in crate::app) fn answer_restart_wired(&mut self, yes: bool) {
        let Mode::Prompting(Prompt {
            kind:
                PromptKind::RestartWired {
                    agent,
                    tools,
                    hooks,
                    working,
                },
            ..
        }) = self.state.mode
        else {
            return;
        };
        let in_front = self.end_question_of_tab();
        self.view.needs_full_repaint = true;
        if !yes {
            let name = wiring::name(agent);
            let what = if tools {
                "spyc's tools"
            } else {
                "its status hooks"
            };
            self.state.flash_info(format!(
                "{name} finds {what} once it is restarted (`^a R` in its tab)"
            ));
        } else if !in_front {
            self.state
                .flash_info("the tab it asked about is no longer in front: nothing restarted");
        } else if self.front_in_a_turn() && !working {
            self.ask_to_restart_wired(agent, Finds { tools, hooks });
        } else if !self.asked_to_restart_beside_its_jar() {
            self.restart_active_tab_now();
        }
    }
}
