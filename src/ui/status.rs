//! Draws the status bar's powerline segments (pepper, session, `PROJECT_HOME`,
//! path, git, agent and the column's state), cutting the path in the middle
//! when the row is too short. While several projects are open, their chips
//! (`ui::project_chips`) take the place of `PROJECT_HOME`. The session leads,
//! as it holds the rest, and gives way first when the path would be squeezed.
//! The pass that draws the bar marks where each segment lands
//! (`ui::status_segments`), for a click to find.

use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

use crate::ui::project_chips::{self, ChipSpans, ProjectChips};
use crate::ui::status_segments::{SegmentSpan, StatusSegment};
use crate::ui::theme::Theme;

pub struct StatusBar<'a> {
    /// Basename of `PROJECT_HOME` if set (e.g. `spyc`). Hidden when `None`.
    pub project_home: Option<&'a str>,
    /// Session display name (e.g. `SAFFRON_CUMIN`), first after the logo.
    /// Hidden when `None`, or when it would leave the path fewer than
    /// [`PATH_FLOOR`] columns.
    pub session_name: Option<&'a str>,
    /// Every open project's chip while several are open, drawn in place of
    /// `project_home`, in the room [`chip_room`] gives them. `None` with one.
    pub projects: Option<&'a ProjectChips>,
    pub path: &'a str,
    /// Optional trailing state, e.g. `[picks:2 hidden:3]`.
    pub suffix: &'a str,
    /// A shorter `suffix` (`[p:2 h:3]`), drawn instead when the full one would
    /// cut the path. `None` keeps `suffix` whatever the width.
    pub suffix_short: Option<&'a str>,
    /// Git branch + dirty flag, e.g. `"main*"` or `None` if not in a repo.
    pub git_info: Option<&'a str>,
    /// Active pane's agent identity (e.g. `"claude:76422c62"` /
    /// `"agy:4c130f82"` / `"codex"`). `None` when no pane is open
    /// or its command isn't a known agent. Rendered as its own
    /// segment between `git` and `suffix` so it sits in roughly the
    /// same visual band as related state.
    pub agent_info: Option<&'a str>,
    pub theme: &'a Theme,
    /// Render the leading logo as a plain spice-red block instead of the 🌶️
    /// emoji. Set on terminals that mangle the 2-cell astral glyph (GNU screen,
    /// anything not truecolor) so the header reads as branded, not broken.
    pub plain_logo: bool,
    /// The `⚠N` of unread stderr lines ([`stderr_notice`]), drawn right after
    /// the logo. `None` draws nothing there.
    pub stderr_notice: Option<&'a str>,
    /// The simmer's colour this frame while spyc cooks: the pepper glows in
    /// it. `None` draws the pepper still.
    pub cooking: Option<Color>,
    /// Draw this key and `menu` after the suffix: the key that opens an object's
    /// menu in the view with the keyboard, until the first menu ever opens,
    /// unless the prompt row names it.
    pub teach_menu: Option<&'a str>,
}

/// The bar as drawn, and where each of its segments is.
pub struct StatusLine {
    pub line: Line<'static>,
    pub segments: Vec<SegmentSpan>,
    /// Where the suffix's own text was drawn; `None` when it wasn't.
    pub suffix_at: Option<SuffixAt>,
    /// The columns its segments take, before the blanks that fill the row.
    pub end: usize,
}

impl StatusLine {
    /// Draw `text` in `style` from column `at`, past [`Self::end`], where the
    /// row was blank. It is no segment.
    pub fn put(&mut self, at: usize, text: String, style: Style) {
        let mut spans = std::mem::take(&mut self.line.spans);
        let mut width: usize = spans.iter().map(|s| dw(&s.content)).sum();
        while width > self.end
            && let Some(blanks) = spans.pop()
        {
            width -= dw(&blanks.content);
        }
        spans.push(Span::raw(" ".repeat(at.saturating_sub(width))));
        spans.push(Span::styled(text, style));
        self.line = Line::from(spans);
    }
}

/// Where the suffix's text starts on the bar, and which form of it was drawn,
/// so a caller can find a field it placed in that form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SuffixAt {
    /// The display column of its first character, from the bar's left edge.
    pub col: usize,
    /// The short form (`suffix_short`) was drawn, not `suffix`.
    pub short: bool,
}

/// The bar's spans as they are pushed, the columns they take, and the
/// segments marked on them.
#[derive(Default)]
struct Bar {
    spans: Vec<Span<'static>>,
    segments: Vec<SegmentSpan>,
    width: usize,
    suffix_at: Option<SuffixAt>,
    /// The blanks at its end.
    blanks: usize,
}

impl Bar {
    fn push(&mut self, span: Span<'static>) {
        self.width += dw(&span.content);
        self.spans.push(span);
    }

    /// Mark what was pushed since column `from` as `segment`, one span with
    /// the `segment` marked last when it ends at `from`.
    fn mark(&mut self, segment: StatusSegment, from: usize) {
        if let Some(last) = self.segments.last_mut()
            && last.segment == segment
            && last.end == from
        {
            last.end = self.width;
        } else if self.width > from {
            self.segments.push(SegmentSpan {
                segment,
                start: from,
                end: self.width,
            });
        }
    }

    /// Mark each folder of `path`, drawn as `drawn` from column `from`.
    fn mark_folders(&mut self, path: &str, drawn: &str, from: usize) {
        self.segments
            .extend(crate::ui::status_segments::path_folder_spans(
                path, drawn, ELLIPSIS, from,
            ));
    }

    /// Push `chips`, each in `style` patched with its own, marking each chip
    /// and the count.
    fn push_chips(&mut self, chips: ChipSpans, style: Style) {
        for (span, part) in chips.spans.into_iter().zip(chips.parts) {
            let from = self.width;
            self.push(Span::styled(span.content, style.patch(span.style)));
            if let Some(part) = part {
                self.mark(part, from);
            }
        }
    }

    fn finish(self) -> StatusLine {
        StatusLine {
            line: Line::from(self.spans),
            segments: self.segments,
            suffix_at: self.suffix_at,
            end: self.width - self.blanks,
        }
    }
}

/// `suffix` with the status bar's lesson after it, until a menu first opens:
/// `key` opens one.
fn with_menu_key(suffix: &str, key: &str) -> String {
    if suffix.is_empty() {
        format!("{key} menu")
    } else {
        format!("{suffix} {key} menu")
    }
}

/// Powerline right-pointing triangle (requires a Nerd Font or powerline-patched font).
const PL_SEP: &str = "\u{e0b0}";

const ELLIPSIS: &str = "...";

/// The columns the path keeps (or all it needs, when less) before the session
/// segment gives way to it.
const PATH_FLOOR: usize = 16;

/// The columns the path keeps beside the suffix: with fewer, the suffix isn't
/// drawn at all, so the terminal's edge never cuts it short.
const SUFFIX_PATH_FLOOR: usize = 8;

/// The status bar's mark for `unread` stderr lines, `⚠3` or `⚠99+`; `None`
/// when there are none.
pub fn stderr_notice(unread: u64) -> Option<String> {
    match unread {
        0 => None,
        1..=99 => Some(format!("\u{26a0}{unread}")),
        _ => Some("\u{26a0}99+".to_string()),
    }
}

/// Whether display column `col` of a drawn bar `line` falls on its `notice`.
/// The mouse asks this of the line the renderer recorded, so a click and the
/// glyph it hits can't disagree about where the glyph is.
pub fn notice_at(line: &Line<'_>, col: usize, notice: &str) -> bool {
    let mut x = 0;
    for span in &line.spans {
        let w = dw(&span.content);
        if (x..x + w).contains(&col) {
            return span.content == notice;
        }
        x += w;
    }
    false
}

/// Segment `segment`: `text` in `fg` on `bg`, then the separator into
/// `next_bg`, which is part of it.
fn push_segment(
    bar: &mut Bar,
    segment: StatusSegment,
    text: &str,
    fg: Color,
    bg: Color,
    next_bg: Color,
) {
    let from = bar.width;
    bar.push(Span::styled(
        text.to_string(),
        Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
    ));
    bar.push(Span::styled(PL_SEP, Style::default().fg(bg).bg(next_bg)));
    bar.mark(segment, from);
}

/// The suffix's segment, `text` padded, noting where its own text starts and
/// whether it is the `short` form.
fn push_suffix(bar: &mut Bar, text: &str, short: bool, fg: Color, bg: Color, next_bg: Color) {
    // Past the space that pads it.
    bar.suffix_at = Some(SuffixAt {
        col: bar.width + 1,
        short,
    });
    push_segment(bar, StatusSegment::Suffix, text, fg, bg, next_bg);
}

/// [`push_segment`] for a segment of styled spans: each drawn on `bg`, in `fg`
/// unless it has a colour of its own; the projects segment on its own deeper
/// brown. The separator leaves the last span's background, the tab in view's
/// when it ends the segment.
fn push_spans(
    bar: &mut Bar,
    segment: StatusSegment,
    spans: ChipSpans,
    fg: Color,
    bg: Color,
    next_bg: Color,
) {
    let from = bar.width;
    let bg = segment_bg(segment, bg);
    let end = spans.last().and_then(|s| s.style.bg).unwrap_or(bg);
    bar.push_chips(spans, Style::default().fg(fg).bg(bg));
    bar.push(Span::styled(PL_SEP, Style::default().fg(end).bg(next_bg)));
    bar.mark(segment, from);
}

/// The background of a segment of spans: the projects segment's own deeper
/// brown, else `bg`.
fn segment_bg(segment: StatusSegment, bg: Color) -> Color {
    if segment == StatusSegment::Projects {
        project_chips::SEGMENT_BG
    } else {
        bg
    }
}

/// The background a segment of `spans` starts on, for the separator into it:
/// its first span's own (the tab in view's, when it comes first), else the
/// segment's.
fn start_bg(segment: StatusSegment, spans: &ChipSpans, bg: Color) -> Color {
    spans
        .first()
        .and_then(|s| s.style.bg)
        .unwrap_or_else(|| segment_bg(segment, bg))
}

impl StatusBar<'_> {
    /// The session's segment text, ` NAME `, unless with it the path would
    /// get fewer than [`PATH_FLOOR`] columns of the `room` the other segments
    /// leave, with the shortest suffix: where you are keeps the room first.
    fn session_text(&self, room: usize) -> Option<String> {
        let text = format!(" {} ", self.session_name?);
        let least = dw(&text) + 1 + self.least_suffix(3);
        (room.saturating_sub(least) >= self.least_path(2)).then_some(text)
    }

    /// What the shortest suffix takes, with `around` columns of padding and
    /// separator; 0 for none.
    fn least_suffix(&self, around: usize) -> usize {
        let suffix = self.suffix_short.unwrap_or(self.suffix);
        if suffix.is_empty() {
            0
        } else {
            dw(suffix) + around
        }
    }

    /// The columns the path keeps before another segment is cut for it:
    /// [`PATH_FLOOR`], or all it takes with `padding`, when less.
    fn least_path(&self, padding: usize) -> usize {
        (dw(self.path) + padding).min(PATH_FLOOR)
    }

    /// The columns a suffix leaves the path: [`SUFFIX_PATH_FLOOR`], or the whole
    /// path when shorter.
    fn suffix_floor(&self) -> usize {
        dw(self.path).min(SUFFIX_PATH_FLOOR)
    }

    /// The suffix to draw in `room` columns, given what a suffix costs there
    /// and what the uncut path needs: the full one, unless it would cut the path
    /// and a short form exists. Whether it is the short one, too.
    fn fitting_suffix(
        &self,
        room: usize,
        cost: impl Fn(&str) -> usize,
        path_need: usize,
    ) -> (&str, bool) {
        match self.suffix_short {
            Some(short) if room.saturating_sub(cost(self.suffix)) < path_need => (short, true),
            _ => (self.suffix, false),
        }
    }

    /// [`Self::build`]'s line alone.
    #[cfg(test)]
    pub fn build_line(&self, area: Rect) -> Line<'static> {
        self.build(area).line
    }

    /// The bar as a styled [`Line`], exactly as it will be drawn — including the
    /// width-driven truncation — and where each segment of it is. Split out so
    /// the app layer can record what was actually rendered: a mouse selection
    /// maps screen COLUMNS back to characters, and a click a column to a
    /// segment, which only works against the drawn line.
    pub fn build(&self, area: Rect) -> StatusLine {
        if let Some(key) = self.teach_menu {
            let full = with_menu_key(self.suffix, key);
            let short = self.suffix_short.map(|short| with_menu_key(short, key));
            let bar = StatusBar {
                suffix: &full,
                suffix_short: short.as_deref(),
                teach_menu: None,
                ..*self
            };
            return bar.build(area);
        }
        if self.theme.mono {
            return self.plain_line(area);
        }
        self.powerline(area)
    }

    /// The logo, and the stderr notice after it. Truecolor terminals get the 🌶️
    /// emoji; degraded ones (GNU screen, non-truecolor) mangle the 2-cell astral
    /// glyph into junk, so paint a spice-red block instead — same 4-col
    /// footprint, reads as intentional.
    fn push_logo(&self, bar: &mut Bar, term_bg: Color) {
        self.push_pepper(bar, term_bg);
        if let Some(notice) = self.stderr_notice {
            bar.push(Span::styled(
                notice.to_string(),
                Style::default()
                    .fg(self.theme.prompt_prefix)
                    .bg(term_bg)
                    .add_modifier(Modifier::BOLD),
            ));
            bar.push(Span::styled(" ", Style::default().bg(term_bg)));
        }
    }

    /// Columns [`Self::push_logo`] takes: the pepper's four, and the notice
    /// with its trailing space.
    fn logo_width(&self) -> usize {
        4 + self.stderr_notice.map_or(0, |notice| dw(notice) + 1)
    }

    /// The pepper, four columns wide. Cooking, the plain block takes the
    /// simmer's colour, and the emoji glows between two half blocks of it.
    fn push_pepper(&self, bar: &mut Bar, term_bg: Color) {
        let plain = Style::default().bg(term_bg);
        if self.plain_logo {
            let (r, g, b) = crate::ui::theme::SPICE_HEAT[0];
            let pepper_red = Color::Rgb(r, g, b);
            let block = self.cooking.unwrap_or(pepper_red);
            bar.push(Span::styled(" ", plain));
            bar.push(Span::styled("  ", Style::default().bg(block)));
            bar.push(Span::styled(" ", plain));
            return;
        }
        // Pepper emoji gets its own span with terminal-default bg so the
        // emoji colour rendering isn't clipped by the segment background.
        let emoji = "\u{1f336}\u{fe0f}";
        match self.cooking {
            Some(glow) => {
                bar.push(Span::styled("\u{2590}", plain.fg(glow)));
                bar.push(Span::styled(emoji, plain));
                bar.push(Span::styled("\u{258c}", plain.fg(glow)));
            }
            None => bar.push(Span::styled(format!(" {emoji} "), plain)),
        }
    }

    #[allow(clippy::similar_names)]
    fn powerline(&self, area: Rect) -> StatusLine {
        let avail = area.width as usize;

        // Segment background/foreground colours.
        let proj_bg = Color::Rgb(0x7a, 0x4d, 0x3a); // warm brown (pepper-ish)
        let proj_fg = Color::Rgb(0xf2, 0xe8, 0xcf); // cream

        let sess_bg = self.theme.status_user; // lavender (reused)
        let sess_fg = Color::Rgb(0x1a, 0x1b, 0x26); // tokyo night bg

        let path_bg = Color::Rgb(0x3b, 0x40, 0x61); // muted indigo
        let path_fg = self.theme.status_path;

        let git_bg = Color::Rgb(0x2a, 0x2e, 0x45); // slightly lighter than suffix
        let git_fg = self.theme.exec; // soft green

        // Agent segment sits between git and suffix. Uses the pick
        // accent so it visually distinguishes from the
        // git/file-state band.
        let agent_bg = Color::Rgb(0x32, 0x36, 0x52);
        let agent_fg = self.theme.pick;

        let suffix_bg = Color::Rgb(0x24, 0x28, 0x3b); // darker
        let suffix_fg = self.theme.status_suffix;

        let term_bg = Color::Reset;

        let emoji_w = self.logo_width(); // space + 🌶️ (2 cols) + space, then the notice

        let git_text = self.git_info.map(|g| format!(" \u{e0a0} {g} "));
        let agent_text = self.agent_info.map(|a| format!(" \u{f120} {a} ")); // 󰰠 terminal-shell-like glyph

        let width_of = |t: &Option<String>| t.as_deref().map_or(0, |s| dw(s) + 1);
        let git_w = width_of(&git_text);
        let agent_w = width_of(&agent_text);
        // The path's padding and its separator.
        let least = emoji_w + git_w + agent_w + self.least_suffix(3) + self.least_path(2) + 1;
        let project_spans = self.project_spans(avail, least);
        let project_w = project_spans
            .as_ref()
            .map_or(0, |(_, s)| project_chips::width(s) + 1);
        let session_text =
            self.session_text(avail.saturating_sub(emoji_w + project_w + git_w + agent_w + 1));
        let session_w = width_of(&session_text);
        // A suffix segment is ` text ` plus its separator; the path's is ` path `.
        let room = avail.saturating_sub(emoji_w + project_w + session_w + git_w + agent_w + 1);
        let cost = |s: &str| if s.is_empty() { 0 } else { dw(s) + 3 };
        let (suffix, short) = self.fitting_suffix(room, cost, dw(self.path) + 2);
        let suffix_text = whole_suffix(suffix, room, self.suffix_floor());
        let suffix_w = width_of(&suffix_text);

        // path_budget = avail − (emoji + optional segments + path-sep).
        let fixed = emoji_w + project_w + session_w + git_w + agent_w + suffix_w + 1;
        let path_budget = avail.saturating_sub(fixed);
        let path_cut = truncate_middle(self.path, path_budget.saturating_sub(2));
        let path_text = format!(" {path_cut} ");

        let path_next_bg = if git_text.is_some() {
            git_bg
        } else if agent_text.is_some() {
            agent_bg
        } else if suffix_text.is_some() {
            suffix_bg
        } else {
            term_bg
        };

        let mut bar = Bar::default();
        self.push_logo(&mut bar, term_bg);

        if let Some(ref text) = session_text {
            let next_bg = project_spans.as_ref().map_or(path_bg, |(segment, spans)| {
                start_bg(*segment, spans, proj_bg)
            });
            let session = StatusSegment::Session;
            push_segment(&mut bar, session, text, sess_fg, sess_bg, next_bg);
        }
        if let Some((segment, project)) = project_spans {
            push_spans(&mut bar, segment, project, proj_fg, proj_bg, path_bg);
        }

        // Path (always present).
        let from = bar.width;
        bar.push(Span::styled(
            path_text.clone(),
            Style::default().fg(path_fg).bg(path_bg),
        ));
        bar.push(Span::styled(
            PL_SEP,
            Style::default().fg(path_bg).bg(path_next_bg),
        ));
        bar.mark(StatusSegment::Path, from);
        bar.mark_folders(self.path, &path_cut, from + 1);

        if let Some(ref text) = git_text {
            let next_bg = if agent_text.is_some() {
                agent_bg
            } else if suffix_text.is_some() {
                suffix_bg
            } else {
                term_bg
            };
            push_segment(&mut bar, StatusSegment::Git, text, git_fg, git_bg, next_bg);
        }
        if let Some(ref text) = agent_text {
            let next_bg = suffix_text.as_ref().map_or(term_bg, |_| suffix_bg);
            let agent = StatusSegment::Agent;
            push_segment(&mut bar, agent, text, agent_fg, agent_bg, next_bg);
        }
        if let Some(ref text) = suffix_text {
            push_suffix(&mut bar, text, short, suffix_fg, suffix_bg, term_bg);
        }

        // Fill remaining width.
        let used: usize =
            emoji_w + project_w + session_w + dw(&path_text) + 1 + git_w + agent_w + suffix_w;
        if used < avail {
            bar.blanks = avail - used;
            bar.push(Span::styled(
                " ".repeat(avail - used),
                Style::default().bg(term_bg),
            ));
        }

        bar.finish()
    }

    /// The project segment, padded, before the bar's colours: `PROJECT_HOME`'s
    /// basename with one project open, else the chips, beside the `least`
    /// columns the other segments take at their shortest.
    fn project_spans(&self, avail: usize, least: usize) -> Option<(StatusSegment, ChipSpans)> {
        let mut spans = ChipSpans::default();
        let Some(chips) = self.projects else {
            let home = self.project_home?;
            let bold = Style::default().add_modifier(Modifier::BOLD);
            spans.push(Span::styled(format!(" {home} "), bold), None);
            return Some((StatusSegment::Project, spans));
        };
        // The logo, the padding and the separator.
        let most = avail.saturating_sub(4 + 3);
        let drawn = chips.spans(chip_room(avail, least + 3), most, self.theme);
        let [before, after] = drawn.edges;
        let [first, last] = drawn.edge_parts();
        spans.push(Span::styled(" ", before), first);
        spans.append(drawn);
        spans.push(Span::styled(" ", after), last);
        Some((StatusSegment::Projects, spans))
    }

    /// Fallback plain rendering for mono mode.
    fn plain_line(&self, area: Rect) -> StatusLine {
        let avail = area.width as usize;

        let bold = Style::default().add_modifier(Modifier::BOLD);
        let mut bar = Bar::default();
        if let Some(notice) = self.stderr_notice {
            bar.push(Span::styled(notice.to_string(), bold));
            bar.push(Span::raw(" "));
        }
        if let Some(chips) = self.projects {
            if let Some(session) = self.session_name {
                let from = bar.width;
                bar.push(Span::styled(session.to_string(), bold));
                bar.mark(StatusSegment::Session, from);
                bar.push(Span::styled(" ", bold));
            }
            let from = bar.width;
            let most = avail.saturating_sub(2 + bar.width);
            // The `: ` after the chips, too.
            let least = bar.width + 2 + self.least_suffix(2) + self.least_path(0);
            bar.push_chips(
                chips.spans(chip_room(avail, least), most, self.theme),
                Style::default(),
            );
            bar.push(Span::raw(": "));
            bar.mark(StatusSegment::Projects, from);
        } else {
            self.push_plain_prefix(&mut bar, bold);
        }
        let pre_w = bar.width;
        let cost = |s: &str| if s.is_empty() { 0 } else { 2 + dw(s) };
        let (suffix, short) = self.fitting_suffix(avail.saturating_sub(pre_w), cost, dw(self.path));
        let suffix_w = cost(suffix);

        let path_budget = avail.saturating_sub(pre_w + suffix_w);
        let (path_disp, suffix_disp) = if path_budget >= self.suffix_floor() {
            (truncate_middle(self.path, path_budget), suffix.to_string())
        } else {
            let budget = avail.saturating_sub(pre_w);
            (truncate_middle(self.path, budget), String::new())
        };

        let from = bar.width;
        bar.mark_folders(self.path, &path_disp, from);
        bar.push(Span::raw(path_disp));
        bar.mark(StatusSegment::Path, from);
        if !suffix_disp.is_empty() {
            bar.push(Span::raw("  "));
            let from = bar.width;
            bar.suffix_at = Some(SuffixAt { col: from, short });
            bar.push(Span::styled(
                suffix_disp,
                Style::default().add_modifier(Modifier::DIM),
            ));
            bar.mark(StatusSegment::Suffix, from);
        }
        bar.finish()
    }

    /// Mono's `SAFFRON_CUMIN spyc: `: the session and the project, each a
    /// segment of its own, and nothing when neither is set.
    fn push_plain_prefix(&self, bar: &mut Bar, bold: Style) {
        let parts = [
            (self.session_name, StatusSegment::Session),
            (self.project_home, StatusSegment::Project),
        ];
        let mut any = false;
        for (text, segment) in parts {
            let Some(text) = text else { continue };
            if any {
                bar.push(Span::styled(" ", bold));
            }
            let from = bar.width;
            bar.push(Span::styled(text.to_string(), bold));
            bar.mark(segment, from);
            any = true;
        }
        if any {
            bar.push(Span::styled(": ", bold));
        }
    }
}

/// The suffix's segment, ` suffix `, when it fits whole in `room` with `floor`
/// columns and their padding left for the path, as in mono; otherwise none, so
/// the terminal's edge never cuts it short.
fn whole_suffix(suffix: &str, room: usize, floor: usize) -> Option<String> {
    let text = format!(" {suffix} ");
    let need = dw(&text) + 1 + floor + 2;
    (!suffix.is_empty() && room >= need).then_some(text)
}

/// The chips' room in an `avail`-wide bar whose other segments take `least`
/// columns at their shortest, the session left out where it gives way: all that
/// is left, so a label is cut only once the bar is full. Never less than a third
/// of the bar, less the powerline segment's padding and separator, however much
/// the others take.
fn chip_room(avail: usize, least: usize) -> usize {
    let third = (avail / 3).saturating_sub(3);
    avail.saturating_sub(least).max(third)
}

/// Elide the middle of `s` to fit `max` display columns, keeping a third of the
/// budget for the head and two thirds for the tail — a path's leaf identifies it
/// better than its root does. Both halves cut on grapheme-cluster boundaries.
/// (Deliberately not `unicode_truncate_centered`, which would split the budget
/// evenly and lose that bias.)
pub fn truncate_middle(s: &str, max: usize) -> String {
    if dw(s) <= max {
        return s.to_string();
    }
    let ellipsis_w = dw(ELLIPSIS);
    if max <= ellipsis_w {
        // Degenerate: just return the tail that fits.
        return display_take_tail(s, max);
    }
    let budget = max - ellipsis_w;
    let head_budget = budget / 3;
    let tail_budget = budget - head_budget;
    let head = super::display_truncate(s, head_budget);
    let tail = display_take_tail(s, tail_budget);
    format!("{head}{ELLIPSIS}{tail}")
}

/// Take the last `max` display columns from a string. Thin owned wrapper over
/// the shared [`super::display_truncate_tail`], which cuts on grapheme-cluster
/// boundaries — this used to walk chars and could both mismeasure a cluster's
/// width and slice one in half.
fn display_take_tail(s: &str, max: usize) -> String {
    super::display_truncate_tail(s, max).to_string()
}

/// Shorthand for `super::display_width(s)`.
fn dw(s: &str) -> usize {
    super::display_width(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::widgets::Paragraph;

    #[test]
    fn short_path_unchanged() {
        assert_eq!(truncate_middle("/a/b", 20), "/a/b");
    }

    #[test]
    fn middle_truncation_favours_tail() {
        let s = "/Users/x/src/spyc/a/b/c/very_long_directory_name";
        let out = truncate_middle(s, 25);
        assert_eq!(dw(&out), 25);
        assert!(out.starts_with("/User"));
        assert!(out.contains("..."));
        assert!(out.ends_with("directory_name") || out.ends_with("ctory_name"));
    }

    #[test]
    fn degenerate_budget_keeps_tail() {
        let out = truncate_middle("/very/long/path", 3);
        assert_eq!(out, "ath");
    }

    // ── snapshot tests (TestBackend) ──────────────────────────────

    use ratatui::{Terminal, backend::TestBackend};

    #[allow(clippy::too_many_arguments)]
    fn render_status_to_string(
        project_home: Option<&str>,
        session_name: Option<&str>,
        path: &str,
        suffix: &str,
        git_info: Option<&str>,
        agent_info: Option<&str>,
        mono: bool,
        width: u16,
    ) -> String {
        render_with_logo(
            project_home,
            session_name,
            path,
            suffix,
            git_info,
            agent_info,
            mono,
            false,
            width,
        )
    }

    #[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
    fn render_with_logo(
        project_home: Option<&str>,
        session_name: Option<&str>,
        path: &str,
        suffix: &str,
        git_info: Option<&str>,
        agent_info: Option<&str>,
        mono: bool,
        plain_logo: bool,
        width: u16,
    ) -> String {
        let backend = TestBackend::new(width, 1);
        let mut terminal = Terminal::new(backend).unwrap();
        let theme = if mono {
            Theme {
                mono: true,
                ..Theme::default()
            }
        } else {
            Theme::default()
        };
        terminal
            .draw(|f| {
                let area = Rect::new(0, 0, width, 1);
                let bar = StatusBar {
                    project_home,
                    session_name,
                    projects: None,
                    path,
                    suffix,
                    suffix_short: None,
                    git_info,
                    agent_info,
                    theme: &theme,
                    plain_logo,
                    stderr_notice: None,
                    cooking: None,
                    teach_menu: None,
                };
                f.render_widget(Paragraph::new(bar.build_line(area)), area);
            })
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        let mut out = String::new();
        for x in 0..buf.area.width {
            out.push_str(buf.cell((x, 0)).map_or(" ", |c| c.symbol()));
        }
        out.trim_end().to_string()
    }

    /// The bar's text at `width`, with a short suffix to fall back on.
    fn bar_text(path: &str, mono: bool, width: u16) -> String {
        let theme = Theme {
            mono,
            ..Theme::default()
        };
        let bar = StatusBar {
            project_home: Some("spyc"),
            session_name: None,
            projects: None,
            path,
            suffix: "[picks:3 hidden:12 sort:mtime]",
            suffix_short: Some("[p:3 h:12 s:t]"),
            git_info: None,
            agent_info: None,
            theme: &theme,
            plain_logo: true,
            stderr_notice: None,
            cooking: None,
            teach_menu: None,
        };
        bar.build_line(Rect::new(0, 0, width, 1))
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect()
    }

    const PATH: &str = "~/src/spyc/src/app/render";

    #[test]
    fn the_full_suffix_is_drawn_while_the_path_fits() {
        for mono in [false, true] {
            let text = bar_text(PATH, mono, 120);
            assert!(text.contains("[picks:3 hidden:12 sort:mtime]"), "{text}");
            assert!(text.contains(PATH), "{text}");
        }
    }

    /// The width where the full words would cut the path but the short forms
    /// don't: the path is what the user navigates by, so it wins the room.
    #[test]
    fn the_short_suffix_is_drawn_when_the_full_one_would_cut_the_path() {
        for mono in [false, true] {
            let text = bar_text(PATH, mono, 58);
            assert!(text.contains("[p:3 h:12 s:t]"), "mono={mono}: {text}");
            assert!(text.contains(PATH), "mono={mono}: {text}");
        }
    }

    /// The lesson rides the suffix in both styles: after the column's state,
    /// in the short form too, and alone when the column has none.
    #[test]
    fn teach_menu_follows_the_suffix_or_stands_alone() {
        let theme = Theme::default();
        let mono = Theme {
            mono: true,
            ..Theme::default()
        };
        for theme in [&theme, &mono] {
            let text = |suffix: &str, suffix_short: Option<&str>, width: u16| -> String {
                let bar = StatusBar {
                    project_home: Some("spyc"),
                    session_name: None,
                    projects: None,
                    path: PATH,
                    suffix,
                    suffix_short,
                    git_info: None,
                    agent_info: None,
                    theme,
                    plain_logo: true,
                    stderr_notice: None,
                    cooking: None,
                    teach_menu: Some("."),
                };
                bar.build_line(Rect::new(0, 0, width, 1))
                    .spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect()
            };
            let mono = theme.mono;
            let full = text(
                "[picks:3 hidden:12 sort:mtime]",
                Some("[p:3 h:12 s:t]"),
                120,
            );
            assert!(
                full.contains("[picks:3 hidden:12 sort:mtime] . menu"),
                "mono={mono}: {full}"
            );
            let short = text("[picks:3 hidden:12 sort:mtime]", Some("[p:3 h:12 s:t]"), 65);
            assert!(
                short.contains("[p:3 h:12 s:t] . menu"),
                "mono={mono}: {short}"
            );
            assert!(short.contains(PATH), "mono={mono}: {short}");
            let alone = text("", None, 120);
            assert!(alone.contains(". menu"), "mono={mono}: {alone}");
        }
    }

    #[test]
    fn with_no_short_form_the_path_truncates_as_before() {
        let theme = Theme::default();
        let bar = StatusBar {
            project_home: Some("spyc"),
            session_name: None,
            projects: None,
            path: PATH,
            suffix: "[picks:3 hidden:12 sort:mtime]",
            suffix_short: None,
            git_info: None,
            agent_info: None,
            theme: &theme,
            plain_logo: true,
            stderr_notice: None,
            cooking: None,
            teach_menu: None,
        };
        let text: String = bar
            .build_line(Rect::new(0, 0, 58, 1))
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(text.contains("[picks:3 hidden:12 sort:mtime]"), "{text}");
        assert!(text.contains(ELLIPSIS), "{text}");
    }

    #[test]
    fn snapshot_status_mono_basic() {
        let out = render_status_to_string(
            None,
            Some("SAFFRON_CUMIN"),
            "/tmp",
            "",
            None,
            None,
            true,
            60,
        );
        insta::assert_snapshot!(out);
    }

    #[test]
    fn snapshot_status_mono_with_suffix() {
        let out = render_status_to_string(
            Some("spyc"),
            Some("SAFFRON_CUMIN"),
            "/home/user/src",
            "[picks:2 m1:on]",
            None,
            None,
            true,
            60,
        );
        insta::assert_snapshot!(out);
    }

    #[test]
    fn snapshot_status_powerline_basic() {
        let out = render_status_to_string(
            None,
            Some("SAFFRON_CUMIN"),
            "/tmp",
            "",
            None,
            None,
            false,
            80,
        );
        insta::assert_snapshot!(out);
    }

    #[test]
    fn snapshot_status_powerline_with_git() {
        let out = render_status_to_string(
            Some("spyc"),
            Some("SAFFRON_CUMIN"),
            "/home/src",
            "[picks:1]",
            Some("main*"),
            None,
            false,
            80,
        );
        insta::assert_snapshot!(out);
    }

    #[test]
    fn snapshot_status_powerline_with_agent() {
        // New segment: agent identity (claude/codex/agy with short
        // session-id when known) renders between `git` and `suffix`.
        let out = render_status_to_string(
            Some("spyc"),
            Some("SAFFRON_CUMIN"),
            "/home/src",
            "[picks:1]",
            Some("main*"),
            Some("claude:76422c62"),
            false,
            96,
        );
        insta::assert_snapshot!(out);
    }

    /// The chips take the project segment's place, after the session's, on
    /// the project segment's background, each glyph keeping its own colour.
    #[test]
    fn the_chips_take_the_project_place_after_the_session() {
        use crate::ui::project_chips::{BLOCKED_RED, ProjectAttention, ProjectChip};
        let theme = Theme::default();
        let chips = ProjectChips {
            chips: vec![
                ProjectChip {
                    label: "web".into(),
                    attention: Some(ProjectAttention::Blocked),
                    active: false,
                },
                ProjectChip {
                    label: "spyc".into(),
                    attention: None,
                    active: true,
                },
            ],
            pulse: Color::Red,
            held: None,
        };
        let bar = StatusBar {
            project_home: Some("spyc"),
            session_name: Some("SAFFRON_CUMIN"),
            projects: Some(&chips),
            path: PATH,
            suffix: "",
            suffix_short: None,
            git_info: None,
            agent_info: None,
            theme: &theme,
            plain_logo: true,
            stderr_notice: None,
            cooking: None,
            teach_menu: None,
        };
        let line = bar.build_line(Rect::new(0, 0, 120, 1));
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains(" web ■ \u{e0b0} spyc "), "{text}");
        let session = text.find(" SAFFRON_CUMIN ").expect("the session is drawn");
        assert!(session < text.find(" web ").unwrap_or(0), "{text}");
        let glyph = line
            .spans
            .iter()
            .find(|s| s.content == "■")
            .expect("a glyph");
        let label = |name: &str| {
            line.spans
                .iter()
                .find(|s| s.content == name)
                .expect("a label")
                .style
        };
        assert_eq!(glyph.style.fg, Some(BLOCKED_RED));
        assert_eq!(glyph.style.bg, label("web").bg);
        assert!(glyph.style.bg.is_some());
        assert_eq!(label("web").bg, Some(project_chips::SEGMENT_BG));
        let tab = Some(theme.cursor_bg);
        assert_eq!(label("spyc").bg, tab);
        let at = line
            .spans
            .iter()
            .position(|s| s.content == "spyc")
            .expect("the tab");
        let after = &line.spans[at + 3];
        assert_eq!(
            (after.content.as_ref(), after.style.bg),
            (" ", tab),
            "the tab reaches the bar's padding"
        );
        let sep = &line.spans[at + 4];
        assert_eq!(
            (sep.content.as_ref(), sep.style.fg),
            (PL_SEP, tab),
            "and the segment ends from the tab's colour"
        );
    }

    /// A bar of `width` with the session, `chips` or one project `spyc`,
    /// and `path`, as text, and its spans.
    fn session_bar(chips: Option<&ProjectChips>, path: &str, width: u16) -> Line<'static> {
        let theme = Theme::default();
        StatusBar {
            project_home: Some("spyc"),
            session_name: Some("SAFFRON_CUMIN"),
            projects: chips,
            path,
            suffix: "[picks:1]",
            suffix_short: Some("[p:1]"),
            git_info: Some("main*"),
            agent_info: Some("claude:76422c62"),
            theme: &theme,
            plain_logo: true,
            stderr_notice: None,
            cooking: None,
            teach_menu: None,
        }
        .build_line(Rect::new(0, 0, width, 1))
    }

    fn two_chips(active_first: bool) -> ProjectChips {
        use crate::ui::project_chips::ProjectChip;
        ProjectChips {
            chips: vec![
                ProjectChip {
                    label: "web".into(),
                    attention: None,
                    active: active_first,
                },
                ProjectChip {
                    label: "spyc".into(),
                    attention: None,
                    active: !active_first,
                },
            ],
            pulse: Color::Red,
            held: None,
        }
    }

    fn line_text(line: &Line<'_>) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    /// The session leads the bar, before the project, with one project open
    /// or several.
    #[test]
    fn the_session_leads_the_projects() {
        let chips = two_chips(false);
        for (chips, project) in [(None, " spyc "), (Some(&chips), " web ")] {
            let text = line_text(&session_bar(chips, PATH, 160));
            let session = text.find("SAFFRON_CUMIN").expect("the session is drawn");
            let project = text.find(project).expect("the project is drawn");
            assert!(session < project, "{text}");
            assert!(text[..session].trim().chars().count() <= 2, "{text}");
        }
    }

    /// The separator out of the session runs into the colour the projects
    /// start on: the tab's, when the project in view comes first.
    #[test]
    fn the_session_runs_into_the_first_chips_colour() {
        let theme = Theme::default();
        for (active_first, start) in [(true, theme.cursor_bg), (false, project_chips::SEGMENT_BG)] {
            let chips = two_chips(active_first);
            let line = session_bar(Some(&chips), PATH, 160);
            let at = line
                .spans
                .iter()
                .position(|s| s.content.contains("SAFFRON_CUMIN"))
                .expect("the session");
            let sep = &line.spans[at + 1];
            assert_eq!(
                (sep.content.as_ref(), sep.style.fg, sep.style.bg),
                (PL_SEP, Some(theme.status_user), Some(start)),
                "active_first={active_first}"
            );
        }
    }

    /// In a narrow bar the session gives way before the path is squeezed
    /// under [`PATH_FLOOR`] columns; in a wide one both are whole.
    #[test]
    fn the_session_gives_way_to_the_path() {
        let path = "/home/someone/src/a/long/path/to/somewhere";
        let (mut shown, mut hidden) = (false, false);
        for width in 40u16..=160 {
            let text = line_text(&session_bar(None, path, width));
            if !text.contains("SAFFRON_CUMIN") {
                hidden = true;
                continue;
            }
            shown = true;
            let drawn = text
                .split('\u{e0b0}')
                .find(|s| s.trim().starts_with('/'))
                .map_or(0, |s| dw(s.trim()));
            assert!(drawn >= PATH_FLOOR - 2, "width={width}: {text}");
        }
        assert!(shown && hidden, "shown={shown} hidden={hidden}");
    }

    /// Three projects, the second in view, with these labels.
    fn three_chips(labels: [&str; 3]) -> ProjectChips {
        use crate::ui::project_chips::ProjectChip;
        let chip = |i: usize| ProjectChip {
            label: labels[i].into(),
            attention: None,
            active: i == 1,
        };
        ProjectChips {
            chips: (0..3).map(chip).collect(),
            pulse: Color::Red,
            held: None,
        }
    }

    const LONG_PATH: &str = "/home/someone/src/a/long/path/to/somewhere";

    /// A bar with every segment, its projects `chips`, `width` columns wide.
    fn full_bar(chips: &ProjectChips, mono: bool, width: u16) -> StatusLine {
        let theme = Theme {
            mono,
            ..Theme::default()
        };
        StatusBar {
            project_home: Some("spyc"),
            session_name: Some("SAFFRON_CUMIN"),
            projects: Some(chips),
            path: LONG_PATH,
            suffix: "[picks:1]",
            suffix_short: Some("[p:1]"),
            git_info: Some("main*"),
            agent_info: Some("claude:76422c62"),
            theme: &theme,
            plain_logo: true,
            stderr_notice: None,
            cooking: None,
            teach_menu: None,
        }
        .build(Rect::new(0, 0, width, 1))
    }

    /// The labels are cut only once the bar is full: wherever the whole bar
    /// fits, every segment is whole, and as it narrows the session, the long
    /// suffix and the path's middle give way before any label does. The label
    /// in view is whole until the others are at their shortest. Mono, which
    /// has no place for them, leaves out git and the agent and keeps the
    /// session.
    #[test]
    fn the_labels_are_whole_until_the_bar_is_full() {
        let labels = ["warehouse_in_cloud", "inventory_platform", "docs"];
        let chips = three_chips(labels);
        for mono in [false, true] {
            let widest = full_bar(&chips, mono, 400);
            let need = widest.segments.last().expect("segments").end;
            let (mut whole, mut cut) = (0, 0);
            for width in (60..=400u16).rev() {
                let text = line_text(&full_bar(&chips, mono, width).line);
                let at = format!("mono={mono} width={width}: {text}");
                let all = labels.iter().all(|l| text.contains(l));
                if usize::from(width) >= need {
                    whole += 1;
                    assert!(all, "{at}");
                    for part in ["SAFFRON_CUMIN", LONG_PATH, "[picks:1]"] {
                        assert!(text.contains(part), "{part}: {at}");
                    }
                } else if !all {
                    cut += 1;
                    assert!(mono || !text.contains("SAFFRON_CUMIN"), "{at}");
                    assert!(!text.contains("[picks:1]"), "{at}");
                    assert!(!text.contains(LONG_PATH), "{at}");
                    let path = text
                        .split(['\u{e0b0}', ' '])
                        .rfind(|s| s.contains("..."))
                        .map_or(0, dw);
                    assert!(path <= PATH_FLOOR, "{at}");
                    let shortest = !text.contains("docs") || text.contains("w\u{2026}ud");
                    assert!(text.contains(labels[1]) || shortest, "{at}");
                }
            }
            assert!(whole > 0 && cut > 0, "mono={mono} whole={whole} cut={cut}");
        }
    }

    /// A path shorter than the columns kept beside a suffix needs no more than
    /// its own: the short suffix is there at every width, and no label is cut
    /// beside blank columns.
    #[test]
    fn a_short_path_leaves_no_blank_beside_a_cut_label() {
        let labels = ["warehouse_in_cloud", "inventory_platform", "docs"];
        let chips = three_chips(labels);
        let mut cut = 0;
        for mono in [false, true] {
            let theme = Theme {
                mono,
                ..Theme::default()
            };
            for width in 70..=130u16 {
                let bar = StatusBar {
                    project_home: Some("spyc"),
                    session_name: None,
                    projects: Some(&chips),
                    path: "/tmp",
                    suffix: "[picks:1]",
                    suffix_short: Some("[p:1]"),
                    git_info: Some("main*"),
                    agent_info: None,
                    theme: &theme,
                    plain_logo: true,
                    stderr_notice: None,
                    cooking: None,
                    teach_menu: None,
                }
                .build(Rect::new(0, 0, width, 1));
                let text = line_text(&bar.line);
                let at = format!("mono={mono} width={width}: {text}");
                assert!(text.contains("[p:1]") || text.contains("[picks:1]"), "{at}");
                assert!(text.contains("/tmp"), "{at}");
                cut += usize::from(!labels.iter().all(|l| text.contains(l)));
            }
        }
        assert!(cut > 0, "no width cut a label");
    }

    /// At every width each chip's click area holds that chip's label and no
    /// other, and a label of wide characters is cut between two of them.
    #[test]
    fn a_chips_click_area_is_where_its_label_is_drawn() {
        use ratatui::buffer::Buffer;
        let labels = ["日本語の仕事", "今日は雨です", "web-api-server"];
        let chips = three_chips(labels);
        let mut seen = 0;
        for mono in [false, true] {
            for width in 60..=300u16 {
                let bar = full_bar(&chips, mono, width);
                let area = Rect::new(0, 0, width, 1);
                let mut buffer = Buffer::empty(area);
                ratatui::widgets::Widget::render(Paragraph::new(bar.line), area, &mut buffer);
                for span in &bar.segments {
                    let StatusSegment::ProjectLabel(i) = span.segment else {
                        continue;
                    };
                    let mut drawn = String::new();
                    let mut x = span.start;
                    while x < span.end {
                        let symbol = buffer[(u16::try_from(x).expect("a column"), 0)].symbol();
                        drawn.push_str(symbol);
                        x += dw(symbol).max(1);
                    }
                    let drawn = drawn.trim();
                    let (head, tail) = drawn.split_once('\u{2026}').unwrap_or((drawn, ""));
                    let fits = labels[i].starts_with(head) && labels[i].ends_with(tail);
                    assert!(fits && !drawn.is_empty(), "width={width} chip {i}: {drawn}");
                    seen += 1;
                }
            }
        }
        assert!(seen > 1000, "{seen}");
    }

    /// Mono draws the session first too: `SAFFRON_CUMIN web | spyc: path`.
    #[test]
    fn mono_draws_the_session_before_the_chips() {
        let theme = Theme {
            mono: true,
            ..Theme::default()
        };
        let chips = two_chips(false);
        let bar = StatusBar {
            project_home: Some("spyc"),
            session_name: Some("SAFFRON_CUMIN"),
            projects: Some(&chips),
            path: PATH,
            suffix: "",
            suffix_short: None,
            git_info: None,
            agent_info: None,
            theme: &theme,
            plain_logo: true,
            stderr_notice: None,
            cooking: None,
            teach_menu: None,
        };
        let text = line_text(&bar.build_line(Rect::new(0, 0, 120, 1)));
        assert!(text.starts_with("SAFFRON_CUMIN web"), "{text}");
    }

    /// However narrow the bar, the narrowest step's `■` and the segment's end
    /// (the separator, or mono's `: `) are on it: the label is cut first.
    #[test]
    fn the_narrowest_chips_fit_the_bar() {
        use crate::ui::project_chips::{ProjectAttention, ProjectChip};
        let chips = ProjectChips {
            chips: vec![
                ProjectChip {
                    label: "a-long-project-name".into(),
                    attention: None,
                    active: true,
                },
                ProjectChip {
                    label: "x".into(),
                    attention: Some(ProjectAttention::Blocked),
                    active: false,
                },
            ],
            pulse: Color::Red,
            held: None,
        };
        for mono in [false, true] {
            let theme = Theme {
                mono,
                ..Theme::default()
            };
            let end = if mono { ": " } else { PL_SEP };
            for w in 12..40u16 {
                let bar = StatusBar {
                    project_home: None,
                    session_name: None,
                    projects: Some(&chips),
                    path: PATH,
                    suffix: "",
                    suffix_short: None,
                    git_info: None,
                    agent_info: None,
                    theme: &theme,
                    plain_logo: true,
                    stderr_notice: None,
                    cooking: None,
                    teach_menu: None,
                };
                let line = bar.build_line(Rect::new(0, 0, w, 1));
                let mut col = 0;
                let mut block = false;
                let ends = line.spans.iter().find_map(|s| {
                    block |= s.content == "■";
                    col += dw(&s.content);
                    (block && s.content == end).then_some(col)
                });
                let ends = ends.expect("the block and the segment's end");
                assert!(ends <= usize::from(w), "mono={mono} w={w}: {line:?}");
            }
        }
    }

    /// What follows the chips on the bar stays where it is as the projects'
    /// agents change, in colour and in mono, at any width: the path starts
    /// at one column whatever they are doing.
    #[test]
    fn the_bar_holds_its_place_as_agents_change() {
        use crate::ui::project_chips::{ProjectAttention, ProjectChip};
        for mono in [false, true] {
            let theme = Theme {
                mono,
                ..Theme::default()
            };
            for w in [120u16, 40, 30] {
                let mut starts = std::collections::BTreeSet::new();
                for attention in [
                    None,
                    Some(ProjectAttention::Working),
                    Some(ProjectAttention::Blocked),
                ] {
                    let chips = ProjectChips {
                        chips: vec![
                            ProjectChip {
                                label: "web".into(),
                                attention,
                                active: false,
                            },
                            ProjectChip {
                                label: "spyc".into(),
                                attention: None,
                                active: true,
                            },
                        ],
                        pulse: Color::Red,
                        held: None,
                    };
                    let bar = StatusBar {
                        project_home: None,
                        session_name: None,
                        projects: Some(&chips),
                        path: PATH,
                        suffix: "",
                        suffix_short: None,
                        git_info: None,
                        agent_info: None,
                        theme: &theme,
                        plain_logo: true,
                        stderr_notice: None,
                        cooking: None,
                        teach_menu: None,
                    };
                    let line = bar.build_line(Rect::new(0, 0, w, 1));
                    let path = line
                        .spans
                        .iter()
                        .position(|s| s.content.trim_start().starts_with("~/"))
                        .expect("the path");
                    let before = line.spans[..path]
                        .iter()
                        .map(|s| dw(&s.content))
                        .sum::<usize>();
                    starts.insert(before);
                }
                assert_eq!(starts.len(), 1, "mono={mono} w={w}: {starts:?}");
            }
        }
    }

    /// The parting between the chips is drawn neither bold nor dim, so it
    /// stands out from the dim labels on either side of it.
    #[test]
    fn the_parting_stands_out_from_the_dim_labels() {
        use crate::ui::project_chips::ProjectChip;
        let theme = Theme::default();
        let chips = ProjectChips {
            chips: vec![
                ProjectChip {
                    label: "web".into(),
                    attention: None,
                    active: false,
                },
                ProjectChip {
                    label: "api".into(),
                    attention: None,
                    active: false,
                },
                ProjectChip {
                    label: "spyc".into(),
                    attention: None,
                    active: true,
                },
            ],
            pulse: Color::Red,
            held: None,
        };
        let bar = StatusBar {
            project_home: None,
            session_name: None,
            projects: Some(&chips),
            path: PATH,
            suffix: "",
            suffix_short: None,
            git_info: None,
            agent_info: None,
            theme: &theme,
            plain_logo: true,
            stderr_notice: None,
            cooking: None,
            teach_menu: None,
        };
        let line = bar.build_line(Rect::new(0, 0, 120, 1));
        let parting = line
            .spans
            .iter()
            .find(|s| s.content.contains('\u{e0b1}'))
            .expect("a parting");
        let web = line
            .spans
            .iter()
            .find(|s| s.content == "web")
            .expect("web's label");
        let loud = Modifier::DIM | Modifier::BOLD;
        assert!(!parting.style.add_modifier.intersects(loud), "{parting:?}");
        assert!(web.style.add_modifier.contains(Modifier::DIM), "{web:?}");
    }

    #[test]
    fn plain_logo_replaces_pepper_emoji_with_a_block() {
        // Truecolor: the 🌶️ emoji is present in the rendered header.
        let emoji = render_with_logo(None, Some("S"), "/tmp", "", None, None, false, false, 60);
        assert!(
            emoji.contains('\u{1f336}'),
            "expected pepper emoji, got {emoji:?}"
        );
        // Degraded (GNU screen / non-truecolor): the mangled glyph is gone,
        // replaced by a plain block — the segment text still renders after it.
        let plain = render_with_logo(None, Some("S"), "/tmp", "", None, None, false, true, 60);
        assert!(
            !plain.contains('\u{1f336}'),
            "emoji must be dropped, got {plain:?}"
        );
        assert!(
            plain.contains("/tmp"),
            "rest of the bar still renders: {plain:?}"
        );
    }

    /// Cooking, the pepper glows in the simmer's colour, and keeps its four
    /// columns, so nothing after it moves as it starts and stops.
    #[test]
    fn a_cooking_pepper_glows_in_the_simmer_colour() {
        let glow = Color::Rgb(0xFF, 0xC4, 0x36);
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 1);
        for plain_logo in [false, true] {
            let line = |cooking| {
                StatusBar {
                    project_home: Some("spyc"),
                    session_name: None,
                    projects: None,
                    path: "/tmp",
                    suffix: "",
                    suffix_short: None,
                    git_info: None,
                    agent_info: None,
                    theme: &theme,
                    plain_logo,
                    stderr_notice: None,
                    cooking,
                    teach_menu: None,
                }
                .build_line(area)
            };
            let still = line(None);
            let cooking = line(Some(glow));
            let pepper_width = |l: &Line<'_>| {
                let at = l
                    .spans
                    .iter()
                    .position(|s| s.content.contains("spyc"))
                    .expect("the project segment");
                l.spans[..at].iter().map(|s| dw(&s.content)).sum::<usize>()
            };
            assert_eq!(pepper_width(&cooking), pepper_width(&still));
            let glows = |l: &Line<'_>| {
                l.spans
                    .iter()
                    .any(|s| s.style.fg == Some(glow) || s.style.bg == Some(glow))
            };
            assert!(glows(&cooking), "plain_logo={plain_logo}: {cooking:?}");
            assert!(!glows(&still), "plain_logo={plain_logo}: {still:?}");
            if !plain_logo {
                let text: String = cooking.spans.iter().map(|s| s.content.as_ref()).collect();
                assert!(text.contains('\u{1f336}'), "{text:?}");
            }
        }
    }

    #[test]
    fn the_notice_counts_unread_lines_and_caps_at_ninety_nine() {
        assert_eq!(stderr_notice(0), None);
        assert_eq!(stderr_notice(3).as_deref(), Some("\u{26a0}3"));
        assert_eq!(stderr_notice(99).as_deref(), Some("\u{26a0}99"));
        assert_eq!(stderr_notice(150).as_deref(), Some("\u{26a0}99+"));
    }

    /// The notice is drawn right after the pepper, and the column the terminal
    /// actually paints it in is the one `notice_at` answers for — the two
    /// halves a click on it depends on.
    #[test]
    fn the_notice_sits_by_the_pepper_where_a_click_finds_it() {
        for (mono, plain_logo) in [(false, false), (false, true), (true, false)] {
            let theme = Theme {
                mono,
                ..Theme::default()
            };
            let area = Rect::new(0, 0, 80, 1);
            let bar = StatusBar {
                project_home: Some("spyc"),
                session_name: None,
                projects: None,
                path: PATH,
                suffix: "[hidden:1]",
                suffix_short: None,
                git_info: Some("main"),
                agent_info: None,
                theme: &theme,
                plain_logo,
                stderr_notice: Some("\u{26a0}3"),
                cooking: None,
                teach_menu: None,
            };
            let line = bar.build_line(area);
            let mut terminal = Terminal::new(TestBackend::new(area.width, 1)).unwrap();
            terminal
                .draw(|f| f.render_widget(Paragraph::new(line.clone()), area))
                .unwrap();
            let buf = terminal.backend().buffer().clone();
            let cells: Vec<&str> = (0..area.width)
                .map(|x| buf.cell((x, 0)).map_or(" ", |c| c.symbol()))
                .collect();
            let at = cells
                .iter()
                .position(|c| *c == "\u{26a0}")
                .unwrap_or_else(|| panic!("no notice in {cells:?}"));
            let expected = if mono { 0 } else { 4 };
            assert_eq!(
                at, expected,
                "mono={mono} plain_logo={plain_logo}: {cells:?}"
            );
            assert_eq!(cells[at + 1], "3");
            assert!(notice_at(&line, at, "\u{26a0}3"), "mono={mono}");
            assert!(notice_at(&line, at + 1, "\u{26a0}3"), "mono={mono}");
            assert!(!notice_at(&line, at + 2, "\u{26a0}3"), "mono={mono}");
            if at > 0 {
                assert!(!notice_at(&line, at - 1, "\u{26a0}3"), "mono={mono}");
            }
            let text: String = cells.concat();
            assert!(text.contains(PATH), "the path still fits: {text}");
            if !mono {
                assert_eq!(
                    line.width(),
                    usize::from(area.width),
                    "the bar fills its row"
                );
            }
        }
    }
}
