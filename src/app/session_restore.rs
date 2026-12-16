//! Rebuild safe tabs and workspace layout without losing refused saved records,
//! and drive the `/resume` keystrokes that recover a Claude conversation.

use super::pane_tabs::TabSlot;
use super::state::restore::{DeferredTab, restored_active_index};
use super::state::{Focus, ProjectId, Side, VSplit, VsplitMode};
use super::{
    App, Effect, RESTORE_BANNER_SETTLE, RESTORE_RESUME_ENTER_DELAY, RESTORE_RESUME_VERIFY_DELAY,
    RESTORE_RESUME_VERIFY_RETRIES, RESTORE_RESUME_VERIFY_TAIL,
};
use crate::agent::ResumeAction;
use crate::pane::tabs::StartEnv;
use crate::state::sessions::{Held, Manifest, SavedProject, SavedTab};

pub(super) mod shell_tab;
mod take;

impl App {
    /// Restore's spawn: [`Self::spawn_tab_for`], as the saved tab's
    /// agent hint, taking back its saved `pane_id` (see `TabInfo::id`) unless
    /// it is empty or a live tab in any project already holds it, in the
    /// environment `start` names (`Self::spawn_tab_for`).
    pub(super) fn open_restored_pane_tab(
        &mut self,
        cmd: &str,
        cwd: &std::path::Path,
        home: Option<&std::path::Path>,
        tab: &crate::state::sessions::SavedTab,
        start: StartEnv,
    ) -> bool {
        let pane_id = tab.pane_id.as_str();
        // Any project's: an MCP call finds its tab by id across them all.
        let taken = self.runtime.project_of_pane(pane_id).is_some();
        // A tab given a new id keeps its record of the jar, which a start
        // asks first (SPYC-TRAP `jar-never-twice`).
        let renamed;
        let restoring = if pane_id.is_empty() || taken {
            renamed = crate::state::sessions::SavedTab {
                pane_id: uuid::Uuid::now_v7().to_string(),
                ..tab.clone()
            };
            &renamed
        } else {
            tab
        };
        self.spawn_tab_for(
            cmd,
            cwd,
            TabSlot::Append,
            home,
            super::pane_starts::Record::Restoring(restoring),
            tab.agent_hint,
            start,
        )
    }

    /// For tabs that have a `pending_resume_send` armed (set by
    /// `restore_session`), drive the two-phase keystroke injection
    /// that recovers a Claude conversation. We avoid the `--resume`
    /// CLI flag because it trips a known regression that crashes at
    /// mount; the slash-command path goes through `tM_` and works
    /// fine.
    ///
    /// Three phases:
    /// - `Text` (after banner-settle): write `/resume <sid>` with no
    ///   trailing Enter and transition to `Enter`.
    /// - `Enter` (after a small additional delay): write `\r` and
    ///   transition to `Verify`.
    /// - `Verify` (closed-loop): if `/resume <sid>` is still sitting
    ///   unsubmitted in the pane tail, re-send `\r` and re-arm, up to
    ///   `RESTORE_RESUME_VERIFY_RETRIES` times.
    ///
    /// Splitting the text/Enter writes narrows the race where
    /// Claude's TUI was still mid-render when the original combined
    /// `/resume <sid>\r` arrived, but no fixed delay closes it —
    /// async startup work (MCP connects, version check, org-message
    /// fetch) can remount the input component and eat a lone `\r`
    /// seconds after spawn. The `Verify` phase makes the submit
    /// observed rather than hoped-for: the sid vanishing from the
    /// screen tail is the success signal, and while it's visible a
    /// retry `\r` is harmless. (The v1.70 "bells" design subsumes
    /// this; delete the phase when that lands.)
    pub fn send_pending_resumes(&mut self, now: std::time::Instant) {
        use crate::pane::tabs::{PendingResumeSend, resume_still_unsubmitted};
        // Every project's tabs: a restored project the user isn't in still
        // resumes its conversations.
        let entries = self
            .runtime
            .every_tab_set_mut()
            .flat_map(|(_, tabs)| tabs.tabs_mut().iter_mut());
        // A starting tab's waits for its pane to land (`pane_starts`).
        for entry in entries.filter(|e| !e.pane.starting()) {
            match entry.info.pending_resume_send.take() {
                Some(PendingResumeSend::Text { sid, after }) if now >= after => {
                    let _ = entry.pane.send_bytes(format!("/resume {sid}").as_bytes());
                    entry.info.pending_resume_send = Some(PendingResumeSend::Enter {
                        sid,
                        after: now + RESTORE_RESUME_ENTER_DELAY,
                    });
                }
                Some(PendingResumeSend::Enter { sid, after }) if now >= after => {
                    let _ = entry.pane.send_bytes(b"\r");
                    entry.info.pending_resume_send = Some(PendingResumeSend::Verify {
                        sid,
                        after: now + RESTORE_RESUME_VERIFY_DELAY,
                        retries_left: RESTORE_RESUME_VERIFY_RETRIES,
                    });
                }
                Some(PendingResumeSend::Verify {
                    sid,
                    after,
                    retries_left,
                }) if now >= after => {
                    let tail = entry.pane.recent_lines(RESTORE_RESUME_VERIFY_TAIL);
                    if resume_still_unsubmitted(&tail, &sid) && retries_left > 0 {
                        let _ = entry.pane.send_bytes(b"\r");
                        entry.info.pending_resume_send = Some(PendingResumeSend::Verify {
                            sid,
                            after: now + RESTORE_RESUME_VERIFY_DELAY,
                            retries_left: retries_left - 1,
                        });
                    }
                    // Submitted (sid gone from the tail) or retries
                    // exhausted: cleared by take(). On exhaustion the
                    // user recovers by pressing Enter themselves.
                }
                other => {
                    // Not yet due, or empty — put back what we took.
                    entry.info.pending_resume_send = other;
                }
            }
        }
    }

    fn spawn_restored_tab(
        &mut self,
        command: &str,
        cwd: &std::path::Path,
        tab: &crate::state::sessions::SavedTab,
        copy_of: Option<&str>,
    ) -> bool {
        // A tab a copy left unstarted stays so at every later restore of the
        // copy's record, whichever path brings it back (#1848).
        let shell = shell_tab::login_shell();
        let here = shell.as_deref().unwrap_or_default();
        let start = match (tab.copy_of.as_deref(), copy_of) {
            (Some(host), _) => Err(host),
            (None, Some(host)) if waits_in_a_copy(tab, shell.as_deref()) => Err(host),
            // What a copy starts by itself is found here, never on the PATH
            // its project saved, and runs through this machine's `$SHELL` in
            // this machine's environment (#1848).
            (None, Some(host)) => shell_tab::started_here(command, tab, shell.as_deref())
                .map(|command| (command, StartEnv::Here(here.to_owned())))
                .ok_or(host),
            (None, None) => Ok((command.to_owned(), StartEnv::Project)),
        };
        let (command, start) = match start {
            Ok(start) => start,
            Err(host) => return self.open_unstarted_tab(tab, cwd, host),
        };
        let home = (tab.effective_kind() == crate::state::sessions::AgentKind::Codex)
            .then_some(tab.codex_home.as_deref())
            .flatten();
        self.open_restored_pane_tab(&command, cwd, home, tab, start)
    }

    /// Give each tab a copy of a session saved elsewhere held every variable
    /// `project` saved where it ran, which it and what `^a R` starts from it
    /// start with (#1848). The copy's project itself has none of them.
    fn keep_the_saved_env_for_held_tabs(&mut self, project: &SavedProject) {
        let saved = crate::envset::ProjectEnv::restored(&project.env).pairs();
        let tabs = self.runtime.project_mut().pane_tabs.as_mut();
        for entry in tabs.into_iter().flat_map(|tabs| tabs.tabs_mut().iter_mut()) {
            if entry.info.copy_of.is_some() {
                entry.info.start_env = StartEnv::Saved(saved.clone());
            }
        }
    }

    /// A tab of a copy left unstarted (#1848): its stand-in says why and what
    /// `^a R` does, and the tab ends `[not started]`. It keeps `tab`'s saved
    /// command, codex home and agent hint, which a restart starts as they are,
    /// and `host`, so a save records it held. Its Claude home is set by
    /// [`Self::restore_tab`], as every restored tab's is.
    fn open_unstarted_tab(
        &mut self,
        tab: &crate::state::sessions::SavedTab,
        cwd: &std::path::Path,
        host: &str,
    ) -> bool {
        let size = Self::pane_spawn_size(
            self.effective_pane_pct(),
            self.state.active_project().config.layout.status_position,
        );
        let agent = tab.agent_hint.is_some()
            || tab.effective_kind() != crate::state::sessions::AgentKind::Other;
        let why = unstarted_in_a_copy(host, agent);
        let stand_in = crate::pane::jar::ended(&why, crate::pane::jar::Lost::Unstarted, size);
        let pane = match super::Pane::standing_in(stand_in, false, size, self.make_pane_wake()) {
            Ok(pane) => pane,
            Err(e) => {
                self.state.flash_error(format!("pane spawn failed: {e:#}"));
                return false;
            }
        };
        let mut info = super::TabInfo::new(&tab.command, cwd);
        info.copy_of = Some(host.to_owned());
        info.built_by_spyc = tab.built_by_spyc;
        info.agent_hint = tab.agent_hint;
        info.codex_home.clone_from(&tab.codex_home);
        let entry = super::TabEntry::new(pane, info);
        match self.runtime.project_mut().pane_tabs.as_mut() {
            Some(tabs) => tabs.push(entry),
            None => self.runtime.project_mut().pane_tabs = Some(super::PaneTabs::new(entry)),
        }
        true
    }

    /// Restore every project in `manifest`: the one the user was in into this
    /// spyc's active project, and each of the others beside it, out of view,
    /// in the order the file saved them.
    ///
    /// The restore adopts the file (its id and name, so later saves overwrite
    /// it) only when this spyc carries everything in it: every project opened,
    /// every jar answered, and no other spyc still writing it or taking it
    /// ([`Manifest::taken`]).
    /// Otherwise it is a copy and the file is left as it was, so nothing the
    /// restore didn't open is lost. What another live spyc owns, which a
    /// handover gave it before this session's spyc died, is left out of the
    /// restore and of the file it adopts ([`Manifest::without_jars`]). A copy
    /// of a session another spyc has also
    /// leaves that spyc's agents alone: their
    /// conversations, tab ids and scope claims stay with it, and the copy's
    /// agents start fresh. So does any tab that would resume into a
    /// conversation another running spyc is in, whichever file saved it
    /// ([`restore_plans`]): a copy leaves its file's pid behind, and restoring
    /// that file again would resume the conversations the copy runs.
    ///
    /// Its jars are asked here, on the caller's thread; the `-r` picker asks
    /// them off the loop and restores through [`Self::restore_session_judged`].
    pub fn restore_session(&mut self, manifest: &Manifest) -> Vec<Effect> {
        let judged = manifest.judge();
        self.restore_session_judged(manifest, &judged)
    }

    /// [`Self::restore_session`], with what `manifest`'s jars said.
    pub(super) fn restore_session_judged(
        &mut self,
        manifest: &Manifest,
        judged: &crate::state::sessions::Judged,
    ) -> Vec<Effect> {
        // A session saved elsewhere comes back as a copy, as a running one's
        // does: the other spyc's file and tab ids stay its own (#1848). So
        // does a session a handover gives to its own jar's spyc, which takes
        // none of its jars (#2037).
        let running = manifest.saved_elsewhere() || judged.taken.is_some();
        // What another live process holds, which a handover gave it before
        // this session's spyc died, stays its own, never restored beside it;
        // a jar that didn't answer is left alone, never taken as no one's or
        // started again, and its tab stays in the file, which the restore
        // then doesn't adopt, for a later one to try (#2037).
        let manifest = &manifest.without_jars(&judged.left_out());
        let Some(active) = manifest.active() else {
            self.state
                .flash_error("session restore: the session has no projects");
            return Vec::new();
        };
        // The project the user was in comes back in view, else the first that
        // can: one whose directories have all gone (a worktree removed after
        // its merge) stays shut, and the rest still open.
        let Some(project) = std::iter::once(active)
            .chain(&manifest.projects)
            .find(|p| has_a_place(p))
        else {
            self.state
                .flash_error(format!("session dir gone: {}", active.anchor().display()));
            return Vec::new();
        };
        let copy_of = copy_of(manifest);
        let held = Held::by_running(&crate::state::sessions::load_manifests());
        let TabPlans {
            tabs: saved_tabs,
            plans,
            held: held_here,
        } = restore_plans(project, running, &held, self.own_claude_home().as_deref());
        // A wholly refused tab set leaves the current session intact. Mixed
        // sessions proceed, without ever spawning a refused command.
        if !plans.is_empty()
            && plans
                .iter()
                .all(|plan| matches!(plan.resume, ResumeAction::Refuse { .. }))
        {
            if let ResumeAction::Refuse { reason } = &plans[0].resume {
                self.state.flash_error(format!(
                    "session restore refused for all {} tabs: {reason}",
                    plans.len()
                ));
            }
            return Vec::new();
        }
        let Some(effects) = self.restore_column_a(project, true) else {
            return Vec::new();
        };
        self.restore_project(project, &saved_tabs, plans, copy_of.as_deref());
        let mut others = self.restore_other_projects(manifest, project, running, &held);
        others.held.extend(held_here);
        let adopt = !running && others.unopened.is_empty() && judged.unanswered.is_empty();
        if adopt {
            self.adopt_session(manifest);
        }
        // A running session's captures and tasks are its spyc's.
        if !running {
            self.restore_tasks(&manifest.tasks);
        }
        // P2: restore the scope-coordination registry, once every
        // project's tabs are back — independent of tab-restore success. A
        // claim whose owning
        // tab failed to respawn (or whose save predates `claim_owner`) just
        // shows up "orphaned" on the registry / orchestration screen, still
        // informative and releasable rather than silently lost. A running
        // session's claims belong to its live agents, so a copy leaves them,
        // and a restore leaves those of each tab it starts fresh because
        // another spyc's agent is in its conversation.
        if !running {
            self.state.scope_registry = manifest
                .scope_claims
                .iter()
                .filter(|claim| claim.owner.is_empty() || !others.held.contains(&claim.owner))
                .cloned()
                .collect();
        }
        self.record_open_roots();
        self.flash_restored(manifest, judged, &others);
        effects
    }

    /// Bring the active project back as `project` saved it: its settings, its
    /// tabs, any it can't open kept saved, unopened, and its split. A copy of
    /// a session saved on `copy_of`, another machine, starts no tab's own
    /// program ([`waits_in_a_copy`]).
    fn restore_project(
        &mut self,
        project: &SavedProject,
        saved_tabs: &[SavedTab],
        plans: Vec<crate::agent::RestorePlan>,
        copy_of: Option<&str>,
    ) {
        self.restore_project_settings(project, copy_of);
        if !saved_tabs.is_empty() {
            self.runtime.project_mut().pane_tabs = None;
            let mut restored = Vec::new();
            for (index, (tab, plan)) in saved_tabs.iter().zip(plans).enumerate() {
                let anchor = project.anchor();
                self.restore_tab(index, tab, plan, anchor, copy_of, &mut restored);
            }
            if copy_of.is_some() {
                self.keep_the_saved_env_for_held_tabs(project);
            }
            if let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() {
                tabs.switch_to(restored_active_index(&restored, project.active_tab));
            }
            let want_pane = project.pane_focused && !restored.is_empty();
            self.state.set_focus_pane_or_list(want_pane);
        }
        // Restore the vertical split (shape + previewed file). Independent of
        // the pane block above — a split can exist without a bottom pane.
        if let Some(sv) = &project.vsplit {
            self.restore_vsplit(sv, project.pane_focused);
        }
    }

    /// Open each project of `manifest` but `active`, the one restored into the
    /// project in view, beside it and out of view, then put every project in
    /// the order the file saved them.
    fn restore_other_projects(
        &mut self,
        manifest: &Manifest,
        active: &SavedProject,
        running: bool,
        held: &Held,
    ) -> RestoreOutcome {
        let mut order = Vec::new();
        let mut others = RestoreOutcome::default();
        let copy = copy_of(manifest);
        let copy = copy.as_deref();
        for saved in &manifest.projects {
            if std::ptr::eq(saved, active) {
                order.push(self.state.active);
            } else if let Some(opened) = self.restore_out_of_view_as(saved, running, copy, held) {
                order.push(opened.id);
                others.held.extend(opened.held);
                others.problems.extend(
                    opened
                        .problem
                        .map(|p| format!("{}: {p}", saved_label(saved))),
                );
            } else {
                others.unopened.push(saved_label(saved));
            }
        }
        self.state.order_projects(&order);
        others
    }

    /// Open `saved` as a project beside the one in view, its config read where
    /// it [`opens_at`], with its column `a`, tabs and split as it saved them,
    /// and its context file written so its agents' tools answer for it.
    /// `None` when none of those directories is left, or when an open project
    /// already has its home or its start directory, which are one project's
    /// each (`App::project_at_saved`).
    pub(super) fn restore_out_of_view(
        &mut self,
        saved: &SavedProject,
        running: bool,
        held: &Held,
    ) -> Option<OutOfView> {
        self.restore_out_of_view_as(saved, running, None, held)
    }

    /// [`Self::restore_out_of_view`], for a copy of a session saved on
    /// `copy_of`, another machine, when it is one.
    fn restore_out_of_view_as(
        &mut self,
        saved: &SavedProject,
        running: bool,
        copy_of: Option<&str>,
        held: &Held,
    ) -> Option<OutOfView> {
        let at = std::fs::canonicalize(opens_at(saved)?).ok()?;
        if self.project_at_saved(saved).is_some() {
            return None;
        }
        let (id, config_problem) = self.create_project(&at, saved.anchor());
        let tabs = restore_plans(saved, running, held, self.own_claude_home().as_deref());
        let column_problem = self.in_project(id, |app| {
            let landed = app.restore_column_a(saved, false).is_some();
            app.reconcile_harpoon();
            app.restore_project(saved, &tabs.tabs, tabs.plans, copy_of);
            app.write_context();
            // `in_project` keeps the flash from the user, so its cause is read
            // here.
            (!landed).then(|| {
                app.state.flash.as_ref().map_or_else(
                    || "column a could not open".to_owned(),
                    |flash| flash.text.clone(),
                )
            })
        });
        Some(OutOfView {
            id,
            problem: config_problem.or(column_problem),
            held: tabs.held,
        })
    }

    /// Bring `saved`'s tabs into the project in view, after its own, as a
    /// restore opens them: a tab whose jar runs is taken back, and one that
    /// can't open is kept saved, unopened. The labels of those that opened and
    /// of those that didn't. Each that opens is appended and made active, as a
    /// new tab is.
    pub(super) fn restore_tabs_here(
        &mut self,
        saved: &SavedProject,
        held: &Held,
    ) -> (Vec<String>, Vec<String>) {
        let plans = restore_plans(saved, false, held, self.own_claude_home().as_deref());
        let first = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .map_or(0, crate::pane::PaneTabs::len)
            + self.state.active_project().deferred_tabs.len();
        let mut restored = Vec::new();
        for (i, (tab, plan)) in plans.tabs.iter().zip(plans.plans).enumerate() {
            self.restore_tab(first + i, tab, plan, saved.anchor(), None, &mut restored);
        }
        let (opened, unopened): (Vec<_>, Vec<_>) = plans
            .tabs
            .iter()
            .enumerate()
            .partition(|(i, _)| restored.contains(&(first + i)));
        let label = |(_, t): (usize, &SavedTab)| crate::pane::tabs::strip_exit_suffix(&t.label);
        (
            opened.into_iter().map(label).collect(),
            unopened.into_iter().map(label).collect(),
        )
    }

    /// Land column `a` where the project left it: its own directory, else the
    /// project's anchor, which is all a version 1 file saved, else its start
    /// directory ([`landings`]). The first that is a directory, or a place
    /// inside an archive, wins, and the start directory (the `` ` `` target)
    /// comes back with it. `None`, flashed, when none is left.
    ///
    /// Inside an archive, the project in view gets back the effect that mounts
    /// it. `Effect::ChangeDir` acts on the project in view, so one restored out
    /// of view lands beside the container instead, cursor on it: one `Enter`
    /// from where it was.
    fn restore_column_a(&mut self, project: &SavedProject, in_view: bool) -> Option<Vec<Effect>> {
        let anchor = project.anchor();
        let start_dir = if project.start_dir.is_dir() {
            project.start_dir.clone()
        } else {
            anchor.to_path_buf()
        };
        let mut failure = None;
        for dir in landings(project) {
            if dir.is_dir() {
                match self.state.chdir_side(Side::Left, dir) {
                    Ok(()) => {
                        self.state.set_start_dir(&start_dir);
                        let at = &self.state.col(Side::Left).listing.dir;
                        if let Some(saved) = project
                            .left_column
                            .as_ref()
                            .filter(|_| saved_here(project.left_cwd.as_deref(), at))
                        {
                            self.state.restore_column(Side::Left, saved);
                        }
                        return Some(Vec::new());
                    }
                    Err(e) => failure = Some(format!("session chdir: {e:#}")),
                }
            } else if let Some((archive, _)) = super::archive::archive_ancestor_of(dir) {
                // The user quit while browsing an archive. It isn't a directory
                // and never was — the effect screen mounts it and lands the
                // column back where they left off. The rest of the restore
                // carries on meanwhile.
                self.state.set_start_dir(&start_dir);
                if in_view {
                    return Some(vec![Effect::ChangeDir {
                        path: dir.to_path_buf(),
                        focus: None,
                        on_ok: None,
                        err_prefix: "session chdir failed",
                    }]);
                }
                if let Some(parent) = archive.parent()
                    && self.state.chdir_side(Side::Left, parent).is_ok()
                {
                    self.state.focus_on_path(&archive);
                    return Some(Vec::new());
                }
            }
        }
        self.state.flash_error(
            failure.unwrap_or_else(|| format!("session dir gone: {}", anchor.display())),
        );
        None
    }

    /// Spawn one saved tab by its plan, or keep it saved, unopened, when the
    /// plan refuses it or the spawn fails. In a copy of a session saved on
    /// `copy_of`, a tab that [`waits_in_a_copy`] opens on a stand-in instead,
    /// as one an earlier copy left unstarted (`SavedTab::copy_of`) does in
    /// any restore.
    fn restore_tab(
        &mut self,
        index: usize,
        tab: &SavedTab,
        plan: crate::agent::RestorePlan,
        anchor: &std::path::Path,
        copy_of: Option<&str>,
        restored: &mut Vec<usize>,
    ) {
        if let ResumeAction::Refuse { reason } = &plan.resume {
            self.state
                .active_project_mut()
                .deferred_tabs
                .push(DeferredTab {
                    saved_index: index,
                    tab: tab.clone(),
                    reason: reason.clone(),
                });
            return;
        }
        let cwd = if tab.cwd.is_dir() { &tab.cwd } else { anchor };
        // Codex restores by spawning `codex resume <UUID>`
        // directly — the CLI flag works, no `/resume` stdin
        // dance needed. Claude has a regression on the CLI
        // flag (crashes at mount with non-empty initialMessages),
        // so we always spawn fresh and type `/resume <sid>`
        // once it has settled.
        // Reconstruct the spawn command via the agent profile.
        // Codex/agy bake the resume into the command;
        // claude spawns fresh and arms the `/resume <sid>` stdin
        // send below (its `--resume` CLI flag crashes at mount
        // with non-empty initialMessages).
        // Only arm the `/resume` injection when the spawn actually
        // added a tab — `last_mut()` is "the tab we just pushed". If
        // the spawn failed, the last tab is a *different*, already-
        // restored pane, and we'd type `/resume <sid>` into the wrong
        // agent.
        let spawned = self.spawn_restored_tab(&plan.command, cwd, tab, copy_of);
        if spawned
            && let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut()
            && let Some(entry) = tabs.tabs_mut().last_mut()
        {
            restored.push(index);
            // Label the tab we just pushed from ITS saved entry.
            // Setting labels inline (rather than zipping tabs ↔
            // session.tabs after the loop) keeps them aligned even
            // when an earlier tab's spawn failed and the two vectors
            // diverge. Defensive `strip_exit_suffix` heals older
            // session files saved before the save-side strip landed.
            entry
                .info
                .relabel(&crate::pane::tabs::strip_exit_suffix(&tab.label));
            // P2: re-bind this respawned tab to its pre-restore scope-
            // claim owner key (empty on an older save, or a tab that
            // never had one) — leave the fresh one `TabInfo::new` just
            // assigned rather than overwrite with an empty string.
            if !tab.claim_owner.is_empty() {
                entry.info.claim_owner.clone_from(&tab.claim_owner);
            }
            entry.info.claude_home.clone_from(&tab.claude_home);
            entry.info.built_by_spyc = tab.built_by_spyc;
            entry.info.carried_live.clone_from(&tab.live);
            if let crate::agent::ResumeAction::ClaudeStdin { session_id } = plan.resume {
                // Pin the exact session this pane is resuming so the next
                // save persists it directly, never re-deriving it from the
                // spawn-proximity heuristic that crosses panes restored
                // together (they all spawn within the same second).
                entry.info.live_session_id = Some(session_id.clone());
                // An agent taken back from its jar, or left in one another
                // spyc owns, is still in its conversation: typing `/resume`
                // into it would queue a prompt.
                if !entry.pane.adopted() && !entry.pane.detached() {
                    entry.info.pending_resume_send =
                        Some(crate::pane::tabs::PendingResumeSend::Text {
                            sid: session_id,
                            after: std::time::Instant::now() + RESTORE_BANNER_SETTLE,
                        });
                }
            }
        } else {
            let reason = self
                .state
                .flash
                .as_ref()
                .map_or_else(|| "pane could not start".into(), |flash| flash.text.clone());
            self.state
                .active_project_mut()
                .deferred_tabs
                .push(DeferredTab {
                    saved_index: index,
                    tab: tab.clone(),
                    reason,
                });
        }
    }

    /// Take `manifest`'s identity, when the restore adopts it.
    fn adopt_session(&mut self, manifest: &Manifest) {
        // Keep the startup-generated name when an older session file
        // has no name field; otherwise take the saved one.
        if !manifest.name.is_empty() {
            self.adopt_name(&manifest.name);
        }
        // Continue overwriting the restored session's own `<id>.json` on
        // subsequent saves/autosaves (P3-2), rather than forking a new file.
        self.state.session_id = Some(manifest.id);
        // The file's closed projects are this spyc's to reopen and save now.
        self.state.adopt_closed(&manifest.closed_projects);
    }

    /// The restored project's own settings apart from its tabs and split.
    fn restore_project_settings(&mut self, project: &SavedProject, copy_of: Option<&str>) {
        let restored = self.state.active_project_mut();
        restored.deferred_tabs.clear();
        restored.home = project.home.clone().filter(|p| p.is_dir());
        restored.pane.pane_height_pct = project.pane_height_pct;
        // Before its tabs start, so they get them. A copy of a session saved
        // elsewhere has this machine's environment, which no `:setenv` here
        // has added to yet: only its held tabs keep what was saved (#1848).
        restored.env = if copy_of.is_some() {
            crate::envset::ProjectEnv::default()
        } else {
            crate::envset::ProjectEnv::restored(&project.env)
        };
        if let Some(mode) = project.agent_hud {
            restored.pane.agent_hud.choice = Some(mode);
        }
    }

    /// What the restore came to, in one flash: whether it was a copy and why,
    /// then any tabs kept unopened and anything that went wrong opening a
    /// project, so none of them hides another.
    fn flash_restored(
        &mut self,
        manifest: &Manifest,
        judged: &crate::state::sessions::Judged,
        others: &RestoreOutcome,
    ) {
        use crate::state::sessions::Taken;
        // The name came off disk, perhaps another machine's (#1848).
        let name = if manifest.name.is_empty() {
            "(unnamed)".to_owned()
        } else {
            spyc_jar::clean::shown_name(&manifest.name)
        };
        let total = manifest.projects.len();
        // A copy of a session another spyc has takes no jar, so only a
        // restore that isn't one says what it left alone.
        let unanswered = (judged.taken.is_none() && !judged.unanswered.is_empty()).then(|| {
            format!(
                "{} jar(s) didn't answer, left alone and kept saved for a later restore",
                judged.unanswered.len()
            )
        });
        let headline = if let Some(saved) = manifest.saved_where() {
            format!("restored a copy of {name}, {saved} — its agents start fresh here")
        } else if let Some(taken) = judged.taken {
            // Each says only what was found: a running pid, a session jar
            // running its spyc, or a jar another process owns.
            let whose = match (taken, manifest.pid) {
                (Taken::Running, Some(pid)) => format!("running in pid {pid}"),
                (Taken::Running, None) => "which another spyc runs".to_owned(),
                (Taken::SessionJar, _) => "which its own jar's spyc is taking".to_owned(),
                (Taken::HandingOver, _) => "which its spyc is handing to its own jar".to_owned(),
                (Taken::JarsHeld, _) => "a jar of which another process owns".to_owned(),
            };
            format!("restored a copy of {name}, {whose} — its agents start fresh here")
        } else if !others.unopened.is_empty() {
            format!(
                "restored {} of {total} projects of {name} as a copy, without {}: the session keeps them all",
                total - others.unopened.len(),
                others.unopened.join(", ")
            )
        } else if let Some(unanswered) = &unanswered {
            format!("restored {name} as a copy: {unanswered}")
        } else if total > 1 {
            format!("session restored: {total} projects")
        } else {
            "session restored".to_owned()
        };
        let unopened: usize = self
            .state
            .open_projects()
            .map(|p| p.deferred_tabs.len())
            .sum();
        let mut parts = self.restored_parts(headline, &manifest.name);
        if let Some(unanswered) = unanswered.filter(|_| !others.unopened.is_empty()) {
            parts.push(unanswered);
        }
        if !others.held.is_empty() {
            parts.push(format!(
                "{} tab(s) start fresh: another spyc has their conversations",
                others.held.len()
            ));
        }
        if unopened > 0 {
            parts.push(format!(
                "{unopened} tab(s) unopened, kept saved — session info shows reasons"
            ));
        }
        parts.extend(others.problems.iter().cloned());
        let text = parts.join("; ");
        if parts.len() > 1 {
            self.state.flash_error(text);
        } else {
            self.state.flash_info(text);
        }
    }

    /// Restore a saved vertical split: reopen the second commander at its saved
    /// cwd (PR G) or re-load the Stage-1 preview file, then apply the saved
    /// shape. Split out of `restore_project` so it's unit-testable without the
    /// rest of a session.
    pub(super) fn restore_vsplit(
        &mut self,
        sv: &crate::state::sessions::SavedVsplit,
        pane_focused: bool,
    ) {
        let mode = if sv.full_height {
            VsplitMode::FullHeight
        } else {
            VsplitMode::TopOnly
        };
        let focus = if sv.focus_right {
            Side::Right
        } else {
            Side::Left
        };
        let width_pct = sv.width_pct.clamp(20, 80); // clamp a hand-edited / older width
        // A column browsing a container has a cwd that is not a directory and
        // never was, so it fails the filter below, falls through to the preview
        // branch with no `preview_path`, and the blank-split guard drops the
        // whole split — silently. Land it on the directory the container is in,
        // cursor on the container itself: one `Enter` from where they were, and
        // a split they still have. (The left column remounts instead, but it can
        // afford to: `Effect::ChangeDir` acts on the focused column, so aiming
        // one at `b` would need the effect to be able to name a column.)
        let container = sv
            .right_cwd
            .as_ref()
            .filter(|p| !p.is_dir())
            .and_then(|p| super::archive::archive_ancestor_of(p))
            .map(|(archive, _)| archive);
        if let Some(archive) = container {
            let Some(parent) = archive.parent() else {
                return;
            };
            self.open_second_commander_at(parent);
            if let Some(v) = self.state.active_project_mut().vsplit.as_mut() {
                v.width_pct = width_pct;
                v.mode = mode;
                v.focus = focus;
            }
            self.state.focus_on_path(&archive);
            self.state.active_project_mut().focus = if pane_focused {
                Focus::Pane
            } else {
                Focus::FileList
            };
            self.state.flash_info(format!(
                "b was inside {} — reopened beside it",
                archive
                    .file_name()
                    .unwrap_or(archive.as_os_str())
                    .to_string_lossy()
            ));
            return;
        }
        if let Some(right_cwd) = sv.right_cwd.as_ref().filter(|p| p.is_dir()) {
            // PR G: reopen the second commander at its saved cwd (this sets
            // `state.right` + `vsplit` + git/harpoon + rows), then override the
            // split shape with the saved one (open_* uses defaults).
            self.open_second_commander_at(right_cwd);
            if let Some(v) = self.state.active_project_mut().vsplit.as_mut() {
                v.width_pct = width_pct;
                v.mode = mode;
                v.focus = focus;
            }
            if let Some(saved) = sv.right_column.as_ref().filter(|_| {
                self.state
                    .get_col(Side::Right)
                    .is_some_and(|c| saved_here(Some(right_cwd), &c.listing.dir))
            }) {
                self.state.restore_column(Side::Right, saved);
            }
            // `open_second_commander_at` forces `state.focus = FileList`;
            // re-apply the saved region focus (the pane block may have wanted
            // `Pane`).
            self.state.active_project_mut().focus = if pane_focused {
                Focus::Pane
            } else {
                Focus::FileList
            };
        } else {
            self.state.active_project_mut().vsplit = Some(VSplit {
                width_pct,
                mode,
                focus,
            });
            // Re-load the previewed file if it still exists (wraps to the
            // restored column width).
            if let Some(path) = sv.preview_path.as_ref().filter(|p| p.exists()) {
                self.load_right_preview(path);
            }
            // Don't restore a blank split: if the preview file is gone or
            // failed to load, there'd be a carved, empty right column with no
            // content. Match `cycle_vsplit`'s open-branch guard.
            if self.view.project().right_pager.is_none() {
                self.state.active_project_mut().vsplit = None;
            }
        }
    }
}

/// What restoring a manifest came to: the labels of the projects that didn't
/// open, each config problem of those that did, and, in every project, the
/// claim owners of the tabs that started fresh because another spyc's agent
/// is in their conversations ([`TabPlans::held`]), one entry per tab.
#[derive(Default)]
struct RestoreOutcome {
    unopened: Vec<String>,
    problems: Vec<String>,
    held: Vec<String>,
}

/// A project [`App::restore_out_of_view`] opened: its id, what went wrong
/// opening it, if anything, and its [`TabPlans::held`].
pub(super) struct OutOfView {
    pub(super) id: ProjectId,
    pub(super) problem: Option<String>,
    pub(super) held: Vec<String>,
}

/// A project's tabs as the restore opens them, each with how it comes back.
#[derive(Default)]
struct TabPlans {
    tabs: Vec<SavedTab>,
    plans: Vec<crate::agent::RestorePlan>,
    /// The saved claim owner of each tab that starts fresh because another
    /// spyc's agent is in its conversation; empty for one saved without.
    held: Vec<String>,
}

/// Where column `a` may land, in order: its own directory, the project's
/// anchor, its start directory.
fn landings(project: &SavedProject) -> impl Iterator<Item = &std::path::Path> {
    project
        .left_cwd
        .as_deref()
        .into_iter()
        .chain([project.anchor(), project.start_dir.as_path()])
}

/// Whether a column that lands in `at` (a listing's directory, already
/// canonical) is where it was saved at `saved`, a path the session file may
/// write another way: a link, `.` or `..`.
fn saved_here(saved: Option<&std::path::Path>, at: &std::path::Path) -> bool {
    saved
        .and_then(|path| std::fs::canonicalize(path).ok())
        .is_some_and(|path| path == at)
}

/// Whether column `a` has somewhere to land: one of its [`landings`] is a
/// directory, or a place inside an archive.
fn has_a_place(project: &SavedProject) -> bool {
    landings(project).any(|dir| dir.is_dir() || super::archive::archive_ancestor_of(dir).is_some())
}

/// The directory a project opened out of view opens at: its start directory,
/// else its anchor, else column `a`'s, the first still a directory.
pub(super) fn opens_at(project: &SavedProject) -> Option<&std::path::Path> {
    [project.start_dir.as_path(), project.anchor()]
        .into_iter()
        .chain(project.left_cwd.as_deref())
        .find(|dir| dir.is_dir())
}

/// A saved project's name for the user: its label, else its anchor.
pub(super) fn saved_label(project: &SavedProject) -> String {
    if project.label.is_empty() {
        project.anchor().display().to_string()
    } else {
        project.label.clone()
    }
}

/// The machine a restore of `manifest` is a copy from, as a person is told
/// it, when it was saved on another process table (#1848).
fn copy_of(manifest: &Manifest) -> Option<String> {
    manifest
        .saved_elsewhere()
        .then(|| manifest.process_table.named())
}

/// Whether a copy of a session saved elsewhere leaves `tab` unstarted (the
/// owner's rulings of 2026-12-14, #1848): every tab whose record doesn't say
/// spyc built its command (`SavedTab::built_by_spyc`), since what it runs
/// may still run where it was saved, except the person's own shell: a
/// command exactly `shell`, this machine's `$SHELL`, or its bare name
/// ([`shell_tab::is_the_users_shell`]). spyc reads no command's arguments.
fn waits_in_a_copy(tab: &SavedTab, shell: Option<&str>) -> bool {
    !tab.built_by_spyc && !shell_tab::is_the_users_shell(&tab.command, shell)
}

/// What a tab [`waits_in_a_copy`] says, of a session saved on `host`. An
/// `agent`'s says what `^a R` does: it starts the saved command as it is.
fn unstarted_in_a_copy(host: &str, agent: bool) -> String {
    if agent {
        format!(
            "spyc: this is a copy, so this tab's agent wasn't started.\n\
             The original may still run on {host}.\n\n\
             ^a R starts it as saved, which continues a conversation\n\
             the original may still be using. A fresh agent is a new tab.\n"
        )
    } else {
        format!(
            "spyc: this is a copy, so this tab's program wasn't started.\n\
             The original may still run on {host}.\n\n^a R starts it.\n"
        )
    }
}

/// `project`'s tabs as the restore opens them, each by the plan its agent
/// rebuilds for it in the directory it spawns in. A tab the plan refuses stays
/// refused, its record whole. Any other tab starts fresh, with nothing resumed
/// ([`crate::agent::resume::fresh_command`]), when the session is still
/// running, or when its plan would resume into something `held`: a second
/// process in a conversation.
///
/// SPYC-TRAP(restore-skips-held-conversations): a resumed tab whose
/// conversation another spyc runs splits it silently, so the check reads the
/// plan, not the id alone: an id-less codex or zot resumes the newest.
/// `claude_home` is spyc's own, where a claude tab's conversation is looked for.
fn restore_plans(
    project: &SavedProject,
    running: bool,
    held: &Held,
    claude_home: Option<&std::path::Path>,
) -> TabPlans {
    let mut out = TabPlans::default();
    for tab in &project.tabs {
        let cwd = if tab.cwd.is_dir() {
            &tab.cwd
        } else {
            project.anchor()
        };
        let plan = crate::agent::resume::reconstruct_saved_tab(tab, cwd, claude_home);
        let refused = matches!(plan.resume, ResumeAction::Refuse { .. });
        let is_held = !running && !refused && resumes(&plan, tab) && held.holds(tab, cwd);
        if is_held {
            out.held.push(tab.claim_owner.clone());
        }
        let fresh = (running || is_held) && !refused;
        out.tabs
            .push(if fresh { fresh_tab(tab) } else { tab.clone() });
        out.plans.push(if fresh {
            crate::agent::RestorePlan {
                command: crate::agent::resume::fresh_command(tab),
                resume: ResumeAction::None,
            }
        } else {
            plan
        });
    }
    out
}

/// Whether `plan` resumes a conversation: claude's by typing `/resume`, the
/// others' by a resume its rebuilt command has that a fresh start's doesn't.
fn resumes(plan: &crate::agent::RestorePlan, tab: &SavedTab) -> bool {
    match &plan.resume {
        ResumeAction::ClaudeStdin { .. } => true,
        ResumeAction::None => plan.command != crate::agent::resume::fresh_command(tab),
        ResumeAction::Refuse { .. } => false,
    }
}

/// `tab` as a restore that starts it fresh keeps it, a copy of a running
/// session's or one whose conversation another spyc's agent is in: without
/// the conversation, tab id and claim owner that agent still has.
fn fresh_tab(tab: &SavedTab) -> SavedTab {
    SavedTab {
        agent_session_id: None,
        agent_session_name: None,
        pane_id: String::new(),
        claim_owner: String::new(),
        jar_socket: None,
        jar_process: None,
        jar_program: None,
        program_state: crate::state::sessions::SavedProgramState::Fresh,
        ..tab.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "019e8b21-9e7c-7553-a118-d1cdada725fd";

    /// #1848, the owner's rulings of 2026-12-14: a copy holds every tab whose
    /// record doesn't say spyc built its command, whatever its words, but the
    /// person's own shell, and starts every tab whose record does.
    #[test]
    fn a_copy_holds_every_tab_spyc_didnt_build_whatever_its_words() {
        let commands = [
            "claude --model opus[1m]",
            "claude",
            "claude --resume",
            "codex",
            "zsh",
            "",
            "make watch",
            "sh -c 'npm run dev'",
        ];
        for command in commands {
            assert!(
                waits_in_a_copy(&tab(command, None), None),
                "{command:?}, not built by spyc, started in a copy"
            );
            let built = SavedTab {
                built_by_spyc: true,
                ..tab(command, None)
            };
            assert!(
                !waits_in_a_copy(&built, None),
                "{command:?}, built by spyc, held back in a copy"
            );
        }
        let shell = Some("/bin/zsh");
        assert!(
            !waits_in_a_copy(&tab("zsh", None), shell),
            "the person's own shell, not built by spyc, held back in a copy"
        );
        assert!(
            waits_in_a_copy(&tab("zsh -l", None), shell),
            "the person's shell with an argument started in a copy"
        );
    }

    /// #1848: only a JSON `true` reads as built. An absent mark and every
    /// other value, a string `"true"` or a `1` among them, read as not built,
    /// and a copy holds that tab; a built tab saves its mark and an unbuilt
    /// one none.
    #[test]
    fn only_a_json_true_reads_as_built() {
        let with = |mark: Option<serde_json::Value>| {
            let mut json =
                serde_json::json!({"command": "make watch", "label": "t", "cwd": "/tmp"});
            if let Some(mark) = mark {
                json["built_by_spyc"] = mark;
            }
            serde_json::from_value::<SavedTab>(json)
        };
        let unbuilt = with(None).expect("a tab with no mark reads");
        assert!(
            waits_in_a_copy(&unbuilt, None),
            "a tab with no mark read as built"
        );
        let back = serde_json::to_value(&unbuilt).expect("a tab saves");
        assert!(
            back.get("built_by_spyc").is_none(),
            "an unbuilt tab saved a mark: {back}"
        );
        let others = [
            serde_json::json!("true"),
            serde_json::json!(1),
            serde_json::json!("1"),
            serde_json::json!(null),
            serde_json::json!(false),
            serde_json::json!({}),
            serde_json::json!([true]),
            serde_json::json!("True"),
            serde_json::json!(1.0),
            serde_json::json!("yes"),
            serde_json::json!({"built_by_spyc": true}),
        ];
        for mark in others {
            if let Ok(tab) = with(Some(mark.clone())) {
                assert!(
                    !tab.built_by_spyc && waits_in_a_copy(&tab, None),
                    "the mark {mark} read as built"
                );
            }
        }
        let built = with(Some(serde_json::json!(true))).expect("a JSON true reads");
        assert!(
            !waits_in_a_copy(&built, None),
            "a JSON true read as not built"
        );
        let back = serde_json::to_value(&built).expect("a tab saves");
        assert_eq!(
            back["built_by_spyc"],
            serde_json::json!(true),
            "a built tab lost its mark"
        );
    }

    /// #1848: a tab spyc built starts in a copy whatever its command; one it
    /// didn't starts only when its command is the person's exact shell, and
    /// never with `$SHELL` unset or empty.
    #[test]
    fn a_built_tab_or_the_exact_shell_starts_and_nothing_else() {
        let mut tab = tab("make watch", None);
        let rows = [
            ("make watch", false, Some("/bin/sh"), true),
            ("make watch", true, Some("/bin/sh"), false),
            ("sh", false, Some("/bin/sh"), false),
            ("sh", false, None, true),
            ("sh", false, Some(""), true),
            ("sh -l", false, Some("/bin/sh"), true),
            ("claude --model opus[1m]", false, Some("/bin/sh"), true),
            ("", false, Some("/bin/sh"), true),
            ("", true, None, false),
        ];
        for (command, built, shell, waits) in rows {
            tab.command = command.into();
            tab.built_by_spyc = built;
            assert_eq!(
                waits_in_a_copy(&tab, shell),
                waits,
                "{command:?}, built {built}, $SHELL {shell:?}"
            );
        }
    }

    /// #1848: a copy's unstarted tab says it is a copy, where the original
    /// may still run, and that `^a R` starts it.
    #[test]
    fn a_copys_unstarted_tab_says_where_the_original_may_run_and_how_to_start_it() {
        for agent in [false, true] {
            let said = unstarted_in_a_copy("elsewhere-1848", agent);
            let parts = [
                "this is a copy",
                "may still run on elsewhere-1848",
                "^a R starts it",
            ];
            for part in parts {
                assert!(said.contains(part), "{said:?} doesn't say {part:?}");
            }
        }
    }

    /// #1743: a session restored under the name a running session goes by
    /// takes a name of its own, and says so: two sessions never share one.
    #[test]
    fn a_restore_under_a_running_sessions_name_takes_another() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = crate::pane::jar::test_dir::TestDir::new("jrn");
        let binary = std::env::current_exe()
            .unwrap()
            .ancestors()
            .skip(1)
            .map(|d| d.join("spyc-jar"))
            .find(|j| j.is_file())
            .expect("a built spyc-jar: make test builds it");
        let place = crate::pane::jar::Place {
            binary: crate::pane::jar::warmed(binary),
            dirs: vec![dir.path().join("spyc"), dir.path().join("spyc").join("s")],
            tokens: dir.path().join("tokens"),
            hold: crate::pane::jar::place::HOLD,
            repaint_hold: std::time::Duration::from_secs(2),
        };
        let socket = crate::pane::jar::session::start(
            Some(place),
            "SAME_NAME",
            vec!["sleep".into(), "300".into()],
            dir.path(),
            (24, 80),
        )
        .expect("a session jar starts");
        crate::state::with_state_root(&tmp.path().join("state"), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.runtime.sessions_dir = Some(socket.parent().unwrap().to_path_buf());
            let mut saved = app.build_manifest();
            saved.name = "SAME_NAME".into();
            app.adopt_session(&saved);
            let name = app.state.session_name.clone().unwrap_or_default();
            assert_ne!(
                name, "SAME_NAME",
                "the restore shares a running session's name"
            );
            let flash = app.flash_text().unwrap_or_default().to_string();
            assert!(
                flash.contains("SAME_NAME") && flash.contains(&name),
                "the restore didn't say so: {flash:?}"
            );
            // The restore's own flash, once its session is restored, says the
            // rename in full too, apart from the rename's own.
            app.state.flash = None;
            app.flash_restored(
                &saved,
                &crate::state::sessions::Judged::default(),
                &RestoreOutcome::default(),
            );
            let restored = app.flash_text().unwrap_or_default().to_string();
            let note = format!("SAME_NAME is another session's; this one goes by {name}");
            assert!(
                restored.contains(&note),
                "the restore's flash doesn't say {note:?}: {restored:?}"
            );
        });
    }

    fn tab(command: &str, hint: Option<&str>) -> SavedTab {
        serde_json::from_value(serde_json::json!({
            "command": command, "label": "t", "cwd": "/tmp", "agent_kind": "codex",
            "agent_session_id": UUID, "codex_home": "/tmp/codex-home", "agent_hint": hint
        }))
        .expect("fixture")
    }

    /// A plan resumes when it adds a resume to the fresh start, even one an
    /// older save kept in its command, and a wrapper's never does.
    #[test]
    fn a_plan_resumes_when_it_adds_a_resume_to_the_fresh_start() {
        let at = std::path::Path::new("/tmp");
        for command in ["codex", &format!("codex resume {UUID}")] {
            let saved = tab(command, None);
            let plan = crate::agent::resume::reconstruct_saved_tab(&saved, at, None);
            assert!(resumes(&plan, &saved), "{command}: {}", plan.command);
        }
        let wrapper = tab("my-codex", Some("codex"));
        let plan = crate::agent::resume::reconstruct_saved_tab(&wrapper, at, None);
        assert!(!resumes(&plan, &wrapper), "{}", plan.command);
    }
}
