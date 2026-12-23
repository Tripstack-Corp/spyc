//! The saved tabs a restore doesn't start again by their plan: one spyc can't
//! rebuild (`ResumeAction::Refuse`), and one whose start would send its agent
//! a prompt it had already (#2478,
//! [`crate::agent::resume::sends_its_prompt_again`]). While the jar of either
//! may still hold its program, the tab is taken back from it and nothing is
//! ever started in its place (#2479, `Record::TakingBack`). With that jar
//! gone, the first stays saved, unopened, and the second opens on a stand-in
//! that says why: `^a R` is the person's word to start it.
//!
//! A copy of a session (`CopyOf`) holds its own tabs, and takes no jar of the
//! original's.

use super::super::state::restore::DeferredTab;
use super::super::{App, Pane, PaneTabs, TabEntry, TabInfo};
use super::shell_tab::CopyOf;
use crate::agent::{RestorePlan, ResumeAction};
use crate::pane::earlier::Earlier;
use crate::state::sessions::SavedTab;

/// How a restore brings a saved tab back.
pub(super) enum ComesBack {
    /// Started by its plan, or taken back from its jar.
    ByItsPlan,
    /// Taken back from its jar, never started.
    FromItsJar,
    /// Left unstarted, so its prompt isn't sent again.
    Unstarted,
    /// Kept saved, unopened, for this reason.
    Unopened(String),
}

/// What a tab left unstarted for its prompt says.
const UNSTARTED: &str = "spyc: this tab's agent wasn't started. Its command\n\
                         gives the agent a prompt, or runs it once, and spyc knows no\n\
                         conversation of it to go back to.\n\n\
                         ^a R starts it, which sends any prompt again.\n";

/// What a tab says whose command spyc can't tell gives a prompt or not
/// ([`crate::agent::resume::prompt_is_unknown`]).
const UNTOLD: &str = "spyc: this tab's agent wasn't started. Its command has an option\n\
                      spyc doesn't know, or words only the shell can read, so spyc can't\n\
                      tell whether it gives the agent a prompt.\n\n\
                      ^a R starts it, which sends any prompt again.\n";

/// What a tab says whose resume spyc can't tell in its command
/// ([`crate::agent::resume::resume_is_unclear`]).
const UNREAD: &str = "spyc: this tab's agent wasn't started. spyc can't tell the resume flag\n\
                      in its command from another option's value, so it left the command\n\
                      as it was.\n\n\
                      ^a R starts it as saved, which sends any prompt again.\n";

/// What a tab says whose conversation is known, and whose prompt spyc can't
/// leave out of its command.
const UNPARTED: &str = "spyc: this tab's agent wasn't started. spyc knows its conversation,\n\
                        but its command may give the agent a prompt that spyc can't leave\n\
                        out, or run it once.\n\n\
                        ^a R starts it as saved, which sends any prompt again.\n";

impl App {
    /// How `tab` comes back, `plan` its agent's, in a copy when `copy_of`.
    pub(super) fn comes_back(
        &self,
        tab: &SavedTab,
        plan: &RestorePlan,
        copy_of: Option<&CopyOf>,
    ) -> ComesBack {
        let restores = copy_of.is_none() && tab.copy_of.is_none();
        if let ResumeAction::Refuse { reason } = &plan.resume {
            return if restores && self.in_its_jar(tab) {
                ComesBack::FromItsJar
            } else {
                ComesBack::Unopened(reason.clone())
            };
        }
        if !restores || !crate::agent::resume::sends_its_prompt_again(tab, plan) {
            ComesBack::ByItsPlan
        } else if self.in_its_jar(tab) || self.ran_on_without_its_jar(tab) {
            ComesBack::FromItsJar
        } else if Earlier::of_saved(tab).shown_ended().is_ok() {
            ComesBack::Unstarted
        } else {
            // Its start refuses too, while the program may still run, and
            // keeps what the record knows of it, so `^a R` does as well.
            ComesBack::ByItsPlan
        }
    }

    /// Whether `plans` leave every one of `tabs` unopened, and why the first.
    pub(super) fn all_unopened(
        &self,
        tabs: &[SavedTab],
        plans: &[RestorePlan],
        copy_of: Option<&CopyOf>,
    ) -> Option<String> {
        let mut first = None;
        for (tab, plan) in tabs.iter().zip(plans) {
            let ComesBack::Unopened(reason) = self.comes_back(tab, plan, copy_of) else {
                return None;
            };
            first.get_or_insert(reason);
        }
        first
    }

    /// A tab left unstarted, by a copy (#1848) or for its prompt
    /// ([`Self::comes_back`]): its stand-in says `why` and what `^a R` does, and the tab
    /// ends `[not started]`. It keeps `command`, `tab`'s saved one or, held by
    /// a copy for its prompt, its fresh start, and its codex home and agent
    /// hint, which a restart starts as they are, and a copy's `host`, so a
    /// save records it held. Its Claude home is set by
    /// [`Self::restore_tab`], as every restored tab's is.
    pub(super) fn open_unstarted_tab(
        &mut self,
        tab: &SavedTab,
        command: &str,
        cwd: &std::path::Path,
        host: Option<&str>,
        why: &str,
    ) -> bool {
        let size = Self::pane_spawn_size(
            self.effective_pane_pct(),
            self.state.active_project().config.layout.status_position,
        );
        let stand_in = crate::pane::jar::ended(why, crate::pane::jar::Lost::Unstarted, size);
        let pane = match Pane::standing_in(stand_in, false, size, self.make_pane_wake()) {
            // Known to have run nothing from the start: a save taken before
            // the loop reads its end would say its program may still run.
            Ok(mut pane) => {
                pane.try_harvest_exit_status();
                pane
            }
            Err(e) => {
                self.state.flash_error(format!("pane spawn failed: {e:#}"));
                return false;
            }
        };
        let mut info = TabInfo::new(command, cwd);
        info.copy_of = host.map(str::to_owned);
        info.built_by_spyc = tab.built_by_spyc;
        info.agent_hint = tab.agent_hint;
        info.codex_home.clone_from(&tab.codex_home);
        let entry = TabEntry::new(pane, info);
        match self.runtime.project_mut().pane_tabs.as_mut() {
            Some(tabs) => tabs.push(entry),
            None => self.runtime.project_mut().pane_tabs = Some(PaneTabs::new(entry)),
        }
        true
    }

    /// `tab` on a stand-in that says why it wasn't started. It keeps its
    /// saved command and the conversation its record names, though spyc found
    /// none by that name.
    pub(super) fn open_unstarted_for_its_prompt(
        &mut self,
        tab: &SavedTab,
        plan: &RestorePlan,
        cwd: &std::path::Path,
    ) -> bool {
        let why = if crate::agent::resume::resume_is_unclear(tab) {
            UNREAD
        } else if crate::agent::resume::resumes_its_own(tab, plan) {
            UNPARTED
        } else if crate::agent::resume::prompt_is_unknown(tab) {
            UNTOLD
        } else {
            UNSTARTED
        };
        // Its own id, as any restored tab's: a part restore takes the tabs it
        // has out of the session's record by it (`Self::leave_the_rest_of`).
        let id = Some(tab.pane_id.as_str())
            .filter(|id| !id.is_empty() && self.runtime.project_of_pane(id).is_none());
        let opened = self.open_unstarted_tab(tab, &tab.command, cwd, None, why);
        let tabs = self.runtime.project_mut().pane_tabs.as_mut();
        if opened && let Some(entry) = tabs.and_then(|tabs| tabs.tabs_mut().last_mut()) {
            entry.info.held_for_its_prompt = true;
            if let Some(id) = id {
                id.clone_into(&mut entry.info.id);
            }
            entry.info.live_session_id.clone_from(&tab.agent_session_id);
        }
        opened
    }

    /// Take `tab` back from its jar, starting nothing if that has gone.
    pub(super) fn take_back_restored_tab(
        &mut self,
        command: &str,
        cwd: &std::path::Path,
        tab: &SavedTab,
    ) -> bool {
        self.open_restored_pane_tab_as(
            command,
            cwd,
            super::codex_home_of(tab),
            tab,
            crate::pane::tabs::StartEnv::Project,
            true,
        )
    }

    /// Bring back the tab `kept`, unopened in the project in view, whose jar
    /// `socket` is, as the user asked for that jar (`app::orphan_jars`).
    pub(in crate::app) fn restore_kept_tab(
        &mut self,
        kept: DeferredTab,
        socket: std::path::PathBuf,
    ) {
        let tab = SavedTab {
            jar_socket: Some(socket),
            ..kept.tab
        };
        let anchor = self.state.active_project().anchor().to_path_buf();
        let cwd = if tab.cwd.is_dir() { &tab.cwd } else { &anchor };
        let own_home = self.own_claude_home();
        let plan = crate::agent::resume::reconstruct_saved_tab(&tab, cwd, own_home.as_deref());
        self.restore_tab(kept.saved_index, &tab, plan, &anchor, None, &mut Vec::new());
    }

    /// How many open tabs a restore left unstarted for their prompts.
    pub(super) fn unstarted_for_their_prompts(&self) -> usize {
        self.runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|entry| entry.info.held_for_its_prompt)
            .count()
    }
}
