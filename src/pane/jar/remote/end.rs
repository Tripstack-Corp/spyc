//! The end of what a closed remote tab may run on its host.
//!
//! Its project may be open again meanwhile (#2764), the tab then asking the
//! same host for the same jar: from there on only that tab decides.

use std::sync::{Arc, PoisonError};
use std::time::Duration;

use super::{Doubt, FarStart, FarTab, Next, Pace, Reached, Unsettled, Why, mark, ssh};
use crate::pane::pty_host::Asks;

/// How long a program asked to end there has before it is killed.
pub(super) const END_GRACE: Duration = Duration::from_millis(250);

/// How many times a closed tab's host is asked again while it can't say.
const END_TRIES: u32 = 7;

/// Why a closed tab's program may run on its host.
pub struct NotEnded {
    /// The host never said what became of it.
    pub unavailable: bool,
    pub why: String,
}

/// How long a program on each host here has to end over a second connection, for a test
/// whose machine may be loaded: what `PtyHost::end_grace` is to a tab's own.
#[cfg(test)]
pub static GRACES: std::sync::Mutex<Vec<(String, Duration)>> = std::sync::Mutex::new(Vec::new());

impl super::Reached<'_> {
    /// The host that ends the program of the tab's jar, `jarred` taken for that. It asks
    /// as the tab's own would, by what the mark says was started: a close has no command.
    pub(super) fn to_end(&self, jarred: super::Jarred) -> anyhow::Result<super::PtyHost> {
        let mut host = super::PtyHost::around_jar(jarred, self.start.size)?;
        let (place, tab) = (&self.start.place, self.start.tab);
        if let Some(command) = mark::command_of(place, tab, &tab.jar().socket) {
            host.asks = Asks::of(&command);
        }
        #[cfg(test)]
        {
            host.end_grace = (GRACES.lock().unwrap_or_else(PoisonError::into_inner).iter())
                .find(|(name, _)| *name == self.start.tab.host)
                .map(|(_, grace)| *grace);
        }
        Ok(host)
    }
}

impl NotEnded {
    const fn refused(why: String) -> Self {
        let unavailable = false;
        Self { unavailable, why }
    }

    const fn unavailable(why: String) -> Self {
        let unavailable = true;
        Self { unavailable, why }
    }
}

impl FarTab {
    /// The closed project of this tab, which is being ended, is open again: its
    /// program is that project's, so the end stops. Whether nothing was left
    /// for it to stop, the tab's jar having gone.
    pub fn reopens(&self) -> bool {
        let mut jar = self.lock();
        jar.reopened = !jar.gone;
        jar.gone
    }

    /// This tab, put back as the project `closed` was closed with is open again.
    #[must_use]
    pub fn closed_as(mut self, closed: &Self) -> Self {
        self.closing = Some(Arc::clone(&closed.jar));
        self
    }

    /// Whether the close of its project saw the jar at `socket` go, and so let
    /// its token go, which its host may not say yet (#2769).
    pub(super) fn close_saw_it_go(&self, socket: &str) -> bool {
        self.closing.as_ref().is_some_and(|closing| {
            let closing = closing.lock().unwrap_or_else(PoisonError::into_inner);
            closing.gone && closing.socket == socket
        })
    }
}

/// End what the closed tab `tab` may run on its host, asked once more each
/// time it can't say, a few times. `Err` when its program may run on there.
/// Once its project is open again ([`FarTab::reopens`]) it asks no more, gives
/// up the `ssh` it waits for, and has nothing to say.
pub fn end_there(tab: &FarTab) -> Result<(), NotEnded> {
    let asked = tab.clone();
    let _asking = spyc_jar::client::rest::while_wanted(move || !asked.jar().reopened);
    end_unless_reopened(tab).or_else(|e| if tab.jar().reopened { Ok(()) } else { Err(e) })
}

fn end_unless_reopened(tab: &FarTab) -> Result<(), NotEnded> {
    let refused = |e: anyhow::Error| NotEnded::refused(format!("{e:#}"));
    let place = tab.this_place().map_err(refused)?;
    let start = FarStart {
        tab,
        reason: Why::Again,
        command: "",
        size: (24, 80),
        place,
        watch: None,
    };
    // A yes to it was to another program's start, not to forgetting this one.
    let mut jar = tab.lock();
    (jar.doubt, jar.asked_about) = (None, None);
    drop(jar);
    let mut pace = Pace::new();
    let mut last = NotEnded::unavailable(String::new());
    for _ in 0..END_TRIES {
        if tab.jar().reopened {
            return Ok(());
        }
        let (link, at) = ssh::hosts()
            .reach(&tab.machine())
            .map_err(|e| NotEnded::unavailable(e.to_string()))?;
        let host = Reached {
            start: &start,
            link,
            at,
        };
        match host.ask_host(false) {
            // Gone, which would start it again.
            Ok(Next::Start) => return Ok(()),
            Ok(Next::Ask) => {}
            Ok(Next::Done(_)) => {
                let not_taken = || "its jar there didn't take this spyc".to_string();
                let why = tab.jar().doubt.map_or_else(not_taken, Doubt::unended);
                return Err(NotEnded::refused(why));
            }
            Err(Unsettled::Unknown(e)) => last = NotEnded::refused(e),
            Err(Unsettled::Held) => last = NotEnded::refused(super::not_taken::STILL_HELD.into()),
            Err(Unsettled::Unheard(e)) => last = NotEnded::unavailable(e),
            Err(Unsettled::Fails(e)) => return Err(refused(e)),
        }
        pace.wait(None).map_err(refused)?;
    }
    Err(last)
}
