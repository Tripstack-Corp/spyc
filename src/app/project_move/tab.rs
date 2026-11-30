//! `:detach tab [N]`: one tab of the project in view leaves this spyc for a
//! session of its own, holding a copy of its project with that tab alone and
//! its claims; the project stays here. `project_move`'s doc has the whole.

use std::collections::HashSet;

use super::unused_session_name;
use crate::app::App;
use crate::handover_fault::{self, Point};
use crate::state::sessions::Manifest;

impl App {
    /// `:detach tab [N]`: tab N of the project in view, counted from 1 as
    /// `^a 1` counts, or the active one.
    pub(in crate::app) fn detach_tab(&mut self, n: &str) {
        let Some(index) = self.tab_to_move(n) else {
            return;
        };
        let pane_id = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .expect("tab_to_move found the tab")
            .tabs()[index]
            .info
            .id
            .clone();
        self.detach_tab_pane(&pane_id);
    }

    /// Detach the tab `pane` of the project in view, the tab asked for: an
    /// answer that lands later moves that one, wherever the user is.
    pub(in crate::app) fn detach_tab_pane(&mut self, pane: &str) {
        let _step = crate::handover_fault::step();
        // Typed or waiting on the installed spyc, the same checks.
        if self.refused_mid_handover() {
            return;
        }
        let index = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .and_then(|tabs| tabs.tabs().iter().position(|e| e.info.id == pane));
        let Some(index) = index else {
            self.state
                .flash_error("detach tab: the tab asked for has closed");
            return;
        };
        if !self.tab_can_move(index) {
            return;
        }
        let (label, pane_id, owner) = {
            let tabs = self.runtime.project().pane_tabs.as_ref();
            let info = &tabs.expect("tab_to_move found the tab").tabs()[index].info;
            (
                info.label.clone(),
                info.id.clone(),
                info.claim_owner.clone(),
            )
        };
        let then = crate::app::detach::installed::Then::DetachTab {
            project: self.state.active,
            pane: pane_id.clone(),
        };
        let what = format!("detach tab {label}");
        if !self.installed_takes_this(&label, &what, then, "`:detach tab` again") {
            return;
        }
        let name = match unused_session_name(self.runtime.sessions_dir.as_deref()) {
            Ok(name) => name,
            Err(e) => {
                self.state
                    .flash_error(format!("can't detach tab {label}: {e:#}"));
                return;
            }
        };
        let Some(manifest) = self.moved_tab_manifest(&pane_id, &owner, &name) else {
            self.state.flash_error(format!(
                "detach tab: {label} has no saved form, so it stays"
            ));
            return;
        };
        // SPYC-TRAP(move-saved-before-release): the session is on disk before
        // any jar is let go; a spyc that dies in between strands nothing.
        if let Err(e) = crate::state::sessions::save_session_durably(&manifest) {
            self.state.flash_error(format!(
                "detach tab {label}: it wasn't saved, so it stays: {e:#}"
            ));
            return;
        }
        handover_fault::reached(Point::MoveTabSaved);
        let cwd = manifest
            .projects
            .first()
            .map_or_default(|p| p.anchor().to_path_buf());
        self.state
            .note_event(&format!("detaching tab {label} into session {name}"));
        self.let_tab_go(index, pane_id, owner, &name);
        self.start_moved_session(label, name, cwd);
    }

    /// The index of tab `n` of the project in view, the active one for none;
    /// flashed when there's none, or it can't move: still starting, ended, or
    /// outside a jar.
    fn tab_to_move(&mut self, n: &str) -> Option<usize> {
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            self.state.flash_error("detach tab: no tab is open");
            return None;
        };
        let index = if n.is_empty() {
            tabs.active_index()
        } else {
            match n.parse::<usize>() {
                Ok(k) if (1..=tabs.len()).contains(&k) => k - 1,
                _ => {
                    let count = tabs.len();
                    self.state.flash_error(format!(
                        "detach tab: no tab {n}; this project's are 1 to {count}"
                    ));
                    return None;
                }
            }
        };
        self.tab_can_move(index).then_some(index)
    }

    /// Whether tab `index` of the project in view can move; flashed when it
    /// can't: still starting, ended, or outside a jar.
    fn tab_can_move(&mut self, index: usize) -> bool {
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return false;
        };
        let entry = &tabs.tabs()[index];
        let why = if entry.pane.starting() {
            "it's still starting"
        } else if entry.pane.is_closed() {
            "its program has ended"
        } else if !entry.pane.host.jarred() {
            "it runs outside a jar and would end"
        } else {
            return true;
        };
        let label = entry.info.label.clone();
        self.state
            .flash_error(format!("can't detach tab {label}: {why}"));
        false
    }

    /// The project in view as a session of its own named `name`, holding only
    /// its tab `pane_id`, with that tab's claims (`owner`'s) and last report.
    /// `None` when the save has no such tab.
    pub(in crate::app) fn moved_tab_manifest(
        &mut self,
        pane_id: &str,
        owner: &str,
        name: &str,
    ) -> Option<Manifest> {
        let mut project = self.closed_snapshot(self.state.active).project;
        project.tabs.retain(|t| t.pane_id == pane_id);
        if project.tabs.is_empty() {
            return None;
        }
        project.active_tab = 0;
        project.pane_focused = true;
        let owners: HashSet<String> = std::iter::once(owner.to_string())
            .filter(|o| !o.is_empty())
            .collect();
        Some(self.session_of(project, &owners, name))
    }

    /// Let tab `index` of the project in view go, its program running on: end
    /// the connection to its jar, close its agent's MCP connection as it next
    /// speaks, and close the tab, its claims gone with it, the user left on
    /// the tab they were on; then save this session without it.
    fn let_tab_go(&mut self, index: usize, pane_id: String, owner: String, name: &str) {
        let _step = crate::handover_fault::step();
        let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() else {
            return;
        };
        let users = tabs.active_info().id.clone();
        tabs.switch_to(index);
        tabs.active().host.sever_jar();
        handover_fault::reached(Point::MoveTabReleased);
        // Severed first, so what closing the tab sends its jar goes nowhere.
        self.close_active_tab_now();
        if let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut()
            && let Some(back) = tabs.tabs().iter().position(|e| e.info.id == users)
        {
            tabs.switch_to(back);
        }
        crate::mcp::panes_moved(vec![pane_id]);
        if !owner.is_empty() {
            self.drop_claims_of(
                &HashSet::from([owner]),
                &format!("this agent's tab moved to session {name}"),
            );
        }
        if self.autosave_session() {
            self.runtime.autosave_last_saved_fp = Some(self.session_fingerprint());
        }
        handover_fault::reached(Point::MoveTabResaved);
    }
}
