//! The status bar's `projects` segment while several projects are open: a
//! chip for each, its label and the glyph of what its agents most need, and
//! the steps the segment narrows by when the bar is short. Each chip, out to
//! its partings, and the collapsed segment's count, is marked on the spans
//! drawn for it, for a click to find. The `Space j` rows show the same glyphs.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use crate::ui::status_segments::StatusSegment;
use crate::ui::theme::Theme;

/// A blocked agent's red, on its tab's dot and on its project's chip.
pub const BLOCKED_RED: Color = Color::Rgb(0xF7, 0x76, 0x8E);

/// The segment's background while several projects are open: deeper than the
/// one project's brown, so the tab in view, in the list cursor's colours,
/// stands out and the others recede.
pub const SEGMENT_BG: Color = Color::Rgb(0x52, 0x33, 0x27);

/// What a project's agents most need from the user, least urgent first. A
/// project whose agents are all idle, or that has none, has none of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProjectAttention {
    /// Waiting on background work that will wake it.
    Waiting,
    Working,
    /// Finished while the user wasn't looking at its tab.
    UnseenDone,
    /// Waiting on the user.
    Blocked,
}

/// One open project in the segment.
pub struct ProjectChip {
    pub label: String,
    pub attention: Option<ProjectAttention>,
    /// The project in view.
    pub active: bool,
}

/// Every open project's chip in switcher order, the colour of the working
/// glyph this frame, the tab dots' pulse, and the place of the chip whose
/// label is held down to be dragged, if it is drawn as held (#2871).
pub struct ProjectChips {
    pub chips: Vec<ProjectChip>,
    pub pulse: Color,
    pub held: Option<usize>,
}

impl ProjectAttention {
    /// What it says in words, on the agent board and in a notification alike.
    pub const fn words(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Working => "working",
            Self::UnseenDone => "finished",
            Self::Blocked => "needs you",
        }
    }
}

/// The glyph for `attention`, wherever an agent's state is drawn, its tab's dot
/// included: a red `■` blocked, a teal `■` a done, a `●` in `pulse` working and a
/// hollow `○` waiting, which never pulses and is uncoloured in mono. Mono
/// can't tell red from teal, so there a done is a `◊`, which isn't one of the
/// characters some terminals draw two columns wide.
pub fn glyph(attention: ProjectAttention, pulse: Color, theme: &Theme) -> Span<'static> {
    let bold = |fg| Style::default().fg(fg).add_modifier(Modifier::BOLD);
    match attention {
        ProjectAttention::Blocked => Span::styled("\u{25a0}", bold(BLOCKED_RED)),
        ProjectAttention::UnseenDone if theme.mono => Span::styled("\u{25ca}", bold(theme.take)),
        ProjectAttention::UnseenDone => Span::styled("\u{25a0}", bold(theme.take)),
        ProjectAttention::Working => Span::styled("\u{25cf}", bold(pulse)),
        ProjectAttention::Waiting if theme.mono => Span::raw("\u{25cb}"),
        ProjectAttention::Waiting => Span::styled("\u{25cb}", Style::default().fg(theme.dir)),
    }
}

/// The narrowest a label is cut to, its ellipsis included.
const MIN_CUT: usize = 4;

/// The most columns a label takes while every chip shows.
#[derive(Clone, Copy)]
struct LabelCaps {
    in_view: usize,
    others: usize,
}

/// The segment's spans, each with the part of it a click lands on: a
/// project's chip, or the collapsed count.
#[derive(Default)]
pub struct ChipSpans {
    pub spans: Vec<Span<'static>>,
    /// One per span: [`StatusSegment::ProjectLabel`] or
    /// [`StatusSegment::ProjectCount`], else `None`.
    pub parts: Vec<Option<StatusSegment>>,
    /// The style of the padding the bar draws before and after the spans:
    /// the chip in view's when it is the first or the last, so its highlight
    /// reaches as far either side.
    pub edges: [Style; 2],
}

impl ChipSpans {
    pub fn push(&mut self, span: Span<'static>, part: Option<StatusSegment>) {
        self.spans.push(span);
        self.parts.push(part);
    }

    /// `other`'s spans after these, with their parts; `other`'s edges are
    /// dropped.
    pub fn append(&mut self, other: Self) {
        self.spans.extend(other.spans);
        self.parts.extend(other.parts);
    }

    /// What a click on the padding before and after the spans lands on: the
    /// first span's part and the last's, so the chips at the ends reach the
    /// padding as their highlight does.
    pub fn edge_parts(&self) -> [Option<StatusSegment>; 2] {
        let part = |p: Option<&Option<StatusSegment>>| p.copied().flatten();
        [part(self.parts.first()), part(self.parts.last())]
    }
}

impl std::ops::Deref for ChipSpans {
    type Target = [Span<'static>];

    fn deref(&self) -> &Self::Target {
        &self.spans
    }
}

/// What parts the chips: powerline's thin chevron, or a `|` in mono, where the
/// status bar draws no powerline glyphs. Both are as wide.
const PARTING: &str = " \u{e0b1} ";
const MONO_PARTING: &str = " | ";

/// Powerline's solid arrow, into and out of the tab in view in place of the
/// chevron, as wide.
const TAB_EDGE: &str = "\u{e0b0}";

impl ProjectChips {
    /// The segment in at most `room` columns, the first that fits of: every
    /// chip; every chip with the longer labels cut, to one length and no
    /// shorter than [`MIN_CUT`], and once they are that short the label of
    /// the project in view cut as far; the project in view with its place among them
    /// (`2/4`) and the others' most urgent glyph, its label cut to fit. Else
    /// the project in view's label cut to the room, with a red `■` while
    /// another project is blocked: a blocked agent elsewhere is what the
    /// segment is for. However short the room, that label is kept to
    /// [`MIN_CUT`] columns, and `most`, where the bar ends, is cut to before
    /// the `■` is lost.
    ///
    /// Each step is as wide whatever the agents are doing, so what follows
    /// the segment never moves as they work, block and finish: each glyph has
    /// its cell, blank while there is nothing to show, and which step is
    /// drawn doesn't depend on them.
    pub fn spans(&self, room: usize, most: usize, theme: &Theme) -> ChipSpans {
        if let Some(caps) = self.label_caps(room, theme) {
            return self.every_chip(caps, theme);
        }
        self.collapsed(room, theme)
            .unwrap_or_else(|| self.alone(room, most, theme))
    }

    /// The columns every chip takes beside the labels: a space and a cell
    /// after each, and a parting between two.
    fn around_labels(&self, theme: &Theme) -> usize {
        let count = self.chips.len();
        2 * count + super::display_width(parting(theme)) * count.saturating_sub(1)
    }

    /// The longest labels with which every chip fits `room`: whole when they
    /// all fit, else the others' cut, and the one in view's only once theirs
    /// is at [`MIN_CUT`]. `None` when they don't fit with every label that
    /// short.
    fn label_caps(&self, room: usize, theme: &Theme) -> Option<LabelCaps> {
        let budget = room.checked_sub(self.around_labels(theme))?;
        let others: Vec<usize> = self
            .others()
            .map(|c| super::display_width(&c.label))
            .collect();
        let widest = others.iter().copied().max().unwrap_or(0);
        let in_view = self.active_width();
        let cut_to = |cap: usize| others.iter().map(|w| (*w).min(cap)).sum::<usize>();
        let shortest = widest.min(MIN_CUT);
        if let Some(cap) = (shortest..=widest)
            .rev()
            .find(|&cap| cut_to(cap) + in_view <= budget)
        {
            return Some(LabelCaps {
                in_view,
                others: cap,
            });
        }
        let left = budget.checked_sub(cut_to(shortest))?;
        (left >= in_view.min(MIN_CUT)).then_some(LabelCaps {
            in_view: left,
            others: shortest,
        })
    }

    /// Every chip as `label glyph`, each label in at most its `caps` columns,
    /// [`PARTING`]s between them: the one in view bold, the others dim, and
    /// the parting neither, to stand out from both. A click lands on a chip
    /// anywhere between its partings, spaces and glyph too, but not on a
    /// parting's own mark. The one in view is a tab
    /// in [`in_view`]'s colours, out to the spaces either side of it, its
    /// parting's or the bar's padding ([`ChipSpans::edges`]), entered and left
    /// by [`TAB_EDGE`]s in colour. The one held down to be dragged is drawn as
    /// held ([`Theme::held_label`]) in place of that, as wide, its glyph on a
    /// dark cell, since no glyph's colour reads on the amber.
    fn every_chip(&self, caps: LabelCaps, theme: &Theme) -> ChipSpans {
        let mut spans = ChipSpans::default();
        let last = self.chips.len().saturating_sub(1);
        let mut before = Style::default();
        for (i, chip) in self.chips.iter().enumerate() {
            let held = self.held == Some(i);
            let pill = if held {
                theme.held_label()
            } else if chip.active {
                in_view(theme)
            } else {
                Style::default()
            };
            let part = Some(StatusSegment::ProjectLabel(i));
            if i > 0 {
                let prior = Some(StatusSegment::ProjectLabel(i - 1));
                spans.push(Span::styled(" ", before), prior);
                spans.push(edge(before, pill, theme), None);
                spans.push(Span::styled(" ", pill), part);
            } else {
                spans.edges[0] = pill;
            }
            let cap = if chip.active {
                caps.in_view
            } else {
                caps.others
            };
            let drawn = label(chip, cap);
            let drawn = Span::styled(drawn.content, pill.patch(drawn.style));
            spans.push(drawn, part);
            spans.push(Span::styled(" ", pill), part);
            let glyph = cell(chip.attention, self.pulse, theme);
            let under = match theme.held_glyph_bg() {
                Some(bg) if held && chip.attention.is_some() => pill.bg(bg),
                _ => pill,
            };
            spans.push(Span::styled(glyph.content, under.patch(glyph.style)), part);
            if i == last {
                spans.edges[1] = pill;
            }
            before = pill;
        }
        spans
    }

    /// `label 2/4 ■` in `room`, the label cut to fit, or `None` when that
    /// would cut it shorter than [`MIN_CUT`].
    fn collapsed(&self, room: usize, theme: &Theme) -> Option<ChipSpans> {
        // The project in view is always one of the open ones.
        let at = self.chips.iter().position(|c| c.active).unwrap_or(0);
        let place = format!("{}/{}", at + 1, self.chips.len());
        let cap = room.checked_sub(super::display_width(&place) + 3)?;
        if cap < self.active_width().min(MIN_CUT) {
            return None;
        }
        let mut spans = self.active_label(cap);
        spans.push(Span::raw(" "), None);
        spans.push(Span::raw(place), Some(StatusSegment::ProjectCount));
        spans.push(Span::raw(" "), None);
        let others = self.others().filter_map(|c| c.attention).max();
        spans.push(cell(others, self.pulse, theme), None);
        Some(spans)
    }

    fn alone(&self, room: usize, most: usize, theme: &Theme) -> ChipSpans {
        let cap = room.max(MIN_CUT + 2).min(most).saturating_sub(2);
        let mut spans = self.active_label(cap);
        let blocked = self
            .others()
            .any(|c| c.attention == Some(ProjectAttention::Blocked));
        spans.push(Span::raw(" "), None);
        let blocked = blocked.then_some(ProjectAttention::Blocked);
        spans.push(cell(blocked, self.pulse, theme), None);
        spans
    }

    /// The project in view's label's columns.
    fn active_width(&self) -> usize {
        self.chips
            .iter()
            .find(|c| c.active)
            .map_or(0, |c| super::display_width(&c.label))
    }

    /// The project in view's label, in at most `cap` columns. It isn't drawn as
    /// held: no other label shows, so there is none to drag it past.
    fn active_label(&self, cap: usize) -> ChipSpans {
        let mut spans = ChipSpans::default();
        if let Some(at) = self.chips.iter().position(|c| c.active) {
            let part = Some(StatusSegment::ProjectLabel(at));
            spans.push(label(&self.chips[at], cap), part);
        }
        spans
    }

    fn others(&self) -> impl Iterator<Item = &ProjectChip> {
        self.chips.iter().filter(|c| !c.active)
    }
}

/// The tab in view's colours: the list cursor's, or reversed in mono, which
/// draws no colours. Only its label is bold, as a label is ([`label`]).
fn in_view(theme: &Theme) -> Style {
    if theme.mono {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default().bg(theme.cursor_bg).fg(theme.cursor_fg)
    }
}

/// What parts a chip drawn in `before` from one in `after`: a [`TAB_EDGE`]
/// from the segment's colour into the tab's or out of it, else the parting.
fn edge(before: Style, after: Style, theme: &Theme) -> Span<'static> {
    let mark = parting(theme).trim();
    if theme.mono {
        return Span::raw(mark);
    }
    match (before.bg, after.bg) {
        (None, Some(tab)) => Span::styled(TAB_EDGE, Style::default().fg(SEGMENT_BG).bg(tab)),
        (Some(tab), None) => Span::styled(TAB_EDGE, Style::default().fg(tab).bg(SEGMENT_BG)),
        _ => Span::raw(mark),
    }
}

/// The parting `theme` draws between chips.
const fn parting(theme: &Theme) -> &'static str {
    if theme.mono { MONO_PARTING } else { PARTING }
}

/// The glyph for `attention`, or a blank in its place, so a glyph coming and
/// going moves nothing beside it.
pub fn cell(attention: Option<ProjectAttention>, pulse: Color, theme: &Theme) -> Span<'static> {
    attention.map_or_else(|| Span::raw(" "), |a| glyph(a, pulse, theme))
}

/// `chip`'s label in at most `cap` columns ([`cut`]), bold for the project in
/// view and dim for the others.
fn label(chip: &ProjectChip, cap: usize) -> Span<'static> {
    let modifier = if chip.active {
        Modifier::BOLD
    } else {
        Modifier::DIM
    };
    Span::styled(
        cut(&chip.label, cap),
        Style::default().add_modifier(modifier),
    )
}

/// `label` in at most `columns`, its middle given up for an ellipsis when it
/// doesn't fit: a third for the head and the rest for the tail, since a
/// project's siblings often share its start (`web-api`, `web-app`).
pub(super) fn cut(label: &str, columns: usize) -> String {
    if super::display_width(label) <= columns {
        return label.to_owned();
    }
    let Some(room) = columns.checked_sub(1) else {
        return String::new();
    };
    let head = room / 3;
    format!(
        "{}\u{2026}{}",
        super::display_truncate(label, head),
        super::display_truncate_tail(label, room - head)
    )
}

/// How many columns `spans` take.
pub fn width(spans: &[Span]) -> usize {
    spans.iter().map(|s| super::display_width(&s.content)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chips(list: &[(&str, Option<ProjectAttention>, bool)]) -> ProjectChips {
        ProjectChips {
            chips: list
                .iter()
                .map(|(label, attention, active)| ProjectChip {
                    label: (*label).to_string(),
                    attention: *attention,
                    active: *active,
                })
                .collect(),
            pulse: Color::Red,
            held: None,
        }
    }

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    use ProjectAttention::{Blocked, UnseenDone, Waiting, Working};

    /// Each step is taken only when the one before doesn't fit, and the last
    /// is drawn whatever the room: every chip, the longer labels cut, the
    /// project in view collapsed with its label cut to fit, then alone.
    #[test]
    fn the_segment_narrows_one_step_at_a_time() {
        let theme = Theme::default();
        let c = chips(&[
            ("alpha", Some(Blocked), false),
            ("bravo", None, true),
            ("charlie", Some(Working), false),
            ("delta", None, false),
        ]);
        let at = |room| text(&c.spans(room, 100, &theme));
        let (p, t) = ("\u{e0b1}", TAB_EDGE);
        let every = format!("alpha ■ {t} bravo   {t} charlie ● {p} delta  ");
        assert_eq!(at(100), every);
        assert_eq!(at(39), every);
        assert_eq!(
            at(38),
            format!("alpha ■ {t} bravo   {t} c…rlie ● {p} delta  ")
        );
        assert_eq!(at(33), format!("a…ha ■ {t} b…vo   {t} c…ie ● {p} d…ta  "));
        assert_eq!(at(32), "bravo 2/4 ■");
        assert_eq!(at(11), "bravo 2/4 ■");
        assert_eq!(at(10), "b…vo 2/4 ■");
        assert_eq!(at(9), "bravo ■");
        assert_eq!(at(0), "b…vo ■");
    }

    /// Each state's glyph in a held chip is drawn in its own colour on the dark
    /// cell, the label beside it and an agentless chip's blank on the amber; in
    /// mono all of it is reversed. The chip takes the columns it took unheld.
    #[test]
    fn a_held_chips_glyph_is_drawn_on_a_dark_cell() {
        use ratatui::{buffer::Buffer, layout::Rect, text::Line, widgets::Widget};
        let states = [Blocked, UnseenDone, Waiting, Working].map(Some);
        for (mono, state) in [false, true]
            .into_iter()
            .flat_map(|mono| states.into_iter().chain([None]).map(move |s| (mono, s)))
        {
            let theme = Theme {
                mono,
                ..Theme::default()
            };
            let mut c = chips(&[("alpha", state, true), ("bravo", None, false)]);
            let unheld = width(&c.spans(100, 100, &theme));
            c.held = Some(0);
            let spans = c.spans(100, 100, &theme);
            let at = format!("mono {mono}, {state:?}");
            assert_eq!(width(&spans), unheld, "{at}");
            let mut buf = Buffer::empty(Rect::new(0, 0, 40, 1));
            Line::from(spans.spans).render(buf.area, &mut buf);
            let (label, mark) = (&buf[(0, 0)], &buf[(6, 0)]);
            if mono {
                for cell in [label, mark] {
                    assert!(cell.modifier.contains(Modifier::REVERSED), "{at}");
                }
                continue;
            }
            assert_eq!(label.bg, theme.pick, "{at}");
            let Some(state) = state else {
                assert_eq!((mark.symbol(), mark.bg), (" ", theme.pick), "{at}");
                continue;
            };
            let own = glyph(state, c.pulse, &theme);
            assert_eq!(mark.symbol(), own.content, "{at}");
            assert_eq!(Some(mark.fg), own.style.fg, "{at}");
            assert_eq!(mark.bg, theme.cursor_bg_dim, "{at}");
        }
    }

    /// Collapsed, the glyph is the others' most urgent; alone, only a block
    /// elsewhere is kept, and the project in view's own state isn't drawn
    /// in either, since its tab bar shows it.
    #[test]
    fn collapsed_and_alone_speak_for_the_others() {
        let theme = Theme::default();
        let c = chips(&[
            ("x", Some(Waiting), false),
            ("y", Some(Blocked), true),
            ("z", Some(UnseenDone), false),
        ]);
        let collapsed = c.collapsed(100, &theme).expect("room to collapse");
        assert_eq!(text(&collapsed), "y 2/3 ■");
        assert_eq!(collapsed.last().map(|s| s.style.fg), Some(Some(theme.take)));
        assert_eq!(text(&c.alone(100, 100, &theme)), "y  ");
        let quiet = chips(&[("x", None, false), ("y", None, true)]);
        let quiet = quiet.collapsed(100, &theme).expect("room to collapse");
        assert_eq!(text(&quiet), "y 2/2  ");
    }

    /// Narrowest, the label is cut to the room, kept to `MIN_CUT` columns,
    /// and cut further only where the bar ends short of it and its `■`, so
    /// the `■` is kept; with nothing blocked elsewhere, the label is cut
    /// alike and its cell left blank, so the step holds its width.
    #[test]
    fn the_narrowest_step_cuts_the_label_not_the_block() {
        let theme = Theme::default();
        let c = chips(&[("a-long-project", None, true), ("x", Some(Blocked), false)]);
        assert_eq!(text(&c.spans(9, 100, &theme)), "a-\u{2026}ject ■");
        assert_eq!(text(&c.spans(0, 100, &theme)), "a\u{2026}ct ■");
        assert_eq!(text(&c.spans(0, 5, &theme)), "\u{2026}ct ■");
        assert_eq!(text(&c.spans(0, 3, &theme)), "\u{2026} ■");
        assert_eq!(text(&c.spans(0, 2, &theme)), " ■");
        let quiet = chips(&[("a-long-project", None, true), ("x", Some(Working), false)]);
        assert_eq!(text(&quiet.spans(9, 100, &theme)), "a-\u{2026}ject  ");
    }

    /// The glyphs are the tab dots': shape and colour. In mono the waiting `○`
    /// drops its colour, as on the dot, and no two share a shape: the done's
    /// is `◊`, one column wide even in a terminal that draws East Asian
    /// ambiguous characters in two.
    #[test]
    fn each_attention_has_the_tab_dots_glyph() {
        let theme = Theme::default();
        let cases = [
            (Blocked, "■", BLOCKED_RED),
            (UnseenDone, "■", theme.take),
            (Working, "●", Color::Red),
            (Waiting, "○", theme.dir),
        ];
        for (attention, shape, fg) in cases {
            let span = glyph(attention, Color::Red, &theme);
            assert_eq!((span.content.as_ref(), span.style.fg), (shape, Some(fg)));
        }
        let mono = Theme {
            mono: true,
            ..Theme::default()
        };
        let span = glyph(Blocked, Color::Red, &mono);
        assert_eq!(
            span.style.fg,
            Some(BLOCKED_RED),
            "kept in mono, as on the dot"
        );
        let span = glyph(Waiting, Color::Red, &mono);
        assert_eq!((span.content.as_ref(), span.style.fg), ("○", None));
        let shapes = [Blocked, UnseenDone, Working, Waiting]
            .map(|attention| glyph(attention, Color::Red, &mono).content);
        assert_eq!(shapes, ["■", "◊", "●", "○"]);
        let done = unicode_width::UnicodeWidthStr::width_cjk(shapes[1].as_ref());
        assert_eq!(done, 1);
    }

    /// The segment is as wide whatever the agents are doing, at every step it
    /// narrows through and with each project in view, so what follows it on
    /// the bar never moves as they work, block and finish.
    #[test]
    fn the_segment_holds_its_width_whatever_the_agents_do() {
        let theme = Theme::default();
        let states = [
            None,
            Some(Waiting),
            Some(Working),
            Some(UnseenDone),
            Some(Blocked),
        ];
        let labels = ["web", "spyc", "a-long-project", "api"];
        for (room, most) in [(100, 100), (40, 100), (20, 100), (12, 100), (0, 9)] {
            for active in 0..labels.len() {
                let mut widths = std::collections::BTreeSet::new();
                for shift in 0..states.len() {
                    let list: Vec<_> = labels
                        .iter()
                        .enumerate()
                        .map(|(k, label)| (*label, states[(shift + k) % states.len()], k == active))
                        .collect();
                    widths.insert(width(&chips(&list).spans(room, most, &theme)));
                }
                let label = labels[active];
                assert_eq!(
                    widths.len(),
                    1,
                    "room={room} most={most} in {label}: {widths:?}"
                );
            }
        }
    }

    /// The segment never widens as the bar narrows, and keeps to the room
    /// but for the narrowest label it is cut to: each step is no wider than
    /// the one before it.
    #[test]
    fn the_segment_never_widens_as_the_bar_narrows() {
        let theme = Theme::default();
        let sets = [
            chips(&[
                ("spyc", Some(Blocked), false),
                ("tripstack_platform", None, true),
            ]),
            chips(&[
                ("alpha", Some(Blocked), false),
                ("bravo", None, true),
                ("charlie", Some(Working), false),
                ("delta", None, false),
            ]),
            chips(&[
                ("web-api", None, true),
                ("web-app", Some(UnseenDone), false),
            ]),
        ];
        for c in &sets {
            let mut before = usize::MAX;
            for room in (0..=60).rev() {
                let drawn = c.spans(room, 200, &theme);
                let w = width(&drawn);
                assert!(w <= before, "room={room}: {} after {before}", text(&drawn));
                assert!(w <= room.max(MIN_CUT + 2), "room={room}: {}", text(&drawn));
                before = w;
            }
        }
    }

    /// Where every chip doesn't fit whole, each keeps its chip, the longer
    /// labels cut in the middle, so siblings sharing a start stay told apart,
    /// the one in view last; only below a cut of `MIN_CUT` columns do the
    /// chips collapse, the label in view cut to fit.
    #[test]
    fn a_middle_width_cuts_the_label_in_view_last() {
        let theme = Theme::default();
        let c = chips(&[
            ("spyc", Some(Blocked), false),
            ("tripstack_platform", None, true),
            ("fika", Some(Working), false),
        ]);
        let at = |room| text(&c.spans(room, 100, &theme));
        let t = TAB_EDGE;
        assert_eq!(
            at(38),
            format!("spyc ■ {t} tripstack_platform   {t} fika ●")
        );
        assert_eq!(at(30), format!("spyc ■ {t} tri\u{2026}atform   {t} fika ●"));
        assert_eq!(at(24), format!("spyc ■ {t} t\u{2026}rm   {t} fika ●"));
        assert_eq!(at(23), "trips\u{2026}ck_platform 2/3 ■");
        let siblings = chips(&[
            ("web-api", None, false),
            ("web-app", None, true),
            ("docs", None, false),
        ]);
        let at = |room| text(&siblings.spans(room, 100, &theme));
        assert_eq!(at(28), format!("w\u{2026}api   {t} web-app   {t} docs  "));
        assert_eq!(at(27), format!("w\u{2026}pi   {t} web-app   {t} docs  "));
        assert_eq!(
            at(25),
            format!("w\u{2026}pi   {t} w\u{2026}app   {t} docs  ")
        );
    }

    /// Projects are parted by a chevron, powerline's own between the parts of
    /// one segment, but for the tab in view's solid arrows, or by a bar in
    /// mono, where the bar draws no powerline glyphs.
    #[test]
    fn the_chips_are_parted_by_a_chevron() {
        let c = chips(&[
            ("web", Some(Blocked), false),
            ("api", None, false),
            ("spyc", None, true),
        ]);
        let theme = Theme::default();
        assert_eq!(
            text(&c.spans(100, 100, &theme)),
            "web \u{25a0} \u{e0b1} api   \u{e0b0} spyc  "
        );
        let mono = Theme {
            mono: true,
            ..Theme::default()
        };
        assert_eq!(
            text(&c.spans(100, 100, &mono)),
            "web \u{25a0} | api   | spyc  "
        );
    }

    /// While every chip shows, the one in view, and only it, is a tab in the
    /// list cursor's colours, out to the spaces either side of it, entered
    /// and left by solid arrows from and to the segment's colour, its glyph
    /// keeping its own; in mono it is reversed and parted as the others are.
    /// Collapsed or alone, the one label shown needs nothing to set it apart.
    #[test]
    fn the_chip_in_view_is_drawn_as_a_tab() {
        let theme = Theme::default();
        let c = chips(&[
            ("web", Some(Blocked), false),
            ("spyc", Some(Blocked), true),
            ("api", None, false),
        ]);
        let drawn = c.spans(100, 100, &theme);
        let tab = Some(theme.cursor_bg);
        let lit: String = drawn
            .iter()
            .filter(|s| s.style.bg == tab)
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(lit, format!("{TAB_EDGE} spyc ■ "));
        let arrows: Vec<_> = drawn
            .iter()
            .filter(|s| s.content == TAB_EDGE)
            .map(|s| (s.style.fg, s.style.bg))
            .collect();
        assert_eq!(arrows, [(Some(SEGMENT_BG), tab), (tab, Some(SEGMENT_BG))]);
        let label = drawn.iter().find(|s| s.content == "spyc").expect("a label");
        assert_eq!(label.style.fg, Some(theme.cursor_fg));
        assert!(label.style.add_modifier.contains(Modifier::BOLD));
        let glyphs: Vec<_> = drawn.iter().filter(|s| s.content == "■").collect();
        assert!(glyphs.iter().all(|g| g.style.fg == Some(BLOCKED_RED)));
        assert_eq!(drawn.edges, [Style::default(); 2]);

        let first = chips(&[("spyc", None, true), ("web", None, false)]);
        let edges = first.spans(100, 100, &theme).edges;
        assert_eq!(edges, [in_view(&theme), Style::default()]);

        let mono = Theme {
            mono: true,
            ..Theme::default()
        };
        let in_mono = c.spans(100, 100, &mono);
        let reversed: String = in_mono
            .iter()
            .filter(|s| s.style.add_modifier.contains(Modifier::REVERSED))
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(reversed, " spyc ■ ");
        assert_eq!(text(&in_mono), "web ■ | spyc ■ | api  ");

        for room in [11, 0] {
            let drawn = c.spans(room, 100, &theme);
            assert!(drawn.iter().all(|s| s.style.bg.is_none()), "room={room}");
        }
    }

    /// The order the segment ranks by: the user's turn above the agent's.
    #[test]
    fn blocked_outranks_an_unseen_done_outranks_work() {
        assert!(Blocked > UnseenDone && UnseenDone > Working && Working > Waiting);
    }
}
