//! A link to a host that stood still for longer than a jar waits for a silent
//! owner. The jar lets spyc go and its program runs on, while ssh, which waits
//! longer, lives. The tab is then taken back by itself over that same ssh
//! connection ([`Why::Stalled`]), as `spyc attach` makes its own again. A
//! dropped link is never made anew for it.

use std::path::Path;
use std::time::Instant;

use spyc_jar::state::{OWNER_LEFT, OwnerLeft};

use super::super::{ADOPT_WAIT, Signals, place};
use super::{Failure, FarStart, Link, Reached, Ready, Why, ssh};

/// Whether the connection to the jar behind `forward`, which has ended, ended
/// for this spyc's silence, the ssh connection to `host` living on: the jar says
/// so, or has another owner since. A jar that has gone, or says its owner left
/// otherwise, or a connection to the host that has gone, is no stall. The link
/// may stand still again meanwhile: the jar is asked for as long as ssh lives.
/// Where the forward's socket was tidied away, the host says what became of it.
pub(in crate::pane::jar) fn let_go_meanwhile(host: &str, forward: &Path) -> bool {
    while ssh::hosts().connected(host).is_some() {
        if forward.symlink_metadata().is_err() {
            return true;
        }
        let asked = Instant::now();
        match place::describe_within(forward, ADOPT_WAIT) {
            Ok(said) => {
                return (said.iter().find(|(k, _)| k == OWNER_LEFT))
                    .is_none_or(|(_, why)| OwnerLeft::from_word(why) == Some(OwnerLeft::Silent));
            }
            // Closed at once: its jar has gone.
            Err(_) if asked.elapsed() < ADOPT_WAIT => return false,
            Err(_) => {}
        }
    }
    false
}

impl Signals {
    /// Whether [`let_go_meanwhile`] said so of this connection.
    pub fn let_go_in_a_stall(&self) -> bool {
        self.0.stalled.load(std::sync::atomic::Ordering::Acquire)
    }
}

impl FarStart<'_> {
    /// The host, connected first when it has to be, but for a tab taken back
    /// after a stall.
    pub(super) fn reach_host(&self) -> Result<(Link, Ready), Failure> {
        let (hosts, host) = (ssh::hosts(), &self.tab.host);
        if self.reason != Why::Stalled {
            return hosts.reach(host);
        }
        hosts.connected(host).ok_or_else(|| Failure::Lost {
            step: "taking its tabs back",
            said: String::new(),
        })
    }
}

impl Reached<'_> {
    /// Whether an owner that gives no word of itself is another's: the jar let
    /// this spyc's own connection go before this take-back, which has left
    /// none of its own there.
    pub(super) fn taken_in_a_stall(&self) -> bool {
        self.start.reason == Why::Stalled && self.start.tab.jar().trouble.is_empty()
    }
}
