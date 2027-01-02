//! The single-key confirm prompts' handlers (remove, graveyard purge-all,
//! closing or restarting a tab, closing a project, the consents, …), the
//! table that dispatches to them, and `undo_last_remove`.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::app::graveyard_ops::GraveyardOp;
use crate::app::{App, Effect, Mode, Prompt, PromptKind};

/// How a single-key confirm takes its answer.
type Answer = fn(&mut App, KeyEvent) -> Vec<Effect>;

impl App {
    /// The answer to a single-key confirm, when the open prompt is one: each
    /// answers on its first key, so none reaches a line editor. `None` for
    /// any other prompt.
    pub(super) fn handle_confirm_key(&mut self, key: KeyEvent) -> Option<Vec<Effect>> {
        let Mode::Prompting(prompt) = &self.state.mode else {
            return None;
        };
        let answer = Self::confirm_answer(&prompt.kind)?;
        // The hook consent hands any key but its letters on to what has
        // focus (#326), so it gets the key as typed and reads its letters
        // through `unchorded` itself. A key that is a no to replacing files
        // goes on too (`file_ops::still`).
        let passes_on = matches!(prompt.kind, PromptKind::HookConsent { .. });
        let replaces = matches!(prompt.kind, PromptKind::ReplaceConfirm(..));
        // A repeat is of a key pressed before it, the last question's answer too.
        // The question about replacing files takes one that is a no.
        let repeats = key.kind == KeyEventKind::Repeat && !replaces;
        let as_typed = passes_on || replaces;
        let (handled, before) = (self.runtime.inputs_handled, self.view.last_keys.before);
        let keymap = &self.state.active_project().user_keymap;
        if repeats || !prompt.answered_by.takes(&key, handled, before, keymap) {
            if passes_on {
                return Some(
                    self.pass_under_the_question(|app| app.dispatch_key(key).unwrap_or_default()),
                );
            }
            self.say_a_key_was_left_out(key);
            // `dropped` in tests/handover_faults/closed_pane.rs counts this
            // exact line.
            crate::spyc_debug!("question: key dropped: read before it was drawn");
            return Some(Vec::new());
        }
        Some(answer(self, if as_typed { key } else { unchorded(key) }))
    }

    /// A click on a confirm prompt's answer: the key it stands for, typed, so
    /// the prompt takes it as it takes the key. A question that waits for still hands
    /// (`file_ops::still`) doesn't count it as a key that was typed.
    pub(in crate::app) fn answer_by_click(&mut self, code: KeyCode) -> Vec<Effect> {
        let typed = self.view.last_keys;
        // No key is down: neither an earlier answer's nor the one this stands for.
        self.view.held_answer = None;
        let effects = self.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        self.view.held_answer = None;
        let effects = effects.unwrap_or_else(|e| {
            self.state.flash_error(format!("{e:#}"));
            Vec::new()
        });
        self.view.last_keys = typed;
        effects
    }

    /// What was typed or pasted before the question up now was drawn goes to
    /// what has focus, by `dispatch`, and the question stays, unless that put
    /// up a prompt of its own.
    fn pass_under_the_question(
        &mut self,
        dispatch: impl FnOnce(&mut Self) -> Vec<Effect>,
    ) -> Vec<Effect> {
        let question = std::mem::replace(&mut self.state.mode, Mode::Normal);
        let effects = dispatch(self);
        if matches!(self.state.mode, Mode::Normal) {
            self.state.mode = question;
        }
        effects
    }

    /// A paste at the question whether to connect an agent is no answer,
    /// whatever it says: it does as a key that is none does, and goes on whole
    /// to where it was meant for.
    pub(super) fn paste_at_the_consent(&mut self, text: String) -> Vec<Effect> {
        let Mode::Prompting(Prompt {
            kind: PromptKind::HookConsent { agent },
            answered_by,
            ..
        }) = &self.state.mode
        else {
            return Vec::new();
        };
        let agent = *agent;
        if !answered_by.takes_input(self.runtime.inputs_handled) {
            return self.pass_under_the_question(|app| app.dispatch_paste(text));
        }
        self.state.mode = Mode::Normal;
        self.put_off_consent(agent);
        self.dispatch_paste(text)
    }

    /// Whether `kind` is a single-key confirm, whose drawn `y` and `n` a
    /// click answers as the keys do.
    pub(in crate::app) const fn answers_on_one_key(kind: &PromptKind) -> bool {
        Self::confirm_answer(kind).is_some()
    }

    /// What answers a single-key confirm `kind`; `None` for any other
    /// prompt. Every kind is named, so a new one is placed here.
    const fn confirm_answer(kind: &PromptKind) -> Option<Answer> {
        let answer: Answer = match kind {
            PromptKind::RemoveConfirm => Self::handle_remove_confirm_key,
            PromptKind::GraveyardPurgeAllConfirm(_) => Self::handle_graveyard_purge_all_confirm,
            PromptKind::BoardClearConfirm(_) => Self::handle_board_clear_confirm_key,
            PromptKind::BoardTakeOffConfirm(_) => Self::handle_board_take_off_key,
            PromptKind::DropClaims(_) => Self::handle_drop_claims_key,
            PromptKind::HookConsent { .. } => Self::handle_hook_consent_key,
            PromptKind::SkillUpdate { .. } => Self::handle_skill_update_key,
            PromptKind::ProjectTabsConsent { .. } => Self::handle_project_tabs_consent_key,
            PromptKind::ClosePane => Self::handle_close_pane_confirm_key,
            PromptKind::QuitConfirm => Self::handle_quit_confirm_key,
            PromptKind::LeaveConfirm(_) => Self::handle_leave_confirm_key,
            PromptKind::CloseProject(_) => Self::handle_close_project_confirm_key,
            PromptKind::RestartPane => Self::handle_restart_pane_confirm_key,
            PromptKind::ArchiveWriteConfirm { .. } => Self::handle_archive_write_confirm_key,
            PromptKind::ArchiveMountConfirm { .. } => Self::handle_archive_mount_confirm_key,
            PromptKind::LuaRunaway => Self::handle_lua_runaway_confirm_key,
            PromptKind::OlderUpgrade => Self::handle_older_upgrade_key,
            PromptKind::TakeSession => Self::handle_take_session_key,
            PromptKind::DisconnectHost(_) => Self::handle_disconnect_host_key,
            PromptKind::StartHeld { .. } => Self::handle_start_held_key,
            PromptKind::OrphanJars { .. } => Self::handle_orphan_jars_key,
            PromptKind::OrphanJarsDiscard { .. } => Self::handle_orphan_jars_discard_key,
            PromptKind::PipeConfirm { .. } => Self::handle_pipe_confirm_key,
            PromptKind::ReplaceConfirm(..) => Self::handle_replace_confirm_key,
            PromptKind::RestoreElsewhere(..) => Self::handle_restore_elsewhere_key,
            PromptKind::PatternPick
            | PromptKind::ShellCmd
            | PromptKind::Search { .. }
            | PromptKind::Jump
            | PromptKind::CopyTo
            | PromptKind::MoveTo
            | PromptKind::MakeDir
            | PromptKind::NewFile
            | PromptKind::SetEnv
            | PromptKind::ShellCmdCaptured
            | PromptKind::PaneNewTabCmd { .. }
            | PromptKind::PaneNewTabCwd
            | PromptKind::PaneRenameTab
            | PromptKind::WorktreeNewBranch
            | PromptKind::WorktreeDeleteConfirm(_)
            | PromptKind::Limit
            | PromptKind::Command
            | PromptKind::ProjectOpen => return None,
        };
        Some(answer)
    }

    /// Single-key confirmation for `R`. `y` / `Y` triggers the delete;
    /// anything else — including Enter, Esc, or any other letter — cancels.
    /// The prompt closes in every case.
    ///
    /// The archive + unlink is the heavy part (tar+zstd of the whole tree,
    /// seconds-to-minutes for a `target/` / `node_modules/`), so it runs
    /// OFF-thread via `Effect::Graveyard` — the loop stays live and the result
    /// flash + listing refresh land later via `apply_graveyard_outcomes`. Only
    /// the cheap prep (which paths) happens here.
    pub fn handle_remove_confirm_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let confirmed = matches!(key.code, KeyCode::Char('y' | 'Y'));
        let side = self.state.side_of_question();
        self.state.mode = Mode::Normal;
        // The paths named as it asked: the selection may have changed under the
        // question. Owned, so they can move onto the worker.
        let preview = self.state.pending_delete_preview.take();
        if !confirmed {
            return Vec::new();
        }
        let paths = preview.unwrap_or_default();
        if paths.is_empty() {
            return Vec::new();
        }
        // They are gone from the user's intent; the listing still shows the files
        // until the worker unlinks them and the refresh lands. What stays is picked again.
        self.state.will_remove(side, &paths);
        let seen = std::mem::take(&mut self.state.folders.asked_to_remove);
        let removes = paths.iter().map(PathBuf::as_path);
        self.state.folders.work.was_seen(removes, seen);
        // Optimistically ghost the removed rows so they don't momentarily
        // vanish before the off-thread `git status` re-adds a tracked file as a
        // struck-through ghost (the post-`R` list "bounce"). Only with a git
        // worker active (the sync no-worker path already has fresh status, no
        // gap) and inside a repo; skip files git already reports untracked —
        // those should drop cleanly with no ghost. The ghosts are dir-scoped
        // basenames and `apply_git_worker_result` clears them once the
        // authoritative status lands. (Files in subdirs of a removed dir aren't
        // ghosted — only the dir's own row is, and a dir never ghosts.)
        let (worker, in_repo, dir) = {
            let col = self.state.col(side);
            (
                self.state.git_worker_available,
                col.git_cache.current_repo_root.is_some(),
                col.listing.dir.clone(),
            )
        };
        if worker && in_repo {
            let names: Vec<String> = paths
                .iter()
                .filter(|p| p.parent() == Some(dir.as_path()))
                .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .filter(|name| {
                    self.state
                        .col(side)
                        .git
                        .files
                        .get(name)
                        .is_none_or(|st| !st.untracked)
                })
                .collect();
            self.state.col_mut(side).pending_ghosts.extend(names);
        }
        self.state.flash_info(format!(
            "removing {}…",
            crate::words::counted(paths.len(), "item")
        ));
        vec![Effect::Graveyard(GraveyardOp::Archive { paths })]
    }

    /// `:undo` — restore the most-recent graveyard entry to its original path.
    /// Best-effort recovery for the very common "I just deleted the wrong
    /// thing" case. The cheap part (load the inventory, pick the latest entry)
    /// runs here; the un-tar runs OFF-thread via `Effect::Graveyard` and
    /// reports via `apply_graveyard_outcomes` (which surfaces a tar
    /// `set_overwrite(false)` error if the original path is now occupied —
    /// the user can then `:graveyard` + `p` to restore-to-cwd instead).
    pub fn undo_last_remove(&mut self) -> Vec<Effect> {
        let g = crate::state::graveyard::Graveyard::load();
        let Some(latest) = g.entries.into_iter().next() else {
            self.state.flash_info("undo: graveyard is empty");
            return Vec::new();
        };
        let dest = latest
            .orig_path
            .parent()
            .map_or_else(|| PathBuf::from("/"), std::path::Path::to_path_buf);
        self.state
            .flash_info(format!("undo: restoring {}…", latest.filename));
        vec![Effect::Graveyard(GraveyardOp::Restore {
            entry: Box::new(latest),
            dest,
            by: crate::app::graveyard_ops::RestoredBy::Undo,
        })]
    }

    /// Single-key confirmation for "purge ALL graveyard entries to system
    /// trash". Bound on `Z` from the graveyard view; routes to a separate
    /// prompt kind so the wording stays accurate. The cascade-to-trash (one
    /// extract per entry) runs OFF-thread via `Effect::Graveyard`; the count +
    /// graveyard-view refresh land via `apply_graveyard_outcomes`.
    pub(super) fn handle_graveyard_purge_all_confirm(&mut self, key: KeyEvent) -> Vec<Effect> {
        let confirmed = matches!(key.code, KeyCode::Char('y' | 'Y'));
        let prev = std::mem::replace(&mut self.state.mode, Mode::Normal);
        let Mode::Prompting(Prompt {
            kind: PromptKind::GraveyardPurgeAllConfirm(entries),
            ..
        }) = prev
        else {
            return Vec::new();
        };
        if !confirmed {
            return Vec::new();
        }
        if entries.is_empty() {
            self.state
                .flash_info("graveyard: nothing to move to the system trash");
            return Vec::new();
        }
        self.state.flash_info(format!(
            "moving {} to the system trash…",
            crate::words::counted(entries.len(), "item")
        ));
        vec![Effect::Graveyard(GraveyardOp::PurgeAll { entries })]
    }

    /// Single-key confirmation for `^a x` on a tab whose child is still
    /// running. `y`/`Y` closes it; anything else keeps it. A tab that
    /// has gone since takes no other with it. An exited tab opens this prompt only
    /// when its program may still run (`unseen_ends`).
    pub(super) fn handle_close_pane_confirm_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let confirmed = matches!(key.code, KeyCode::Char('y' | 'Y'));
        let is_there = self.end_question_of_tab();
        if confirmed && is_there {
            self.close_active_tab_now();
        } else if confirmed {
            self.state
                .flash_info("nothing closed: that tab is no longer in front");
        } else {
            self.view.needs_full_repaint = true;
        }
        Vec::new()
    }

    /// `:q`'s confirm: `y`/`Y` quits, anything else stays.
    pub(super) fn handle_quit_confirm_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        self.state.mode = Mode::Normal;
        if matches!(key.code, KeyCode::Char('y' | 'Y')) {
            self.quit_now();
        } else {
            self.view.needs_full_repaint = true;
        }
        Vec::new()
    }

    /// `Space x`'s confirm: `y`/`Y` closes the project it asked about,
    /// anything else keeps it.
    pub(super) fn handle_close_project_confirm_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let prev = std::mem::replace(&mut self.state.mode, Mode::Normal);
        self.view.needs_full_repaint = true;
        if let Mode::Prompting(Prompt {
            kind: PromptKind::CloseProject(id),
            ..
        }) = prev
            && matches!(key.code, KeyCode::Char('y' | 'Y'))
            && self.state.has_project(id)
        {
            self.close_project_now(id);
        }
        Vec::new()
    }

    /// `-r`'s question for a session saved on another process table (#1848):
    /// `t` takes it over, `c` restores a copy of it here, anything else
    /// nothing.
    pub(super) fn handle_restore_elsewhere_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let prev = std::mem::replace(&mut self.state.mode, Mode::Normal);
        self.view.needs_full_repaint = true;
        let Mode::Prompting(Prompt {
            kind: PromptKind::RestoreElsewhere(session, shown),
            ..
        }) = prev
        else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Char('t' | 'T') => self.take_over_session(*session, &shown),
            KeyCode::Char('c' | 'C') => self.restore_session(&session),
            _ => {
                self.state.flash_info("not restored: a new session");
                Vec::new()
            }
        }
    }

    /// Single-key confirmation for unmounting an archive with unwritten changes.
    ///
    /// Defaults to yes: the pending changes are work the user did, and the
    /// alternative is losing them. `n` drops them deliberately.
    pub(super) fn handle_archive_write_confirm_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let yes = matches!(key.code, KeyCode::Char('y' | 'Y') | KeyCode::Enter);
        let prev = std::mem::replace(&mut self.state.mode, Mode::Normal);
        self.view.needs_full_repaint = true;
        let Mode::Prompting(Prompt {
            kind: PromptKind::ArchiveWriteConfirm { archive, named },
            ..
        }) = prev
        else {
            return Vec::new();
        };
        self.finish_archive_write_confirm(&archive, &named, yes)
    }

    /// Single-key confirmation for a mount that would extract a lot, or whose
    /// expansion ratio looks like a bomb.
    ///
    /// `y` / `Y` / Enter re-issues the mount with `confirmed`, which is what the
    /// worker needs to skip the same check second time round; anything else
    /// abandons it. Defaults to yes (`[Y/n]`) because the user just pressed Enter
    /// on the archive — the prompt is a size warning, not a trap.
    pub(super) fn handle_archive_mount_confirm_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let confirmed = matches!(key.code, KeyCode::Char('y' | 'Y') | KeyCode::Enter);
        let prev = std::mem::replace(&mut self.state.mode, Mode::Normal);
        self.view.needs_full_repaint = true;
        let Mode::Prompting(Prompt {
            kind: PromptKind::ArchiveMountConfirm { path },
            ..
        }) = prev
        else {
            return Vec::new();
        };
        // Whatever was waiting on this mount was parked when the prompt went up.
        let then = self
            .runtime
            .archive_mount_then
            .take()
            .filter(|(archive, _)| *archive == path)
            .map(|(_, effect)| effect);
        if confirmed {
            self.request_mount_then(&path, true, then)
        } else {
            self.state.flash_info("archive: it isn't open");
            Vec::new()
        }
    }

    /// Single-key confirmation for `^a R` on a tab whose child is still
    /// running. `y`/`Y` restarts it; anything else leaves it alone. An exited
    /// tab never opens this prompt — it restarts straight from
    /// `restart_active_tab`.
    pub(super) fn handle_restart_pane_confirm_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let confirmed = matches!(key.code, KeyCode::Char('y' | 'Y'));
        let is_there = self.end_question_of_tab();
        if confirmed && is_there {
            self.restart_active_tab_now();
        } else if confirmed {
            self.state
                .flash_info("nothing restarted: that tab is no longer in front");
        } else {
            self.far_restart_turned_down();
            self.view.needs_full_repaint = true;
        }
        Vec::new()
    }

    /// First-launch consent before spyc writes Claude status hooks. Only an
    /// explicit `y`/`n` records a decision — `y` installs the hooks for the
    /// launching cwd, `n` remembers the denial.
    ///
    /// **Any other key defers and is re-dispatched** (#326). This prompt is
    /// raised AFTER the pane spawns and after focus moved into it, so a user
    /// typing their first message to the agent types into this dialogue. It
    /// used to swallow each key and re-raise itself, which meant the message
    /// was eaten until it happened to contain a `y` — and that `y` then
    /// recorded consent. `how is spyc structured…` lost its first ten
    /// characters and silently installed hooks. Deferring records nothing, so
    /// the next launch asks again; `:hooks on` sets it up directly.
    pub(super) fn handle_hook_consent_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let prev_mode = std::mem::replace(&mut self.state.mode, Mode::Normal);
        let Mode::Prompting(Prompt {
            kind: PromptKind::HookConsent { agent },
            ..
        }) = prev_mode
        else {
            return Vec::new();
        };
        match unchorded(key).code {
            KeyCode::Char('y' | 'Y') => self.answer_wiring(agent, true),
            KeyCode::Char('n' | 'N') => self.answer_wiring(agent, false),
            _ => {
                // Defer: nothing recorded, so the next launch asks again. The
                // key was aimed at whatever has focus — usually the agent that
                // just spawned — so re-dispatch it now that the prompt is
                // closed rather than consuming it. `mode` is already `Normal`
                // (taken above), so this cannot re-enter this arm.
                self.put_off_consent(agent);
                return self.dispatch_key(key).unwrap_or_default();
            }
        }
        self.hold_answer(key);
        self.view.needs_full_repaint = true;
        Vec::new()
    }

    /// The question about `agent` closed with no answer.
    fn put_off_consent(&mut self, agent: crate::state::sessions::AgentKind) {
        let name = crate::wiring::name(agent);
        self.state
            .flash_info(format!("{name} not set up; `:hooks on {name}` does it"));
        self.view.needs_full_repaint = true;
    }

    /// `[Y/n]` on the startup skill offer. Mirrors [`Self::handle_hook_consent_key`]:
    /// a decision is required, so anything but y/n re-raises it. Unlike the hook
    /// consent, `Esc` is NOT a defer — a stray keypress must not silently answer
    /// a question about overwriting the user's files.
    pub(super) fn handle_skill_update_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let prev_mode = std::mem::replace(&mut self.state.mode, Mode::Normal);
        let Mode::Prompting(Prompt {
            kind:
                PromptKind::SkillUpdate {
                    fingerprint,
                    overwrites_edits,
                },
            prefix,
            buffer,
            editor,
            suggestion,
            answered_by,
            asked_on,
        }) = prev_mode
        else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Char('y' | 'Y') => {
                self.start_skill_work(crate::app::skill::SkillOp::Refresh {
                    over_edits: overwrites_edits,
                });
            }
            KeyCode::Char('n' | 'N') => {
                crate::state::skill_prompt::decline(&fingerprint);
                self.state
                    .flash_info("skill update declined (`:skill update` when you want it)");
            }
            _ => {
                self.state.mode = Mode::Prompting(Prompt {
                    kind: PromptKind::SkillUpdate {
                        fingerprint,
                        overwrites_edits,
                    },
                    prefix,
                    buffer,
                    editor,
                    suggestion,
                    answered_by,
                    asked_on,
                });
                self.state.flash_info("press y or n");
                self.pulse_border();
                return Vec::new();
            }
        }
        self.view.needs_full_repaint = true;
        Vec::new()
    }

    /// `[y/n]` on a project-local startup-tab list. Only `y` runs it, and the
    /// answer binds to this exact list, so an edited rc asks again. `n` is
    /// remembered the same way; `Esc` answers nothing and asks next launch.
    /// Both open the user's own tabs instead. Any other key re-raises the
    /// prompt: unlike the hook consent there is no agent the key could have
    /// been meant for, and a reflexive `Enter` must not approve a command.
    pub(super) fn handle_project_tabs_consent_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let prev_mode = std::mem::replace(&mut self.state.mode, Mode::Normal);
        let Mode::Prompting(Prompt {
            kind: PromptKind::ProjectTabsConsent { source, tabs },
            prefix,
            buffer,
            editor,
            suggestion,
            answered_by,
            asked_on,
        }) = prev_mode
        else {
            return Vec::new();
        };
        let user_tabs = self.state.active_project().config.pane.tabs.clone();
        match key.code {
            KeyCode::Char('y' | 'Y') => {
                crate::state::tab_consent::set_consent(&source, &tabs, true);
                self.seed_startup_tabs(&tabs, Some("project startup tabs approved"));
            }
            KeyCode::Char('n' | 'N') => {
                crate::state::tab_consent::set_consent(&source, &tabs, false);
                self.seed_startup_tabs(
                    &user_tabs,
                    Some(
                        "project startup tabs declined (`:startup-tabs forget` to be asked again)",
                    ),
                );
            }
            KeyCode::Esc => {
                self.seed_startup_tabs(
                    &user_tabs,
                    Some("project startup tabs skipped; spyc asks again at the next launch"),
                );
            }
            _ => {
                self.state.mode = Mode::Prompting(Prompt {
                    kind: PromptKind::ProjectTabsConsent { source, tabs },
                    prefix,
                    buffer,
                    editor,
                    suggestion,
                    answered_by,
                    asked_on,
                });
                self.state.flash_info("press y or n (Esc: not now)");
                self.pulse_border();
                return Vec::new();
            }
        }
        self.view.needs_full_repaint = true;
        Vec::new()
    }
}

/// `key` as a single-key confirm reads it: a letter with `Ctrl`, `Alt` or
/// another modifier but `Shift` held is no letter (#1421), so `^d`, the
/// detach key, or `^y` answers as any key but the pop-up's letters does. A
/// confirm that passes such a key on passes it as typed.
fn unchorded(key: KeyEvent) -> KeyEvent {
    let chorded = key.modifiers.difference(KeyModifiers::SHIFT) != KeyModifiers::NONE;
    if chorded && matches!(key.code, KeyCode::Char(_)) {
        return KeyEvent {
            code: KeyCode::Null,
            ..key
        };
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn seed_hook_consent(app: &mut App) {
        app.state.mode = Mode::Prompting(Prompt::simple(
            PromptKind::HookConsent {
                agent: crate::state::sessions::AgentKind::Claude,
            },
            "consent? [y]es / [n]o ",
        ));
    }

    fn is_hook_consent_prompt(app: &App) -> bool {
        matches!(
            &app.state.mode,
            Mode::Prompting(Prompt {
                kind: PromptKind::HookConsent { .. },
                ..
            })
        )
    }

    /// A key that is neither `y` nor `n` DEFERS the consent dialogue: it
    /// closes, records nothing, and the next launch asks again.
    ///
    /// This replaces the "cannot be dismissed without an explicit decision"
    /// contract, which #326 showed to be the bug: the dialogue is raised after
    /// the agent pane already has focus, so a user typing their first message
    /// typed into it, every key was swallowed, and the first `y` in their own
    /// words recorded consent.
    #[test]
    fn non_yn_keys_defer_hook_consent_without_recording_it() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            for code in [
                KeyCode::Esc,
                KeyCode::Enter,
                KeyCode::Char('q'),
                KeyCode::Char(' '),
            ] {
                let mut app = App::test_app(tmp.path().to_path_buf());
                seed_hook_consent(&mut app);
                let _ = app.handle_key(key(code)).unwrap();
                assert!(
                    !is_hook_consent_prompt(&app),
                    "{code:?} must defer the consent dialogue, not hold it open"
                );
                assert_eq!(
                    crate::state::wiring_consent::answer(crate::state::sessions::AgentKind::Claude),
                    None,
                    "{code:?} must record no decision, so the next launch asks again"
                );
            }
        });
    }

    /// An explicit `n` records the (recoverable) denial for that agent alone
    /// and closes the prompt.
    #[test]
    fn n_closes_hook_consent_prompt() {
        use crate::state::sessions::AgentKind;
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            seed_hook_consent(&mut app);
            let _ = app.handle_key(key(KeyCode::Char('n'))).unwrap();
            assert!(
                matches!(app.state.mode, Mode::Normal),
                "n must close the consent dialogue"
            );
            assert_eq!(
                crate::state::wiring_consent::answer(AgentKind::Claude),
                Some(false)
            );
            assert_eq!(crate::state::wiring_consent::answer(AgentKind::Codex), None);
        });
    }

    /// A letter with `Ctrl` or `Alt` held is no letter at a single-key
    /// confirm (#1421): `^y` records no consent, as any key but `y` and `n`.
    #[test]
    fn a_chorded_y_answers_no_confirm() {
        use crate::state::sessions::AgentKind;
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
                let mut app = App::test_app(tmp.path().to_path_buf());
                seed_hook_consent(&mut app);
                let _ = app
                    .handle_key(KeyEvent::new(KeyCode::Char('y'), modifiers))
                    .unwrap();
                assert_eq!(
                    crate::state::wiring_consent::answer(AgentKind::Claude),
                    None,
                    "{modifiers:?}+y recorded consent"
                );
            }
        });
    }
    /// #1421: a chorded key at the hook consent defers it and reaches what has
    /// focus as typed (#326): `^D` there does what `^D` does without it.
    #[test]
    fn a_chorded_key_at_hook_consent_is_passed_on_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        crate::state::with_state_root(state.path(), || {
            let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
            let mut app = App::test_app(tmp.path().to_path_buf());
            let _ = app.handle_key(ctrl_d).unwrap();
            let alone = app.flash_text().unwrap_or_default();
            assert!(!alone.is_empty(), "premise: ^D says something");
            let mut app = App::test_app(tmp.path().to_path_buf());
            seed_hook_consent(&mut app);
            let _ = app.handle_key(ctrl_d).unwrap();
            assert!(matches!(app.state.mode, Mode::Normal), "premise: deferred");
            assert_eq!(
                app.flash_text().unwrap_or_default(),
                alone,
                "the deferred ^D was passed on as another key"
            );
        });
    }
}
