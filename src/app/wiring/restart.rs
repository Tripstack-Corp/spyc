//! What spyc says of an agent that was running when it was connected (#2726).
//! An agent finds new MCP tools only as it starts, and codex and agy read
//! their hooks only then. So for each tab that ran the agent as its wiring
//! landed, spyc says once, while that tab is in front, that `^a R` there
//! restarts it. It is a flash and asks nothing: the user may be typing to the
//! agent, where a question would take a `y` meant for it.
//!
//! An agent typed into a shell is not told of here, since `^a R` would start
//! the shell again: the note of the install says it needs a restart.

use std::path::Path;

use super::{App, Mode, Status, wiring};
use crate::app::pane_tabs::lacks_its_codex_home;
use crate::pane::TabEntry;
use crate::state::sessions::AgentKind;

/// What of its wiring an agent finds only as it starts.
#[derive(Clone, Copy)]
pub(super) struct Finds {
    pub tools: bool,
    pub hooks: bool,
}

impl Finds {
    /// The line said of `agent`. What it asks fits in 80 columns; after that
    /// comes what the note of the install says too, whose place it takes:
    /// codex's hooks to approve, and one more of the agent `in_a_shell`.
    fn line(self, agent: AgentKind, in_a_shell: bool) -> String {
        let name = wiring::name(agent);
        let what = if self.tools {
            "spyc's tools"
        } else {
            "its hooks"
        };
        let approve = if self.hooks && agent == AgentKind::Codex {
            "; then approve its hooks in /hooks"
        } else {
            ""
        };
        let shell = if in_a_shell {
            "; restart the one in a shell there"
        } else {
            ""
        };
        format!(
            "{name} finds {what} once restarted: `^a R` in its tab, which ends any turn{approve}{shell}"
        )
    }
}

/// A tab to tell of.
pub(super) struct ToTell {
    tab: String,
    pub(super) agent: AgentKind,
    line: String,
    /// `:events` has it, though no frame may have shown it yet.
    noted: bool,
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
    /// each tab running it is to be told of, but `but`, which restarts anyway.
    /// Whether one also runs in a shell, which the install's note tells of.
    pub(super) fn restarts_to_tell(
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
        let waiting = &mut self.runtime.wiring.to_tell;
        waiting.retain(|w| !found.contains(&w.tab));
        waiting.extend(found.into_iter().map(|tab| ToTell {
            tab,
            agent,
            line: finds.line(agent, in_a_shell),
            noted: false,
        }));
        in_a_shell
    }

    /// Say the line of the tab in front, when one waits for it and nothing
    /// hides the flash row or has an error on it. Whether it did. The line
    /// waits on until a frame has shown it ([`Self::note_restart_told`]): a
    /// key handled before that takes the flash away unseen.
    pub(super) fn tell_of_restart(&mut self) -> bool {
        if self.runtime.wiring.to_tell.is_empty() || self.state.error_shows() || self.row_hidden() {
            return false;
        }
        let there: Vec<String> = (self.runtime.every_tab_set())
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|tab| !tab.pane.is_closed())
            .map(|tab| tab.info.id.clone())
            .collect();
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let front = tabs.map(|tabs| &tabs.tabs()[tabs.active_index()]);
        // A codex whose home isn't known yet would be refused its restart.
        let ready = |tab: &&TabEntry| runs(tab) && !lacks_its_codex_home(&tab.info);
        let front = front.filter(ready).map(|tab| tab.info.id.clone());
        let waiting = &mut self.runtime.wiring.to_tell;
        waiting.retain(|w| there.contains(&w.tab));
        let Some(next) = waiting.iter_mut().find(|w| Some(&w.tab) == front.as_ref()) else {
            return false;
        };
        if self
            .state
            .flash
            .as_ref()
            .is_some_and(|f| f.text == next.line)
        {
            return false;
        }
        if std::mem::replace(&mut next.noted, true) {
            self.state.flash_hint(next.line.clone());
        } else {
            self.state.flash_info(next.line.clone());
        }
        true
    }

    /// A frame showed the flash: a line in it has been said of the tab in front.
    pub(in crate::app) fn note_restart_told(&mut self) {
        let Some(flash) = &self.state.flash else {
            return;
        };
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let Some(front) = tabs.map(|tabs| tabs.active_info().id.clone()) else {
            return;
        };
        let waiting = &mut self.runtime.wiring.to_tell;
        waiting.retain(|w| w.tab != front || w.line != flash.text);
    }

    /// Whether a question, a full-frame pager or an image has the flash row.
    fn row_hidden(&self) -> bool {
        !matches!(self.state.mode, Mode::Normal)
            || self.modal_pager_open()
            || self.view.image_view.is_some()
    }
}
