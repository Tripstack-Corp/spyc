//! Modal/overlay draw helpers: the centred harpoon menu
//! (`render_harpoon_menu`), the image gallery, the hook-consent pop-up, the
//! chord-hint popup and the visual bell. Split from `app/render.rs` verbatim;
//! an `impl App` child module reading App's private state via the
//! descendant-module rule.

use ratatui::Frame;

use crossterm::event::KeyCode;

use crate::app::{App, Mode, OrphanDiscard, PromptKind};

/// A consent pop-up's answer: its key as drawn, its word, and the key it
/// stands for.
type ConsentAnswer = (&'static str, &'static str, KeyCode);

/// A consent pop-up's title, widest width and answers.
type ConsentFrame = (&'static str, u16, &'static [ConsentAnswer]);

/// [`consent_frame`] for what a second key does to the jars.
const fn discard_frame(asks: &OrphanDiscard) -> ConsentFrame {
    match asks {
        OrphanDiscard::Programs => (
            " spyc: end their programs? ",
            90,
            &[
                ("[Y] ", "shift-y ends them     ", KeyCode::Char('Y')),
                ("[n] ", "no", KeyCode::Char('n')),
            ],
        ),
        OrphanDiscard::Jar => (
            " spyc: discard the jar? ",
            90,
            &[
                ("[Y] ", "shift-y discards     ", KeyCode::Char('Y')),
                ("[n] ", "no", KeyCode::Char('n')),
            ],
        ),
        OrphanDiscard::Jars => (
            " spyc: discard jars? ",
            90,
            &[
                ("[Y] ", "shift-y discards     ", KeyCode::Char('Y')),
                ("[n] ", "no", KeyCode::Char('n')),
            ],
        ),
    }
}

/// A consent pop-up's title, widest width and answers, for each prompt that
/// draws as one; `None` for any other.
const fn consent_frame(kind: &PromptKind) -> Option<ConsentFrame> {
    Some(match kind {
        PromptKind::HookConsent { .. } => (
            " spyc: agent status ",
            68,
            &[
                ("[y] ", "yes     ", KeyCode::Char('y')),
                ("[n] ", "no", KeyCode::Char('n')),
            ],
        ),
        PromptKind::BoardTakeOffConfirm(_) => (
            " spyc: take a thread off the board ",
            76,
            &[
                ("[y] ", "take it off     ", KeyCode::Char('y')),
                ("[n] ", "no", KeyCode::Char('n')),
            ],
        ),
        PromptKind::ProjectTabsConsent { .. } => (
            " spyc: project startup tabs ",
            100,
            &[
                ("[y] ", "run them     ", KeyCode::Char('y')),
                ("[n] ", "no     ", KeyCode::Char('n')),
                ("[Esc] ", "not now", KeyCode::Esc),
            ],
        ),
        PromptKind::OrphanJars { asking: true } => (
            " spyc: jars no spyc owns ",
            90,
            &[("[Esc] ", "leave them", KeyCode::Esc)],
        ),
        PromptKind::OrphanJars { asking: false } => (
            " spyc: jars no spyc owns ",
            90,
            &[
                ("[r] ", "restore     ", KeyCode::Char('r')),
                ("[d] ", "discard     ", KeyCode::Char('d')),
                ("[Esc] ", "not now", KeyCode::Esc),
            ],
        ),
        PromptKind::OrphanJarsDiscard { asks } => discard_frame(asks),
        PromptKind::OlderUpgrade => (
            " spyc: an older spyc is installed ",
            76,
            &[
                ("[y] ", "move to it     ", KeyCode::Char('y')),
                ("[n] ", "no, stay", KeyCode::Char('n')),
            ],
        ),
        PromptKind::TakeSession => (
            " spyc: take a session from its terminal ",
            76,
            &[
                ("[y] ", "bring it here     ", KeyCode::Char('y')),
                ("[n] ", "no, leave it", KeyCode::Char('n')),
            ],
        ),
        PromptKind::DisconnectHost(_) => (
            " spyc: disconnect a host ",
            76,
            &[
                ("[y] ", "disconnect     ", KeyCode::Char('y')),
                ("[n] ", "no", KeyCode::Char('n')),
            ],
        ),
        PromptKind::StartHeld { .. } => (
            " spyc: start held tabs ",
            100,
            &[
                ("[y] ", "start them     ", KeyCode::Char('y')),
                ("[n] ", "no", KeyCode::Char('n')),
            ],
        ),
        _ => return None,
    })
}

/// The one line a terminal too small to lay out shows.
const TOO_SMALL: &str = "spyc: window too small";

/// The same while `^d`, the one key that answers there, waits on a question
/// the line has no room for.
const TOO_SMALL_ASKS: &str = "spyc: window too small; enlarge it to answer";

impl App {
    /// The frame of a terminal below [`super::layout::frame_fits`]: its top row
    /// says so, as far as it fits; nothing else is drawn.
    pub(super) fn render_too_small(&self, frame: &mut Frame) {
        use ratatui::{style::Style, text::Span, widgets::Paragraph};
        let area = frame.area();
        let row = ratatui::layout::Rect {
            height: area.height.min(1),
            ..area
        };
        let style = Style::default().fg(self.view.theme.status_suffix);
        let said = if self.leave_question_waits() {
            TOO_SMALL_ASKS
        } else {
            self.detach_ask_notice().unwrap_or(TOO_SMALL)
        };
        frame.render_widget(Paragraph::new(Span::styled(said, style)), row);
    }

    /// Visual bell: paint spyc's spice-heat gradient border pulse over the
    /// outermost ring of cells — a non-destructive bg tint, no reflow / layout
    /// change. Reads `view.visual_bell.frame` (advanced off the draw in
    /// `settle_visual_bell`, so this pure pass never reads the clock) to sweep the
    /// pepper→ember→orange→spark gradient. A no-op when no flash is active — the
    /// pulse only arms on a Blocked/Done transition (`[notify].visual`, on by
    /// default), so steady-state panes never touch this.
    pub(super) fn render_visual_bell(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let Some(bell) = self.view.visual_bell else {
            return;
        };
        if area.width < 2 || area.height < 2 {
            return;
        }
        let phase = bell.frame;
        let buf = frame.buffer_mut();
        let last_col = f32::from(area.width - 1);
        // Top + bottom rows: sweep the gradient horizontally across the frame.
        for x in area.x..area.right() {
            let frac = f32::from(x - area.x) / last_col;
            let color = self.spice_pulse_color(frac, phase);
            if let Some(cell) = buf.cell_mut((x, area.y)) {
                cell.set_bg(color);
            }
            if let Some(cell) = buf.cell_mut((x, area.bottom() - 1)) {
                cell.set_bg(color);
            }
        }
        // Left + right columns (corners already painted above): the gradient's
        // two ends.
        let left = self.spice_pulse_color(0.0, phase);
        let right = self.spice_pulse_color(1.0, phase);
        for y in (area.y + 1)..(area.bottom() - 1) {
            if let Some(cell) = buf.cell_mut((area.x, y)) {
                cell.set_bg(left);
            }
            if let Some(cell) = buf.cell_mut((area.right() - 1, y)) {
                cell.set_bg(right);
            }
        }
    }

    /// The harpoon menu's slot list: one row per slot, its number as the jump
    /// key, the path relative to the project where it can be, the cursor row
    /// highlighted (and warned when a delete is armed).
    fn harpoon_menu_lines(
        &self,
        h: &crate::state::Harpoon,
        menu: &crate::app::HarpoonMenu,
    ) -> Vec<ratatui::text::Line<'static>> {
        use ratatui::{
            style::{Color, Modifier, Style},
            text::{Line, Span},
        };
        let mut body_lines: Vec<Line> = Vec::with_capacity(h.slots.len().max(1));
        if h.slots.is_empty() {
            body_lines.push(Line::from(Span::styled(
                "  (empty; Ha adds the file or folder under the cursor)",
                Style::default().fg(self.view.theme.status_suffix),
            )));
        } else {
            let cursor_style = Style::default()
                .fg(Color::Black)
                .bg(self.view.theme.prompt_prefix)
                .add_modifier(Modifier::BOLD);
            let normal_style = Style::default().fg(self.view.theme.status_path);
            let key_style = Style::default()
                .fg(self.view.theme.pick)
                .add_modifier(Modifier::BOLD);
            for (i, path) in h.slots.iter().enumerate() {
                let on_cursor = i == menu.cursor;
                let armed = on_cursor && menu.delete_armed;
                let prefix = if armed { " ⚠ " } else { "   " };
                // Display path relative to project_home when possible
                // (shorter, more readable); otherwise use the absolute.
                let shown = path
                    .strip_prefix(&h.project)
                    .map_or_else(|_| path.display().to_string(), |p| p.display().to_string());
                let line = Line::from(vec![
                    Span::styled(prefix, normal_style),
                    Span::styled(format!("{}  ", i + 1), key_style),
                    Span::styled(
                        shown,
                        if on_cursor {
                            cursor_style
                        } else {
                            normal_style
                        },
                    ),
                ]);
                body_lines.push(line);
            }
        }
        body_lines
    }

    /// Render the harpoon menu overlay. Centred modal box listing
    /// the active project's slots, with the menu cursor on a
    /// highlighted row. Footer shows the bindings. `h_divider_row` /
    /// `v_divider_col` let it nudge its border off a structural divider
    /// (see [`Self::render_chord_hint`]).
    pub(super) fn render_harpoon_menu(
        &self,
        frame: &mut Frame,
        h_divider_row: Option<u16>,
        v_divider_col: Option<u16>,
    ) {
        use ratatui::{
            layout::Rect,
            style::{Modifier, Style},
            text::Span,
            widgets::{Block, Borders, Paragraph},
        };
        let Some(menu) = self.view.harpoon_menu.as_ref() else {
            return;
        };
        let Some(h) = self.state.cur().harpoon.as_ref() else {
            return;
        };

        let area = frame.area();
        // Box dims: width clamped, height = 2 chrome + N slots + 2 footer.
        let width = area.width.clamp(40, 72);
        let body_h = (h.slots.len().max(1)) as u16;
        let height = (2 + body_h + 2).min(area.height); // borders + body + footer
        let cx = area.x + (area.width.saturating_sub(width)) / 2;
        let cy = area.y + (area.height.saturating_sub(height)) / 2;
        let x = place_clear_of_line(cx, width, v_divider_col, area.x, area.right());
        let y = place_clear_of_line(cy, height, h_divider_row, area.y, area.bottom());
        let rect = Rect {
            x,
            y,
            width,
            height,
        };
        clear_box(frame, rect);

        let title = format!(
            " harpoon: {} ",
            h.project.file_name().map_or_else(
                || h.project.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            )
        );
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(self.view.theme.popup_border));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);

        let footer_h = 1u16;
        let body_rect = Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: inner.height.saturating_sub(footer_h),
        };
        let footer_rect = Rect {
            x: inner.x,
            y: inner.y + inner.height.saturating_sub(footer_h),
            width: inner.width,
            height: footer_h,
        };

        frame.render_widget(Paragraph::new(self.harpoon_menu_lines(h, menu)), body_rect);

        let footer_style = Style::default()
            .fg(self.view.theme.status_suffix)
            .add_modifier(Modifier::DIM);
        let footer_text = if menu.delete_armed {
            "   d again = delete · any other key cancels"
        } else {
            "   j/k move · 1-9/Enter jump · K/J reorder · dd delete · q/Esc close"
        };
        frame.render_widget(
            Paragraph::new(Span::styled(footer_text, footer_style)),
            footer_rect,
        );
    }

    /// Render the `^a g` image gallery as a centred modal popup.
    ///
    /// A popup rather than a view the frame switches into: checking what you
    /// attached is a glance mid-task, and taking the whole file list away to
    /// answer it loses the user's place for nothing. Same placement + dodge
    /// treatment as [`Self::render_harpoon_menu`]. Pure `&self`.
    pub(super) fn render_image_gallery(
        &self,
        frame: &mut Frame,
        h_divider_row: Option<u16>,
        v_divider_col: Option<u16>,
    ) {
        use ratatui::{
            layout::Rect,
            style::{Color, Modifier, Style},
            text::{Line, Span},
            widgets::{Block, Borders, Paragraph},
        };
        let Some(g) = self.view.image_gallery.as_ref() else {
            return;
        };
        let project = self.state.active_project();
        let pending = project
            .pane
            .pending_images
            .get(&g.tab_id)
            .map_or(&[][..], Vec::as_slice);
        let total = pending.len() + g.received.len();

        let area = frame.area();
        let width = area.width.clamp(48, 88);
        // Cap the body so a long conversation can't outgrow the screen; the
        // cursor half is what gets shown when it does.
        let max_body = area.height.saturating_sub(5).max(1);
        let body_h = u16::try_from(total.max(1))
            .unwrap_or(u16::MAX)
            .min(max_body);
        let height = (2 + body_h + 1).min(area.height);
        let cx = area.x + (area.width.saturating_sub(width)) / 2;
        let cy = area.y + (area.height.saturating_sub(height)) / 2;
        let rect = Rect {
            x: place_clear_of_line(cx, width, v_divider_col, area.x, area.right()),
            y: place_clear_of_line(cy, height, h_divider_row, area.y, area.bottom()),
            width,
            height,
        };
        clear_box(frame, rect);

        let title = if pending.is_empty() {
            format!(" agent images: {} received ", g.received.len())
        } else {
            format!(
                " agent images: {} unsent, {} received ",
                pending.len(),
                g.received.len()
            )
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(self.view.theme.popup_border));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);

        let footer_h = 1u16;
        let body_rect = Rect {
            height: inner.height.saturating_sub(footer_h),
            ..inner
        };
        let footer_rect = Rect {
            y: inner.y + inner.height.saturating_sub(footer_h),
            height: footer_h,
            ..inner
        };

        let cursor_style = Style::default()
            .fg(Color::Black)
            .bg(self.view.theme.prompt_prefix)
            .add_modifier(Modifier::BOLD);
        let normal = Style::default().fg(self.view.theme.status_path);
        let dim = Style::default()
            .fg(self.view.theme.status_suffix)
            .add_modifier(Modifier::DIM);
        let unsent_style = Style::default()
            .fg(self.view.theme.pick)
            .add_modifier(Modifier::BOLD);

        let mut rows: Vec<Line> = Vec::with_capacity(total.max(1));
        if total == 0 {
            rows.push(Line::from(Span::styled(
                if g.loading {
                    "  reading transcript…"
                } else {
                    "  (no images in this conversation yet)"
                },
                dim,
            )));
        }
        // Unsent first — they're the newest and the reason you're looking.
        for (i, p) in pending.iter().enumerate() {
            let (w, h) = p.dims;
            rows.push(Line::from(vec![
                Span::styled(if i == g.cursor { " ▸ " } else { "   " }, normal),
                Span::styled("📎 unsent  ", unsent_style),
                Span::styled(
                    format!(
                        "{w}×{h}  {}  {}",
                        crate::ui::format_size(p.encoded.len() as u64),
                        crate::app::state::format_age(p.captured_at),
                    ),
                    if i == g.cursor { cursor_style } else { normal },
                ),
            ]));
        }
        for (i, img) in g.received.iter().enumerate() {
            let row = pending.len() + i;
            let on_cursor = row == g.cursor;
            let label = img
                .agent_label
                .as_deref()
                .map_or_else(|| format!("{}.", img.seq), |l| format!("{l} "));
            let kind = img
                .media_type
                .strip_prefix("image/")
                .unwrap_or(&img.media_type);
            rows.push(Line::from(vec![
                Span::styled(if on_cursor { " ▸ " } else { "   " }, normal),
                Span::styled(format!("{label:<6}"), dim),
                Span::styled(
                    format!(
                        "{kind:<5} {:>8}  {}",
                        crate::ui::format_size(img.bytes_len as u64),
                        img.prompt_excerpt,
                    ),
                    if on_cursor { cursor_style } else { normal },
                ),
            ]));
        }
        // Scroll the body so the cursor stays visible in a long conversation.
        let body_len = usize::from(body_rect.height);
        let first = g.cursor.saturating_sub(body_len.saturating_sub(1));
        let shown: Vec<Line> = rows.into_iter().skip(first).take(body_len).collect();
        frame.render_widget(Paragraph::new(shown), body_rect);

        frame.render_widget(
            Paragraph::new(Span::styled(
                "   j/k move · Enter/i view · 1-9 jump · q/Esc close",
                dim,
            )),
            footer_rect,
        );
    }

    /// Render the first-launch status-hooks consent (`PromptKind::HookConsent`)
    /// as a centred modal pop-up. It fires automatically when an agent pane
    /// launches — while the user's eyes are on the pane — so the old one-line
    /// prompt bar read as "spyc isn't taking my input". A bordered box in the
    /// middle of the screen with a prominent `y`/`n` footer makes the ask
    /// unmissable. Only `y`/`n` dismiss it (the confirm handler enforces that);
    /// drawn on top of everything from `render`. A project's startup-tab
    /// consent (`PromptKind::ProjectTabsConsent`) uses the same box, wider, with
    /// one row per command. `h_divider_row`/`v_divider_col`
    /// nudge the border off a structural divider (see [`Self::render_harpoon_menu`]).
    pub(super) fn render_hook_consent_popup(
        &self,
        frame: &mut Frame,
        h_divider_row: Option<u16>,
        v_divider_col: Option<u16>,
    ) {
        use ratatui::{
            layout::Rect,
            style::{Modifier, Style},
            text::{Line, Span},
            widgets::{Block, Borders, Paragraph},
        };
        let Mode::Prompting(prompt) = &self.state.mode else {
            return;
        };
        // A project's startup-tab list shares the pop-up: it asks at launch,
        // and every command it would run needs a row the user can read.
        let Some((title, max_w, answers)) = consent_frame(&prompt.kind) else {
            return;
        };

        let area = frame.area();
        let width = area.width.clamp(40, max_w);
        // Body wraps to the inner width (box minus two border columns + a
        // one-column pad each side).
        let text_w = usize::from(width).saturating_sub(4).max(1);
        let mut body = match &prompt.kind {
            PromptKind::ProjectTabsConsent { tabs, .. } => {
                crate::app::startup_tabs::consent_lines(&prompt.prefix, tabs, text_w)
            }
            PromptKind::StartHeld { tabs, .. } => {
                let rows = tabs.iter().map(|tab| tab.row.clone());
                crate::app::startup_tabs::listed(&prompt.prefix, rows, text_w)
            }
            _ => wrap_label(&prompt.prefix, text_w),
        };
        let instead = if matches!(prompt.kind, PromptKind::StartHeld { .. }) {
            "n, then ^a R starts one at a time"
        } else {
            "read the file first"
        };
        // Never cut the list silently: past the screen, the last row says how
        // many rows it hides.
        let max_body = usize::from(area.height.saturating_sub(4)).max(1);
        if body.len() > max_body {
            let hidden = body.len() + 1 - max_body;
            body.truncate(max_body - 1);
            body.push(format!(
                "… {} hidden; {instead}",
                crate::words::counted(hidden, "more row")
            ));
        }
        // 2 borders + body rows + 1 blank spacer + 1 footer.
        let height = (2 + body.len() as u16 + 2).min(area.height);
        let cx = area.x + (area.width.saturating_sub(width)) / 2;
        let cy = area.y + (area.height.saturating_sub(height)) / 2;
        let x = place_clear_of_line(cx, width, v_divider_col, area.x, area.right());
        let y = place_clear_of_line(cy, height, h_divider_row, area.y, area.bottom());
        let rect = Rect {
            x,
            y,
            width,
            height,
        };
        clear_box(frame, rect);

        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(
                Style::default()
                    .fg(self.view.theme.popup_border)
                    .add_modifier(Modifier::BOLD),
            );
        let inner = block.inner(rect);
        frame.render_widget(block, rect);

        let body_style = Style::default().fg(self.view.theme.status_path);
        let mut lines: Vec<Line> = body
            .into_iter()
            .map(|l| Line::from(Span::styled(format!(" {l}"), body_style)))
            .collect();
        // The spacer, or what became of a key or a paste that answered nothing.
        let word = prompt.suggestion.as_deref().unwrap_or_default();
        let dim = body_style.add_modifier(Modifier::DIM);
        lines.push(Line::from(Span::styled(format!(" {word}"), dim)));
        let footer_row = u16::try_from(lines.len()).unwrap_or(u16::MAX);
        if footer_row < inner.height {
            self.record_consent_answers(answers, inner.x, inner.y + footer_row);
        }
        lines.push(self.consent_footer(answers));
        frame.render_widget(Paragraph::new(lines), inner);
    }

    /// A consent pop-up's footer: each answer's key, then its word.
    fn consent_footer(&self, answers: &[ConsentAnswer]) -> ratatui::text::Line<'static> {
        use ratatui::style::{Modifier, Style};
        use ratatui::text::{Line, Span};
        let key = Style::default()
            .fg(self.view.theme.prompt_prefix)
            .add_modifier(Modifier::BOLD);
        let word = Style::default().fg(self.view.theme.status_suffix);
        let mut footer = vec![Span::raw(" ")];
        for (k, w, _) in answers {
            footer.push(Span::styled(*k, key));
            footer.push(Span::styled(*w, word));
        }
        Line::from(footer)
    }

    /// Record where [`Self::consent_footer`] draws each answer, its key and
    /// its word, on row `y` from column `x`, for a click on one.
    fn record_consent_answers(&self, answers: &[ConsentAnswer], x: u16, y: u16) {
        let width = |s: &str| u16::try_from(crate::ui::display_width(s)).unwrap_or(u16::MAX);
        let mut at = x.saturating_add(1);
        let mut choices = self.view.confirm_choices.borrow_mut();
        for (k, w, code) in answers {
            choices.push(crate::app::mouse::ChoiceSpan {
                y,
                x: at,
                width: width(k).saturating_add(width(w.trim_end())),
                key: *code,
            });
            at = at.saturating_add(width(k)).saturating_add(width(w));
        }
    }

    /// Render the which-key chord-hint popup: a centred box listing the armed
    /// chord's continuations (`keys → label`), under the lines of its head, if
    /// it has any, or with those in its border. A long chord's rows are under
    /// headings, and its bottom border counts those a small window has no room
    /// for. Long labels **wrap** onto indented continuation lines (never
    /// truncated); entries flow into as many columns as the terminal height
    /// needs. Drawn from `view.chord_hint` (built in
    /// `settle_chord_hint`); a pure `&self` read. No-op when no popup is active.
    ///
    /// `h_divider_row` / `v_divider_col` are the horizontal pane divider's row
    /// and the vertical split separator's column (when present), so the popup
    /// can nudge its border off them — a box edge sitting exactly on a divider
    /// merges the two single-cell rules into one line that reads as broken.
    pub(super) fn render_chord_hint(
        &self,
        frame: &mut Frame,
        area: ratatui::layout::Rect,
        h_divider_row: Option<u16>,
        v_divider_col: Option<u16>,
    ) {
        use crate::app::mouse::chord_hit::{head::Part, not_shown};
        use ratatui::{
            style::{Modifier, Style},
            text::{Line, Span},
            widgets::{Block, Borders, Paragraph},
        };
        let Some(hint) = self.view.chord_hint.as_ref() else {
            return;
        };
        // The mouse hit-tests this same layout, so a click on the box lands on
        // the box drawn here.
        let Some(layout) = hint.laid_out(area, h_divider_row, v_divider_col) else {
            return;
        };
        let key_style = Style::default()
            .fg(self.view.theme.pick)
            .add_modifier(Modifier::BOLD);
        let label_style = Style::default().fg(self.view.theme.status_path);
        // As `?` draws its sections; with no colour a key is bold too.
        let heading_style = Style::default()
            .fg(self.view.theme.status_user)
            .add_modifier(Modifier::BOLD | self.view.theme.mono_underline());

        clear_box(frame, layout.rect);
        let title = layout.border.parts.iter().map(|it| match it.part {
            Part::Key => Span::styled(it.text.as_str(), key_style),
            Part::Plain | Part::Dim => Span::raw(it.text.as_str()),
        });
        let not_shown = not_shown(layout.left_out).filter(|_| hint.menu.is_none());
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Line::from_iter(title))
            .title_bottom(not_shown.unwrap_or_default())
            .border_style(Style::default().fg(self.view.theme.popup_border));
        let inner = block.inner(layout.rect);
        frame.render_widget(block, layout.rect);

        // Stitch the columns side by side row-by-row; pad missing cells with a
        // blank span as wide so columns stay aligned. An entry's first line
        // carries its key; its continuation lines leave the key column blank.
        // A menu's highlighted entry is reversed on every line it takes.
        let selected = hint.menu.as_ref().and_then(|m| m.selected);
        let lit = |style: Style, entry: usize| {
            if selected == Some(entry) {
                style.add_modifier(Modifier::REVERSED)
            } else {
                style
            }
        };
        let rows_tall = layout.columns.iter().map(|c| c.lines.len()).max();
        let rows_tall = rows_tall.unwrap_or(0);
        let mut lines: Vec<Line> = Vec::with_capacity(layout.head.len() + rows_tall);
        for row in &layout.head {
            let spans = row.parts.iter().map(|it| {
                let style = match it.part {
                    Part::Plain => label_style,
                    Part::Key => key_style,
                    Part::Dim => label_style.add_modifier(Modifier::DIM),
                };
                let style = it.entry.map_or(style, |entry| lit(style, entry));
                Span::styled(it.text.as_str(), style)
            });
            lines.push(Line::from_iter(spans));
        }
        for r in 0..rows_tall {
            let mut spans: Vec<Span> = Vec::with_capacity(layout.columns.len() * 2);
            for col in &layout.columns {
                let (key_w, label_w) = (col.key_w, col.label_w);
                let line = col.lines.get(r);
                let Some((line, entry)) = line.and_then(|line| Some((line, line.entry?))) else {
                    // A heading, or nothing.
                    let words = line.map_or("", |line| line.label.as_str());
                    let after = col.width() - 1 - crate::ui::display_width(words);
                    spans.push(Span::styled(" ", label_style));
                    spans.push(Span::styled(words, heading_style));
                    spans.push(Span::styled(" ".repeat(after), label_style));
                    continue;
                };
                let key_cell = if line.first {
                    let keys = hint.rows.get(entry).map_or("", |(k, _)| k.as_str());
                    format!(" {keys:>key_w$}  ")
                } else {
                    " ".repeat(key_w + 3)
                };
                spans.push(Span::styled(key_cell, lit(key_style, entry)));
                spans.push(Span::styled(
                    format!("{:<label_w$} ", line.label),
                    lit(label_style, entry),
                ));
            }
            lines.push(Line::from(spans));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

impl App {
    /// Draw the preview of an image pasted and not sent, where
    /// `settle_paste_preview` put it (`app::paste_preview`). No-op with none.
    pub(super) fn render_paste_preview(&self, frame: &mut Frame) {
        use ratatui::style::Style;
        use ratatui::widgets::Block;
        let previews = &self.view.paste_previews;
        let Some(shown) = previews.shown() else {
            return;
        };
        let Some(image) = previews.cells(shown) else {
            return;
        };
        let rect = shown.rect;
        if rect.intersection(frame.area()) != rect {
            return;
        }
        clear_box(frame, rect);
        let mut block =
            Block::bordered().border_style(Style::default().fg(self.view.theme.popup_border));
        if shown.of > 1 {
            block = block.title(format!(" {0} of {0} ", shown.of));
        }
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let left = inner.x + inner.width.saturating_sub(image.area.width) / 2;
        let top = inner.y + inner.height.saturating_sub(image.area.height) / 2;
        let buf = frame.buffer_mut();
        for at in image.area.positions() {
            if let Some(cell) = buf.cell_mut((left + at.x, top + at.y)) {
                *cell = image[at].clone();
            }
        }
    }
}

/// Clear the cells of a box about to be drawn at `rect`. A wide character that
/// reaches into them from the left goes too, as a terminal would draw it over
/// the box's edge.
fn clear_box(frame: &mut Frame, rect: ratatui::layout::Rect) {
    frame.render_widget(ratatui::widgets::Clear, rect);
    let Some(x) = rect.x.checked_sub(1) else {
        return;
    };
    for y in rect.top()..rect.bottom() {
        let cell = frame.buffer_mut().cell_mut((x, y));
        if let Some(cell) = cell.filter(|cell| crate::ui::display_width(cell.symbol()) > 1) {
            cell.set_symbol(" ");
        }
    }
}

/// Place a popup span of `size` cells so neither of its edges (`start` and
/// `start + size - 1`) sits on `line`, staying within `[min, max_end)`. Starts
/// from the centred `start` and, only if it collides, tries the nearest
/// offsets (±1, ±2); if none fit (the popup nearly fills the axis, leaving no
/// room to dodge), returns the centred value unchanged. `line: None` (no such
/// divider on screen) is a no-op.
pub(in crate::app) fn place_clear_of_line(
    start: u16,
    size: u16,
    line: Option<u16>,
    min: u16,
    max_end: u16,
) -> u16 {
    let Some(line) = line else {
        return start;
    };
    let collides = |s: u16| s == line || s + size.saturating_sub(1) == line;
    if !collides(start) {
        return start;
    }
    for delta in [1i32, -1, 2, -2] {
        let s = i32::from(start) + delta;
        if s >= i32::from(min) && s + i32::from(size) <= i32::from(max_end) && !collides(s as u16) {
            return s as u16;
        }
    }
    start
}

/// Greedy word-wrap a popup label to `width` display columns. Returns one
/// segment per line. A word wider than `width` (a Makefile's
/// `TARGET=a|b|c…` help line) fills the line it starts on and breaks between
/// characters, so no line is drawn past the box's edge.
pub(in crate::app) fn wrap_label(label: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    if crate::ui::display_width(label) <= width {
        return vec![label.to_string()];
    }
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    for word in label.split(' ') {
        let ww = crate::ui::display_width(word);
        if cur_w > 0 && cur_w + 1 + ww <= width {
            cur.push(' ');
            cur.push_str(word);
            cur_w += 1 + ww;
            continue;
        }
        // A word that fits a line of its own starts one; a wider one starts
        // here when at least a column is left after the space.
        if cur_w > 0 && (ww <= width || cur_w + 2 > width) {
            lines.push(std::mem::take(&mut cur));
            cur_w = 0;
        }
        if cur_w > 0 {
            cur.push(' ');
            cur_w += 1;
        }
        for ch in word.chars() {
            let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
            if cur_w > 0 && cur_w + cw > width {
                lines.push(std::mem::take(&mut cur).trim_end().to_string());
                cur_w = 0;
            }
            cur.push(ch);
            cur_w += cw;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::{place_clear_of_line, wrap_label};

    #[test]
    fn a_word_longer_than_the_width_breaks_at_the_edge() {
        let label = "run with T=archive_name|dsl_parse|render_markdown|highlight to pick";
        let lines = wrap_label(label, 20);
        assert!(
            lines.iter().all(|l| crate::ui::display_width(l) <= 20),
            "every line fits: {lines:?}"
        );
        let rejoined: String = lines.concat().split_whitespace().collect();
        let original: String = label.split_whitespace().collect();
        assert_eq!(rejoined, original, "no character is lost");
    }

    #[test]
    fn a_long_word_of_wide_characters_breaks_between_characters() {
        let lines = wrap_label(&"漢".repeat(9), 4);
        assert_eq!(lines, ["漢漢", "漢漢", "漢漢", "漢漢", "漢"]);
    }

    #[test]
    fn no_line_or_no_collision_keeps_centered() {
        // No divider on screen → unchanged.
        assert_eq!(place_clear_of_line(10, 5, None, 0, 80), 10);
        // Divider clear of both edges (10..=14) → unchanged.
        assert_eq!(place_clear_of_line(10, 5, Some(20), 0, 80), 10);
    }

    #[test]
    fn top_edge_on_line_shifts_down() {
        // start == line: nudged to 11 (edges 11 and 15, both clear of 10).
        assert_eq!(place_clear_of_line(10, 5, Some(10), 0, 80), 11);
    }

    #[test]
    fn bottom_edge_on_line_shifts() {
        // bottom edge (start+size-1 = 14) == line → +1 makes edges 11 and 15,
        // neither is 14 → resolved.
        assert_eq!(place_clear_of_line(10, 5, Some(14), 0, 80), 11);
    }

    #[test]
    fn falls_back_to_minus_one_when_down_would_overflow() {
        // Height 5 at the very bottom: start=5, max_end=10 (edges 5..=9),
        // line=5 (top edge). +1 would push the bottom edge past max_end, so it
        // shifts up to 4 instead (edges 4 and 8).
        assert_eq!(place_clear_of_line(5, 5, Some(5), 0, 10), 4);
    }

    #[test]
    fn no_room_to_dodge_returns_centered() {
        // Popup fills the whole axis (size == span): can't move, stays put.
        assert_eq!(place_clear_of_line(0, 10, Some(0), 0, 10), 0);
    }
}
