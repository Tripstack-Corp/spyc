//! The main draw pass (`render_inner`): paints the composed frame for every
//! branch — `;cmd`/`$EDITOR` top-overlay, a `TopPane`/`LowerPane`-mounted
//! pager, and the default status-bar + file-list + prompt + bottom-pane
//! layout — plus the centred `Overlay` pager and the harpoon menu on top.
//! Split from `app/render.rs` verbatim; an `impl App` child module reading
//! App's private state via the descendant-module rule.

use ratatui::Frame;

use crate::pane::PaneWidget;
use crate::ui::list_view::ListView;
use crate::ui::pager;
use crate::ui::status::StatusBar;

use crate::app::{App, FlashKind, FlashMessage, FrameLayout, Mode, path_basename_display, state};

/// What the prompt row shows: the open prompt, else a flash, else the
/// chord-arming hint or a folder slow to open.
enum PromptRow<'a> {
    Prompt(&'a crate::app::Prompt),
    Flash(&'a FlashMessage),
    Waiting(String),
}

impl App {
    pub(super) fn render_inner(&self, frame: &mut Frame, layout: FrameLayout) {
        self.render_agent_hud_strip(frame, layout.agent_hud);
        // `layout` and the list rows/grid are settled by `prepare_frame`
        // before this draw pass; this method only paints.

        // If a top-overlay pty is active (`;top`, `;vim`, etc.), it
        // replaces the entire spyc area. Status, list, and prompt are
        // hidden; only the overlay + divider + bottom pane render.
        if let Some(overlay) = self.runtime.project().top_overlay.as_ref() {
            self.render_top_overlay_branch(frame, layout, overlay);
            return;
        }

        // A `TopPane`-mounted pager (today: only `D` opening a file in-pager)
        // replaces the status + list + prompt area, just like the `;cmd` top
        // overlay does, so the bottom pane (claude / zsh) keeps running visibly
        // below. The pager's own title bar provides the visual identity; status
        // / prompt rows aren't drawn behind it. While the pager-help overlay is
        // open, the pager it covers (given back on dismiss) still owns its
        // slot — draw that under it so the user doesn't see the pane
        // "jump" back to live-pty / file-list rendering for the lifetime of the
        // help overlay.
        if self.top_pane_pager_is_open() {
            // Same spyc-unit region as the `;cmd` overlay above (see the
            // `top_unit` note); anchoring at `status.y` panics under
            // `status_position = "bottom"`.
            let top_area = layout.top_unit;
            if let Some(view) = self.top_pager_under_help() {
                crate::ui::pager::render(frame, top_area, view, &self.view.theme);
                // The pager lives in the left (or only) column (`overlay_column`)
                // and fades whenever that column lacks the keys, as the list it
                // replaces does: a `D` in `a` fades on `^a l` to `b`, and on
                // `^a j` to the pane, split or not.
                if self.view.dim_inactive && !self.column_focused(state::Side::Left) {
                    self.dim_region(frame, top_area);
                }
            }
            // Divider + bottom region render normally below. The bottom region
            // is the `^a v` scrollback (`view.scroll_pager`) if open, else the
            // live pane — so a `D` top pager and a bottom scrollback coexist.
            let displaced = self.displaced_prompt_row(&layout);
            if let Some(divider_rect) = layout.divider
                && displaced != Some(divider_rect)
            {
                self.render_pane_status_line(frame, divider_rect);
            }
            if let Some(rect) = layout.pane {
                self.render_bottom_region(frame, rect, false);
            }
            // The TopPane pager (`top_unit`) is scoped to the focused column
            // when a vertical split is open; keep the OTHER column visible
            // beside it.
            self.render_column_beside_overlay(frame, &layout);
            // As in the overlay branch above.
            if self.state.active_project().vsplit.is_some() {
                self.render_prompt_line(frame, layout.prompt);
            } else if let Some(rect) = displaced {
                frame.render_widget(ratatui::widgets::Clear, rect);
                self.render_prompt_line(frame, rect);
            }
            // The TopPane branch returns early — if the pager-help
            // overlay is up over a TopPane pager, render it here on
            // top of the just-drawn slot before returning. The
            // standard branch's centred-overlay tail (further down)
            // never runs in this path.
            let top = self.view.project().pager.as_ref();
            if let Some(help) = top.filter(|view| view.is_help()) {
                crate::ui::pager::render(frame, frame.area(), help, &self.view.theme);
            }
            return;
        }

        self.render_status_bar(frame, &layout);

        // When the right column is zoomed (`^a z` on the preview), the preview
        // fills the body instead of the list — the pane is collapsed exactly
        // like `TopList`, but the body renders `view.right_pager`.
        if self.state.active_project().pane.zoom == state::ZoomTarget::RightColumn
            && let Some(view) = self.view.project().right_pager.as_ref()
        {
            crate::ui::pager::render(frame, layout.list, view, &self.view.theme);
        } else {
            self.render_left_list(frame, layout.list);
        }

        // Right column of a vertical split (the live-reloading preview): its
        // own slot (`view.right_pager`) painted into `layout.right`, coexisting
        // with the top/bottom region pagers, plus the 1-column vertical
        // divider. Both are `None` until a split is open, so single-column is a
        // no-op here.
        self.render_right_split(frame, &layout);

        // The bottom region is the `^a v` scrollback pager
        // (`view.scroll_pager`, a `LowerPane` snapshot) when one is open — it
        // replaces the pty widget while the pty runs off-screen — else the live
        // pane. Drawn by the shared `render_bottom_region` helper so it works
        // identically whether the top region is the file list or a `D` pager.
        // The scrollback lives in its own slot, independent of the help
        // overlay's `view.pager` stash.
        if let Some(rect) = layout.pane {
            self.render_bottom_region(frame, rect, false);
            // output_dirty cleared in `prepare_panes`.
        }
        // Cursor placement for the bottom-pane branch is folded into the
        // `with_frame` block above (grid + cursor of one moment).

        if let Some(divider_rect) = layout.divider {
            self.render_pane_status_line(frame, divider_rect);
        }

        self.render_prompt_line(frame, layout.prompt);

        // Pager comes after list but before help (help always wins).
        // `LowerPane` and `TopPane` mounts already rendered into
        // their slots above; only `Overlay` mount hits this centred
        // render path.
        self.render_modal_pager(frame, layout.prompt);

        // Harpoon menu overlay — modal, drawn on top of everything
        // except the activity monitor.
        if self.view.harpoon_menu.is_some() {
            self.render_harpoon_menu(
                frame,
                layout.divider.map(|r| r.y),
                layout.vdivider.map(|r| r.x),
            );
        }

        // Agent image gallery — same modal popup treatment as harpoon.
        if self.view.image_gallery.is_some() {
            self.render_image_gallery(
                frame,
                layout.divider.map(|r| r.y),
                layout.vdivider.map(|r| r.x),
            );
        }
    }

    /// Draw the centred `Overlay` pager, if one is open. A question on the
    /// prompt row, `row`, is drawn over a `!` command's: it takes the keys there
    /// (`route::route_input`).
    fn render_modal_pager(&self, frame: &mut Frame, row: ratatui::layout::Rect) {
        let Some(view) = self.view.project().pager.as_ref() else {
            return;
        };
        if !matches!(view.mount, crate::ui::pager::Mount::Overlay) {
            return;
        }
        pager::render(frame, frame.area(), view, &self.view.theme);
        if self.capture_is_in_front() && matches!(self.prompt_row(), Some(PromptRow::Prompt(_))) {
            self.view.confirm_choices.borrow_mut().clear();
            frame.render_widget(ratatui::widgets::Clear, row);
            self.render_prompt_line(frame, row);
        }
    }

    /// Draw the bottom region into `rect`: the `^a v` scrollback pager
    /// (`view.scroll_pager`) when one is open, else the live pty pane. Shared
    /// by all three top-region branches (file list, `D` TopPane pager, and the
    /// `;cmd`/`$EDITOR` overlay) so a top surface and a bottom scrollback
    /// coexist — routing it through here is what keeps `^a v` working under an
    /// open overlay. Cursor placement comes from the frame the pane was drawn
    /// from (grid + cursor of one moment — no off-by-one tear during fast
    /// input). `suppress_cursor` hides the pty cursor even when the pane is
    /// focused — the overlay branch passes `overlay_awaiting_dismiss` so the
    /// "[process exited — press any key]" frame shows no stray cursor. A modal
    /// pager drawn over the pane has the keys, so it hides the cursor too.
    fn render_bottom_region(
        &self,
        frame: &mut Frame,
        rect: ratatui::layout::Rect,
        suppress_cursor: bool,
    ) {
        if let Some(view) = self.view.project().scroll_pager.as_ref() {
            // The scrollback snapshot owns this rect; the pty runs off-screen.
            // The first-frame scroll snap (pending) is settled in `prepare_panes`.
            // It has the keys exactly when the pane does, and fades as the pane
            // does without them.
            crate::ui::pager::render(frame, rect, view, &self.view.theme);
            if self.view.dim_inactive && !self.state.pane_focused() {
                self.dim_region(frame, rect);
            }
        } else if let Some(tabs) = self.runtime.project().pane_tabs.as_ref() {
            let focused = self.state.pane_focused();
            let held = self.pane_drag_screen(Some(rect));
            if self.view.mouse_selection == Some(super::super::mouse::MouseDragTarget::Pane)
                && let Some(screen) = held
            {
                frame.render_widget(
                    PaneWidget {
                        screen,
                        focused,
                        dimmed: !focused && self.view.dim_inactive,
                        selection: self.pane_selection_screen_coords(),
                    },
                    rect,
                );
                self.view.part_ground(frame.buffer_mut(), rect);
                self.render_paste_preview(frame);
                // Keep the host terminal cursor hidden on this reading surface.
                // PaneWidget still paints a main-screen block from the held grid;
                // live cursor placement resumes on release.
                return;
            }
            if self.render_start_steps(frame, rect) {
                return;
            }
            tabs.active().with_frame(|screen| {
                frame.render_widget(
                    PaneWidget {
                        screen,
                        focused,
                        dimmed: !focused && self.view.dim_inactive,
                        selection: self.pane_selection_on_live_screen(screen, held),
                    },
                    rect,
                );
                if focused && !suppress_cursor && !self.modal_pager_open() {
                    crate::app::util::place_pty_cursor_from_screen(frame, screen, rect);
                }
            });
            self.view.part_ground(frame.buffer_mut(), rect);
            // Quick Select labels paint *over* the live pane widget so the user
            // keeps the output as context, whatever is drawn above the pane.
            self.render_quick_select_overlay(frame, rect);
            self.render_paste_preview(frame);
        }
    }

    /// The top pager, or the one its help covers.
    fn top_pager_under_help(&self) -> Option<&crate::ui::pager::PagerView> {
        let view = self.view.project().pager.as_ref()?;
        if view.is_help() {
            view.covered.as_deref()
        } else {
            Some(view)
        }
    }

    /// A `TopPane` pager (`D`) owns the spyc unit, counting one that the
    /// pager-help overlay covers.
    fn top_pane_pager_is_open(&self) -> bool {
        self.top_pager_under_help()
            .is_some_and(|v| matches!(v.mount, crate::ui::pager::Mount::TopPane))
    }

    /// What the prompt row has to show, if anything. A prompt that draws as a
    /// pop-up (`PromptKind::draws_as_popup`) has none there.
    fn prompt_row(&self) -> Option<PromptRow<'_>> {
        if let Mode::Prompting(p) = &self.state.mode {
            return (!p.kind.draws_as_popup()).then_some(PromptRow::Prompt(p));
        }
        // What a `^d` waits for shows for as long as it does, after what was
        // just said (a quit's warning), and an error alone.
        let waits = self.start_wait_notice();
        match (&self.state.flash, waits) {
            (Some(flash), Some(waits)) if !self.state.error_shows() => {
                return Some(PromptRow::Waiting(format!("{} · {waits}", flash.text)));
            }
            (Some(flash), _) => return Some(PromptRow::Flash(flash)),
            (None, Some(waits)) => return Some(PromptRow::Waiting(waits)),
            (None, None) => {}
        }
        let arming = self.state.resolver.pending_display();
        arming
            .or_else(|| self.view.spyc_on_its_way.clone())
            .or_else(|| self.folder_notice())
            .or_else(|| self.image_notice())
            .or_else(|| self.replacing_notice())
            .or_else(|| self.mount_notice())
            .map(PromptRow::Waiting)
    }

    /// A frame was written: its flash has been drawn, unless something hid it.
    pub(in crate::app) fn note_flash_drawn(&mut self) {
        if self.flash_in_sight() {
            self.note_restart_told();
            self.state.note_flash_drawn();
        }
    }

    /// Whether the flash was in the last frame: on its row, with no pager or
    /// image over that.
    fn flash_in_sight(&self) -> bool {
        let Some(PromptRow::Flash(flash)) = self.prompt_row() else {
            return false;
        };
        let rows = self.view.chrome_rows.borrow();
        let holds = |row: &&crate::app::mouse::ChromeRow| matches!(&row.line.spans[..], [text] if text.content == flash.text);
        let Some(row) = rows.iter().find(holds) else {
            return false;
        };
        let (width, height) = self.view.term_size;
        let covers = |pager: &pager::PagerView| {
            let frame = ratatui::layout::Rect::new(0, 0, width, height);
            let over = pager::pager_inner_area(frame, pager);
            (over.y..over.y + over.height).contains(&row.y)
        };
        let pager = self.view.project().pager.as_ref();
        self.view.image_view.is_none()
            && !pager.is_some_and(|pager| self.modal_pager_open() && covers(pager))
    }

    /// Where the prompt row goes while a full-screen `V` editor or `D` pager
    /// paints over it: the pane's tab bar, which gives way as the status bar
    /// does for a zoomed pane, so the surface's own text is never covered; with
    /// no pane open, the surface's last row. `None` when the row is idle, when
    /// nothing covers it, or in a split, which reserves the row below its
    /// columns.
    pub(crate) fn displaced_prompt_row(
        &self,
        layout: &FrameLayout,
    ) -> Option<ratatui::layout::Rect> {
        let covered = self.runtime.project().top_overlay.is_some() || self.top_pane_pager_is_open();
        if !covered || self.state.active_project().vsplit.is_some() || self.prompt_row().is_none() {
            return None;
        }
        let top = layout.top_unit;
        Some(layout.divider.unwrap_or(ratatui::layout::Rect {
            y: top.y + top.height.saturating_sub(1),
            height: top.height.min(1),
            ..top
        }))
    }

    /// Paint the prompt/flash/arming line into `rect` (the spyc command line),
    /// or the keys of the view in use when [`Self::prompt_row`] is idle. Called
    /// by the default draw and by the overlay / `D`-pager branches, which return
    /// early.
    fn render_prompt_line(&self, frame: &mut Frame, rect: ratatui::layout::Rect) {
        use ratatui::{
            style::{Modifier, Style},
            text::{Line, Span},
        };
        match self.prompt_row() {
            Some(PromptRow::Prompt(p)) => {
                // Same wrapping PromptLine::render would do, but drawn row-by-row
                // through the chrome funnel so the text is selectable. A long `:`
                // command wraps, and each visible row is independently selectable.
                let line = self.prompt_line(p);
                self.record_confirm_choices(p, &line, rect);
                self.draw_chrome_rows(frame, rect, line.wrapped_lines(rect.width));
            }
            Some(PromptRow::Flash(flash)) => {
                let color = match flash.kind {
                    // Progress reads as info: the difference is how long it lives,
                    // not how it looks.
                    FlashKind::Info | FlashKind::Progress(_) => self.view.theme.take,
                    FlashKind::Error => self.view.theme.cursor_bg,
                };
                let text = crate::ui::before_a_cut_command(&flash.text, rect.width.into());
                let line = Line::from(Span::styled(
                    text.to_owned(),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ));
                // A flashed error is the single most copy-worthy string spyc
                // produces — it carries the whole `source()` chain (see the
                // `flashed_errors_render_their_whole_chain` guard), and it is
                // exactly what someone pastes into a bug report.
                self.draw_chrome_line(frame, rect, line);
            }
            Some(PromptRow::Waiting(pending)) => {
                let line = Line::from(Span::styled(
                    pending,
                    Style::default()
                        .fg(self.view.theme.prompt_prefix)
                        .add_modifier(Modifier::BOLD),
                ));
                self.draw_chrome_line(frame, rect, line);
            }
            None => {
                // Not chrome to select: a hint, with nothing worth a copy.
                if let Some(line) = self.view_keys_line(rect.width) {
                    frame.render_widget(ratatui::widgets::Paragraph::new(line), rect);
                }
            }
        }
    }

    /// Record where a single-key confirm drew the `y` and the `n` of its
    /// choice in `rect`, wrapped as it is drawn, for a click on one.
    fn record_confirm_choices(
        &self,
        prompt: &crate::app::Prompt,
        line: &crate::ui::prompt::PromptLine<'_>,
        rect: ratatui::layout::Rect,
    ) {
        if !Self::answers_on_one_key(&prompt.kind) {
            return;
        }
        let Some((y, n)) = crate::ui::prompt::choice_in(&prompt.prefix) else {
            return;
        };
        let mut choices = self.view.confirm_choices.borrow_mut();
        for (at, key) in [(y, 'y'), (n, 'n')] {
            let Some((row, col)) = line.prefix_cell(rect.width, at) else {
                continue;
            };
            let (Ok(row), Ok(col)) = (u16::try_from(row), u16::try_from(col)) else {
                continue;
            };
            if row < rect.height && col < rect.width {
                choices.push(crate::app::mouse::ChoiceSpan {
                    y: rect.y + row,
                    x: rect.x + col,
                    width: 1,
                    key: crossterm::event::KeyCode::Char(key),
                });
            }
        }
    }

    /// Draw a multi-row chrome surface: one [`Self::draw_chrome_line`] per row,
    /// so each row records itself and paints its own selection. Rows past
    /// `rect.height` are dropped, matching the clipping a single `Paragraph`
    /// over the same rect would apply.
    pub(super) fn draw_chrome_rows(
        &self,
        frame: &mut Frame,
        rect: ratatui::layout::Rect,
        lines: Vec<ratatui::text::Line<'static>>,
    ) {
        for (i, line) in lines.into_iter().enumerate() {
            let Ok(dy) = u16::try_from(i) else { break };
            if dy >= rect.height {
                break;
            }
            let row = ratatui::layout::Rect {
                x: rect.x,
                y: rect.y.saturating_add(dy),
                width: rect.width,
                height: 1,
            };
            self.draw_chrome_line(frame, row, line);
        }
    }

    /// Paint the status bar into `layout.status`. Yields the row to the
    /// prompt/flash/arming line when the bottom pane is zoomed (they share the
    /// single top row, per `compute_layout`'s `pane_pct >= 100` branch). Called
    /// by the default draw and — when a vsplit keeps the status row free above a
    /// column-scoped overlay — by the overlay / TopPane-pager branches.
    fn render_status_bar(&self, frame: &mut Frame, layout: &FrameLayout) {
        let rect = layout.status;
        let prompt_row_occupied = matches!(self.state.mode, Mode::Prompting(_))
            || self.state.flash.is_some()
            || self.state.resolver.pending_display().is_some()
            || self.view.spyc_on_its_way.is_some()
            || self.folder_notice().is_some()
            || self.image_notice().is_some()
            || self.start_wait_notice().is_some();
        if self.state.active_project().pane.zoom == state::ZoomTarget::BottomPane
            && prompt_row_occupied
        {
            return;
        }
        let (path, suffix) = self.header_parts();
        // The user's own file names the project; else its home, hidden unset.
        let project = self.state.active_project();
        let project_label = project.config.project.as_ref().map_or_else(
            || project.home.as_deref().map(path_basename_display),
            |file| Some(file.label.clone()),
        );
        let agent_info = self.active_agent_status();
        let chips = self.project_chips(self.spicy_pulse_color(self.view.agent_anim_frame));
        let stderr_notice = crate::ui::status::stderr_notice(self.state.stderr.unread());
        let menu_key = self.menu_key_on_the_bar(layout.prompt.width);
        let bar = |suffix: &crate::ui::status_flags::Suffix| {
            StatusBar {
                project_home: project_label.as_deref(),
                session_name: self.state.session_name.as_deref(),
                projects: chips.as_ref(),
                path: &path,
                suffix: &suffix.full,
                suffix_short: suffix.short.as_deref(),
                git_info: self.state.cur().git.info.as_deref(),
                agent_info: agent_info.as_deref(),
                theme: &self.view.theme,
                // Non-truecolor terminals (GNU screen) mangle the 🌶️ glyph → red block.
                plain_logo: self.view.color_depth != crate::ui::color_depth::ColorDepth::TrueColor,
                stderr_notice: stderr_notice.as_deref(),
                cooking: self
                    .view
                    .cooking_frame
                    .map(|frame| self.spicy_pulse_color(frame)),
                teach_menu: menu_key.as_deref(),
            }
            .build(rect)
        };
        let mut line = bar(&suffix);
        // Claims with no room for even their short form give way, so they
        // never take the column's other flags off the bar with them.
        let claimed = line.suffix_at.is_some() || self.claimed_field().is_none();
        if !claimed {
            line = bar(&self.header_parts_with(true, claimed).1);
        }
        // The `A` overlay drawn over this row shows the tasks' tag whole or
        // hides it; where it would cut it, the bar leaves it out (#1934).
        if self.overlay_cuts_tasks_tag(frame.area(), rect, &line.line) {
            line = bar(&self.header_parts_with(false, claimed).1);
        } else {
            self.record_status_bar_tasks(rect, line.suffix_at, claimed);
        }
        self.name_other_host(&mut line, frame.area(), layout);
        *self.view.status_row.borrow_mut() = Some(crate::app::mouse::StatusRow {
            y: rect.y,
            x: rect.x,
            width: rect.width,
            segments: line.segments,
        });
        self.draw_chrome_line(frame, rect, line.line);
    }

    /// Draw a single-line chrome surface, recording what was drawn and painting any
    /// mouse selection on it.
    ///
    /// The single funnel for the status bar and the divider, so "what got drawn" and
    /// "what a selection copies" cannot diverge — the copy reads exactly the line
    /// recorded here, including its width-driven truncation.
    pub(in crate::app) fn draw_chrome_line(
        &self,
        frame: &mut Frame,
        area: ratatui::layout::Rect,
        line: ratatui::text::Line<'static>,
    ) {
        use ratatui::widgets::Paragraph;
        self.view
            .chrome_rows
            .borrow_mut()
            .push(crate::app::mouse::ChromeRow {
                y: area.y,
                x: area.x,
                width: area.width,
                line: line.clone(),
            });
        let painted = match self.view.chrome_selection {
            Some(sel) if sel.y == area.y => {
                let (lo, hi) = sel.range();
                crate::ui::line_select::highlight_columns(&line, usize::from(lo), usize::from(hi))
            }
            _ => line,
        };
        frame.render_widget(Paragraph::new(painted), area);
    }

    /// The pane selection as ordered screen coordinates, for the widget.
    ///
    /// Ordered here rather than at drag time so the stored `(anchor, focus)` can
    /// keep its direction — the renderer only ever wants start-before-end. Ordered
    /// as `(row, col)` PAIRS, not per-axis: a backwards drag up-and-right must keep
    /// each column attached to its own row, the same trap `char_endpoints` documents
    /// for the pager.
    fn pane_selection_screen_coords(&self) -> Option<((u16, u16), (u16, u16))> {
        let (a, b) = self.view.pane_selection?;
        Some(if a.0 < b.0 || (a.0 == b.0 && a.1 <= b.1) {
            (a, b)
        } else {
            (b, a)
        })
    }

    fn pane_selection_on_live_screen(
        &self,
        screen: &impl crate::pane::engine::TerminalScreen,
        held: Option<&crate::pane::snapshot::ScreenSnapshot>,
    ) -> Option<((u16, u16), (u16, u16))> {
        let held = held?;
        let ordered = self.pane_selection_screen_coords()?;
        // A released highlight must still identify the bytes copied. Compare
        // with the frame being drawn, so output racing release cannot move it.
        (crate::pane::selection_text(held, ordered.0, ordered.1)
            == crate::pane::selection_text(screen, ordered.0, ordered.1))
        .then_some(ordered)
    }

    /// The inclusive row range to highlight in `side`'s list, if a mouse row
    /// selection is active there. `None` for the other column, so a selection in `a`
    /// never paints in `b`.
    fn list_selection_for(&self, side: state::Side) -> Option<(usize, usize)> {
        self.view
            .list_selection
            .filter(|s| s.side == side)
            .map(|s| s.range())
    }

    /// Paint the left column's file list into `rect`. The bright/focused column
    /// only when the file-pane row owns the keyboard and the right column isn't
    /// the active one (the `ListView` fades on `!focused`); always bright with
    /// dimming off (`^a d`). Shared by the default draw and the "overlay in the
    /// right column" path (which keeps the left list visible beside it).
    fn render_left_list(&self, frame: &mut Frame, rect: ratatui::layout::Rect) {
        // Bright only when dimming is off, or the LEFT column owns the keyboard.
        // `column_focused` (not `right_column_focused`) so opening a pager/editor
        // in `b` — which makes focus `Pager`/`Overlay`, not `FileList` — still
        // dims `a`. (Regression: `a` un-dimmed the moment `b` opened a pager.)
        let list_focused = !self.view.dim_inactive || self.column_focused(state::Side::Left);
        let no_rows = self.no_rows_said(state::Side::Left);
        frame.render_widget(
            ListView {
                rows: &self.view.project().cached_rows,
                claims: self.view.project().claims_of(state::Side::Left),
                cursor: self.state.active_project().left.cursor.index,
                view_top: self.state.active_project().left.cursor.view_top,
                no_rows: &no_rows,
                focused: list_focused,
                theme: &self.view.theme,
                selection: self.list_selection_for(state::Side::Left),
            },
            rect,
        );
    }

    /// Paint the column NOT covered by an open `V`/`D` overlay/pager — which
    /// occupies the *focused* column's `top_unit` — plus the divider. Overlay in
    /// the left column → the right column (commander/preview) shows beside it;
    /// overlay in the right → the left list shows beside it. So a `V`/`D` from
    /// `b` opens inside `b` with `a` still visible (symmetric to editing in `a`).
    fn render_column_beside_overlay(&self, frame: &mut Frame, layout: &FrameLayout) {
        // No split → the overlay is full-width; nothing renders beside it and
        // the status row is part of the overlay region (no status bar).
        if self.state.active_project().vsplit.is_none() {
            return;
        }
        // A column-scoped overlay sits below the shared status row, so keep the
        // status bar visible above both columns. This path runs for the LEFT /
        // single overlay slot (`top_overlay` / `view.pager`), which always scopes
        // to the left column — so the RIGHT column shows beside it (its list /
        // preview, or its OWN `V`/`D` overlay when both columns have one).
        self.render_status_bar(frame, layout);
        self.render_right_split(frame, layout);
    }

    /// Paint the right column of a vertical split (a second commander or the
    /// live preview) into `layout.right` plus the vertical divider — the default
    /// draw path, and (via [`Self::render_column_beside_overlay`]) the path where
    /// a left-column `V`/`;cmd`/`D` keeps the right column visible beside it.
    /// Fades the right when its column isn't the input target. No-op when no
    /// split is open (`right` is `None`).
    fn render_right_split(&self, frame: &mut Frame, layout: &FrameLayout) {
        if let Some(rect) = layout.right {
            let right_focused = self.column_focused(state::Side::Right);
            if let Some(overlay) = self.runtime.project().top_overlay_right.as_ref() {
                // `b`'s own editor / `$PAGER` overlay PTY (`V`/`D`-huge) — covers
                // the column, coexisting with whatever `a` is doing. Bright only
                // when `b` owns the keyboard (dims on `^a h` to `a`). Always
                // auto-dismisses on exit (no "press any key" frame), so no
                // dismiss-prompt branch here.
                overlay.with_frame(|screen| {
                    frame.render_widget(
                        PaneWidget {
                            screen,
                            focused: right_focused,
                            dimmed: !right_focused && self.view.dim_inactive,
                            selection: None,
                        },
                        rect,
                    );
                    if right_focused && !self.modal_pager_open() {
                        crate::app::util::place_pty_cursor_from_screen(frame, screen, rect);
                    }
                });
                self.view.part_ground(frame.buffer_mut(), rect);
            } else if let Some(view) = self.view.project().pager_right.as_ref() {
                // `b`'s own `D` TopPane pager.
                crate::ui::pager::render(frame, rect, view, &self.view.theme);
                if self.view.dim_inactive && !right_focused {
                    self.dim_region(frame, rect);
                }
            } else if let Some(right) = self.state.active_project().right.as_ref() {
                // A second file-commander (`^s`): paint its list, rows + grid
                // settled in `prepare_frame` against the right caches. The
                // ListView fades itself on `!focused`, so no separate dim pass.
                let focused = !self.view.dim_inactive || self.right_column_focused();
                let no_rows = self.no_rows_said(state::Side::Right);
                frame.render_widget(
                    ListView {
                        rows: &self.view.project().right_cached_rows,
                        claims: self.view.project().claims_of(state::Side::Right),
                        cursor: right.cursor.index,
                        view_top: right.cursor.view_top,
                        no_rows: &no_rows,
                        focused,
                        theme: &self.view.theme,
                        selection: self.list_selection_for(state::Side::Right),
                    },
                    rect,
                );
            } else if let Some(view) = self.view.project().right_pager.as_ref() {
                // Otherwise the live-reloading preview (`^a |`).
                crate::ui::pager::render(frame, rect, view, &self.view.theme);
                if self.view.dim_inactive && !self.right_column_focused() {
                    self.dim_region(frame, rect);
                }
            }
        }
        if let (Some(vd), Some(vsplit)) = (layout.vdivider, self.state.active_project().vsplit) {
            let pane_top = layout.divider.or(layout.pane).map(|r| r.y);
            self.render_vsplit_divider(frame, vd, vsplit.mode, pane_top);
        }
    }

    /// Paint the 1-column vertical separator between the left and right columns
    /// of a vertical split: `│` down the column, in the accent colour and bold
    /// beside the region that has the keys, and muted like the pane rule's
    /// unfocused style (`theme.status_suffix`) elsewhere, so the divider points
    /// at where typing goes (#1175). [`super::layout::vsplit_divider_lit_rows`]
    /// decides which rows that is.
    fn render_vsplit_divider(
        &self,
        frame: &mut Frame,
        rect: ratatui::layout::Rect,
        mode: state::VsplitMode,
        pane_top: Option<u16>,
    ) {
        use ratatui::style::{Modifier, Style};
        let focus = (!self.state.pane_focused()).then(|| self.focused_side());
        let lit_rows = super::layout::vsplit_divider_lit_rows(mode, rect, pane_top, focus);
        let lit = Style::default()
            .fg(self.view.theme.prompt_prefix)
            .add_modifier(Modifier::BOLD);
        let muted = Style::default().fg(self.view.theme.status_suffix);
        let buf = frame.buffer_mut();
        for y in rect.y..rect.y.saturating_add(rect.height) {
            if let Some(cell) = buf.cell_mut((rect.x, y)) {
                let style = if lit_rows.contains(&y) { lit } else { muted };
                cell.set_char('│').set_style(style);
            }
        }
    }

    /// Fade an already-painted region by OR-ing the `DIM` modifier into every
    /// cell (SGR 2, ~50% lightness on modern terminals) — the same fade
    /// ListView and PaneWidget use for an unfocused surface. Used to dim the
    /// right preview column when it isn't the input target.
    pub(super) fn dim_region(&self, frame: &mut Frame, rect: ratatui::layout::Rect) {
        let dim = ratatui::style::Style::default().add_modifier(ratatui::style::Modifier::DIM);
        let buf = frame.buffer_mut();
        for y in rect.y..rect.y.saturating_add(rect.height) {
            for x in rect.x..rect.x.saturating_add(rect.width) {
                if let Some(cell) = buf.cell_mut((x, y)) {
                    cell.set_style(dim);
                }
            }
        }
    }

    /// Draw the full-screen image overlay (a mermaid diagram via the pager `i`
    /// key, or an image file opened from the list) on top of everything, with a
    /// verb-hint footer. No-op when no image is up. The `Protocol` was built
    /// off-thread at terminal size by the producer; this is a pure blit
    /// (graphics terminals only). Pure `&self`.
    pub(super) fn render_image_overlay(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let Some(iv) = self.view.image_view.as_ref() else {
            return;
        };
        let protocol = &iv.protocol;
        use ratatui::layout::Rect;
        use ratatui::style::{Modifier, Style};
        use ratatui::text::{Line, Span};
        use ratatui::widgets::{Clear, Paragraph};
        frame.render_widget(Clear, area);
        // Centre the diagram in the region above the one-row dismiss hint.
        // ratatui-image anchors at the rect's top-left, so we place a rect of
        // the protocol's own cell size at the centred offset. `allow_clipping`
        // guards an off-by-one from Fit's cell rounding.
        let avail = Rect {
            height: area.height.saturating_sub(1),
            ..area
        };
        let psize = protocol.size();
        let iw = psize.width.min(avail.width);
        let ih = psize.height.min(avail.height);
        let img_area = Rect {
            x: avail.x + avail.width.saturating_sub(iw) / 2,
            y: avail.y + avail.height.saturating_sub(ih) / 2,
            width: iw,
            height: ih,
        };
        frame.render_widget(
            ratatui_image::Image::new(protocol).allow_clipping(true),
            img_area,
        );
        let hint_area = Rect {
            y: area.y + area.height.saturating_sub(1),
            height: 1,
            ..area
        };
        let style = Style::default()
            .fg(self.view.theme.prompt_prefix)
            .add_modifier(Modifier::BOLD);
        // Footer: transient verb feedback if set, else what this is plus the key
        // hints. `Y` names what it yanks per origin; `c` (theme) is mermaid-only
        // and is offered only there rather than advertising a key that refuses,
        // as `o` does for a file on another host. That one is named beside
        // what is said too, and marked if its host is a production one.
        let far = iv.origin.far();
        let footer = iv.flash.clone().map(|said| match far {
            Some(_) => format!(" {said} \u{00b7} {}", iv.origin.label()),
            None => said,
        });
        let footer = footer.unwrap_or_else(|| {
            let (yank, open) = if iv.origin.mermaid_source().is_some() {
                (
                    "Y copy source \u{00b7} c theme \u{00b7} ",
                    "o open \u{00b7} ",
                )
            } else if far.is_some() {
                ("Y copy path \u{00b7} ", "")
            } else {
                ("Y copy path \u{00b7} ", "o open \u{00b7} ")
            };
            let (w, h) = iv.dims;
            format!(
                " {} · {w}×{h} · s save · y copy image · {yank}b base64 · {open}q/Esc dismiss",
                iv.origin.label()
            )
        });
        let mut spans = vec![Span::styled(footer, style)];
        if far.is_some_and(|far| far.production) {
            let mark = format!(" {} ", crate::ui::theme::PROD);
            let mark = Span::styled(mark, self.view.theme.production());
            spans.insert(0, mark);
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), hint_area);
    }
}

impl App {
    fn render_top_overlay_branch(
        &self,
        frame: &mut Frame,
        layout: FrameLayout,
        overlay: &crate::pane::Pane,
    ) {
        // The overlay occupies the spyc unit above the divider
        // (`top_unit`) — not `status.y + Σheights`, which lands
        // off-screen and panics with `status_position = "bottom"`.
        let overlay_area = layout.top_unit;
        // Overlay resize/drain + the dismissal flag are settled in
        // `prepare_panes` before this draw.
        // Visual focus tracks `state.pane_focused`: false ⇒
        // overlay focused (cursor block, full colour); true ⇒
        // bottom pane focused (overlay dims to half-lightness via
        // PaneWidget's DIM modifier). User toggles with ^a-j/k.
        // The overlay is bright only when it actually owns the keyboard: not
        // the bottom pane, AND (in a vsplit) its own column is focused — so a
        // `V` in `a` dims when `^a l` moves focus to `b`. This is the LEFT /
        // single / no-split overlay slot; the right column's overlay is drawn
        // (and focus-tracked) in `render_right_split`. A modal pager drawn over
        // it has the keys, so the cursor isn't the editor's while it is open.
        let overlay_focused = self.column_focused(state::Side::Left);
        let want_overlay_cursor = overlay_focused
            && !self.view.project().overlay_awaiting_dismiss
            && !self.modal_pager_open();
        overlay.with_frame(|screen| {
            frame.render_widget(
                PaneWidget {
                    screen,
                    focused: overlay_focused,
                    dimmed: !overlay_focused && self.view.dim_inactive,
                    selection: None,
                },
                overlay_area,
            );
            if want_overlay_cursor {
                crate::app::util::place_pty_cursor_from_screen(frame, screen, overlay_area);
            }
        });
        self.view.part_ground(frame.buffer_mut(), overlay_area);
        // Show a dismiss prompt when the subprocess has exited.
        if self.view.project().overlay_awaiting_dismiss && overlay_area.height > 0 {
            use ratatui::{
                style::{Modifier, Style},
                text::{Line, Span},
                widgets::Paragraph,
            };
            let prompt_y = overlay_area.y + overlay_area.height.saturating_sub(1);
            let prompt_rect = ratatui::layout::Rect {
                x: overlay_area.x,
                y: prompt_y,
                width: overlay_area.width,
                height: 1,
            };
            let style = Style::default()
                .fg(self.view.theme.prompt_prefix)
                .add_modifier(Modifier::BOLD);
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "[the program has ended; press any key to continue]",
                    style,
                ))),
                prompt_rect,
            );
        }

        // Divider + bottom region still render normally. The bottom region
        // is the `^a v` scrollback (`view.scroll_pager`) if open, else the
        // live pane — so a top overlay and a bottom scrollback coexist (the
        // shared helper is what makes `^a v` work while an editor is open).
        let displaced = self.displaced_prompt_row(&layout);
        if let Some(divider_rect) = layout.divider
            && displaced != Some(divider_rect)
        {
            self.render_pane_status_line(frame, divider_rect);
        }
        if let Some(rect) = layout.pane {
            // Suppress the pty cursor while the overlay awaits dismissal so
            // the "[process exited — press any key]" frame shows no stray
            // cursor (the overlay's own cursor is suppressed the same way).
            self.render_bottom_region(frame, rect, self.view.project().overlay_awaiting_dismiss);
        }
        // The overlay (`top_unit`) is scoped to the focused column when a
        // vertical split is open; keep the OTHER column (its list / the
        // preview) visible beside it.
        self.render_column_beside_overlay(frame, &layout);
        // This branch returns early, so the prompt line is painted here: into
        // the row a split reserves below its columns, else wherever
        // `displaced_prompt_row` moved it.
        if self.state.active_project().vsplit.is_some() {
            self.render_prompt_line(frame, layout.prompt);
        } else if let Some(rect) = displaced {
            frame.render_widget(ratatui::widgets::Clear, rect);
            self.render_prompt_line(frame, rect);
        }
        // A centred `Overlay` pager (help / grep / git-view / version, …)
        // opened while the editor is up, from the editor or after `^a l` to
        // `b`, owns focus (`decide_focus`) but has no draw site in this
        // branch — paint it on top before returning (mirrors the TopPane
        // branch's help tail below). Without this it's invisible yet still
        // eats input.
        self.render_modal_pager(frame, displaced.unwrap_or(layout.prompt));
    }
}
