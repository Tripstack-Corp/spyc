//! Lines pasted at a program that would run them, or cut a long one, held until
//! it asks for paste marks or is at its prompt (`pane::held_paste`, #2635): what
//! the tab's own line says of them, the two chords that send or drop them now,
//! and what leaving the tab says.
//!
//! It is no question. One that took the keyboard would be answered by a key
//! meant for the shell, the `y` of `yarn` or an Enter, so the lines wait and
//! the pane keeps the keys, held behind the lines in their turn. Only spyc's
//! own prefix, or a press on the chord in the line, sends or drops them. Both
//! chords end in a key that a shell's own `^a` (go to the start of the line)
//! isn't followed by, `>` for in and `Del` for gone, and the two are far apart.

use super::{App, Effect, PaneInput, PaneTarget};
use crate::pane::held_paste::LinesHeld;
use crate::pane::tabs::PaneTabs;
use crate::ui::display_width;

/// What becomes of held lines now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldChord {
    /// `^a >`: they go in as they are.
    Send,
    /// `^a Del`: they are gone.
    Drop,
}

impl HeldChord {
    const fn keys(self) -> &'static str {
        match self {
            Self::Send => "^a >",
            Self::Drop => "^a Del",
        }
    }
}

/// A chord for the lines the active tab holds, as the divider names it,
/// recorded by the renderer: what a click on it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldChordSpan {
    pub y: u16,
    pub x: u16,
    pub width: u16,
    pub chord: HeldChord,
}

/// A piece of the line: a chord to press, or the words between.
pub(super) type Piece = (String, Option<HeldChord>);

/// What the pane's divider ends in while the pane is zoomed.
pub(super) const ZOOM_TAG: &str = " [ZOOM]";

/// The widest a program's name is said in the line.
const NAME_AT_MOST: usize = 24;

/// The ways to say that `held` waits in the tab labelled `label`, the fullest
/// first. All but the last two say what the lines wait for; in the shorter
/// ones the tab's label, beside them, names the program.
fn ways_to_say(held: LinesHeld, label: &str) -> [Vec<Piece>; 6] {
    // Without the directory its program is in.
    let first = label.split(' ').next().unwrap_or_default();
    let from = first.rfind('/').map_or(0, |at| at + 1);
    let name = spyc_jar::clean::shown(&label[from..], NAME_AT_MOST);
    let (them, they_go) = if held.is_one() {
        ("it", "It goes")
    } else {
        ("them", "They go")
    };
    let say = |lead: String, sends: &str, drops: &str| {
        vec![
            (lead, None),
            (HeldChord::Send.keys().to_string(), Some(HeldChord::Send)),
            (sends.to_string(), None),
            (HeldChord::Drop.keys().to_string(), Some(HeldChord::Drop)),
            (drops.to_string(), None),
        ]
    };
    let (does, till, awaited) = if held.long {
        let does = format!("reads by the line and would cut {them}");
        (does, "is at its prompt", "its prompt")
    } else {
        let till = "asks for paste marks";
        (format!("would run {them}"), till, "paste marks")
    };
    let full = format!("{held} held: {name} {does}. {they_go} in once it {till}, or now with ");
    let till = format!("{held} held till {name} {till} · ");
    [
        say(full, "; ", &format!(" drops {them}")),
        say(till.clone(), " send now · ", " drop"),
        say(till, " send · ", " drop"),
        say(format!("{held} held for {awaited} · "), " send · ", " drop"),
        say(format!("{held} held · "), " send · ", " drop"),
        say(format!("{held} held "), " ", ""),
    ]
}

fn width_of(pieces: &[Piece]) -> usize {
    pieces.iter().map(|(text, _)| display_width(text)).sum()
}

/// What `tabs`'s line says, in `room` columns, of the lines its active tab
/// holds: the fullest way that fits, a space before it when there is room.
/// Nothing with none held.
pub(super) fn line_for(tabs: &PaneTabs, room: usize) -> Vec<Piece> {
    let Some(held) = tabs.active().lines_held() else {
        return Vec::new();
    };
    let ways = ways_to_say(held, &tabs.active_info().shown_label());
    let mut pieces = (ways.into_iter())
        .find(|pieces| width_of(pieces) <= room)
        .unwrap_or_default();
    if !pieces.is_empty() && width_of(&pieces) < room {
        pieces.insert(0, (" ".to_string(), None));
    }
    pieces
}

/// The columns of a tab bar `bar_width` wide that its tabs leave to what the
/// active one holds: a short way to say it, and half the bar at most.
pub(super) fn left_by_the_tabs(tabs: &PaneTabs, bar_width: u16) -> u16 {
    let Some(held) = tabs.active().lines_held() else {
        return 0;
    };
    let short = &ways_to_say(held, "")[4];
    let wanted = u16::try_from(width_of(short)).unwrap_or(u16::MAX);
    wanted.min(bar_width / 2)
}

impl App {
    /// Say in the status line what the active tab holds, when its tabs leave
    /// their own line no room for it: input that goes nowhere in sight would
    /// look like a dead shell.
    pub(super) fn say_held_without_room(&mut self) {
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return;
        };
        let Some(held) = tabs.active().lines_held() else {
            return;
        };
        let width = self.view.term_size.0;
        let cells = super::mouse::tab_hit::tab_layout(tabs, false, width);
        let zoomed = self.state.active_project().pane.zoom == super::state::ZoomTarget::BottomPane;
        let tag = if zoomed { ZOOM_TAG.len() as u16 } else { 0 };
        let mut room = width.saturating_sub(tag);
        for cell in cells {
            let Some(left) = room.checked_sub(cell.width) else {
                break;
            };
            room = left;
        }
        if line_for(tabs, usize::from(room)).is_empty() {
            let label = tabs.active_info().shown_label();
            self.state.flash_info(format!(
                "{held} held for {label}: {} sends, {} drops",
                HeldChord::Send.keys(),
                HeldChord::Drop.keys()
            ));
        }
    }

    /// The lines the active tab holds.
    pub(super) fn active_lines_held(&self) -> Option<LinesHeld> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        tabs.active().lines_held()
    }

    /// `^a >`: send what the active tab holds. The executor sends it
    /// ([`Self::send_held_lines`]).
    pub(super) fn send_held_to_pane(&mut self) -> Vec<Effect> {
        if self.runtime.project().pane_tabs.is_none() {
            self.state.flash_error("no pane open (Ctrl-\\ to open one)");
            return Vec::new();
        }
        vec![Effect::SendToPane {
            target: PaneTarget::Active,
            input: PaneInput::Held,
            on_ok: None,
            err_prefix: None,
        }]
    }

    /// Send the active tab's program the lines it is held, as they are, and
    /// its later pastes with no wait.
    pub(super) fn send_held_lines(&mut self) {
        self.settle_held_lines(HeldChord::Send);
    }

    /// `^a Del`: forget the lines the active tab holds, and what was typed
    /// after them.
    pub(super) fn drop_held_lines(&mut self) -> Vec<Effect> {
        self.settle_held_lines(HeldChord::Drop);
        Vec::new()
    }

    fn settle_held_lines(&mut self, chord: HeldChord) {
        let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() else {
            self.state.flash_error("no pane open");
            return;
        };
        let label = tabs.active_info().shown_label();
        let pane = tabs.active_mut();
        let held = match chord {
            HeldChord::Send => pane.send_held_lines(),
            HeldChord::Drop => pane.drop_held_lines(),
        };
        // The pane that takes the tab back knows whether they still wait.
        let on_the_way = pane.holds_a_paste();
        self.state.flash_info(match (held, chord) {
            (None, _) if on_the_way => format!("{label} isn't back yet: its lines still wait"),
            (None, _) => format!("no lines are held for {label}"),
            (Some(held), HeldChord::Send) => {
                format!("sent {held} to {label}; its later pastes go straight in")
            }
            (Some(held), HeldChord::Drop) => {
                format!("dropped {held}: {label} never got them")
            }
        });
    }

    /// The chord of the tab's line at `column` of `row`, as drawn.
    pub(super) fn held_chord_at(&self, column: u16, row: u16) -> Option<HeldChord> {
        let spans = self.view.held_chords.borrow();
        let at =
            |s: &&HeldChordSpan| s.y == row && (s.x..s.x.saturating_add(s.width)).contains(&column);
        spans.iter().find(at).map(|s| s.chord)
    }

    /// A press on `chord` in the tab's line: what the chord does.
    pub(super) fn press_held_chord(&mut self, chord: HeldChord) -> Vec<Effect> {
        match chord {
            HeldChord::Send => self.send_held_to_pane(),
            HeldChord::Drop => self.drop_held_lines(),
        }
    }

    /// `question`, which ends the active tab's program, saying what its lines
    /// held would come to.
    pub(super) fn naming_held_lines(&self, question: String) -> String {
        const ENDS: &str = "? [y/N] ";
        match (self.active_lines_held(), question.strip_suffix(ENDS)) {
            (Some(held), Some(asked)) => format!("{asked} and lose the {held} it holds{ENDS}"),
            _ => question,
        }
    }

    /// The lines held in every project's tabs, for a question or a refusal to
    /// say that they would be lost.
    pub(super) fn held_everywhere(&self) -> Option<String> {
        let tabs = self.runtime.every_tab_set();
        held_in(tabs.flat_map(|(_, tabs)| tabs.tabs()))
    }

    /// The same of the project in view.
    pub(super) fn held_in_view(&self) -> Option<String> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        held_in(tabs.tabs().iter())
    }

    /// Why the active tab can't be moved to the tasks, which hold nothing.
    pub(super) fn refused_over_held_lines(&mut self) -> bool {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let Some(why) = tabs.and_then(|t| held_by(&t.tabs()[t.active_index()])) else {
            return false;
        };
        self.state.flash_error(format!(
            "{why}: {} sends them first, {} drops them",
            HeldChord::Send.keys(),
            HeldChord::Drop.keys()
        ));
        true
    }

    /// The active tab's id and, if it holds lines, what to say of them once
    /// another tab is in front.
    pub(super) fn held_before_a_switch(&self) -> Option<(String, String)> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        let held = tabs.active().lines_held()?;
        let info = tabs.active_info();
        let said = format!(
            "{held} still held for {} in tab {}",
            info.shown_label(),
            tabs.active_index() + 1
        );
        Some((info.id.clone(), said))
    }

    /// Say what the tab just left holds, `before` it was left.
    pub(super) fn say_held_after_a_switch(&mut self, before: Option<(String, String)>) {
        if let Some((id, said)) = before
            && self.active_tab_info().is_some_and(|info| info.id != id)
        {
            self.state.flash_info(said);
        }
    }
}

/// What `tabs` hold, the first of them named, and that it would be lost.
fn held_in<'a>(tabs: impl Iterator<Item = &'a crate::pane::tabs::TabEntry>) -> Option<String> {
    let mut holding = tabs.filter_map(held_by);
    let first = holding.next()?;
    Some(match holding.count() {
        0 => first,
        1 => format!("{first}, as would another tab's"),
        more => format!("{first}, as would {more} more tabs'"),
    })
}

/// What the tab `entry` holds, and that it would be lost.
pub(super) fn held_by(entry: &crate::pane::tabs::TabEntry) -> Option<String> {
    let held = entry.pane.lines_held()?;
    let label = entry.info.shown_label();
    Some(format!(
        "{label} hasn't read {held} held for it, which would be lost"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn lines(lines: usize, keys: usize) -> LinesHeld {
        LinesHeld {
            lines,
            keys,
            long: false,
        }
    }

    fn said(held: LinesHeld, label: &str) -> Vec<String> {
        let ways = ways_to_say(held, label);
        ways.map(|way| way.into_iter().map(|(text, _)| text).collect())
            .to_vec()
    }

    /// What a user of macOS's bash reads at their first paste of two lines, 80
    /// columns wide: the tab's cell takes 11 of them.
    #[test]
    fn the_line_fits_beside_a_shells_tab_in_80_columns() {
        let ways = said(lines(2, 0), "bash");
        let fits = ways.iter().find(|way| display_width(way) <= 80 - 11);
        assert_eq!(
            fits.map(String::as_str),
            Some("2 lines held till bash asks for paste marks · ^a > send · ^a Del drop")
        );
        assert_eq!(
            ways[0],
            "2 lines held: bash would run them. They go in once it asks for paste marks, or now \
             with ^a >; ^a Del drops them"
        );
    }

    /// Each way is narrower than the one before it, and each has both chords.
    #[test]
    fn each_way_to_say_it_is_shorter_and_has_both_chords() {
        for held in [
            lines(1, 0),
            lines(2, 14),
            LinesHeld {
                long: true,
                ..lines(1, 1)
            },
        ] {
            let ways = ways_to_say(held, "/opt/a very long name of a program");
            let widths: Vec<usize> = ways.iter().map(|way| width_of(way)).collect();
            assert!(widths.is_sorted_by(|a, b| a > b), "{widths:?}");
            for way in &ways {
                let chords: Vec<HeldChord> = way.iter().filter_map(|(_, c)| *c).collect();
                assert_eq!(chords, [HeldChord::Send, HeldChord::Drop]);
            }
        }
        let one = &said(lines(1, 0), "/bin/sh -s a/b")[0];
        assert!(
            one.starts_with("1 line held: sh -s a/b would run it."),
            "{one}"
        );
    }
}
