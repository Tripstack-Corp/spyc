//! The end of what a closed remote tab may run on its host.

use super::{Doubt, FarStart, FarTab, Next, Pace, Reached, Unsettled, Why, ssh};

/// How many times a closed tab's host is asked again while it can't say.
const END_TRIES: u32 = 7;

/// Why a closed tab's program may run on its host.
pub struct NotEnded {
    /// The host never said what became of it.
    pub unavailable: bool,
    pub why: String,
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

/// End what the closed tab `tab` may run on its host, asked once more each
/// time it can't say, a few times. `Err` when its program may run on there.
pub fn end_there(tab: &FarTab) -> Result<(), NotEnded> {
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
        let (link, at) = ssh::hosts()
            .reach(&tab.host)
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
            Err(Unsettled::Unheard(e)) => last = NotEnded::unavailable(e),
            Err(Unsettled::Fails(e)) => return Err(refused(e)),
        }
        pace.wait(None).map_err(refused)?;
    }
    Err(last)
}
