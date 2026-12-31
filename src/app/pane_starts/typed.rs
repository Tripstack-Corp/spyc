//! What was typed into a tab as it started. Its stand-in holds it
//! (`pane::send`), and it goes to the pane that lands for that very start, or
//! to nobody: a start that started no program, a tab closed or started again
//! meanwhile, and a program that ended before it had any of it drop it, which
//! is said with how much it was.

use crate::pane::jar::bytes_of;
use crate::pane::{Landed, Pane, TabEntry};
use crate::state::sessions::AgentKind;

use super::{App, far};

/// That `bytes` typed into a tab reached no program.
pub(super) fn never_sent(bytes: usize) -> String {
    format!(
        "what you typed into this tab meanwhile ({}) wasn't sent to its program",
        bytes_of(bytes)
    )
}

/// Give what `entry`'s stand-in holds to `pane`, landed in its place, once its
/// start `started` a program there, or took it back. What to say of it when it
/// goes nowhere.
pub(super) fn hand_on(entry: &mut TabEntry, pane: &mut Pane, started: bool) -> Option<String> {
    let far = entry.info.far.is_some();
    if far && !pane.jarred() {
        return far::not_sent(&entry.pane, pane);
    }
    // Typed to a program that was running, and still its own: with its jar
    // gone it is asked about as spyc leaves (`Pane::left_for_good`).
    if entry.pane.retaking() {
        pane.carry_held_input(entry.pane.take_held_input());
        pane.set_resuming(entry.info.pending_resume_send.is_some());
        return None;
    }
    let held = entry.pane.take_held_input();
    if started && !pane.detached() {
        pane.take_early(held, landed(entry));
        return None;
    }
    (held.bytes() > 0).then(|| never_sent(held.bytes()))
}

fn landed(entry: &TabEntry) -> Landed {
    Landed {
        agent: entry.info.launched_agent().kind() != AgentKind::Other,
        resuming: entry.info.pending_resume_send.is_some(),
    }
}

impl App {
    /// Say that the `bytes` a tab held go with it, if it held any: it closes,
    /// starts again or has ended.
    pub(in crate::app) fn say_never_sent(&mut self, bytes: usize) {
        if bytes > 0 {
            self.state.flash_error(never_sent(bytes));
        }
    }

    /// Say what tabs held for programs that ended, and what a jar
    /// `refused`, each as its own tab's event. Whether any was said.
    pub(in crate::app) fn say_not_sent(
        &mut self,
        held: Vec<(String, usize)>,
        refused: Vec<(String, String)>,
    ) -> bool {
        let said = self.say_never_read(held) || !refused.is_empty();
        for (tab, note) in refused {
            let origin = Some(self.tab_origin(&tab));
            self.noting_from(origin, |app| app.state.flash_error(note));
        }
        said
    }

    /// [`Self::say_never_sent`] of each tab `held` names, as that tab's own
    /// event, wherever the user is. Whether any was said.
    pub(in crate::app) fn say_never_read(&mut self, held: Vec<(String, usize)>) -> bool {
        let mut said = false;
        for (tab, bytes) in held.into_iter().filter(|(_, bytes)| *bytes > 0) {
            let origin = Some(self.tab_origin(&tab));
            self.noting_from(origin, |app| app.say_never_sent(bytes));
            said = true;
        }
        said
    }
}
