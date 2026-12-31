//! Action dispatch: `apply` / `apply_inner` — the controller that turns
//! a resolved `Action` into state mutations plus effects for the
//! run loop, with post-action project-state reconciliation
//! (`reconcile_harpoon`).
//!
//! `apply` runs `apply_inner` then reconciles the harpoon list;
//! pure-domain actions are handled first by `AppState::apply`
//! (`src/app/state.rs`), and the arms here are the ones that need
//! terminal / pane / pager / session access.
//!
//! An `impl App` block in a child module: reads App's private state via the
//! descendant-module rule. `apply` (called from `commands` / `key_dispatch`)
//! and `reconcile_harpoon` (called from `app` and siblings) are `pub`;
//! `apply_inner` stays private.

use anyhow::Result;

use crate::fs;
use crate::keymap::{Action, PanePrefix, Tier};
use crate::pane::PaneTabs;
use crate::pane::tabs::AsGiven;
use crate::spyc_debug;
use crate::state::Harpoon;

use super::remote_tabs::RESUME;
use super::state;
use super::state::folder::Seek;
use super::{
    ActivateIntent, App, ClipMsg, Effect, Mode, PaneTextKind, PaneTextSink, Prompt, PromptKind,
    View,
};

impl App {
    /// Wrapper around the action dispatcher that reconciles each column's
    /// per-worktree harpoon list after every action. Cheap: a no-op for a
    /// column whose [`AppState::harpoon_root`] matches its loaded list.
    pub fn apply(&mut self, action: &Action) -> Result<Vec<Effect>> {
        crate::crash_report::note_action(action.canonical_name());
        let result = self.apply_inner(action);
        self.reconcile_harpoon();
        result
    }

    /// Reconcile every active column's harpoon list: load a column's list
    /// when its [`AppState::harpoon_root`] has shifted (chdir into a
    /// different worktree, or `PROJECT_HOME` set/unset). Per-column so `b` in a
    /// separate worktree keeps its own bookmarks. Cheap: a no-op for each
    /// column whose root is unchanged (the common case every frame). A
    /// focus switch needs no reload — each column's list is already loaded for
    /// its own worktree, so `cur().harpoon` just resolves to the right one.
    pub fn reconcile_harpoon(&mut self) {
        for side in self.state.active_sides() {
            self.reconcile_harpoon_for(side);
        }
    }

    fn reconcile_harpoon_for(&mut self, side: state::Side) {
        let want = self.state.harpoon_root(side);
        let have = self
            .state
            .col(side)
            .harpoon
            .as_ref()
            .map(|h| h.project.clone());
        if want == have {
            return;
        }
        // Every change is saved as it is made, so only one whose save failed
        // is owed here: this copy may be older than the file.
        if let Some(h) = self.state.col_mut(side).harpoon.as_mut()
            && let Err(e) = h.save_unsaved()
        {
            spyc_debug!("harpoon save on root swap failed: {e}");
        }
        // Another column's copy before the file's: it may hold a change whose
        // save failed.
        let held = want.as_ref().and_then(|want| {
            self.state
                .every_column_mut()
                .filter_map(|c| c.harpoon.as_ref())
                .find(|h| h.project == *want && h.is_unsaved())
                .cloned()
        });
        self.state.col_mut(side).harpoon = held.or_else(|| want.as_deref().map(Harpoon::load));
        self.sync_harpoon_filter_set_for(side);
        // The menu's cursor referenced the old list — close it, unless the
        // column is in a project an agent drives in the background: the open
        // menu is the user's, over a list in their own project.
        if side == self.state.focused_side() && !self.state.in_background {
            self.view.harpoon_menu = None;
        }
        // Under `=h` the column lists what its harpoon holds, whichever column
        // has the keyboard.
        if matches!(self.state.col(side).temp_filter.as_deref(), Some("h")) {
            self.state.rebuild_rows_keeping_cursor_for(side);
        }
    }

    /// Refresh `side`'s `harpoon_filter_set` from its harpoon, so `=h` reflects
    /// the list it was just given.
    fn sync_harpoon_filter_set_for(&mut self, side: state::Side) {
        let set = self
            .state
            .col(side)
            .harpoon
            .as_ref()
            .map_or_default(|h| h.ancestor_set().clone());
        self.state.col_mut(side).harpoon_filter_set = set;
    }

    fn apply_inner(&mut self, action: &Action) -> Result<Vec<Effect>> {
        // While a top-overlay editor (`V`) or foreground command (`;`) owns the
        // top region (`Focus::Overlay`), the `^a …` pane-prefix chord still
        // resolves (meta chords escape the overlay in `route_input`) — but
        // acting on it here would mutate panes hidden *behind* the editor (the
        // reported `^a c`-creates-a-hidden-tab confusion) and the user can't
        // see the status line those commands rely on. The chord is already
        // fully consumed by the resolver, so nothing leaks to the editor;
        // swallow the Pane-tier action with a hint. Quit the editor to resume.
        // EXCEPTION: pure focus-nav — `^a j`/`^a k` (to/from the bottom pane)
        // and `^a h`/`^a l` (between split columns). These move the keyboard,
        // not pane state, and every region they target stays visible while `V`
        // runs: the editor only replaces its own column's top area, so the
        // bottom pane and the other split column keep rendering (and the
        // overlay stays pinned to its column). This is the same workflow `D`'s
        // pager already allows (it never hits this gate — `Focus::Pager`, not
        // `Focus::Overlay`). Without the exemption the `^a` chord armed (the
        // which-key popup even appeared) but the completing key did nothing.
        if matches!(self.state.active_project().focus, state::Focus::Overlay)
            && action.tier() == Tier::Pane
            && !matches!(
                action,
                Action::PaneFocusDown
                    | Action::PaneFocusUp
                    | Action::VsplitFocusLeft
                    | Action::VsplitFocusRight
            )
        {
            self.state
                .flash_info("pane commands paused while editing — quit the editor first");
            return Ok(Vec::new());
        }

        // Inside a mounted archive, refuse the handful of actions whose meaning
        // depends on the rows being real files, and a read-only mount's edits —
        // before dispatch, so no handler has to know about mounts.
        if let Some(why) = self.state.place_refusal(action) {
            self.state.flash_error(why);
            return Ok(Vec::new());
        }

        spyc_debug!(
            "apply {:?}: cursor={} vt={} grid={}x{} pp={} len={}",
            action,
            self.state.cur().cursor.index,
            self.state.cur().cursor.view_top,
            self.state.cur().grid_dims.cols,
            self.state.cur().grid_dims.rows_per_col,
            self.state.cur().grid_dims.items_per_page(),
            self.state.cur().rows.len(),
        );

        if let Some(effects) = self.apply_before_the_model(action) {
            return Ok(effects);
        }

        // Try pure-domain dispatch first, normalized to the unified `Update`
        // (`Handled` and `Post` collapse into `Handled(fx)`).
        match state::Update::from(self.state.apply(action)) {
            state::Update::Handled(post) => {
                // Yolo mode: `[delete] confirm = false` opts out of
                // the y/N prompt. The pure-domain dispatch set up
                // the prompt and `pending_delete_preview` as
                // normal; synthesize the `y` keystroke here so the
                // deletion fires in the same tick — no warning
                // highlight ever paints. The check is gated on
                // `mode == Prompting(RemoveConfirm)`, which only the
                // delete action sets. Its `post` counts files for the
                // question, and nobody is asked: it is dropped.
                if !self.state.active_project().config.delete.confirm
                    && matches!(
                        self.state.mode,
                        Mode::Prompting(ref p) if matches!(p.kind, PromptKind::RemoveConfirm)
                    )
                {
                    let synthetic = crossterm::event::KeyEvent::new(
                        crossterm::event::KeyCode::Char('y'),
                        crossterm::event::KeyModifiers::NONE,
                    );
                    return Ok(self.handle_remove_confirm_key(synthetic));
                }
                return Ok(post);
            }
            state::Update::OpenPager(req) => {
                self.open_pager_request(req);
                return Ok(Vec::new());
            }
            state::Update::Quit => {
                // `ApplyResult` has no such variant, so this is unreachable
                // today; handle defensively (no panic on a daily-driver path)
                // in case a future Action maps to one.
                self.leave(false);
                return Ok(Vec::new());
            }
            state::Update::Defer => {}
        }

        // Terminal-touching arms that must stay in App. Most arms mutate
        // and produce no effects; the few that do (pane send/pipe) assign
        // into `effects`, which is returned after the post-match cursor
        // clamp (so the clamp still runs for those arms, as before).
        let mut effects: Vec<Effect> = Vec::new();
        if self.pane_action_cancels_pane_prompt(action) {
            self.cancel_prompt();
            return self.apply(action);
        }

        match action {
            Action::EnterOrDisplay => {
                let post = self.activate(ActivateIntent::Display);
                let n = self.state.cur().rows.len();
                self.state.cur_mut().cursor.clamp(n);
                return Ok(post);
            }
            Action::EnterOrEdit => {
                let post = self.activate(ActivateIntent::Edit);
                let n = self.state.cur().rows.len();
                self.state.cur_mut().cursor.clamp(n);
                return Ok(post);
            }
            Action::EditInPane => {
                return Ok(self.edit_in_pane());
            }
            Action::DisplayInPane => {
                return Ok(self.display_in_pane());
            }

            Action::ChmodAdd(mode_char) => {
                let paths = self.state.selection_paths();
                if paths.is_empty() {
                    return Ok(Vec::new());
                }
                let bits: u32 = match mode_char {
                    'w' => 0o200,
                    'x' => 0o111,
                    _ => return Ok(Vec::new()),
                };
                let count = paths.len();
                self.run_and_flash(
                    fs::ops::chmod_add_bits(&paths, bits),
                    format!("chmod +{mode_char} on {count} item(s)"),
                );
                self.state.refresh_listing();
            }

            Action::Help => self.open_help(),

            Action::About => self.open_about(),

            Action::SortCycle => {
                let next = self.state.cur().sort_order.cycle_next();
                self.state.cur_mut().sort_order = next;
                self.state.apply_sort();
                let suffix = if self.state.cur().sort_reversed {
                    " (reversed)"
                } else {
                    ""
                };
                self.state
                    .flash_info(format!("sort: {}{}", self.state.cur().sort_order, suffix));
            }

            Action::OpenTaskViewer => self.open_task_viewer(None),

            Action::ReopenLastBuffer => {
                if let Some(prev) = self.view.project_mut().pager_history.pop_back() {
                    let msg = format!("buffer ←{}", self.view.project().pager_history.back_len());
                    // The reopened pager covers the status bar (#166).
                    self.show_closed(prev, msg);
                } else {
                    // Nothing reopened — the user is still on the list.
                    self.state.flash_info("no buffers in history");
                }
            }

            Action::FindFile => self.open_find_picker(),

            Action::ReloadConfig => self.reload_config(),

            Action::TogglePane => self.toggle_pane(),
            Action::ResumePane => {
                if !self.opens_there(RESUME) {
                    self.open_built_pane_tab(RESUME);
                }
            }
            Action::PaneFocusDown => self.set_pane_focus(true),
            Action::PaneFocusUp => self.set_pane_focus(false),
            Action::PaneSendSelection => effects = self.send_selection_to_pane(),
            Action::PaneSendPrefix => effects = self.send_prefix_to_pane(PanePrefix::CtrlA),
            // Context-sensitive: resize the split the focused pane belongs to
            // — the vertical split's width when a column is focused, else the
            // bottom pane's height.
            Action::PaneGrow => self.resize_focused_split(5),
            Action::PaneShrink => self.resize_focused_split(-5),
            Action::VsplitToggle => self.toggle_vsplit(),
            Action::VsplitReopen => self.reopen_right(),
            Action::VsplitToggleHeight => self.toggle_vsplit_height(),
            Action::VsplitFocusLeft => self.vsplit_focus(state::Side::Left),
            Action::VsplitFocusRight => self.vsplit_focus(state::Side::Right),
            Action::OpenSecondCommander => self.open_second_commander(),
            Action::CloseSecondCommander => self.close_second_commander(),
            Action::ToggleDim => {
                self.view.dim_inactive = !self.view.dim_inactive;
                self.view.needs_full_repaint = true;
                self.state.flash_info(if self.view.dim_inactive {
                    "dim: on"
                } else {
                    "dim: off"
                });
            }
            Action::TogglePaneZoom => self.toggle_pane_zoom(),
            Action::PaneScrollEnter => self.open_pane_scroll_pager(),
            Action::PaneScrollSave => self.pane_scroll_save(),

            Action::PaneNewTab => self.start_new_tab_prompt(false),
            Action::PaneNewTabAskCwd => self.start_new_tab_prompt(true),
            Action::PaneCloseTab => self.close_active_tab(),
            Action::PaneTabByIndex(n) => {
                self.go_to_tab(|tabs| tabs.switch_to((*n as usize).saturating_sub(1)));
            }
            Action::PaneNextTab => self.go_to_tab(PaneTabs::next),
            Action::PanePrevTab => self.go_to_tab(PaneTabs::prev),
            Action::PaneLastTab => {
                self.stash_scrollback_pager_to_active_tab();
                let jumped = self
                    .runtime
                    .project_mut()
                    .pane_tabs
                    .as_mut()
                    .is_some_and(PaneTabs::switch_to_last);
                if jumped {
                    // Same rationale as PaneTabByIndex: a tab switch
                    // means "interact with that tab", so pull focus
                    // into the pane.
                    self.state.active_project_mut().focus = state::Focus::Pane;
                    self.fullscreen_tab_if_list_zoomed();
                    self.view.needs_full_repaint = true;
                } else {
                    self.state.flash_info("no previous tab");
                }
                // Runs in both cases: on a jump it surfaces the target
                // tab's stash; on a no-op it round-trips the pager we
                // just stashed back onto the (unchanged) active tab.
                self.restore_active_tab_scrollback_pager();
            }
            Action::PaneRenameTab => {
                if let Some(tabs) = self.runtime.project().pane_tabs.as_ref() {
                    let current = tabs.active_info().label.as_given(AsGiven::Edit).to_owned();
                    let mut p = Prompt::shell(PromptKind::PaneRenameTab, "tab name: ");
                    p.buffer.clone_from(&current);
                    if let Some(ed) = p.editor.as_mut() {
                        ed.set_content(&current);
                    }
                    self.state.mode = Mode::Prompting(p);
                }
            }

            Action::PaneRestartTab => self.restart_active_tab(),
            Action::PaneForkTab => self.fork_active_tab(),
            Action::PaneToggleSuspend => effects = self.toggle_suspend_action(),
            Action::PaneToTask => self.demote_pane_to_task(),
            Action::ExecuteEntry => self.execute_entry(),

            Action::PanePipeContent => effects = self.pipe_content_to_pane(false),
            Action::PanePipeInventory => effects = self.pipe_content_to_pane(true),

            Action::QuickSelectOpen => self.open_quick_select(),
            Action::OpenImageGallery => return Ok(self.open_image_gallery()),
            Action::OpenThinkingHistory => self.open_thinking_history(),
            Action::OpenGraveyardView => {
                self.toggle_graveyard_view();
                // Discoverability hint on entry only — toggle_graveyard_view
                // toggles, so check the post-call view to distinguish
                // enter vs exit. Justin reported being unable to figure
                // out the restore chord from inside the view; the flash
                // surfaces the two main ones plus `?` for the rest.
                if matches!(self.state.cur().view, View::Graveyard) {
                    self.state
                        .flash_info("graveyard: p restore here · P original · dd/x purge · ? help");
                }
            }
            Action::HarpoonJump(n) => return Ok(self.harpoon_jump_key(*n)),
            Action::HarpoonAppend => self.harpoon_append(),
            Action::HarpoonRemove => self.harpoon_remove(),
            Action::HarpoonOpenMenu => self.harpoon_open_menu(),

            Action::WorktreeList => self.worktree_list(),

            a if a.is_git_diff() => self.git_diff_action(a),
            Action::GitBlame => {
                if self.state.cur().git.info.is_none() {
                    self.state.flash_error("not in a git repository");
                } else {
                    self.open_git_blame();
                }
            }
            Action::GitRestore => {
                effects = self.git_restore_cursor();
            }

            Action::ShowMemory => self.show_session_info(),
            Action::ColorToggle => {
                self.view.theme = self.view.theme.toggled();
                self.state.flash_info(if self.view.theme.mono {
                    "colors off"
                } else {
                    "colors on"
                });
            }

            Action::ToggleActivity => {
                self.view.show_activity = !self.view.show_activity;
                self.state.flash_info(if self.view.show_activity {
                    "activity monitor on"
                } else {
                    "activity monitor off"
                });
            }

            Action::Redraw => self.redraw(),
            Action::Quit | Action::Detach => self.leave(matches!(action, Action::Detach)),
            Action::Project(p) => self.project_action(*p),

            Action::GotoFile | Action::GotoFileLine => {
                // Emit a `ReadPaneText`/`GotoFile` effect: the executor reads
                // the pickable lines + the pane's cwd and navigates, so the
                // live-pane read lives in `run_effects`.
                effects = vec![Effect::ReadPaneText {
                    kind: PaneTextKind::Pickable(200),
                    then: PaneTextSink::GotoFile {
                        open_at_line: matches!(action, Action::GotoFileLine),
                    },
                }];
            }

            // All other actions were already handled by `self.state.apply()`.
            _ => {}
        }
        let row_count = self.state.cur().rows.len();
        self.state.cur_mut().cursor.clamp(row_count);
        Ok(effects)
    }

    /// The actions answered before the pure-domain dispatch: `p` in the
    /// directory view, the yanks, the menus of an object, `^a Esc` and the
    /// literal `^w`. `None` for the rest, which go on to `AppState::apply`.
    fn apply_before_the_model(&mut self, action: &Action) -> Option<Vec<Effect>> {
        Some(match action {
            Action::JumpMark(letter) => return self.jump_to_far_mark(*letter),
            // The user's home on the host the column is on.
            Action::Home if self.state.cur().is_far() => {
                let want = self.typed_want("~", Seek::Folder, "chdir");
                self.ask_as_typed(want)
            }
            // In dir view, `p` (Drop) means "put inventory to cwd".
            Action::Drop if self.state.cur().view == View::Dir => self.put_inventory_to_cwd(),
            // yp — yank visible pane output to system clipboard: emit a
            // `ReadPaneText` effect so the live-pane read + guards run in
            // `run_effects` (handler stays pure-Model, no Runtime read).
            Action::YankPrompt => vec![Effect::ReadPaneText {
                kind: PaneTextKind::Visible,
                then: PaneTextSink::Clipboard {
                    ok: ClipMsg::PaneLines,
                },
            }],
            // yP — yank last typed pane prompt to system clipboard.
            Action::YankLastPrompt => self.yank_last_prompt_to_clipboard(),
            // ya — yank full pane scrollback to system clipboard: emits
            // `ReadPaneText` (see `yp`).
            Action::YankScrollback => vec![Effect::ReadPaneText {
                kind: PaneTextKind::Scrollback(10_000),
                then: PaneTextSink::Clipboard {
                    ok: ClipMsg::Scrollback,
                },
            }],
            // yf — yank the cursor entry's absolute path, file or directory
            // (or all picks, newline-separated) to system clipboard.
            Action::YankPaths => self.yank_paths_to_clipboard(),
            Action::YankDir => self.yank_dir_to_clipboard(),
            Action::ContextMenu => self.open_entry_menu(),
            Action::PaneContextMenu => self.open_tab_menu(),
            Action::PaneInfo => self.open_pane_info(),
            Action::PaneStartHeld => self.ask_to_start_held(),
            Action::PaneTabMoveLeft | Action::PaneTabMoveRight => {
                if self.pane_action_cancels_pane_prompt(action) {
                    self.cancel_prompt();
                }
                self.step_tab(matches!(action, Action::PaneTabMoveRight))
            }
            Action::PaneSendEsc => self.send_esc_to_pane(),
            Action::PaneSendCtrlW => self.send_prefix_to_pane(PanePrefix::CtrlW),
            Action::PaneSendHeld => self.send_held_to_pane(),
            Action::PaneDropHeld => self.drop_held_lines(),
            Action::MakeMenu => self.open_make_menu(),
            _ => return None,
        })
    }

    /// A pane action while a pane-tab prompt (new tab, its cwd, a rename) is
    /// open cancels the prompt, then runs.
    const fn pane_action_cancels_pane_prompt(&self, action: &Action) -> bool {
        matches!(
            action,
            Action::TogglePane
                | Action::ResumePane
                | Action::PaneFocusDown
                | Action::PaneFocusUp
                | Action::PaneSendSelection
                | Action::PaneSendPrefix
                | Action::PaneSendEsc
                | Action::PaneSendCtrlW
                | Action::PaneGrow
                | Action::PaneShrink
                | Action::TogglePaneZoom
                | Action::PaneScrollEnter
                | Action::OpenThinkingHistory
                | Action::PaneScrollSave
                | Action::PaneNewTab
                | Action::PaneNewTabAskCwd
                | Action::PaneCloseTab
                | Action::PaneTabByIndex(_)
                | Action::PaneNextTab
                | Action::PanePrevTab
                | Action::PaneLastTab
                | Action::PaneTabMoveLeft
                | Action::PaneTabMoveRight
                | Action::PaneRenameTab
                | Action::PaneRestartTab
                | Action::PaneForkTab
                | Action::PaneToggleSuspend
                | Action::PaneToTask
                | Action::PaneInfo
                | Action::PaneStartHeld
                | Action::HarpoonJump(_)
                | Action::HarpoonAppend
                | Action::HarpoonRemove
                | Action::HarpoonOpenMenu
                | Action::PanePipeContent
                | Action::PanePipeInventory
                | Action::PaneSendHeld
                | Action::PaneDropHeld
                | Action::VsplitToggle
                | Action::VsplitReopen
                | Action::VsplitToggleHeight
                | Action::VsplitFocusLeft
                | Action::VsplitFocusRight
                | Action::ToggleDim
        ) && matches!(
            self.state.mode,
            Mode::Prompting(Prompt {
                kind: PromptKind::PaneNewTabCmd { .. }
                    | PromptKind::PaneNewTabCwd
                    | PromptKind::PaneRenameTab,
                ..
            })
        )
    }

    /// `^a s` (pane-scroll mode's save key, routed through `Action`): save the
    /// active tab's pty scrollback to a file.
    fn pane_scroll_save(&mut self) {
        let result = self
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .map(|tabs| tabs.active_mut().save_to_file());
        if let Some(result) = result {
            self.state.flash_saved_file(result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::state;
    use crate::app::{App, Mode};
    use crate::keymap::Action;

    #[test]
    fn pane_commands_are_paused_while_the_editor_overlay_is_focused() {
        let mut app = App::test_app(std::env::temp_dir());
        // The `V` editor / `;` command overlay owns the top region.
        app.state.active_project_mut().focus = state::Focus::Overlay;
        // `^a c` resolves to PaneNewTab (a Pane-tier action); it must be
        // swallowed, not open the new-tab prompt hidden behind the editor.
        let fx = app.apply(&Action::PaneNewTab).expect("apply ok");
        assert!(fx.is_empty(), "a paused pane action emits no effects");
        assert!(
            matches!(app.state.mode, Mode::Normal),
            "no new-tab prompt opened behind the editor"
        );
        assert!(
            app.state
                .flash
                .as_ref()
                .is_some_and(|f| f.text.contains("paused")),
            "a hint explains why the pane command did nothing"
        );
    }

    #[test]
    fn frame_actions_still_run_under_the_editor_overlay() {
        let mut app = App::test_app(std::env::temp_dir());
        app.state.active_project_mut().focus = state::Focus::Overlay;
        // A Frame-tier action (cursor move) is not a pane command — the
        // overlay guard must not swallow it.
        app.apply(&Action::Down(1)).expect("apply ok");
        let paused = app
            .state
            .flash
            .as_ref()
            .is_some_and(|f| f.text.contains("paused"));
        assert!(!paused, "frame actions are not paused by the overlay guard");
    }
}
