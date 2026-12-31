//! What the divider shows of a tab whose program has ended: a mark in its
//! activity dot's place on every tab, and, for the tab in front, the end in
//! words where its folder was. A tab's name is never a part of either
//! (`pane::tabs::TabEnd` has the state and its words).

use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use crate::pane::pty_host::Verdict;
use crate::pane::tabs::{TabEnd, TabEntry};
use crate::ui::project_chips::BLOCKED_RED;
use crate::ui::theme::Theme;

/// What the divider adds to an end's words where `^a R` starts the tab again.
const STARTS_AGAIN: &str = " · ^a R starts it again";

/// The mark of `end`, one column wide: a grey `✕` for a program that ended
/// well, a red one for an error or a signal, and an amber `?` where nothing says
/// how it ended or it may still run. In mono the first is dim and the others
/// bold, and the words tell the rest.
pub(super) fn mark(end: &TabEnd, theme: &Theme) -> Span<'static> {
    let (glyph, colour, weight) = match end.verdict() {
        Verdict::Succeeded => ("\u{2715}", theme.status_suffix, Modifier::empty()),
        Verdict::Failed => ("\u{2715}", BLOCKED_RED, Modifier::BOLD),
        Verdict::Unknown => ("?", theme.pick, Modifier::BOLD),
    };
    let style = if theme.mono {
        let dim = weight.is_empty();
        Style::default().add_modifier(if dim { Modifier::DIM } else { weight })
    } else {
        Style::default().fg(colour).add_modifier(weight)
    };
    Span::styled(glyph, style)
}

/// Whether `^a R` starts the ended tab again with nothing in its way that shows
/// here: its program was seen to end, and no refusal of a restart that needs no
/// look at the system applies (`App::restart_active_tab`). One that may still
/// run is ended, asked about or taken back first, so nothing is promised.
fn starts_again(entry: &TabEntry) -> bool {
    entry.pane.host.saw_program_end()
        && !entry.pane.starting()
        && entry.info.copy_of.is_none()
        && !crate::app::pane_tabs::lacks_its_codex_home(&entry.info)
}

/// The end of `entry`'s program in words, in the `room` columns left after the
/// tabs, with what `^a R` does where `spare` columns hold that too. Whole or not
/// at all: a number cut short is another number. `None` with no room, or for a
/// tab that hasn't ended.
pub(super) fn words(
    entry: &TabEntry,
    style: Style,
    room: usize,
    spare: usize,
) -> Option<Span<'static>> {
    let end = entry.info.ended.as_ref()?;
    let brief = format!("── {end} ");
    let full = format!("── {end}{STARTS_AGAIN} ");
    let fits = |text: &str, room: usize| crate::ui::display_width(text) <= room;
    if fits(&full, spare.min(room)) && starts_again(entry) {
        return Some(Span::styled(full, style));
    }
    fits(&brief, room).then(|| Span::styled(brief, style))
}
