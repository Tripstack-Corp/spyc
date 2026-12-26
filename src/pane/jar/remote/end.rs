//! The end of what a closed remote tab may run on its host.

use super::{Doubt, FarStart, FarTab, Next, Pace, Reached, Unsettled, Why, ssh};

/// How many times a closed tab's host is asked again while it can't say.
const END_TRIES: u32 = 7;

/// End what the closed tab `tab` may run on its host, asked once more each
/// time it can't say, a few times. `Err` when its program may run on there:
/// why.
pub fn end_there(tab: &FarTab) -> Result<(), String> {
    let place = tab.this_place().map_err(|e| format!("{e:#}"))?;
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
    let mut why = String::new();
    for _ in 0..END_TRIES {
        let (link, at) = ssh::hosts().reach(&tab.host).map_err(|e| e.to_string())?;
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
                let refused = || "its jar there didn't take this spyc".to_string();
                return Err(tab.jar().doubt.map_or_else(refused, Doubt::unended));
            }
            Err(Unsettled::Unknown(e)) => why = e,
            Err(Unsettled::Fails(e)) => return Err(format!("{e:#}")),
        }
        pace.wait(None).map_err(|e| format!("{e:#}"))?;
    }
    Err(why)
}
