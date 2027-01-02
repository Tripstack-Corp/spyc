//! Rebuild safe tabs and workspace layout without losing refused saved records,
//! and drive the `/resume` keystrokes that recover a Claude conversation.

use std::collections::HashSet;

use super::navigate::SavedB;
use super::pane_starts::Record;
use super::pane_tabs::TabSlot;
use super::state::folder::NewProject;
use super::state::restore::{DeferredTab, restored_active_index};
use super::state::{Focus, ProjectId, Side, VSplit, VsplitMode};
use super::{
    App, Effect, RESTORE_BANNER_SETTLE, RESTORE_RESUME_ENTER_DELAY, RESTORE_RESUME_VERIFY_DELAY,
    RESTORE_RESUME_VERIFY_RETRIES, RESTORE_RESUME_VERIFY_TAIL,
};
use crate::pane::jar::start_mark::AskedMarks;
use crate::pane::tabs::StartEnv;
use crate::state::sessions::{Held, Manifest, SavedProgramState, SavedProject, SavedTab};

mod flash;
pub(super) mod places;
pub(super) mod plans;
pub(super) mod resumes;
pub(super) mod shell_tab;
pub(super) mod start_held;
mod take;
mod unanswered;
pub(super) mod unlearned;
pub(super) mod unsent;
pub(super) mod waiting;

use places::{At, ColumnRead};
use plans::{TabPlans, restore_plans};
use shell_tab::{
    CopyOf, copy_of, may_run_on, unstarted_agent, unstarted_in_a_copy, unstarted_unclaimed,
};
use unsent::{BackFrom, ComesBack};
use waiting::Asked;

impl App {
    /// Restore's spawn: [`Self::spawn_tab_for`], as the saved tab's
    /// agent hint, taking back its saved `pane_id` (see `TabInfo::id`) unless
    /// it is empty or a tab in any project, or a task, already holds it, in the
    /// environment `start` names (`Self::spawn_tab_for`).
    pub(super) fn open_restored_pane_tab(
        &mut self,
        cmd: &str,
        cwd: &std::path::Path,
        home: Option<&std::path::Path>,
        tab: &crate::state::sessions::SavedTab,
        start: StartEnv,
    ) -> bool {
        self.open_restored_pane_tab_as(cmd, cwd, home, tab, start, false)
    }

    /// [`Self::open_restored_pane_tab`], or, when `only_back`, the tab taken
    /// back from its jar and never started.
    fn open_restored_pane_tab_as(
        &mut self,
        cmd: &str,
        cwd: &std::path::Path,
        home: Option<&std::path::Path>,
        tab: &crate::state::sessions::SavedTab,
        start: StartEnv,
        only_back: bool,
    ) -> bool {
        let pane_id = tab.pane_id.as_str();
        // Any project's: an MCP call finds its tab by id across them all. Or a
        // task's, whose program has it.
        let taken = self.runtime.pane_id_taken(pane_id);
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
            if only_back {
                Record::TakingBack(restoring)
            } else {
                Record::Restoring(restoring)
            },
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
                    let _ = entry.pane.send_ahead(format!("/resume {sid}").as_bytes());
                    entry.info.pending_resume_send = Some(PendingResumeSend::Enter {
                        sid,
                        after: now + RESTORE_RESUME_ENTER_DELAY,
                    });
                }
                Some(PendingResumeSend::Enter { sid, after }) if now >= after => {
                    let _ = entry.pane.send_ahead(b"\r");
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
                        let _ = entry.pane.send_ahead(b"\r");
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
            let resuming = entry.info.pending_resume_send.is_some();
            entry.pane.set_resuming(resuming);
        }
    }

    fn spawn_restored_tab(
        &mut self,
        command: &str,
        cwd: &std::path::Path,
        tab: &crate::state::sessions::SavedTab,
        copy_of: Option<&CopyOf>,
    ) -> bool {
        // A tab a copy left unstarted stays so at every later restore of the
        // copy's record, whichever path brings it back (#1848).
        let shell = shell_tab::login_shell();
        let here = shell.as_deref().unwrap_or_default();
        // Held as the copy would start it, fresh, so `^a R` sends the prompt
        // and continues no conversation.
        if let Some(copy) = copy_of.filter(|copy| {
            tab.copy_of.is_none()
                && (copy.holds_an_agent(tab, shell.as_deref())
                    || copy.holds_beside_the_original(tab))
        }) {
            let why = if copy.unclaimed {
                unstarted_unclaimed(&copy.host, tab)
            } else {
                unstarted_agent(&copy.host, tab)
            };
            return self.open_unstarted_tab(tab, command, cwd, Some(&copy.host), &why);
        }
        let start = match (tab.copy_of.as_deref(), copy_of) {
            (Some(host), _) => Err(host),
            (None, Some(copy)) if copy.holds(tab, shell.as_deref()) => Err(copy.host.as_str()),
            // What a copy of a session saved elsewhere starts by itself is
            // found here, never on the PATH its project saved, and runs
            // through this machine's `$SHELL` in this machine's environment
            // (#1848).
            (None, Some(copy)) if copy.elsewhere => {
                shell_tab::started_here(command, tab, shell.as_deref())
                    .map(|command| (command, StartEnv::Here(here.to_owned())))
                    .ok_or(copy.host.as_str())
            }
            (None, _) => Ok((command.to_owned(), StartEnv::Project)),
        };
        let (command, start) = match start {
            Ok(start) => start,
            Err(host) => {
                // Only a copy made without a claim keeps what the original ran.
                let unclaimed = copy_of.is_some_and(|copy| copy.unclaimed) || may_run_on(tab);
                let why = if unclaimed {
                    unstarted_unclaimed(host, tab)
                } else {
                    unstarted_in_a_copy(host, tab)
                };
                return self.open_unstarted_tab(tab, &tab.command, cwd, Some(host), &why);
            }
        };
        self.open_restored_pane_tab(&command, cwd, codex_home_of(tab), tab, start)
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

    /// Restore every project in `manifest`: the one the user was in into this
    /// spyc's active project, and each of the others beside it, out of view,
    /// in the order the file saved them.
    ///
    /// The restore adopts the file (its id and name, so later saves overwrite
    /// it) only when this spyc carries everything in it: every project opened,
    /// every jar answered, and no other spyc still writing it or taking it
    /// ([`Manifest::taken`]).
    /// Otherwise it is a copy, and the file keeps what the restore didn't
    /// open, without the jars' tabs it did, once this spyc's own file has them
    /// ([`Self::save_and_settle_claim`]). What another live spyc owns, which a
    /// handover gave it before this session's spyc died, is left out of the
    /// restore and of the file it adopts ([`Manifest::without_jars`]). A copy
    /// of a session another spyc has also
    /// leaves that spyc's agents alone: their
    /// conversations, tab ids and scope claims stay with it, and the copy's
    /// agents start fresh (one whose command gives it a prompt, or goes to a
    /// session by name, it holds: [`CopyOf::holds_an_agent`]). So does any tab that would resume into a
    /// conversation another running spyc is in, whichever file saved it
    /// ([`restore_plans`]): a copy leaves its file's pid behind, and restoring
    /// that file again would resume the conversations the copy runs. A copy,
    /// of either kind, starts no tab's own program, which may still run in
    /// the original ([`CopyOf::holds`], #1997).
    ///
    /// Its jars are asked here, on the caller's thread; the `-r` picker and a
    /// take-over ask them off the loop, through [`Self::restore_session_judged`].
    pub fn restore_session(&mut self, manifest: &Manifest) -> Vec<Effect> {
        let marks = self.mark_the_jars_of(manifest);
        let judged = manifest.judge();
        self.restore_session_judged(manifest, &judged, &HashSet::new(), marks)
    }

    /// [`Self::restore_session`], with what `manifest`'s jars said, and the
    /// jars a picker found there before its pick asked again, `asked_first`
    /// ([`flash::ended_since_asked`]), and the marks made before they were
    /// asked, which go once it is made but for the jars it took or kept. Made
    /// here unless a disk one of its folders is on doesn't answer
    /// ([`waiting`]).
    pub(super) fn restore_session_judged(
        &mut self,
        manifest: &Manifest,
        judged: &crate::state::sessions::Judged,
        asked_first: &HashSet<std::path::PathBuf>,
        marks: AskedMarks,
    ) -> Vec<Effect> {
        self.restore_once_looked(Asked {
            manifest: manifest.clone(),
            judged: judged.clone(),
            found: asked_first.clone(),
            marks,
            named: None,
        })
    }

    /// The restore `asked` for, what its disks said in `runtime.disks.restores`.
    fn restore_looked(&mut self, asked: Asked) -> Vec<Effect> {
        let Asked {
            manifest,
            judged,
            found,
            marks,
            named: _,
        } = asked;
        let (manifest, judged) = (&manifest, &judged);
        // A test holds a restore here, its session read, while another spyc
        // restores the same session (#1882).
        crate::pause::at("restore.read");
        // What the picker found there counts whatever the claim finds since
        // (#2380): what running spycs have by then replaces the verdict's
        // `held`, and a record saved last names the older one's jars too.
        let found = &found | &judged.asked(manifest);
        let claimed = match take::claimed(manifest, judged) {
            Ok(claimed) => claimed,
            Err(saved_last) => {
                drop(marks);
                return self.restore_saved_since(*saved_last, found);
            }
        };
        let judged = &claimed.judged;
        // A session saved elsewhere comes back as a copy, as a running one's
        // does: the other spyc's file and tab ids stay its own (#1848). So
        // does a session a handover gives to its own jar's spyc, which takes
        // none of its jars (#2037), and one another spyc claimed first (#1882).
        let running = manifest.saved_elsewhere() || judged.taken.is_some();
        // A jar gone since it was asked isn't kept, and the restore names its
        // program as ended (#2380).
        let (judged, ended) = flash::ended_since_asked(manifest, judged, &found);
        let judged = &judged;
        // What a running spyc's session names and that spyc holds, which a
        // handover gave it before this session's spyc died, stays its own;
        // a jar that didn't answer is left alone, never taken as no one's or
        // started again, and its tab stays in the file, which the restore
        // then doesn't adopt, for a later one to try (#2037). This spyc holds
        // it for that restore and keeps its tab saved, unopened (#2239, #2325).
        let read = manifest;
        let manifest = &self.kept_for_a_later_restore(manifest, judged);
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
            .find(|p| self.runtime.disks.restores.places.has_a_place(p))
        else {
            self.state.flash_error(format!(
                "session folder gone: {}",
                active.anchor().display()
            ));
            return Vec::new();
        };
        let copy_of = copy_of(manifest, judged.taken);
        self.leave_what_is_an_originals(read, judged.taken);
        let from = BackFrom::of(manifest, copy_of.as_ref(), self.runtime.handed_save);
        let held = Held::by_running(&crate::state::sessions::load_manifests());
        let TabPlans {
            tabs: saved_tabs,
            plans,
            held: held_here,
        } = self.plans_of(project, from, &held);
        // A wholly refused tab set leaves the current session intact. Mixed
        // sessions proceed, without ever spawning a refused command.
        if let Some(reason) = self.all_unopened(&saved_tabs, &plans, from) {
            self.state.flash_error(format!(
                "session restore refused for all {} tabs: {reason}",
                plans.len()
            ));
            return Vec::new();
        }
        let Some(effects) = self.restore_column_a(project, true) else {
            return Vec::new();
        };
        self.state.restore_agent_hud_said(&manifest.projects);
        self.restore_project(project, &saved_tabs, plans, from);
        let mut others = self.restore_other_projects(manifest, project, from, &held);
        others.held.extend(held_here);
        others.taken_by.clone_from(&claimed.by);
        others.ended = ended;
        if !running {
            others.left_with = take::left_with(read, &judged.held);
        }
        let adopt = !running && others.unopened.is_empty() && judged.unanswered.is_empty();
        if adopt {
            // Read before any save rewrites the file.
            others.saved_for_2x = crate::state::sessions::saved_for_2x(manifest.id);
            self.adopt_session(manifest);
        }
        // A running session's captures and tasks are its spyc's.
        if !running {
            self.restore_tasks(&manifest.tasks);
            self.keep_tasks_and_closed_projects(read, &judged.unanswered);
        }
        // Restore the scope-coordination registry, once every project's tabs
        // are back — independent of tab-restore success. A claim whose owning
        // tab failed to respawn (or whose save predates `claim_owner`) just
        // shows up "orphaned" on the registry / orchestration screen, still
        // informative and releasable rather than silently lost. A running
        // session's claims belong to its live agents, so a copy leaves them,
        // and a restore leaves those of each tab it starts fresh because
        // another spyc's agent is in its conversation.
        if !running {
            let ids = manifest.scope_claims.iter().map(|claim| claim.id);
            let given = &mut self.state.claim_ids_given;
            *given = ids.fold(*given, u64::max);
            self.state.scope_registry = manifest
                .scope_claims
                .iter()
                .filter(|claim| claim.owner.is_empty() || !others.held.contains(&claim.owner))
                .cloned()
                .collect();
        }
        self.record_open_roots();
        // Saved before it says what it kept (#2340).
        self.save_and_settle_claim(claimed.claim, (read, &judged.held), adopt);
        self.settle_the_marks(marks, running);
        self.flash_restored(manifest, judged, &others);
        effects
    }

    /// Bring the active project back as `project` saved it: its settings, its
    /// tabs, any it can't open, or whose jar it keeps for a later restore,
    /// kept saved, unopened, and its split. A copy starts no tab's own program
    /// ([`CopyOf::holds`]).
    fn restore_project(
        &mut self,
        project: &SavedProject,
        saved_tabs: &[SavedTab],
        plans: Vec<crate::agent::RestorePlan>,
        from: BackFrom<'_>,
    ) {
        let copy_of = from.copy();
        self.restore_project_settings(project, copy_of);
        // The vertical split (shape + previewed file), which a project can have
        // without a bottom pane. First, so each tab starts, or is taken back,
        // at the size it leaves the pane.
        if let Some(sv) = &project.vsplit {
            self.restore_vsplit(sv, project.pane_focused);
        }
        if !saved_tabs.is_empty() {
            self.runtime.project_mut().pane_tabs = None;
            let mut restored = Vec::new();
            for (index, (tab, plan)) in saved_tabs.iter().zip(plans).enumerate() {
                // A copy keeps no jar of the original's, a silent one neither.
                let saved = project.tabs.get(index).filter(|_| copy_of.is_none());
                if let Some(kept) = saved.filter(|t| self.keeps_for_a_later_restore(t)) {
                    self.keep_unopened_for_a_later_restore(index, kept);
                    continue;
                }
                let anchor = project.anchor();
                self.restore_tab(index, tab, plan, anchor, from, &mut restored);
            }
            if copy_of.is_some_and(|copy| copy.elsewhere) {
                self.keep_the_saved_env_for_held_tabs(project);
            }
            if let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() {
                tabs.switch_to(restored_active_index(&restored, project.active_tab));
            }
            let want_pane = project.pane_focused && !restored.is_empty();
            self.state.set_focus_pane_or_list(want_pane);
        }
    }

    /// Open each project of `manifest` but `active`, the one restored into the
    /// project in view, beside it and out of view, then put every project in
    /// the order the file saved them.
    fn restore_other_projects(
        &mut self,
        manifest: &Manifest,
        active: &SavedProject,
        from: BackFrom<'_>,
        held: &Held,
    ) -> RestoreOutcome {
        let mut order = Vec::new();
        let mut others = RestoreOutcome::default();
        for saved in &manifest.projects {
            if std::ptr::eq(saved, active) {
                order.push(self.state.active);
            } else if let Some(opened) = self.restore_out_of_view(saved, from, held) {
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
    /// each (`App::project_at_saved`). Its tabs come back from what `from` says.
    fn restore_out_of_view(
        &mut self,
        saved: &SavedProject,
        from: BackFrom<'_>,
        held: &Held,
    ) -> Option<OutOfView> {
        if self.project_at_saved(saved).is_some() {
            return None;
        }
        let reader = self.state.reader();
        let places = &mut self.runtime.disks.restores.places;
        let new = places.take_project(saved, &reader)?;
        Some(self.restore_read_as(new, saved, from, held))
    }

    /// [`restore_plans`] for `project`, by what its disk said.
    fn plans_of(&self, project: &SavedProject, from: BackFrom<'_>, held: &Held) -> TabPlans {
        let home = self.own_claude_home();
        let places = &self.runtime.disks.restores.places;
        restore_plans(project, from, held, home.as_deref(), places)
    }

    /// [`Self::restore_out_of_view`], for a project another spyc handed over.
    pub(super) fn restore_handed_over(
        &mut self,
        saved: &SavedProject,
        held: &Held,
    ) -> Option<OutOfView> {
        let opened = self.restore_out_of_view(saved, BackFrom::Handover, held)?;
        self.note_real_dirs(|dir| {
            let theirs = dir == saved.anchor() || dir == saved.start_dir;
            theirs.then(|| crate::fs::real_path(dir).ok()).flatten()
        });
        Some(opened)
    }

    /// [`Self::restore_out_of_view`], for a project that isn't open and that a
    /// worker has read.
    pub(super) fn restore_read(
        &mut self,
        new: NewProject,
        saved: &SavedProject,
        held: &Held,
    ) -> OutOfView {
        self.restore_read_as(new, saved, BackFrom::Save, held)
    }

    fn restore_read_as(
        &mut self,
        new: NewProject,
        saved: &SavedProject,
        from: BackFrom<'_>,
        held: &Held,
    ) -> OutOfView {
        let (id, config_problem) = self.add_project(new);
        let tabs = self.plans_of(saved, from, held);
        let column_problem = self.in_project(id, |app| {
            let landed = app.restore_column_a(saved, false).is_some();
            app.reconcile_harpoon();
            app.restore_project(saved, &tabs.tabs, tabs.plans, from);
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
        OutOfView {
            id,
            problem: config_problem.or(column_problem),
            held: tabs.held,
        }
    }

    /// Bring `saved`'s tabs, which another spyc handed over, into the project
    /// in view, after its own, as a restore opens them: a tab whose jar runs is
    /// taken back, and one that can't open is kept saved, unopened. The labels
    /// of those that opened and of those that didn't. Each that opens is
    /// appended and made active, as a new tab is.
    pub(super) fn restore_tabs_here(
        &mut self,
        saved: &SavedProject,
        held: &Held,
    ) -> (Vec<String>, Vec<String>) {
        let from = BackFrom::Handover;
        let plans = self.plans_of(saved, from, held);
        let first = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .map_or(0, crate::pane::PaneTabs::len)
            + self.state.active_project().deferred_tabs.len();
        let mut restored = Vec::new();
        for (i, (tab, plan)) in plans.tabs.iter().zip(plans.plans).enumerate() {
            self.restore_tab(first + i, tab, plan, saved.anchor(), from, &mut restored);
        }
        let (opened, unopened): (Vec<_>, Vec<_>) = plans
            .tabs
            .iter()
            .enumerate()
            .partition(|(i, _)| restored.contains(&(first + i)));
        let label =
            |(_, t): (usize, &SavedTab)| crate::pane::tabs::restored_label(&t.label, &t.command);
        (
            opened.into_iter().map(label).collect(),
            unopened.into_iter().map(label).collect(),
        )
    }

    /// Land column `a` where the project left it: its own directory, else the
    /// project's anchor, which is all a version 1 file saved, else its start
    /// directory ([`landings`]). The first that is a directory, or a place
    /// inside an archive, wins, and the start directory (the `` ` `` target)
    /// comes back with it. `None`, flashed, when none is left. On a disk that
    /// hasn't answered it is left unread ([`Self::restore_unread`]).
    ///
    /// Inside an archive, the project in view gets back the effect that mounts
    /// it. `Effect::ChangeDir` acts on the project in view, so one restored out
    /// of view lands beside the container instead, cursor on it: one `Enter`
    /// from where it was.
    fn restore_column_a(&mut self, project: &SavedProject, in_view: bool) -> Option<Vec<Effect>> {
        let anchor = project.anchor();
        let reader = self.state.reader();
        let places = &mut self.runtime.disks.restores.places;
        let start_dir = if places.at(&project.start_dir).may_be_a_folder() {
            project.start_dir.clone()
        } else {
            anchor.to_path_buf()
        };
        let user = !self.state.in_background;
        let failure = match places.take_column(project, &reader) {
            ColumnRead::Folder(read) => match self.state.land_read(Side::Left, read, user) {
                Ok(()) => {
                    self.state.set_start_dir(&start_dir);
                    let left = project.left_cwd.as_deref();
                    let left = left.map(|dir| self.runtime.disks.restores.places.canonical(dir));
                    let at = &self.state.col(Side::Left).listing.dir;
                    let saved = project.left_column.as_ref();
                    if let Some(saved) = saved.filter(|_| left.as_ref() == Some(at)) {
                        self.state.restore_column(Side::Left, saved);
                    }
                    return Some(Vec::new());
                }
                Err(e) => Some(format!("session chdir: {e:#}")),
            },
            // The user quit while browsing an archive. It isn't a directory
            // and never was — the effect screen mounts it and lands the
            // column back where they left off. The rest of the restore
            // carries on meanwhile.
            ColumnRead::InArchive {
                at,
                archive,
                beside,
            } => {
                self.state.set_start_dir(&start_dir);
                if in_view {
                    return Some(vec![Effect::ChangeDir {
                        path: at,
                        focus: None,
                        on_ok: None,
                        err_prefix: "couldn't go to the session's folder",
                    }]);
                }
                if let Some(beside) = beside
                    && self.state.land_read(Side::Left, beside, user).is_ok()
                {
                    self.state.focus_on_path(&archive);
                    return Some(Vec::new());
                }
                None
            }
            ColumnRead::NoAnswer => {
                self.restore_unread(project, &start_dir);
                return Some(Vec::new());
            }
            ColumnRead::Nowhere(why) => why,
        };
        self.state.flash_error(
            failure.unwrap_or_else(|| format!("session folder gone: {}", anchor.display())),
        );
        None
    }

    /// Bring one saved tab back as [`Self::comes_back`] says, or keep it
    /// saved, unopened, when that says so or the spawn fails. In a copy, a tab
    /// it holds ([`CopyOf::holds`]) opens on a stand-in instead, as one an
    /// earlier copy left unstarted (`SavedTab::copy_of`) does in any restore.
    fn restore_tab(
        &mut self,
        index: usize,
        tab: &SavedTab,
        plan: crate::agent::RestorePlan,
        anchor: &std::path::Path,
        from: BackFrom<'_>,
        restored: &mut Vec<usize>,
    ) {
        let far = tab.remote.is_some();
        let places = &self.runtime.disks.restores.places;
        let unanswered = places.keeps_back(tab, anchor);
        let there = unanswered || matches!(places.at(&tab.cwd), At::Folder(_));
        let back = if unanswered {
            self.comes_back_unanswered(tab, from)
        } else {
            self.comes_back(tab, &plan, from)
        };
        if let ComesBack::Unopened(reason) = back {
            self.state
                .active_project_mut()
                .deferred_tabs
                .push(DeferredTab {
                    saved_index: index,
                    tab: tab.clone(),
                    reason,
                });
            return;
        }
        let cwd = if there { &tab.cwd } else { anchor };
        let unlearned = matches!(back, ComesBack::ByItsPlan)
            && tab.copy_of.is_none()
            && matches!(plan.resume, crate::agent::ResumeAction::Unlearned);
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
        let spawned = match back {
            _ if far => {
                let copy = from.copy().map(|copy| copy.host.as_str());
                self.restore_far_tab(tab, copy, from.why_there(tab))
            }
            ComesBack::FromItsJar => self.take_back_restored_tab(&plan.command, cwd, tab),
            ComesBack::Unstarted => self.open_unstarted_for_its_prompt(tab, &plan, cwd),
            ComesBack::Ended => self.open_ended(tab, cwd, from),
            ComesBack::ByItsPlan if from.starts_nothing(tab) => {
                self.take_back_restored_tab(&plan.command, cwd, tab)
            }
            _ => self.spawn_restored_tab(&plan.command, cwd, tab, from.copy()),
        };
        if spawned
            && let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut()
            && let Some(entry) = tabs.tabs_mut().last_mut()
        {
            restored.push(index);
            // Label the tab we just pushed from ITS saved entry.
            // Setting labels inline (rather than zipping tabs ↔
            // session.tabs after the loop) keeps them aligned even
            // when an earlier tab's spawn failed and the two vectors
            // diverge. Defensive: `restored_label` heals older
            // session files, saved with an exit mark or a setting in it.
            entry
                .info
                .relabel(&crate::pane::tabs::restored_label(&tab.label, &tab.command));
            // Re-bind this respawned tab to its pre-restore scope-claim owner
            // key (empty on an older save, or a tab that never had one) — leave
            // the fresh one `TabInfo::new` just assigned rather than overwrite
            // with an empty string.
            if !tab.claim_owner.is_empty() {
                entry.info.claim_owner.clone_from(&tab.claim_owner);
            }
            entry.info.claude_home.clone_from(&tab.claude_home);
            entry.info.built_by_spyc = tab.built_by_spyc;
            entry.info.left_if_ended = from.leaves_ended(tab);
            entry.info.end_was_saved = tab.program_state == SavedProgramState::Ended
                && matches!(back, ComesBack::Ended | ComesBack::FromItsJar);
            entry.info.carried_live.clone_from(&tab.live);
            // Any other save may be older than the prompt's mode.
            entry.info.carried_vim = tab.vim.filter(|_| matches!(from, BackFrom::Handover));
            (entry.info.carried_session).clone_from(&tab.agent_session_id);
            if let crate::agent::ResumeAction::ClaudeStdin { session_id } = plan.resume
                && !far
            {
                // Pin the exact session this pane is resuming so the next
                // save persists it directly, never re-deriving it from the
                // spawn-proximity heuristic that crosses panes restored
                // together (they all spawn within the same second).
                entry.info.live_session_id = Some(session_id.clone());
                // An agent taken back from its jar, or left in one another
                // spyc owns, is still in its conversation: typing `/resume`
                // into it would queue a prompt. One that came back ended has
                // no agent to type to.
                if !entry.pane.adopted() && !entry.pane.detached() && !entry.info.came_back_ended {
                    entry.info.pending_resume_send =
                        Some(crate::pane::tabs::PendingResumeSend::Text {
                            sid: session_id,
                            after: std::time::Instant::now() + RESTORE_BANNER_SETTLE,
                        });
                }
            }
        } else {
            let reason = self.state.flash.as_ref().map_or_else(
                || "the tab couldn't start".into(),
                |flash| flash.text.clone(),
            );
            self.state
                .active_project_mut()
                .deferred_tabs
                .push(DeferredTab {
                    saved_index: index,
                    tab: tab.clone(),
                    reason,
                });
            return;
        }
        if unlearned {
            self.starts_unlearned(tab);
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
        // subsequent saves/autosaves, rather than forking a new file.
        self.state.session_id = Some(manifest.id);
        // The file's closed projects are this spyc's to reopen and save now.
        self.state.adopt_closed(&manifest.closed_projects);
        self.keep_the_unopened_of(&manifest.closed_projects);
    }

    /// The restored project's own settings apart from its tabs and split.
    fn restore_project_settings(&mut self, project: &SavedProject, copy_of: Option<&CopyOf>) {
        self.state.keeps_session = true;
        // What this run has said holds over what the project saved.
        let hud = self.state.agent_hud_said.or(project.agent_hud);
        let places = &self.runtime.disks.restores.places;
        let home = project.home.clone();
        let home = home.filter(|home| places.at(home).may_be_a_folder());
        let restored = self.state.active_project_mut();
        restored.deferred_tabs.clear();
        restored.home = home;
        restored.remote_hosts.clone_from(&project.remote_hosts);
        restored.pane.pane_height_pct = project.pane_height_pct;
        // Before its tabs start, so they get them. A copy of a session saved
        // elsewhere has this machine's environment, which no `:setenv` here
        // has added to yet: only its held tabs keep what was saved (#1848).
        restored.env = if copy_of.is_some_and(|copy| copy.elsewhere) {
            crate::envset::ProjectEnv::default()
        } else {
            crate::envset::ProjectEnv::restored(&project.env)
        };
        if hud.is_some() {
            restored.pane.agent_hud.choice = hud;
        }
    }

    /// Restore a saved vertical split: reopen the second commander at its saved
    /// cwd or re-load the preview file, then apply the saved shape. Split out
    /// of `restore_project` so it's unit-testable without the rest of a
    /// session.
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
        // A folder that has gone leaves no split. A column browsing a container
        // had a cwd that was never one: it lands beside the container, with the
        // cursor on it, one `Enter` from where it was. (Column `a` mounts it
        // again instead: `Effect::ChangeDir` acts on the focused column.)
        let shape = VSplit {
            width_pct,
            mode,
            focus,
        };
        if let Some(right_cwd) = sv.right_cwd.clone() {
            self.reopen_b(SavedB {
                dir: right_cwd,
                column: sv.right_column.clone(),
                shape,
            });
            self.state.active_project_mut().focus = if pane_focused {
                Focus::Pane
            } else {
                Focus::FileList
            };
        } else {
            // Its file is read behind it, and it closes again if that fails.
            if let Some(path) = &sv.preview_path {
                self.restore_preview(path, shape);
            }
        }
    }
}

/// What restoring a manifest came to: the labels of the projects that didn't
/// open, each config problem of those that did, and, in every project, the
/// claim owners of the tabs that started fresh because another spyc's agent
/// is in their conversations ([`TabPlans::held`]), one entry per tab; and
/// the words naming the spyc that claimed the session first (#1882).
#[derive(Default)]
struct RestoreOutcome {
    unopened: Vec<String>,
    problems: Vec<String>,
    held: Vec<String>,
    /// The version of the adopted file, when spyc 2.x restores it
    /// (`sessions::saved_for_2x`): this spyc's next save rewrites it.
    saved_for_2x: Option<u32>,
    taken_by: Option<String>,
    /// The tabs and tasks whose jars didn't answer when asked and have gone
    /// since, as named ([`flash::ended_since_asked`]).
    ended: Vec<String>,
    /// What was left to the running spycs that have it ([`take::left_with`]).
    left_with: Option<String>,
}

/// A project [`App::restore_out_of_view`] opened: its id, what went wrong
/// opening it, if anything, and its [`TabPlans::held`].
pub(super) struct OutOfView {
    pub(super) id: ProjectId,
    pub(super) problem: Option<String>,
    pub(super) held: Vec<String>,
}

/// The home a codex tab's start is given: its record's.
fn codex_home_of(tab: &SavedTab) -> Option<&std::path::Path> {
    (tab.effective_kind() == crate::state::sessions::AgentKind::Codex)
        .then_some(tab.codex_home.as_deref())
        .flatten()
}

/// Where column `a` may land, in order: its own directory, the project's
/// anchor, its start directory.
pub(super) fn landings(project: &SavedProject) -> impl Iterator<Item = &std::path::Path> {
    project
        .left_cwd
        .as_deref()
        .into_iter()
        .chain([project.anchor(), project.start_dir.as_path()])
}

/// Where a project opened out of view may open, in order: its start
/// directory, its anchor, column `a`'s.
fn openings(project: &SavedProject) -> impl Iterator<Item = &std::path::Path> {
    [project.start_dir.as_path(), project.anchor()]
        .into_iter()
        .chain(project.left_cwd.as_deref())
}

/// The first of a project's [`openings`] that is still a directory. Blocks for
/// as long as the disk takes.
pub(super) fn opens_at(project: &SavedProject) -> Option<&std::path::Path> {
    openings(project).find(|dir| crate::fs::folder_is_there(dir))
}

/// A saved project's name for the user: its label, else its anchor.
pub(super) fn saved_label(project: &SavedProject) -> String {
    if project.label.is_empty() {
        project.anchor().display().to_string()
    } else {
        project.label.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_tab::waits_in_a_copy;

    pub(super) const UUID: &str = "019e8b21-9e7c-7553-a118-d1cdada725fd";

    /// #1848: a copy holds every tab whose record doesn't say spyc built its
    /// command, whatever its words, but the person's own shell, and starts
    /// every tab whose record does.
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
        use crate::state::sessions::AgentKind::{Claude, Codex, Zot};
        let id = "0195c0de-0000-7000-8000-000000000000";
        let goes_on = "continues a conversation";
        let may = "may continue a conversation";
        let afresh = "starts it in a new conversation";
        let rows = [
            ("make watch".into(), None, "starts it."),
            ("claude".into(), Some(Claude), afresh),
            ("claude --model opus".into(), Some(Claude), afresh),
            (
                "claude 'fix the tests'".into(),
                Some(Claude),
                "starts it fresh and sends any prompt again",
            ),
            (format!("claude --resume {id}"), Some(Claude), goes_on),
            ("claude --continue".into(), Some(Claude), goes_on),
            (format!("claude attach {id}"), Some(Claude), may),
            ("codex".into(), Some(Codex), afresh),
            (format!("codex resume {id}"), Some(Codex), goes_on),
            ("zot --session /tmp/s".into(), Some(Zot), goes_on),
        ];
        for (command, kind, does) in rows {
            let mut held = tab(&command, None);
            held.agent_kind = kind.unwrap_or_default();
            if kind.is_none() {
                (held.agent_session_id, held.codex_home) = (None, None);
            }
            let said = unstarted_in_a_copy("elsewhere-1848", &held);
            // As a screen's lines read on.
            let said = said.replace('\n', " ");
            let parts = [
                "this is a copy",
                "may still run on elsewhere-1848",
                &format!("^a R {does}"),
            ];
            for part in parts {
                assert!(
                    said.contains(part),
                    "{command}: {said:?} doesn't say {part:?}"
                );
            }
            for other in [goes_on, may] {
                assert_eq!(said.contains(other), does == other, "{command}: {said:?}");
            }
        }
        let mut wrapper = tab("./run-claude", None);
        wrapper.agent_hint = Some(Claude);
        let said = unstarted_in_a_copy("elsewhere-1848", &wrapper).replace('\n', " ");
        assert!(said.contains(may), "a wrapper's: {said:?}");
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
            let note = format!("SAME_NAME is in use; this session is {name}");
            assert!(
                restored.contains(&note),
                "the restore's flash doesn't say {note:?}: {restored:?}"
            );
        });
    }

    pub(super) fn tab(command: &str, hint: Option<&str>) -> SavedTab {
        serde_json::from_value(serde_json::json!({
            "command": command, "label": "t", "cwd": "/tmp", "agent_kind": "codex",
            "agent_session_id": UUID, "codex_home": "/tmp/codex-home", "agent_hint": hint
        }))
        .expect("fixture")
    }
}
