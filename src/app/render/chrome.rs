//! Frame chrome: the pane status-line / divider (`render_pane_status_line`),
//! the status-bar header halves (`header_parts`), and the list-rows cache
//! builder (`build_rows`). Split from `app/render.rs` verbatim; an `impl App`
//! child module reading App's private state via the descendant-module rule.

use std::path::PathBuf;

use ratatui::Frame;

use crate::ui::list_view::Row;
use crate::ui::status_flags;

use crate::app::{App, TaskStatus, View, state};
use crate::pane::pty_host::Verdict;

/// A listing row's pending-archive-change marker, mapped onto the gutter's
/// vocabulary. `None` when the row isn't a member of a mount, or nothing about it
/// is pending — which is every row outside an archive.
fn archive_change(
    mounts: &crate::archive::Mounts,
    path: &std::path::Path,
) -> Option<crate::ui::list_view::GitChange> {
    use crate::archive::MemberChange;
    use crate::ui::list_view::GitChange;
    // The archive *file*, seen from the directory it lives in: an unwritten change
    // inside it is invisible out here otherwise — the suffix badge only shows while
    // you're standing in the mount, and the members aren't listed.
    if let Some(mount) = mounts.get(path) {
        return mount.journal.is_dirty().then_some(GitChange::Modified);
    }
    let (mount, _) = mounts.member_of(path)?;
    let member = mount.member_at(path)?;
    Some(match mount.journal.state_of(member.inner())? {
        MemberChange::Added => GitChange::Added,
        MemberChange::Replaced => GitChange::Modified,
        MemberChange::Renamed => GitChange::Renamed,
    })
}

/// The divider's styles: its rule, the active tab, the other tabs, and a
/// shell tab with output the user hasn't seen.
struct DividerStyles {
    rule: ratatui::style::Style,
    active: ratatui::style::Style,
    inactive: ratatui::style::Style,
    unseen: ratatui::style::Style,
}

/// The divider's cwd: a tab's on another `host` reads `host:path`, the path
/// never shortened by this machine's home.
pub(in crate::app) fn shown_cwd(host: Option<&str>, cwd: &std::path::Path) -> String {
    host.map_or_else(
        || crate::paths::display_tilde(cwd),
        |host| format!("{host}:{}", cwd.display()),
    )
}

/// The active tab's live cwd, `↪`-marked when it has drifted from where the
/// tab started (e.g. a `cd` in a shell tab), in the `room` columns left after
/// the tabs. The mode tags (`tags_width` columns) come after it, so the cwd
/// gives way to them: its tail, the leaf directories, is kept when it's too
/// long, and it's left off when there's no room.
fn cwd_span(
    tabs: &crate::pane::tabs::PaneTabs,
    styles: &DividerStyles,
    room: usize,
    tags_width: usize,
) -> Option<ratatui::text::Span<'static>> {
    let entry = &tabs.tabs()[tabs.active_index()];
    let (cwd, drift) = entry.shown_cwd();
    let cwd_display = shown_cwd(entry.info.far.as_ref().map(|far| far.host.as_str()), cwd);
    let cwd_prefix = if drift { "── ↪ " } else { "── " };
    // Its own prefix and trailing space, then a dash of rule before the tags,
    // or the 12 columns a divider without tags keeps clear, whichever is more.
    let reserve = (crate::ui::display_width(cwd_prefix) + 1 + 1 + tags_width).max(12);
    let avail = room.saturating_sub(reserve);
    if avail <= 4 {
        return None;
    }
    // Truncate by display columns on a char boundary, keeping the
    // tail (the leaf dirs). A byte slice here panics on a
    // non-ASCII cwd ("résumé", "日本語") when the cut lands
    // mid-codepoint.
    let truncated = if crate::ui::display_width(&cwd_display) > avail {
        format!(
            "…{}",
            crate::ui::display_truncate_tail(&cwd_display, avail.saturating_sub(1))
        )
    } else {
        cwd_display
    };
    let style = if drift {
        styles.active
    } else {
        styles.inactive
    };
    Some(ratatui::text::Span::styled(
        format!("{cwd_prefix}{truncated} "),
        style,
    ))
}

/// What follows the active tab: how its program ended, once it has, else its
/// cwd ([`cwd_span`]). What `^a R` does with an ended one gives way to every tag
/// of `tasks`; the rest comes before them, as the cwd does.
fn place_span(
    tabs: &crate::pane::tabs::PaneTabs,
    styles: &DividerStyles,
    room: usize,
    tags_width: usize,
    tasks: &[(String, TaskTone)],
) -> Option<ratatui::text::Span<'static>> {
    let entry = &tabs.tabs()[tabs.active_index()];
    if entry.info.ended.is_none() {
        return cwd_span(tabs, styles, room, tags_width);
    }
    // A dash of rule before the tags; four where tasks have some.
    let room = room.saturating_sub(tags_width + 1);
    let tasks: usize = (tasks.iter())
        .map(|(text, _)| crate::ui::display_width(text))
        .sum();
    let spare = room.saturating_sub(if tasks == 0 { 0 } else { tasks + 3 });
    super::ended::words(entry, styles.inactive, room, spare)
}

/// How a background task's divider tag is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskTone {
    Running,
    Unread,
    Ok,
    Failed,
    /// An end with no exit to judge by.
    Unknown,
}

/// A background task's divider glyph: `⏸` paused, `+` running with output
/// arrived since the last `:fg`, `●` running quietly, `✓` exited cleanly, `✗`
/// a non-zero exit, a signal or a crash, `?` an end with no exit to judge by.
const fn task_glyph(status: &TaskStatus, paused: bool, unread: bool) -> (&'static str, TaskTone) {
    match (status, unread) {
        // Pausing is the user's explicit act, so it outranks unread output.
        (TaskStatus::Running, _) if paused => ("\u{23f8}", TaskTone::Running),
        (TaskStatus::Running, true) => ("+", TaskTone::Unread),
        (TaskStatus::Running, false) => ("\u{25cf}", TaskTone::Running),
        (TaskStatus::Exited(end), _) => (
            end.glyph(),
            match end.verdict() {
                Verdict::Succeeded => TaskTone::Ok,
                Verdict::Failed => TaskTone::Failed,
                Verdict::Unknown => TaskTone::Unknown,
            },
        ),
        (TaskStatus::Crashed(_), _) => ("\u{2717}", TaskTone::Failed),
    }
}

/// The task tags that fit in `budget` columns, given oldest first. They're
/// right-anchored, so when they don't all fit the oldest are dropped; the ones
/// kept come back oldest first.
fn fit_task_tags(
    tags: impl DoubleEndedIterator<Item = (String, TaskTone)>,
    budget: usize,
) -> Vec<(String, TaskTone)> {
    let mut kept = Vec::new();
    let mut used = 0;
    for (text, tone) in tags.rev() {
        // Column width, not bytes — the status glyphs (●✓✗⏸) are 3-byte,
        // 1-column chars.
        let width = crate::ui::display_width(&text);
        if used + width > budget {
            break;
        }
        used += width;
        kept.push((text, tone));
    }
    kept.reverse();
    kept
}

impl App {
    /// Pane status line: tab indicators, active cwd, [SCROLL] tag.
    /// Replaces the old plain-rule divider.
    pub(super) fn render_pane_status_line(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        use ratatui::{
            style::{Modifier, Style},
            text::{Line, Span},
        };
        let width = area.width as usize;
        let is_scrolling = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .is_some_and(|t| t.active().is_scrolling());
        let styles = self.divider_styles(is_scrolling);
        // Only `BottomPane` zoom keeps a divider (this line) to tag; `TopList`
        // zoom has no divider — its cue rides the status-bar suffix instead
        // (see `header_parts`).
        let zoomed = self.state.active_project().pane.zoom == state::ZoomTarget::BottomPane;
        let zoom_tag = if zoomed {
            super::super::held_lines::ZOOM_TAG
        } else {
            ""
        };
        let scroll_tag = if is_scrolling { " [SCROLL]" } else { "" };
        let tag_len = crate::ui::display_width(zoom_tag) + crate::ui::display_width(scroll_tag);
        let tasks = self.task_tags();
        let mut spans: Vec<Span> = Vec::new();
        let mut used = 0usize;
        if let Some(tabs) = &self.runtime.project().pane_tabs {
            let active_shown;
            (used, active_shown) =
                self.push_tab_spans(&mut spans, tabs, &styles, is_scrolling, area.width);
            let room = width.saturating_sub(used + tag_len);
            let held = super::super::held_lines::line_for(tabs, room);
            // The active tab's cwd follows its tab, so it shows only when that
            // tab fitted. The lines it holds are said in the cwd's place, else
            // how its program ended.
            if !held.is_empty() {
                used += self.push_held_spans(&mut spans, held, area, used);
            } else if active_shown {
                used += self.push_production_tag(&mut spans, room);
                let room = width.saturating_sub(used);
                if let Some(place) = place_span(tabs, &styles, room, tag_len, &tasks) {
                    used += crate::ui::display_width(place.content.as_ref());
                    spans.push(place);
                }
            }
        }

        // Background-task tags, right-aligned. Distinct colour from pane tabs
        // so the numbering doesn't visually collide (pane tabs are 1..N
        // left-to-right; bg tasks are 1..N right-anchored). Reserve room for at
        // least 4 dashes + the mode tag(s).
        let task_tags = fit_task_tags(tasks.into_iter(), width.saturating_sub(used + tag_len + 4));
        let tags_width: usize = task_tags
            .iter()
            .map(|(text, _)| crate::ui::display_width(text))
            .sum();

        // Dash fill between pane-tab area and bg group / mode tag(s).
        let fill = width.saturating_sub(used + tag_len + tags_width);
        if fill > 0 {
            spans.push(Span::styled("─".repeat(fill), styles.rule));
        }
        self.record_tasks_indicator(area, used + fill, tags_width);
        for (text, tone) in task_tags {
            let color = match tone {
                TaskTone::Running => self.view.theme.dir, // soft blue
                TaskTone::Unread => self.view.theme.take, // teal -- pulls the eye
                TaskTone::Ok => self.view.theme.exec,     // soft green
                TaskTone::Failed => ratatui::style::Color::Rgb(0xf7, 0x76, 0x8e), // tokyo red
                TaskTone::Unknown => self.view.theme.symlink, // lavender -- no exit to judge by
            };
            // The glyph says the same in mono.
            let style = if self.view.theme.mono {
                Style::default()
            } else {
                Style::default().fg(color)
            };
            spans.push(Span::styled(text, style.add_modifier(Modifier::BOLD)));
        }
        if zoomed {
            spans.push(Span::styled(
                zoom_tag,
                Style::default()
                    .fg(self.view.theme.prompt_prefix)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        if is_scrolling {
            spans.push(Span::styled(
                scroll_tag,
                Style::default()
                    .fg(self.view.theme.dir)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        self.draw_chrome_line(frame, area, Line::from(spans));
    }

    /// Each background task's tag, oldest first.
    fn task_tags(&self) -> Vec<(String, TaskTone)> {
        let tasks = self.runtime.background_tasks.tasks.iter();
        tasks
            .map(|task| {
                let (glyph, tone) = task_glyph(&task.status, task.paused, task.has_unread_output);
                (format!(" [{}{glyph}]", task.id), tone)
            })
            .collect()
    }

    /// Push the whole words for a production host the active tab is on, where
    /// `room` columns hold them; the tab's own mark is there without. The columns
    /// they take.
    fn push_production_tag(
        &self,
        spans: &mut Vec<ratatui::text::Span<'static>>,
        room: usize,
    ) -> usize {
        let Some(host) = self.active_production_host() else {
            return 0;
        };
        let tag = format!(" PRODUCTION host {host} ");
        let width = crate::ui::display_width(&tag);
        if width > room {
            return 0;
        }
        spans.push(ratatui::text::Span::styled(
            tag,
            self.view.theme.production(),
        ));
        width
    }

    /// Push `held`, what the divider says of the lines the active tab holds,
    /// from column `offset` of `area`, and record its chords for the mouse. The
    /// columns it takes.
    fn push_held_spans(
        &self,
        spans: &mut Vec<ratatui::text::Span>,
        held: Vec<super::super::held_lines::Piece>,
        area: ratatui::layout::Rect,
        offset: usize,
    ) -> usize {
        use ratatui::style::{Modifier, Style};
        let words = Style::default()
            .fg(self.view.theme.pick)
            .add_modifier(Modifier::BOLD);
        let mut at = offset;
        for (text, chord) in held {
            let width = crate::ui::display_width(&text);
            if let Some(chord) = chord {
                let column = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
                let span = crate::app::held_lines::HeldChordSpan {
                    y: area.y,
                    x: area.x.saturating_add(column(at)),
                    width: column(width),
                    chord,
                };
                self.view.held_chords.borrow_mut().push(span);
            }
            let style = match chord {
                Some(_) => words.add_modifier(Modifier::REVERSED),
                None => words,
            };
            spans.push(ratatui::text::Span::styled(text, style));
            at += width;
        }
        at - offset
    }

    /// Record where the background tasks' indicator was drawn on the row
    /// `area`: `width` columns from `offset`, kept to what the row shows.
    /// Nothing when it is empty or off the row.
    pub(super) fn record_tasks_indicator(
        &self,
        area: ratatui::layout::Rect,
        offset: usize,
        width: usize,
    ) {
        let offset = u16::try_from(offset).unwrap_or(u16::MAX);
        let room = area.width.saturating_sub(offset);
        let width = u16::try_from(width).unwrap_or(u16::MAX).min(room);
        if width == 0 {
            return;
        }
        *self.view.tasks_indicator.borrow_mut() = Some(crate::app::mouse::TasksIndicator {
            y: area.y,
            x: area.x + offset,
            width,
        });
    }

    /// The divider's styles. Tinting the rule + active tab in scroll mode is
    /// deliberate redundancy with the [SCROLL] tag — three signals in different
    /// parts of the divider make "you've left live view" hard to miss.
    fn divider_styles(&self, is_scrolling: bool) -> DividerStyles {
        use ratatui::style::{Modifier, Style};
        // Scroll mode flips the rule + active-tab colour to blue
        // (theme.dir) so "you're in scrollback" is unambiguous from
        // peripheral vision. Amber stays the "focus" colour for live
        // mode; blue is reserved for scrollback and unused elsewhere
        // as a UI signal. The `[SCROLL]` tag uses the same
        // colour, plus the active tab's label stays uppercased (shape
        // cue independent of colour).
        let rule = if self.active_production_host().is_some() {
            // The pane's only frame: red whatever else it would say, which the tags
            // and the cursor say too.
            let red = Style::default().fg(self.view.theme.diff_del_fg);
            if self.state.pane_focused() || is_scrolling {
                red.add_modifier(Modifier::BOLD)
            } else {
                red
            }
        } else if is_scrolling {
            Style::default()
                .fg(self.view.theme.dir)
                .add_modifier(Modifier::BOLD)
        } else if self.state.pane_focused() {
            Style::default()
                .fg(self.view.theme.prompt_prefix)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(self.view.theme.status_suffix)
        };
        // Active tab gets REVERSED modifier (background fill) so it's
        // unambiguously distinct from a background tab with activity
        // — both used to render as plain amber-bold and were only
        // differentiated by the small `*`/`+` glyph, which users
        // read past in peripheral vision. With
        // reverse, "you are here" registers before glyph parsing.
        let active_colour = if is_scrolling {
            self.view.theme.dir
        } else {
            self.view.theme.prompt_prefix
        };
        DividerStyles {
            rule,
            active: Style::default()
                .fg(active_colour)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED),
            inactive: Style::default().fg(self.view.theme.status_suffix),
            unseen: Style::default()
                .fg(self.view.theme.pick)
                .add_modifier(Modifier::BOLD),
        }
    }

    /// Push each tab's indicator — `─[N]`, one status cell, its label — for as
    /// many tabs as fit. Returns the columns used and whether the active tab
    /// was among them.
    fn push_tab_spans(
        &self,
        spans: &mut Vec<ratatui::text::Span<'static>>,
        tabs: &crate::pane::tabs::PaneTabs,
        styles: &DividerStyles,
        is_scrolling: bool,
        bar_width: u16,
    ) -> (usize, bool) {
        use ratatui::text::Span;
        let tab_layout = self.tab_cells(tabs, is_scrolling, bar_width);
        let in_view = self.in_view_tab();
        let mut used = 0usize;
        let mut active_shown = false;
        let fitted = tabs.tabs().iter().enumerate().zip(tab_layout);
        for ((i, entry), cell) in fitted.filter(|(_, cell)| cell.width > 0) {
            let is_active = i == tabs.active_index();
            let seen = in_view == Some(i);
            let sep = "─";
            let production = self.is_on_production(entry);
            let mark = if cell.marked {
                super::super::mouse::tab_hit::PRODUCTION
            } else {
                ""
            };
            // FIXED-WIDTH indicator so the divider never reflows as statuses
            // change: every tab is `[N]` + exactly one status cell + label.
            // The active tab is marked by reverse-video (`styles.active`),
            // not a `*` glyph — that glyph was redundant with the highlight
            // AND made the active tab one column wider (a focus-switch jump).
            // The single cell is: the coloured activity dot for an agent tab
            // (one with a resolved activity), else `+` for a shell tab with
            // unseen output, else a blank space (still reserved, so a shell's
            // `+` flicking on/off — e.g. htop — no longer changes the width).
            let is_agent = entry.info.activity != crate::pane::AgentActivity::Unknown;
            let bracket = format!("[{}]", i + 1);
            let dot = self.status_mark(&entry.info, seen);
            let shell_cell = if dot.is_some() {
                "" // the dot span fills the cell instead
            } else if entry.info.has_activity && !seen {
                "+"
            } else {
                " " // reserved blank — keeps the width fixed
            };
            // Label text (uppercased in scroll mode, padding cropped and
            // letters shaved to fit the bar) AND width both come from
            // `tab_hit::tab_layout`, NOT recomputed here: the mouse
            // hit-test lays the bar out from that same list, and any drift
            // between the two puts clicks on the wrong tab. See the module
            // doc on `mouse::tab_hit`.
            let label_text = cell.label_text;
            let tab_len = usize::from(cell.width);
            if used + tab_len > bar_width as usize {
                break;
            }
            // The painted spans must add up to the budgeted width, or the
            // bar drifts from what the hit-test believes.
            debug_assert_eq!(
                tab_len,
                crate::ui::display_width(sep)
                    + crate::ui::display_width(mark)
                    + crate::ui::display_width(&bracket)
                    + dot
                        .as_ref()
                        .map_or(0, |s| crate::ui::display_width(s.content.as_ref()))
                    + crate::ui::display_width(shell_cell)
                    + crate::ui::display_width(&label_text),
                "tab {i} paints a different width than tab_layout budgeted"
            );
            spans.push(Span::styled(sep, styles.rule));
            if !mark.is_empty() {
                spans.push(Span::styled(mark, self.view.theme.production()));
            }
            // An agent tab's eye-pull comes from the coloured dot, so its
            // label stays calm (inactive style); a shell tab keeps the teal
            // `unseen` highlight for unseen output.
            let style = if is_active {
                styles.active
            } else if !is_agent && entry.info.has_activity {
                styles.unseen
            } else {
                styles.inactive
            };
            let style = if production {
                style.fg(self.view.theme.diff_del_fg)
            } else {
                style
            };
            spans.push(Span::styled(bracket, style));
            if let Some(dot) = dot {
                spans.push(dot);
            } else {
                spans.push(Span::styled(shell_cell, style));
            }
            spans.push(Span::styled(label_text, style));
            used += tab_len;
            active_shown |= is_active;
        }
        (used, active_shown)
    }

    /// The mark in a tab's status cell, if it has one: how its program ended,
    /// whatever its agent said before; else 💤 for one suspended (`^z`), over
    /// its activity dot; else an agent's own dot. 💤 is 2 cols wide, so a
    /// suspended tab is 1 col wider than its running self — acceptable for a
    /// deliberate, sticky toggle (unlike the per-frame flicker the fixed-width
    /// cell prevents).
    fn status_mark(
        &self,
        info: &crate::pane::tabs::TabInfo,
        seen: bool,
    ) -> Option<ratatui::text::Span<'static>> {
        let theme = &self.view.theme;
        if let Some(end) = &info.ended {
            return Some(super::ended::mark(end, theme));
        }
        if info.shown_suspended() {
            let style = ratatui::style::Style::default().fg(theme.status_suffix);
            return Some(ratatui::text::Span::styled("\u{1F4A4}", style)); // 💤
        }
        self.agent_activity_span(info.shown_activity(seen), info.anim_phase_offset)
    }

    /// The per-tab agent-activity dot span: a spicy heat-pulse `●` while
    /// Working, then a *square* `■` (same visual weight as the dot) for the two
    /// settled "your turn" states — steady hot-red when Blocked ("needs me"),
    /// calm teal when Done ("finished, waiting for the next prompt") — a steady
    /// hollow `○` when Waiting on background work that will wake it, a quiet
    /// `·` when Idle, and `None` for a non-agent tab. Circle = live, square =
    /// stopped, hollow = not working this moment, and in mono Done is a `◊`, so
    /// shape (not just colour) tells them apart. All but Idle's and Error's are
    /// [`glyph`](crate::ui::project_chips::glyph)'s, as a project's chip and the
    /// agent board have them.
    /// The glyph is TIGHT (no leading
    /// space) — the caller renders it right against the `[N*]` bracket so it's
    /// unambiguously that tab's, replacing the redundant `+`. PURE — reads the
    /// theme and the already-settled `agent_anim_frame` (advanced off the draw
    /// path in `settle_agent_activity`); the draw never touches the clock.
    pub(super) fn agent_activity_span(
        &self,
        activity: crate::pane::AgentActivity,
        phase_offset: u64,
    ) -> Option<ratatui::text::Span<'static>> {
        use crate::pane::AgentActivity;
        use crate::ui::project_chips::{BLOCKED_RED, ProjectAttention, glyph};
        use ratatui::style::{Modifier, Style};
        use ratatui::text::Span;
        let theme = &self.view.theme;
        let shown = match activity {
            AgentActivity::Unknown => return None,
            AgentActivity::Idle => {
                let style = Style::default().fg(theme.status_suffix);
                return Some(Span::styled("·", style));
            }
            // Error = a program reported it failed (OSC 7501): a STEADY hot-red
            // `✕`, as urgent as Blocked but a different shape, so "it broke"
            // and "it asks" read apart.
            AgentActivity::Error => {
                let style = Style::default()
                    .fg(BLOCKED_RED)
                    .add_modifier(Modifier::BOLD);
                return Some(Span::styled("\u{2715}", style)); // ✕
            }
            AgentActivity::Working => ProjectAttention::Working,
            AgentActivity::Blocked => ProjectAttention::Blocked,
            AgentActivity::Done => ProjectAttention::UnseenDone,
            AgentActivity::Waiting => ProjectAttention::Waiting,
        };
        let frame = self.view.agent_anim_frame.wrapping_add(phase_offset);
        Some(glyph(shown, self.spicy_pulse_color(frame), theme))
    }

    /// Map a "spicy pulse" frame to a warm pepper-heat colour, so the Working dot
    /// *breathes* like a heating pepper rather than blinking ([`breath_heat`]).
    /// A 256-colour terminal gets the same colours quantized by the frame's
    /// downgrade, a stepped warm ramp; a mono theme drops to the single accent
    /// (no pulse). PURE.
    pub(in crate::app) const fn spicy_pulse_color(&self, frame: u64) -> ratatui::style::Color {
        if self.view.theme.mono {
            return self.view.theme.prompt_prefix;
        }
        let (r, g, b) = breath_heat(frame);
        ratatui::style::Color::Rgb(r, g, b)
    }

    /// Visual-bell colour: a point on spyc's spice-heat gradient
    /// (pepper→ember→orange→spark) at `frac` (0..1 around the border), swept by
    /// the animation `frame`. Truecolor walks the smooth gradient
    /// (`spice_gradient`); a 256-colour terminal still animates via a 3-colour
    /// warm cycle; mono falls back to the popup-border accent.
    pub(super) fn spice_pulse_color(&self, frac: f32, frame: u64) -> ratatui::style::Color {
        use ratatui::style::Color;
        if self.view.theme.mono {
            return self.view.theme.popup_border;
        }
        if !self.view.hud_truecolor {
            const CYCLE: [Color; 3] = [Color::Red, Color::LightRed, Color::Yellow];
            return CYCLE[(frame % 3) as usize];
        }
        let (r, g, b) = spice_gradient(frac, frame);
        Color::Rgb(r, g, b)
    }

    /// Status-bar header: the left (path / view name) and right
    /// (status tags) halves of the top line, per current view.
    pub(in crate::app) fn header_parts(&self) -> (String, status_flags::Suffix) {
        self.header_parts_with(true, true)
    }

    /// [`Self::header_parts`], the background tasks' tag left out of the
    /// suffix unless `tasks`, and who claimed the cursor's file unless
    /// `claimed`.
    pub(super) fn header_parts_with(
        &self,
        tasks: bool,
        claimed: bool,
    ) -> (String, status_flags::Suffix) {
        match self.state.cur().view {
            View::Dir => (
                crate::paths::display_tilde(&self.state.cur().listing.dir),
                {
                    let mut suffix = self.flags_suffix(tasks, claimed);
                    // `TopList` zoom collapses the pane (no divider), so its
                    // zoom cue can't ride the pane divider like `BottomPane`'s
                    // does — surface it here, the same fallback the bg-task tag
                    // uses when there's no divider.
                    if matches!(
                        self.state.active_project().pane.zoom,
                        state::ZoomTarget::TopList | state::ZoomTarget::RightColumn
                    ) {
                        let zoom = |s: &mut String| {
                            s.push_str(if s.is_empty() { "[ZOOM]" } else { " [ZOOM]" });
                        };
                        zoom(&mut suffix.full);
                        if let Some(short) = suffix.short.as_mut() {
                            zoom(short);
                        }
                    }
                    suffix
                },
            ),
            View::Inventory => (
                "<INVENTORY>".to_string(),
                status_flags::Suffix::fixed(format!(
                    "[{} items{}]  (t: tag, p: put, x: remove, ESC: return)",
                    self.state.inventory.len(),
                    if self.state.inventory.picks.is_empty() {
                        String::new()
                    } else {
                        format!(", {} tagged", self.state.inventory.picks.len())
                    }
                )),
            ),
            View::Graveyard => (
                "<GRAVEYARD>".to_string(),
                status_flags::Suffix::fixed(format!(
                    "[{} item(s)]  (p: put cwd, P: restore orig, dd/x: trash, Z: trash all, ESC: return)",
                    self.state.graveyard.len()
                )),
            ),
        }
    }

    /// The focused column's state as the status bar's suffix words it in a
    /// directory, before the zoom cue; the tasks' tag only with `tasks`,
    /// and who claimed the cursor's file only with `claimed`.
    fn flags_suffix(&self, tasks: bool, claimed: bool) -> status_flags::Suffix {
        let col = self.state.cur();
        // A deleted file's row is no entry of the directory.
        let shown = col.rows.iter().filter(|row| !row.deleted).count();
        let hidden = col.listing.entries.len().saturating_sub(shown);
        let bg_tag = self.status_bar_tasks_tag().filter(|_| tasks);
        // Inside a mounted archive, say so — the path alone reads
        // like an ordinary directory under a file, which is exactly
        // what it is, but not obviously deliberate.
        let archive_tag = self
            .state
            .mounts
            .resolve(&col.listing.dir)
            .map(|(mount, _)| {
                let ro = if mount.capability.is_writable() {
                    ""
                } else {
                    " ro"
                };
                let pending = if mount.is_dirty() {
                    format!(" {}", mount.journal.counts().badge())
                } else {
                    String::new()
                };
                format!("{}{ro}{pending}", mount.format().label())
            });
        // Nor does a host's name say that nothing can be changed there.
        let far_tag = || {
            let (host, _) = crate::remote::far_path::split(&col.listing.dir)?;
            let mark = if self.is_production(host) {
                "PRODUCTION host, "
            } else {
                ""
            };
            Some(format!("{mark}read only"))
        };
        let archive_tag = archive_tag.or_else(far_tag);
        let claimed = self.claimed_field().filter(|_| claimed);
        let ignore = &self.state.active_project().config.ignore_masks;
        let mask = |on, group| status_flags::MaskFlag {
            on,
            default_on: crate::state::ignore::default_enabled(ignore, group),
        };
        status_flags::suffix(
            &status_flags::FlagState {
                picks: col.picks.len(),
                inventory: self.state.inventory.len(),
                masks: [
                    mask(col.masks.mask1.enabled, 1),
                    mask(col.masks.mask2.enabled, 2),
                ],
                limit: col.temp_filter.as_deref(),
                hidden,
                sort: col.sort_order,
                sort_reversed: col.sort_reversed,
                archive: archive_tag.as_deref(),
                claimed: claimed.as_ref(),
                bg: bg_tag.as_deref(),
            },
            self.state.status_flags(),
        )
    }

    /// The background tasks' tag the status bar's suffix carries, `bg:N●`,
    /// then the finished ones by how they ended (`bg:N●M✓K✗J?`, a count of 0
    /// left out). Bg tasks normally render in the divider line above the pane
    /// (distinct colour, right-aligned); `None` while there is one, or no
    /// task.
    fn status_bar_tasks_tag(&self) -> Option<String> {
        if self.runtime.project().pane_tabs.is_some() {
            return None;
        }
        let running = self.runtime.background_tasks.running_count();
        let done = self.runtime.background_tasks.done_counts();
        (running > 0 || done.total() > 0).then(|| format!("bg:{running}\u{25cf}{}", done.tag()))
    }

    /// Whether the `A` overlay, drawn over the status bar's row in
    /// `frame_area`, would show part of the tasks' tag the bar drew in `rect`
    /// as `line`, and hide the rest (#1934).
    pub(super) fn overlay_cuts_tasks_tag(
        &self,
        frame_area: ratatui::layout::Rect,
        rect: ratatui::layout::Rect,
        line: &ratatui::text::Line<'_>,
    ) -> bool {
        let (Some(tag), Some((from, to))) = (
            self.status_bar_tasks_tag(),
            self.activity_hud_span(frame_area, rect.y),
        ) else {
            return false;
        };
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        let Some(at) = text.rfind(&tag) else {
            return false;
        };
        let start = usize::from(rect.x) + crate::ui::display_width(&text[..at]);
        let end = start + crate::ui::display_width(&tag);
        let (from, to) = (usize::from(from), usize::from(to));
        let covered = from <= start && end <= to;
        let apart = end <= from || to <= start;
        !covered && !apart
    }

    /// Record where the status bar drew the tasks' tag, given where the bar
    /// drew its suffix, and whether that says who `claimed` the cursor's file. The tag is the suffix's last field, right before the
    /// bracket that closes its flags (`[… bg:1●]`), in either form; anything
    /// after that bracket was added later.
    pub(super) fn record_status_bar_tasks(
        &self,
        rect: ratatui::layout::Rect,
        drawn: Option<crate::ui::status::SuffixAt>,
        claimed: bool,
    ) {
        let (Some(drawn), Some(tag)) = (drawn, self.status_bar_tasks_tag()) else {
            return;
        };
        if self.state.cur().view != View::Dir {
            return;
        }
        let suffix = self.flags_suffix(true, claimed);
        let form = if drawn.short {
            suffix.short.as_deref()
        } else {
            Some(suffix.full.as_str())
        };
        let Some(before) = form
            .and_then(|f| f.strip_suffix(']'))
            .and_then(|f| f.strip_suffix(tag.as_str()))
        else {
            return;
        };
        let offset = drawn.col + crate::ui::display_width(before);
        self.record_tasks_indicator(rect, offset, crate::ui::display_width(&tag));
    }

    /// Build the styled display rows for one commander column `c` (its
    /// `rows`/`view`/`picks`), folding in this column's own git markers plus the
    /// app-wide overlays (inventory `taken`, pending-delete highlight).
    /// Per-column so the right split list can be built the same way; `build_rows`
    /// is the left default. (Git status is per-column — each commander reads its
    /// own `git.files`, so `b` in a different repo shows its own markers, not
    /// `a`'s.)
    pub(super) fn build_rows_for(&self, c: &state::Commander) -> Vec<Row> {
        use crate::ui::list_view::GitFileStatus;
        use std::collections::HashSet;
        use std::path::Path;
        // Hoist the pending-delete paths into a set once. The naive
        // `rows_to_delete(c).iter().any(|p| p == &rd.path)` per row was O(rows ×
        // preview paths) — quadratic when you "delete picks" in a big
        // directory, where every picked path is also in the preview. An O(1)
        // set lookup per row keeps `build_rows` linear.
        let rows_to_delete = self.state.rows_to_delete(c).iter();
        let delete_set: HashSet<&Path> = rows_to_delete.map(PathBuf::as_path).collect();
        c.rows
            .iter()
            .map(|rd| {
                // Per-column git: read THIS commander's markers, so `b` shows
                // its own repo's status, not `a`'s.
                //
                // Inside an archive the gutter carries the *archive's* pending
                // changes instead. It's the same question the git markers answer —
                // "what about this row isn't written yet" — and `:archive write` is
                // the commit, so a pending change reads as unstaged.
                let git_status = archive_change(&self.state.mounts, &rd.path).map_or_else(
                    || {
                        c.git
                            .files
                            .get(rd.git_key())
                            .copied()
                            .unwrap_or_else(GitFileStatus::clean)
                    },
                    |change| GitFileStatus {
                        staged: None,
                        unstaged: Some(change),
                        untracked: false,
                    },
                );
                let pending_delete = delete_set.contains(rd.path.as_path());
                Row {
                    display: rd.display.clone(),
                    kind: rd.kind,
                    picked: c.view == View::Dir && c.picks.contains(&rd.path),
                    taken: self.state.inventory.contains(&rd.path),
                    deleted: rd.deleted,
                    away: rd.away,
                    git_status,
                    pending_delete,
                }
            })
            .collect()
    }
}

use crate::ui::theme::SPICE_HEAT;

/// The stops the working dot breathes across: the spice-heat ramp's orange and
/// spark, without pepper red or ember. A working dot that turns red, or even
/// red-orange, reads as an error, and red is what the blocked dot says.
const BREATH_HEAT: [(u8, u8, u8); 2] = [SPICE_HEAT[2], SPICE_HEAT[3]];

/// Frames in one breath of the working dot: 16 at the animation's 100 ms, so
/// a breath takes 1.6 s, and each frame moves the colour only a little.
const BREATH_FRAMES: u64 = 16;

/// The working dot at `frame`: [`BREATH_HEAT`] breathed from orange out to
/// spark and back along a cosine, so the turns at either end ease in and out
/// instead of bouncing. Pure integer maths, so `const`; the cosine is
/// [`BREATH_COSINE`], tabulated.
const fn breath_heat(frame: u64) -> (u8, u8, u8) {
    // Heat in 1/1000ths of the ramp: 0 at orange, 1000 at spark.
    let heat = BREATH_COSINE[(frame % BREATH_FRAMES) as usize] as usize;
    let last = BREATH_HEAT.len() - 1;
    let scaled = heat * last; // in 1/1000ths of a stop
    let lo = if scaled / 1000 < last {
        scaled / 1000
    } else {
        last - 1
    };
    let blend = scaled - lo * 1000;
    let (a, b) = (BREATH_HEAT[lo], BREATH_HEAT[lo + 1]);
    (
        mix_milli(a.0, b.0, blend),
        mix_milli(a.1, b.1, blend),
        mix_milli(a.2, b.2, blend),
    )
}

/// `from` blended toward `to` by `blend` thousandths, rounded.
const fn mix_milli(from: u8, to: u8, blend: usize) -> u8 {
    let (from, to) = (from as usize, to as usize);
    // At most 255: a weighted mean of two bytes.
    ((from * (1000 - blend) + to * blend + 500) / 1000) as u8
}

/// `(1 - cos(2π·k/16)) / 2` in 1/1000ths, for each of the [`BREATH_FRAMES`]:
/// the breath's heat at frame `k`, rising from 0 to 1000 and back.
const BREATH_COSINE: [u16; BREATH_FRAMES as usize] = [
    0, 38, 146, 309, 500, 691, 854, 962, 1000, 962, 854, 691, 500, 309, 146, 38,
];

/// A point on spyc's spice-heat gradient ([`SPICE_HEAT`]:
/// pepper→ember→orange→spark) at `frac` (0..1 around the border ring), swept by
/// the animation `frame` so the band of heat travels. Pure + truecolor; the
/// visual-bell pulse (`spice_pulse_color`) maps it to a cell bg. Looped, so the
/// gradient wraps seamlessly around the ring (spark folds back into pepper red,
/// an all-warm loop — no cool seam).
fn spice_gradient(frac: f32, frame: u64) -> (u8, u8, u8) {
    let count = SPICE_HEAT.len();
    // Sweep the sampled position by the frame (~0.08 stop-widths/tick).
    let pos = (frame as f32).mul_add(0.08, frac).rem_euclid(1.0);
    let scaled = pos * count as f32;
    let lo = (scaled as usize) % count;
    let hi = (lo + 1) % count;
    let blend = scaled - scaled.floor();
    let mix = |from: u8, to: u8| {
        (f32::from(to) - f32::from(from))
            .mul_add(blend, f32::from(from))
            .round() as u8
    };
    (
        mix(SPICE_HEAT[lo].0, SPICE_HEAT[hi].0),
        mix(SPICE_HEAT[lo].1, SPICE_HEAT[hi].1),
        mix(SPICE_HEAT[lo].2, SPICE_HEAT[hi].2),
    )
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::pane::AgentActivity;
    use std::path::PathBuf;

    /// The pane-tab indicator is fixed-width: `[N]` + exactly one status cell.
    /// Guard the agent half of that invariant — every *agent* activity renders a
    /// single-column dot (so the divider can't reflow as a tab's status changes,
    /// the bug this design fixes). `Unknown` (a non-agent tab) yields no dot; its
    /// cell is the `+`/blank shell glyph (1 col by construction in the loop).
    #[test]
    fn agent_status_dot_is_always_one_column() {
        let app = App::test_app(PathBuf::from("/tmp/proj"));
        for activity in [
            AgentActivity::Working,
            AgentActivity::Idle,
            AgentActivity::Blocked,
            AgentActivity::Done,
            AgentActivity::Waiting,
        ] {
            let span = app
                .agent_activity_span(activity, 0)
                .unwrap_or_else(|| panic!("agent activity {activity:?} should render a dot"));
            assert_eq!(
                crate::ui::display_width(span.content.as_ref()),
                1,
                "{activity:?} dot must be exactly one column (fixed-width indicator)"
            );
        }
        assert!(
            app.agent_activity_span(AgentActivity::Unknown, 0).is_none(),
            "a non-agent tab carries no dot"
        );
    }

    /// `waiting` is told apart by shape, which survives a theme with no
    /// colour: hollow, unlike working's `●`, and round, unlike the squares of
    /// the two states that are the user's turn. It never pulses.
    #[test]
    fn waiting_dot_is_a_steady_hollow_circle_in_both_themes() {
        let mut app = App::test_app(PathBuf::from("/tmp/proj"));
        for mono in [false, true] {
            app.view.theme.mono = mono;
            let dots: Vec<_> = (0..6)
                .map(|frame| {
                    app.view.agent_anim_frame = frame;
                    app.agent_activity_span(AgentActivity::Waiting, 0)
                        .expect("a waiting agent has a dot")
                })
                .collect();
            assert!(dots.iter().all(|dot| dot == &dots[0]), "mono={mono}");
            assert_eq!(dots[0].content, "\u{25cb}", "mono={mono}");
            let fg = dots[0].style.fg;
            assert_eq!(fg, (!mono).then_some(app.view.theme.dir), "mono={mono}");
        }
        for other in [
            AgentActivity::Working,
            AgentActivity::Blocked,
            AgentActivity::Done,
            AgentActivity::Idle,
        ] {
            let glyph = app
                .agent_activity_span(other, 0)
                .expect("an agent state has a dot")
                .content;
            assert_ne!(glyph, "\u{25cb}", "{other:?}");
        }
    }

    /// The requirement behind `anim_phase_offset`: two Working tabs at the SAME
    /// shared frame but different phase seeds land on different heat colours, so
    /// the dots don't breathe in lockstep. Also pins the overflow contract — a
    /// full-range seed must `wrapping_add` onto the frame, not panic.
    /// A project's chip shows its agent's dot: the same glyph in the same
    /// style for each state the chip shows, in colour and in mono.
    #[test]
    fn a_projects_glyph_is_its_agents_dot() {
        use crate::ui::project_chips::{ProjectAttention, glyph};
        let mut app = App::test_app(PathBuf::from("/tmp/proj"));
        app.view.agent_anim_frame = 1;
        for mono in [false, true] {
            app.view.theme.mono = mono;
            let pulse = app.spicy_pulse_color(app.view.agent_anim_frame);
            for (dot, chip) in [
                (AgentActivity::Blocked, ProjectAttention::Blocked),
                (AgentActivity::Done, ProjectAttention::UnseenDone),
                (AgentActivity::Working, ProjectAttention::Working),
                (AgentActivity::Waiting, ProjectAttention::Waiting),
            ] {
                let dot = app.agent_activity_span(dot, 0).expect("an agent's dot");
                let chip = glyph(chip, pulse, &app.view.theme);
                assert_eq!(
                    (dot.content, dot.style),
                    (chip.content, chip.style),
                    "mono={mono}"
                );
            }
        }
    }

    #[test]
    fn working_pulse_phase_offset_desyncs_tabs() {
        let mut app = App::test_app(PathBuf::from("/tmp/proj"));
        app.view.theme.mono = false;
        app.view.agent_anim_frame = 1;

        // Offsets 0 and 3 sit at different points of the breath — distinct
        // seeds, distinct colours at one instant.
        let dot = |offset| {
            app.agent_activity_span(AgentActivity::Working, offset)
                .expect("a working agent has a dot")
                .style
                .fg
        };
        assert_ne!(
            dot(0),
            dot(3),
            "distinct phase seeds must yield distinct pulse colors"
        );

        // A near-max seed added to a non-zero frame must not overflow — the
        // call site wraps. (A raw `+` would panic here in a checked build.)
        let _ = dot(u64::MAX);
    }

    /// The breath's smoothness: no frame moves any channel far, including the
    /// wrap from one breath into the next. The 6-phase walk this replaced
    /// jumped up to 51 per frame.
    #[test]
    fn the_working_breath_moves_a_little_each_frame() {
        let step = |a: (u8, u8, u8), b: (u8, u8, u8)| {
            [a.0.abs_diff(b.0), a.1.abs_diff(b.1), a.2.abs_diff(b.2)]
                .into_iter()
                .max()
                .expect("three channels")
        };
        for frame in 0..super::BREATH_FRAMES {
            let (a, b) = (super::breath_heat(frame), super::breath_heat(frame + 1));
            assert!(step(a, b) <= 32, "frame {frame}: {a:?} → {b:?}");
        }
    }

    /// It eases: a step at either end of the breath moves less than half as far
    /// as one in the middle, so the turns don't bounce. (A linear breath along
    /// this ramp steps almost evenly, 18 against 19 in green.)
    #[test]
    fn the_working_breath_eases_at_its_turns() {
        let green = |frame| super::breath_heat(frame).1;
        let half = super::BREATH_FRAMES / 2;
        let at_the_turn = green(1).abs_diff(green(0));
        let in_the_middle = green(half / 2 + 1).abs_diff(green(half / 2));
        assert!(
            at_the_turn * 2 < in_the_middle,
            "{at_the_turn} vs {in_the_middle}"
        );
    }

    /// The breath spans orange to spark: orange, then spark half a breath
    /// later, and back, the same on the way out as on the way in.
    #[test]
    fn the_working_breath_spans_orange_to_spark_and_back() {
        let n = super::BREATH_FRAMES;
        assert_eq!(super::breath_heat(0), super::SPICE_HEAT[2]);
        assert_eq!(super::breath_heat(n / 2), super::SPICE_HEAT[3]);
        assert_eq!(super::breath_heat(n), super::breath_heat(0));
        for k in 1..n {
            assert_eq!(
                super::breath_heat(k),
                super::breath_heat(n - k),
                "frame {k}"
            );
        }
    }

    /// A working dot never turns red, which reads as an error and is the
    /// blocked dot's message: every frame keeps an orange hue, at least 30°.
    /// Pepper red, where the breath used to start, sits at 5°, and ember at 21°
    /// still read as red.
    #[test]
    fn the_working_breath_never_turns_red() {
        // Hue in degrees of a warm colour, whose red is highest and blue lowest.
        let hue = |(r, g, b): (u8, u8, u8)| {
            assert!(r >= g && g >= b, "{r} {g} {b} is not a warm colour");
            60.0 * f64::from(g - b) / f64::from(r - b)
        };
        for frame in 0..super::BREATH_FRAMES {
            let heat = super::breath_heat(frame);
            assert!(hue(heat) >= 30.0, "frame {frame}: {heat:?}");
        }
    }

    /// The tabulated cosine is the cosine.
    #[test]
    fn the_breath_table_is_the_eased_cosine() {
        let n = super::BREATH_FRAMES;
        for (k, &milli) in super::BREATH_COSINE.iter().enumerate() {
            let exact = (1.0 - (std::f64::consts::TAU * k as f64 / n as f64).cos()) / 2.0;
            assert!(
                exact.mul_add(-1000.0, f64::from(milli)).abs() <= 0.5,
                "frame {k}: {milli} for {exact}"
            );
        }
    }

    /// A 256-colour terminal still breathes, as a stepped warm ramp: the
    /// frame's downgrade quantizes the dot to several distinct indices over a
    /// breath, where the two-hue fallback this replaced blinked.
    #[test]
    fn the_working_dot_breathes_on_a_256_colour_terminal() {
        use ratatui::style::Color;
        let mut app = App::test_app(PathBuf::from("/tmp/proj"));
        app.view.theme.mono = false;
        app.view.hud_truecolor = false;
        let seen: std::collections::BTreeSet<String> = (0..super::BREATH_FRAMES)
            .map(|frame| {
                app.view.agent_anim_frame = frame;
                match app
                    .agent_activity_span(AgentActivity::Working, 0)
                    .expect("a working agent has a dot")
                    .style
                    .fg
                {
                    Some(Color::Rgb(r, g, b)) => {
                        crate::ui::color_depth::rgb_to_ansi256(r, g, b).to_string()
                    }
                    other => format!("{other:?}"),
                }
            })
            .collect();
        assert!(seen.len() >= 4, "{seen:?}");
    }

    /// The visual bell's sweep: it starts at pepper red, and the ring has no
    /// seam where its two ends meet.
    #[test]
    fn spice_gradient_starts_at_pepper_red_and_wraps_seamlessly() {
        // frame 0, frac 0 → the first stop (pepper red) exactly.
        assert_eq!(super::spice_gradient(0.0, 0), (0xE0, 0x32, 0x22));
        // frac 1.0 == frac 0.0 at any frame (`rem_euclid`).
        assert_eq!(super::spice_gradient(1.0, 3), super::spice_gradient(0.0, 3));
    }

    /// Task tags are right-anchored: when they don't all fit, the oldest are
    /// dropped and the newest kept. Width is counted in columns, so a 3-byte
    /// glyph costs one.
    #[test]
    fn task_tags_drop_the_oldest_when_they_dont_fit() {
        use super::{TaskTone, fit_task_tags};
        let tags = || {
            ["one", "two", "three"]
                .map(|t| (format!(" [{t}\u{25cf}]"), TaskTone::Running))
                .into_iter()
        };
        let texts = |kept: Vec<(String, TaskTone)>| -> Vec<String> {
            kept.into_iter().map(|(text, _)| text).collect()
        };
        // " [one●]" is 7 columns, " [two●]" 7, " [three●]" 9.
        assert_eq!(texts(fit_task_tags(tags(), 23)).len(), 3);
        assert_eq!(
            texts(fit_task_tags(tags(), 22)),
            [" [two\u{25cf}]", " [three\u{25cf}]"],
            "the oldest goes first"
        );
        assert_eq!(texts(fit_task_tags(tags(), 9)), [" [three\u{25cf}]"]);
        assert_eq!(
            fit_task_tags(tags(), 8),
            [] as [(String, crate::app::render::chrome::TaskTone); 0]
        );
    }
}
