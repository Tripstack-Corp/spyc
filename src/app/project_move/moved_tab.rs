//! `:detach tab [N]`: one tab leaves this spyc for a session of its own,
//! its project copied there with that tab alone ([`super`] tells how). The
//! session is saved, then its own jar started, and only once that jar runs is
//! the tab's jar let go (`super::Moving::Tab`), as for `:detach project`.

use std::collections::HashSet;

use super::super::App;
use super::super::detach::never_went;
use super::{Moving, unused_session_name};
use crate::handover_fault::{self, Point};
use crate::state::sessions::Manifest;

impl App {
    /// `:detach tab [N]`: tab N of the project in view, counted from 1 as
    /// `^a 1` counts, or the active one.
    pub(in crate::app) fn detach_tab(&mut self, n: &str) {
        let _step = crate::handover_fault::step();
        let Some(index) = self.tab_to_move(n) else {
            return;
        };
        let (label, pane_id, owner) = {
            let tabs = self.runtime.project().pane_tabs.as_ref();
            let info = &tabs.expect("tab_to_move found the tab").tabs()[index].info;
            (
                info.shown_label(),
                info.id.clone(),
                info.claim_owner.clone(),
            )
        };
        let name = match unused_session_name(self.runtime.sessions_dir.as_deref()) {
            Ok(name) => name,
            Err(e) => {
                self.state
                    .flash_error(format!("can't detach tab {label}: {e:#}"));
                return;
            }
        };
        let Some(manifest) = self.moved_tab_manifest(&pane_id, &owner, &name) else {
            self.state
                .flash_error(format!("can't detach tab {label}: it can't be saved"));
            return;
        };
        self.finish_visits();
        self.hold_handover(manifest.id);
        // SPYC-TRAP(move-saved-before-release): the session is on disk before
        // any jar is let go; a spyc that dies in between strands nothing.
        if let Err(e) = crate::state::sessions::save_session_durably(&manifest) {
            self.let_go_handover();
            self.state.flash_error(format!(
                "can't detach tab {label}: it couldn't be saved ({e:#})"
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
        let moving = Moving::Tab {
            project: self.state.active,
            pane_id,
            owner,
        };
        self.start_moved_session(moving, label, name, manifest.id, cwd);
    }

    /// The index of tab `n` of the project in view, the active one for none;
    /// flashed when there's none, or it can't move: still starting, ended,
    /// outside a jar, or its input not all read.
    pub(in crate::app) fn tab_to_move(&mut self, n: &str) -> Option<usize> {
        let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() else {
            self.state
                .flash_error("detach tab: no tab is open (^a c opens one)");
            return None;
        };
        let index = if n.is_empty() {
            tabs.active_index()
        } else {
            match n.parse::<usize>() {
                Ok(k) if (1..=tabs.len()).contains(&k) => k - 1,
                _ => {
                    let count = tabs.len();
                    let shown = crate::shell::assignments::without_values(n);
                    self.state.flash_error(format!(
                        "detach tab: no tab {shown} ({} {count})",
                        crate::words::there(count)
                    ));
                    return None;
                }
            }
        };
        let entry = &mut tabs.tabs_mut()[index];
        // An ended tab stays, so nothing it lost is for this to say.
        let undelivered = if entry.pane.is_closed() {
            None
        } else {
            entry.undelivered_unsaid()
        };
        let away = entry.may_run_unseen_on().map(str::to_string);
        let why = if let Some(host) = &away {
            &format!("not connected to {host}; :detach, then `spyc attach`")
        } else if let Some(bytes) = undelivered {
            &never_went("it", bytes)
        } else if entry.waits_for_its_host() {
            return Some(index);
        } else if entry.pane.starting() {
            "it's still starting"
        } else if entry.pane.is_closed() {
            "its program has ended"
        } else if !entry.pane.host.jarred() {
            "it runs outside a jar and would end"
        } else if entry.awaits_its_conversation() {
            "it's still resuming its conversation"
        } else if entry.input_waits() {
            "its program hasn't read all its input and may lose it"
        } else {
            return Some(index);
        };
        let label = entry.info.shown_label();
        self.state
            .flash_error(format!("can't detach tab {label}: {why}"));
        None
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

    /// Let tab `pane_id` of the project in view go, its program running on:
    /// end the connection to its jar, close its agent's MCP connection as it
    /// next speaks, and close the tab, its claims gone with it, the user left
    /// on the tab they were on; then save this session without it.
    pub(in crate::app) fn let_tab_go(&mut self, pane_id: &str, owner: String, name: &str) {
        let _step = crate::handover_fault::step();
        let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() else {
            return;
        };
        let Some(index) = tabs.tabs().iter().position(|e| e.info.id == pane_id) else {
            return;
        };
        let users = tabs.active_info().id.clone();
        tabs.switch_to(index);
        if tabs.tabs()[index].lets_far_go() {
            handover_fault::reached(Point::MoveTabReleased);
        }
        tabs.active().host.sever_jar();
        handover_fault::reached(Point::MoveTabReleased);
        // Severed first, so what closing the tab sends its jar goes nowhere;
        // its SSH-agent link stays, its program reaching the agent through it.
        self.drop_active_tab();
        if let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut()
            && let Some(back) = tabs.tabs().iter().position(|e| e.info.id == users)
        {
            tabs.switch_to(back);
        }
        crate::mcp::panes_moved(vec![pane_id.to_string()]);
        if !owner.is_empty() {
            self.drop_claims_of(
                &HashSet::from([owner]),
                &format!("this agent's tab moved to session {name}"),
            );
        }
        self.autosave_now();
        crate::pause::at("move-tab.resaved");
        handover_fault::reached(Point::MoveTabResaved);
    }
}
