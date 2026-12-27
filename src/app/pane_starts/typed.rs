//! What was typed into a tab as it started. Its stand-in holds it
//! (`pane::send`), and it goes to the pane that lands for that very start, or
//! to nobody: a start that started no program, a tab closed or started again
//! meanwhile, and a program that ended before it had any of it drop it, which
//! is said with how much it was.

use crate::pane::jar::bytes_of;
use crate::pane::{HeldInput, Landed, Pane, TabEntry};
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
        return None;
    }
    let held = entry.pane.take_held_input();
    if started && !pane.detached() {
        let of = Landed {
            agent: entry.info.launched_agent().kind() != AgentKind::Other,
            resuming: entry.info.pending_resume_send.is_some(),
        };
        pane.take_early(held, of);
        return None;
    }
    (held.bytes() > 0).then(|| never_sent(held.bytes()))
}

impl App {
    /// Say that the `bytes` a tab held go with it, if it held any: it closes,
    /// starts again or has ended.
    pub(in crate::app) fn say_never_sent(&mut self, bytes: usize) {
        if bytes > 0 {
            self.state.flash_error(never_sent(bytes));
        }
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

    /// Give `held` to `tab`, started again by spyc itself as its first start
    /// found no usable jar; said to be lost when it wasn't.
    pub(super) fn hand_to_the_next_start(&mut self, tab: &str, held: HeldInput) {
        let tabs = self.runtime.project_mut().pane_tabs.as_mut();
        let entry = tabs.and_then(|tabs| tabs.tabs_mut().iter_mut().find(|e| e.info.id == tab));
        match entry {
            Some(entry) if entry.pane.starting() => entry.pane.carry_held_input(held),
            _ => self.say_never_sent(held.bytes()),
        }
    }
}
