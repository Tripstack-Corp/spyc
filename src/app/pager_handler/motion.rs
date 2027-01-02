//! The pager's scroll / vi-motion fall-through (`handle_pager_motion`):
//! the terminal handler reached when no input-mode or picker consumed the
//! key — scrolling, search, toggles, yank, close, and the $EDITOR/$PAGER
//! handoff. Always consumes (returns `Vec<Effect>`). Split verbatim.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::shell;

use super::{PagerAction, PagerSlot};
use crate::app::{App, Effect, PagerReturn, TaskStatus, sh_c};
use crate::ui::pager::PagerView;
use crate::ui::pager::below::{Copied, WaitingCopy};

/// The pager's text, for an editor, in a `0600` file in the viewer's private
/// scratch directory.
fn pager_text_for_the_editor(view: &PagerView) -> std::io::Result<std::path::PathBuf> {
    let name = format!("spyc_pager_{}.txt", std::process::id());
    let tmp = crate::app::image_ops::viewer_scratch_path(&name).map_err(std::io::Error::other)?;
    view.write_to_temp(&tmp)?;
    Ok(tmp)
}

/// What the user hears who leaves a file whose copy waits.
pub(super) const LEFT_TOO_EARLY: &str = "nothing copied: you left the file before it had loaded";

impl App {
    /// `y` copies the source of the pager's text and `Y` the text it shows,
    /// once all of it has come.
    fn yank_the_whole_view(&mut self, key: char) -> Vec<Effect> {
        let include_title = self.state.active_project().config.yank.include_pager_title;
        let Some(view) = active_pager_mut!(self) else {
            return Vec::new();
        };
        if let Some(asked) = view.copy_waits(Copied::Whole(key)) {
            self.wait_to_copy(asked);
            return Vec::new();
        }
        let (text, what) = if key == 'y' {
            (view.source_yank_text(include_title), "source")
        } else {
            (view.visible_yank_text(include_title), "visible")
        };
        vec![Effect::CopyToPagerClipboard {
            ok_msg: view.copied(&text, &format!("yanked {what} to clipboard")),
            text,
        }]
    }

    /// `y` with a selection copies it and ends it, once all of it has come.
    pub(super) fn yank_the_selection(&mut self) -> Vec<Effect> {
        let include_title = self.state.active_project().config.yank.include_pager_title;
        let Some(view) = active_pager_mut!(self) else {
            return Vec::new();
        };
        if let Some(asked) = view.copy_waits(Copied::Selection) {
            self.wait_to_copy(asked);
            return Vec::new();
        }
        let Some((text, n, in_block)) = view.visual_yank_text(include_title) else {
            return Vec::new();
        };
        let unit = if in_block { "row" } else { "line" };
        let s = if n == 1 { "" } else { "s" };
        let ok_msg = view.copied(&text, &format!("yanked {n} {unit}{s} to clipboard"));
        vec![Effect::CopyToPagerClipboard { text, ok_msg }]
    }

    /// Press the keys that waited for the line the view was going to, once it
    /// is there, as long as they stay in that view or the help over it. From
    /// the first that needs more than is in, they wait on.
    fn press_due_keys(&mut self) -> Vec<Effect> {
        let Some(view) = active_pager_mut!(self) else {
            return Vec::new();
        };
        let (mut held, path) = (view.take_due_keys(), view.source_path.clone());
        if !held.is_empty() {
            self.settle_history_tail();
        }
        let mut effects = Vec::new();
        while let Some(key) = held.first() {
            let is_there = |view: &&mut PagerView| view.source_path == path || view.is_help();
            let Some(view) = active_pager_mut!(self).filter(is_there) else {
                break;
            };
            if !view.has_the_lines_for(key) {
                view.hold_again(held);
                break;
            }
            held.drop_first();
            effects.extend(self.handle_pager_key(key));
        }
        effects
    }

    /// What waited for a file to be read: the copy, then the keys pressed after
    /// it, if the user still has that file before them. Whether the screen
    /// changed.
    pub(crate) fn land_due_copies(&mut self) -> (bool, Vec<Effect>) {
        let lost = self.lost_a_copy();
        let left = self.drop_copies_left_behind() || lost;
        if left {
            self.say_left_too_early();
        }
        let due = active_pager_mut!(self).and_then(|view| view.copy_due.take());
        let mut effects = due.map_or_else(Vec::new, |copy| self.make_due_copy(&copy));
        effects.extend(self.press_due_keys());
        (left || !effects.is_empty(), effects)
    }

    #[cfg(test)]
    pub(crate) fn take_due_copy(&mut self) -> Vec<Effect> {
        self.land_due_copies().1
    }

    fn make_due_copy(&mut self, copy: &WaitingCopy) -> Vec<Effect> {
        if let Copied::Whole(key) = copy.what {
            return self.yank_the_whole_view(key);
        }
        let Some(view) = active_pager_mut!(self) else {
            return Vec::new();
        };
        let selected = view.select_for(copy);
        let effects = if copy.what == Copied::Drag {
            let slot = self.active_pager_slot();
            self.copy_dragged(slot)
        } else {
            self.yank_the_selection()
        };
        if let Some(view) = active_pager_mut!(self) {
            view.visual = selected;
        }
        effects
    }

    /// Give up each copy that waits in a view the user has left, and say so
    /// there: made later, it would take the place of what
    /// they have copied since. Whether there was one.
    fn drop_copies_left_behind(&mut self) -> bool {
        let active = self.active_pager_ref().map(std::ptr::from_ref);
        let mut dropped = false;
        self.view.each_pager(|view| {
            if active != Some(std::ptr::from_ref(view)) && view.drop_copy() {
                view.flash = Some("nothing was copied: press y again".to_owned());
                dropped = true;
            }
            // Pressed once the user is back, they would act on what they have
            // done since. A file's keys are dropped as it lands.
            if active != Some(std::ptr::from_ref(view)) && view.pane_scroll {
                dropped |= view.drop_held_keys();
            }
        });
        dropped
    }

    /// Whether the view is gone whose copy was last asked for and still waited.
    fn lost_a_copy(&mut self) -> bool {
        let Some(asked) = self.view.asked_copy.take() else {
            return false;
        };
        if asked.strong_count() == 0 {
            return true;
        }
        let mut waits = false;
        self.view.each_pager(|view| waits |= view.awaits_a_copy());
        self.view.asked_copy = waits.then_some(asked);
        false
    }

    pub(in crate::app) fn say_left_too_early(&mut self) {
        match active_pager_mut!(self) {
            Some(view) => view.say_too(LEFT_TOO_EARLY),
            None => self.state.flash_error(LEFT_TOO_EARLY),
        }
    }

    /// A copy waits for the rest of its file. It is newer than an answer that is
    /// still being read.
    pub(in crate::app) fn wait_to_copy(&mut self, asked: std::sync::Weak<()>) {
        self.give_up_answer();
        self.view.asked_copy = Some(asked);
    }

    /// The user copies something else, which is newer than any copy that waits.
    pub(in crate::app) fn give_up_waiting_copies(&mut self) {
        self.view.asked_copy = None;
        self.give_up_answer();
        self.view.each_pager(|view| {
            if view.drop_copy() {
                view.flash = Some("nothing was copied: press y again".to_owned());
            }
        });
    }

    /// Fall-through: scroll / vi-motion / toggles / close / editor handoff.
    /// A down-scroll in a `^a v` scrollback that had nowhere left to go: leave
    /// scroll mode and snap back to the live pane.
    ///
    /// The same "scroll past the end and you're back" contract the raw
    /// scroll mode already has ([`crate::pane::Pane::scroll_down_or_exit`]), and
    /// the one spyc gives codex's own overlay by sending it `q`. This pager is
    /// spyc's, so there is no key to send — it just closes.
    ///
    /// Gated on `pane_scroll`: a `D` doc, a `:grep` overlay or the scrollback's
    /// own `H` help (which deliberately carries `pane_scroll = false`) must sit
    /// still at their end. The user didn't open those *over* something they are
    /// trying to get back to.
    fn exit_scrollback_past_the_end(&mut self) {
        if self.active_pager_ref().is_some_and(|v| v.pane_scroll) {
            self.close_pane_scroll_pager();
        }
    }

    pub(super) fn handle_pager_motion(&mut self, key: KeyEvent, viewport: u16) -> Vec<Effect> {
        let Some(view) = active_pager_mut!(self) else {
            return Vec::new();
        };
        // Close, save, and the task viewer's pause and continue: what the
        // pager's menu offers too.
        if let Some(action) = PagerAction::of_key(key, view.task_id.is_some(), view.saveable) {
            return self.apply_pager_key(action);
        }
        match key.code {
            KeyCode::Char('/') => view.begin_search(),
            KeyCode::Char('?') => view.begin_search_backward(),
            KeyCode::Char('n') => view.search_repeat(viewport),
            KeyCode::Char('N') => view.search_repeat_opposite(viewport),
            KeyCode::Char(':') => view.jump_buf = Some(String::new()),
            KeyCode::Char(c @ ('[' | ']')) => self.view.pager_pending_bracket = Some(c),
            // vim's fold prefix. Armed here, answered in `handle_pager_bracket`
            // alongside the other chords, so the pager has one place where a
            // two-key sequence completes.
            KeyCode::Char('z') => {
                self.view.pager_pending_z = true;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if !scrolled_down(view, 1, viewport) {
                    self.exit_scrollback_past_the_end();
                }
            }
            KeyCode::Char('k') | KeyCode::Up => view.scroll_by(-1, viewport),
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if !scrolled_down(view, i32::from(viewport) / 2, viewport) {
                    self.exit_scrollback_past_the_end();
                }
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                view.scroll_by(-i32::from(viewport) / 2, viewport);
            }
            KeyCode::Char('f') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if !scrolled_down(view, i32::from(viewport), viewport) {
                    self.exit_scrollback_past_the_end();
                }
            }
            KeyCode::Char('b') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                view.scroll_by(-i32::from(viewport), viewport);
            }
            KeyCode::PageDown | KeyCode::Char(' ') => {
                if !scrolled_down(view, i32::from(viewport), viewport) {
                    self.exit_scrollback_past_the_end();
                }
            }
            KeyCode::PageUp | KeyCode::Char('b') => view.scroll_by(-i32::from(viewport), viewport),
            KeyCode::Char('g') | KeyCode::Home => view.go_top(viewport),
            KeyCode::Char('G') | KeyCode::End => view.go_bottom(viewport),
            KeyCode::Char('l') => view.toggle_line_numbers(),
            KeyCode::Char('|') => {
                // git-view diff/show: flip unified ⇄ side-by-side and
                // re-render from the retained model. A no-op for blame /
                // non-git-view pagers (returns false). Re-borrows `self` (the
                // `view` borrow above is not used in this arm).
                self.dispatch_pager_command(crate::app::pager_stream::PagerStreamCmd::ToggleLayout);
            }
            KeyCode::Char('w') => view.toggle_whitespace(),
            KeyCode::Char('W') => view.toggle_wrap(),
            KeyCode::Char('m') if !view.toggle_markdown() => {
                view.flash = Some("not a markdown file".into());
            }
            KeyCode::Char('f') => {
                view.toggle_full_width();
                // git-view diffs bake fixed-width side-by-side rows at the
                // body width; the toggle changes that width, so re-render the
                // retained model. No-op for plain-text pagers (no stream;
                // wrapping handles width at render). Re-borrows `self` after
                // the `view` use above ends.
                self.dispatch_pager_command(crate::app::pager_stream::PagerStreamCmd::Rerender);
            }
            KeyCode::Char(c @ ('y' | 'Y')) => return self.yank_the_whole_view(c),
            KeyCode::Char('V') => {
                // Double-tap `V` to select. The first `V` arms a line
                // placement cursor at the top visible line; the user
                // moves it (j/k/gg/G/…) to the exact start line, then
                // a second `V` anchors the visual line selection there
                // (placement handler → commit_placement_to_visual_line).
                // Decoupling the anchor from "top of viewport" lets the
                // selection start on a precise line. From the armed
                // selection j/k/G/etc. extend it and `y` yanks the
                // inclusive range.
                view.enter_placement_line();
                view.flash = Some("select: j/k move to start line · V anchor · Esc cancel".into());
            }
            KeyCode::Char('v') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                // ^v — enter placement mode. The user moves a
                // cursor with vi motions (hjkl, w/b, 0/$, gg/G)
                // and presses ^v again to commit to a visual
                // block selection at that anchor — or `V` to
                // commit to Line visual at the cursor's row.
                // `Esc` cancels.
                //
                // The old "anchor at top visible line immediately"
                // behaviour was awkward when the user wanted the
                // anchor anywhere other than the top of the
                // viewport; placement makes the anchor explicit.
                view.enter_placement();
                view.flash = Some(
                    "placement: hjkl/w/b/0/$/gG to move · ^v block · V line · Esc cancel".into(),
                );
            }
            KeyCode::Char('p') => {
                // Hand the file off to $PAGER (default less) via full
                // TTY takeover. Same suspend_tui / resume_tui dance as
                // `v` for $EDITOR. Right tool for huge files past our
                // in-app cap, or for users who want less's specific
                // search / mark / pipe-out features.
                let Some(ref src) = view.source_path else {
                    view.flash = Some("no source file (try `s` to save first)".into());
                    return Vec::new();
                };
                let argv = shell::resolve_pager();
                let pager_cmd = argv.join(" ");
                let path_quoted = super::file_view::quoted_for_pager(src);
                self.clear_pager();
                self.view.needs_full_repaint = true;
                return sh_c(&format!("{pager_cmd} {path_quoted}"), false);
            }
            KeyCode::Char('v') if view.waits_for_the_rest("v") => {}
            KeyCode::Char('v') => {
                let argv = shell::resolve_editor();
                if argv.is_empty() {
                    view.flash = Some("no $VISUAL or $EDITOR set".to_string());
                    return Vec::new();
                }
                let editor_cmd = argv.join(" ");
                // Preserve the v1.5 mount + pane_scroll across the
                // editor round-trip so a `v` from the lower-pane
                // scrollback pager doesn't return as a centred
                // overlay (reported as a regression).
                let (scroll, mount, pane_scroll) =
                    (view.reading_line_as_opened(), view.mount, view.pane_scroll);

                // Top-pane pager (D) with a real source path: route
                // the editor through the same top-overlay path as `V`
                // from the file list, so the bottom pane stays visible
                // for the editor session. Other mounts (overlay /
                // lower-pane) and the temp-file edit path keep the
                // full-screen Spawn flow.
                if matches!(mount, crate::ui::pager::Mount::TopPane)
                    && let Some(src) = view.source_path.clone()
                {
                    // The pager's source *is* the staged copy when it was opened on
                    // an archive member, so this hands a member to an editor
                    // without going through `open_member`: a private copy of it.
                    let Some(src) = self.editor_file(&src) else {
                        return Vec::new();
                    };
                    let cmd = format!(
                        "{editor_cmd} {}",
                        shell::shell_quote(&src.display().to_string())
                    );
                    self.clear_pager();
                    self.view.needs_full_repaint = true;
                    // Routes to the focused column's overlay slot (`b` gets its
                    // own), auto-dismiss on exit, focus the editor.
                    self.spawn_top_overlay(&cmd, &src);
                    return Vec::new();
                }

                // Determine the file to edit and the return state.
                let source = view.source_path.clone();
                let (edit_path, pager_return) = if let Some(ref src) = source {
                    (
                        src.clone(),
                        PagerReturn::SourceFile {
                            path: src.clone(),
                            scroll,
                            mount,
                            pane_scroll,
                        },
                    )
                } else {
                    let title = view.title.clone();
                    match pager_text_for_the_editor(view) {
                        Ok(tmp) => (
                            tmp.clone(),
                            PagerReturn::TempFile {
                                path: tmp,
                                title,
                                scroll,
                                mount,
                                pane_scroll,
                            },
                        ),
                        Err(e) => {
                            self.state.flash_error(format!("write temp: {e:#}"));
                            return Vec::new();
                        }
                    }
                };
                // A pager opened on an archive member holds the staged copy as its
                // source, so this hands a member to an editor without going through
                // `open_member`: a private copy of it. (After the `view` borrow,
                // which the editor path above still needs.)
                let Some(edit_path) = self.editor_file(&edit_path) else {
                    return Vec::new();
                };
                self.view.project_mut().pending_pager_return = Some(pager_return);
                // A scrollback `v` lives in `view.scroll_pager`, which
                // `clear_pager` (top slot only) wouldn't touch — clear ITS slot
                // so it isn't orphaned, keeping the pane in scroll mode for the
                // round-trip (the editor return reseats it via
                // `restore_scroll_pager_view`).
                if pane_scroll {
                    self.view.project_mut().scroll_pager = None;
                } else {
                    self.clear_pager();
                }
                self.view.needs_full_repaint = true;
                return sh_c(
                    &format!(
                        "{editor_cmd} {}",
                        shell::shell_quote(&edit_path.display().to_string())
                    ),
                    false,
                );
            }
            KeyCode::Char('H') | KeyCode::F(1) => self.show_pager_help(),
            KeyCode::Char('r') if view.pane_scroll => {
                // Reload a transcript or thinking scrollback: re-resolve +
                // re-read + render off-thread (an agent keeps appending, so the
                // snapshot goes stale). (`view`'s borrow ends at the guard.)
                self.reload_pane_scroll_pager();
            }
            KeyCode::Char('t') if view.pane_scroll => {
                // Toggle agent tool-use / tool-result lines in a transcript
                // scrollback, then re-render with the new setting. (`view`'s
                // borrow ends at the guard.)
                self.toggle_scrollback_tool_calls();
            }
            KeyCode::Char('c') if view.pane_scroll => self.toggle_scrollback_times(),
            KeyCode::Char('T') if view.pane_scroll => {
                // Flip this scrollback between the terminal capture and the
                // agent's transcript. Capital `T` beside lowercase `t`: both are
                // "change what this view shows", and the pair reads as one idea.
                self.flip_scrollback_source();
            }
            // Mermaid diagram on screen: `o` opens it full-res in the OS viewer
            // (Preview.app / xdg-open); `i` renders it as a full-screen image
            // overlay inside spyc (graphics terminals). Both render off-thread
            // via `Effect::RenderMermaid`; `apply_image_outcomes` installs the
            // result + flashes status. `.map(...)` ends the immutable borrow
            // before we mutate `flash`. See docs/archive/MERMAID_PAGER_PLAN.md.
            KeyCode::Char('o' | 'i') => {
                use crate::app::mermaid_ops::{MermaidMode, MermaidRenderOp};
                match view.visible_mermaid_block().map(|b| b.source.clone()) {
                    Some(source) => {
                        view.flash = Some("rendering mermaid diagram\u{2026}".to_string());
                        let mode = if key.code == KeyCode::Char('i') {
                            let (cols, rows) = self.view.term_size;
                            // Reserve the bottom row for the dismiss hint, so the
                            // protocol is sized to the *actual* draw area — else
                            // ratatui-image's Image refuses to render (size > area).
                            MermaidMode::View {
                                cols,
                                rows: rows.saturating_sub(1),
                                // Dark by default — reads best in a terminal.
                                dark: true,
                            }
                        } else {
                            MermaidMode::Open
                        };
                        return vec![Effect::RenderMermaid(MermaidRenderOp { source, mode })];
                    }
                    None => {
                        view.flash = Some(
                            "no mermaid diagram in view (toggle rendered with `m`)".to_string(),
                        );
                    }
                }
            }
            _ => {}
        }
        Vec::new()
    }

    /// `q`, `Q` or `Esc`: close the pager that owns input, restoring what it
    /// covered where it covered something (a split's preview closes the
    /// split, a help view gives back what it was opened over).
    pub(super) fn close_pager_by_key(&mut self) {
        // A help, in the bottom slot over a scrollback or in the shared one
        // over a pager, or an agent's posts over the board: close just that, and what it covers comes back
        // with its mount, its place and its `pane_scroll` flag. Going through
        // `pager_history` would lose the views it leaves out (`no_history`)
        // and pop a stale file viewer instead. First, so that a preview's help
        // doesn't close its split nor a transcript's its scroll mode.
        let gives_back = |view: &PagerView| view.is_help() || view.covered.is_some();
        if self.active_pager_ref().is_some_and(gives_back) {
            let scrollback = self.active_pager_slot() == PagerSlot::Scrollback;
            let project = self.view.project_mut();
            let slot = if scrollback {
                &mut project.scroll_pager
            } else {
                &mut project.pager
            };
            *slot = slot.take().and_then(|help| help.covered).map(|view| *view);
            self.view.pager_pending_bracket = None;
            self.view.needs_full_repaint = true;
            return;
        }
        // A focused right-split preview: q/Esc closes the whole split
        // (drop the preview + clear the shape), not just the pager.
        if self.right_column_focused() {
            self.close_vsplit();
            return;
        }
        // v1.5 pane-scroll pager: snap the underlying pty
        // back to live and clear the divider's [SCROLL]
        // indicator. The pager is closed in the regular
        // path below. (`active_pager_ref` so a focused bottom
        // scrollback in `view.scroll_pager` is what's checked,
        // not the top pager.)
        if self.active_pager_ref().is_some_and(|v| v.pane_scroll) {
            self.close_pane_scroll_pager();
            return;
        }
        // Task viewer special close: if the viewed task has
        // exited (and the user has seen it), promote -- snapshot
        // its rendered view into buffer history and drop the
        // task from the bg list. Running tasks stay in bg, and so
        // do those let go, whose programs may run on (#1806).
        // Reads the ACTIVE pager (the focused column's), not a hardcoded
        // `view.pager` — else closing `b`'s pager would promote `a`'s task.
        let promote_task: Option<u32> = self.active_pager_ref().and_then(|v| {
            let id = v.task_id?;
            let task = self
                .runtime
                .background_tasks
                .tasks
                .iter()
                .find(|t| t.id == id)?;
            if task.viewed_in_task_viewer
                && !matches!(task.status, TaskStatus::Running)
                && !task.status.let_go()
            {
                Some(id)
            } else {
                None
            }
        });
        if let Some(id) = promote_task {
            if let Some(task) = self.runtime.background_tasks.take(id) {
                let mut snapshot = Self::build_task_viewer_for(id, &task);
                snapshot.task_id = None; // not a live viewer anymore
                snapshot.no_history = false; // must be eligible for history
                self.view.project_mut().pager_history.push(snapshot);
                // Reap the child handle if still around (already
                // wait()'d when EOF arrived; this is just to drop
                // the writer/rx). Implicit via task drop.
                drop(task);
            }
            // Don't double-push the original viewer.
            self.clear_pager();
        } else {
            // Save eligible pagers to history before closing. Operates
            // on the ACTIVE pager (the focused column's slot), so closing
            // `b`'s pager doesn't evict `a`'s — a hardcoded
            // `view.pager.take()` here closed both columns at once.
            let eligible = self.active_pager_ref().is_some_and(|v| {
                let done = !v.streaming || v.loading.is_some();
                v.picker.is_none() && v.picker_cursor.is_none() && done
            });
            if eligible {
                // Persist scroll BEFORE the take — otherwise the take
                // leaves the slot None and `remember_pager_position`'s
                // save is a no-op (file pagers closed via Esc/q would
                // never get their scroll saved to disk).
                let slot = self.active_pager_slot();
                self.remember_pager_position();
                if let Some(v) = self.take_active_pager() {
                    self.view.project_mut().pager_history.push(v);
                }
                // The rest of `clear_pager`'s teardown (the slot is
                // already empty after the take). Only the left/single
                // slot uses `overlay_column`; closing `b`'s pager must
                // NOT unpin a still-open pager in `a`.
                if !matches!(slot, crate::app::pager_handler::PagerSlot::Right) {
                    self.unpin_overlay_column();
                }
                self.recompute_focus();
            } else {
                self.clear_pager();
            }
        }
        self.clear_pending_pickers();
        self.view.pager_pending_bracket = None;
        self.view.needs_full_repaint = true;
    }

    /// `H` / F1: the help for the focused pager, over what it covers so that
    /// Esc/q gives that back. A list has one of its own, and `H` there turns to the
    /// pager's keys and back.
    fn show_pager_help(&mut self) {
        use crate::ui::pager::{
            Mount, SCROLLBACK_HELP_TITLE, build_pager_help, build_scrollback_help,
        };
        // What the new page goes over: what a help covers stays covered.
        let covered = |slot: &mut Option<PagerView>| {
            let view = slot.take()?;
            if view.is_help() {
                view.covered
            } else {
                Some(Box::new(view))
            }
        };
        let theme = &self.view.theme;
        if self.active_pager_slot() == PagerSlot::Scrollback {
            // A scrollback has its own help, in its slot so that it keeps the
            // slot's focus and routing. `H` again turns to the pager's keys
            // and back.
            let slot = &self.view.project().scroll_pager;
            let mut help = match slot.as_ref().map(|v| v.title.as_str()) {
                Some(SCROLLBACK_HELP_TITLE) => build_pager_help(theme),
                _ => build_scrollback_help(theme),
            };
            help.mount = Mount::LowerPane;
            let slot = &mut self.view.project_mut().scroll_pager;
            *slot = Some(help.over(covered(slot)));
        } else {
            let list = self.view.project().pager.as_ref().and_then(|view| {
                if view.help_of.is_some() {
                    return None;
                }
                let under_help = view.covered.as_deref().filter(|_| view.is_help());
                under_help.unwrap_or(view).list_keys
            });
            let (width, height) = self.view.term_size;
            let area = ratatui::layout::Rect::new(0, 0, width, height);
            let help = list.map_or_else(
                || build_pager_help(theme),
                |keys| PagerView::list_help(keys, area, theme),
            );
            let slot = &mut self.view.project_mut().pager;
            *slot = Some(help.over(covered(slot)));
        }
        self.view.needs_full_repaint = true;
    }

    /// `c` in a scrollback: show or hide its times, and keep the choice for
    /// every scrollback mounted after it, a reload's included. A view with no
    /// times has no choice to keep: one reopened after `v` shows the default.
    fn toggle_scrollback_times(&mut self) {
        if let Some(view) = active_pager_mut!(self) {
            view.toggle_times_saying_so();
            if view.display_only.has_times() {
                self.view.transcript_show_times = view.show_times;
            }
        }
    }
}

/// Scroll `view` down by `delta` and report whether it actually moved.
///
/// `false` means it was already at the end. Deliberately derived from the scroll
/// position rather than from a separate "am I at the bottom?" computation:
/// `scroll_by` already clamps against `scroll_max`, and a second derivation of
/// where the bottom is would be free to disagree with the first — which is how a
/// view ends up either refusing to exit or exiting one line early.
pub(super) fn scrolled_down(view: &mut PagerView, delta: i32, viewport: u16) -> bool {
    let before = view.top_place();
    view.scroll_by(delta, viewport);
    view.top_place() != before
}

#[cfg(test)]
mod tests {
    use super::super::super::App;
    use crate::pane::jar::test_dir::TestDir;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn down() -> KeyEvent {
        KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)
    }

    fn fifty_lines() -> Vec<ratatui::text::Line<'static>> {
        (0..50).map(|i| format!("line {i}").into()).collect()
    }

    /// **Scrolling down past the end of a `^a v` scrollback returns you to the
    /// live pane.** The same contract the raw scroll mode has, and the one
    /// spyc gives codex's own overlay by sending it `q` — this pager is spyc's, so
    /// it just closes. Without it the user is parked at `[EOF]` hunting for `Esc`.
    #[test]
    fn scrolling_past_the_end_of_a_scrollback_returns_to_the_live_pane() {
        let tmp = TestDir::new("js");
        crate::state::with_state_root(tmp.path(), || {
            let dir = tmp.path().join("work");
            std::fs::create_dir(&dir).unwrap();
            let mut app = App::test_app_in_jars(dir, &tmp);
            app.open_landed_tab("cat");
            app.install_lower_pane_scroll_view(" pane (history)".to_string(), fifty_lines(), None);
            assert!(
                app.view.project().scroll_pager.is_some(),
                "the scrollback mounted"
            );

            // Mid-history: the scroll moves, so it must NOT close.
            app.handle_pager_motion(down(), 10);
            assert!(
                app.view.project().scroll_pager.is_some(),
                "a scroll with somewhere to go must not exit"
            );

            // Park at the very end, then one more down.
            if let Some(v) = app.view.project_mut().scroll_pager.as_mut() {
                v.scroll_by(1000, 10);
            }
            app.handle_pager_motion(down(), 10);
            assert!(
                app.view.project().scroll_pager.is_none(),
                "a down-scroll with nowhere to go exits back to the live pane"
            );
        });
    }

    /// The gate: a pager that is NOT a pane scrollback (a `D` doc, a `:grep`
    /// overlay, the scrollback's own `H` help) sits still at its end. Nothing
    /// behind it is being reached for, so closing on a stray down-scroll would
    /// only lose the user's place.
    #[test]
    fn a_non_scrollback_pager_stays_open_at_its_end() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let dir = tmp.path().join("work");
            std::fs::create_dir(&dir).unwrap();
            let mut app = App::test_app(dir);
            let mut view =
                crate::ui::pager::PagerView::new_styled("doc".to_string(), fifty_lines());
            view.mount = crate::ui::pager::Mount::TopPane;
            assert!(!view.pane_scroll, "a `D` doc is not a pane scrollback");
            view.scroll_by(1000, 10);
            app.view.project_mut().pager = Some(view);

            app.handle_pager_motion(down(), 10);
            assert!(
                app.view.project().pager.is_some(),
                "only a pane scrollback exits on a down-scroll past the end"
            );
        });
    }

    /// **`c` in a transcript scrollback hides its time gutter and shows it
    /// again,** saying which each time.
    #[test]
    fn c_toggles_a_transcript_scrollbacks_times() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let dir = tmp.path().join("work");
            std::fs::create_dir(&dir).unwrap();
            let mut app = App::test_app(dir);
            let mut view =
                crate::ui::pager::PagerView::new_styled("transcript".to_string(), fifty_lines());
            view.mount = crate::ui::pager::Mount::LowerPane;
            view.pane_scroll = true;
            view.display_only.set_time(0, "09:00".to_owned());
            app.view.project_mut().scroll_pager = Some(view);
            app.state.active_project_mut().focus = crate::app::state::Focus::Pane;

            let c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE);
            let shown = |app: &App| {
                let view = app.view.project().scroll_pager.as_ref().expect("the view");
                (view.show_times, view.flash.clone())
            };
            app.handle_pager_motion(c, 10);
            assert_eq!(shown(&app), (false, Some("times: off".to_owned())));
            app.handle_pager_motion(c, 10);
            assert_eq!(shown(&app), (true, Some("times: on".to_owned())));
        });
    }

    /// **`c`'s choice holds when the scrollback is rebuilt** (#2292): `r` and
    /// `t` mount a fresh view, and it shows the times only if `c` last left
    /// them showing.
    #[test]
    fn c_holds_across_a_rebuilt_scrollback() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let dir = tmp.path().join("work");
            std::fs::create_dir(&dir).unwrap();
            let mut app = App::test_app(dir);
            let c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE);
            // What `r` and `t` do once the worker has read the transcript
            // again: mount a fresh view and fill it with timed lines.
            let rebuild = |app: &mut App| {
                app.install_lower_pane_scroll_view(
                    " claude (transcript)".to_owned(),
                    fifty_lines(),
                    None,
                );
                app.view
                    .project_mut()
                    .scroll_pager
                    .as_mut()
                    .expect("the view")
                    .display_only
                    .set_time(0, "09:00".to_owned());
            };
            let shown = |app: &App| {
                app.view
                    .project()
                    .scroll_pager
                    .as_ref()
                    .expect("the view")
                    .show_times
            };

            rebuild(&mut app);
            assert!(shown(&app), "times show by default");
            app.handle_pager_motion(c, 10);
            rebuild(&mut app);
            assert!(!shown(&app), "a rebuild keeps the times hidden");
            app.handle_pager_motion(c, 10);
            rebuild(&mut app);
            assert!(
                shown(&app),
                "and keeps them shown once `c` shows them again"
            );

            // `c` hides them again; then, on a scrollback with no times (as
            // one reopened after `v` is), it has nothing to toggle, and a
            // rebuild still keeps them hidden.
            app.handle_pager_motion(c, 10);
            let mut untimed =
                crate::ui::pager::PagerView::new_styled("doc".to_owned(), fifty_lines());
            untimed.mount = crate::ui::pager::Mount::LowerPane;
            untimed.pane_scroll = true;
            app.view.project_mut().scroll_pager = Some(untimed);
            app.handle_pager_motion(c, 10);
            rebuild(&mut app);
            assert!(
                !shown(&app),
                "a `c` with no times to toggle changes nothing"
            );
        });
    }
}
