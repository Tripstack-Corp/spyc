//! A link to a host that stood still for longer than a jar waits for a silent
//! owner. The jar lets spyc go and its program runs on, while ssh, which waits
//! longer, lives. The tab is then taken back by itself over that same ssh
//! connection ([`Why::Stalled`]), as `spyc attach` makes its own again. A
//! dropped link is never made anew for it, and is told from a stall by facts
//! alone: ssh has ended, or nothing listens where it did.

use std::path::Path;
use std::time::Instant;

use spyc_jar::client::{Client, Refusal};
use spyc_jar::proto::{Msg, Role, reason};
use spyc_jar::state::{OWNER_LEFT, OwnerLeft};

use super::super::link::{GOING_WAIT, runs_on};
use super::super::take::LET_GO_POLL;
use super::super::{ADOPT_WAIT, Signals, place};
use super::{Failure, FarStart, Link, Pace, Reached, Ready, Why, ssh};

/// Whether the connection to the jar behind `forward`, which has ended, ended
/// for this spyc's silence, the ssh connection to `host` living on: the jar says
/// so, or has another owner since. A jar that has gone, or says its owner left
/// otherwise, or a connection to the host that has gone, is no stall. The link
/// may stand still again meanwhile: the jar is asked for as long as ssh lives.
pub(in crate::pane::jar) fn let_go_meanwhile(host: &str, forward: &Path) -> bool {
    let_go(forward, || lives(host))
}

fn lives(host: &str) -> bool {
    ssh::hosts().connected(host).is_some()
}

/// [`let_go_meanwhile`], `lives` saying whether ssh does.
fn let_go(forward: &Path, lives: impl Fn() -> bool) -> bool {
    while lives() {
        // Tidied away with ssh living on, the host says what became of the
        // jar; an ssh that is ending is still there a moment longer.
        if forward.symlink_metadata().is_err()
            || matches!(place::reach(forward), place::Reach::Refused)
        {
            return runs_on(&lives, GOING_WAIT);
        }
        if let Some(silent) = left_for_silence(forward, &lives) {
            return silent;
        }
        std::thread::sleep(LET_GO_POLL);
    }
    false
}

/// Whether the jar behind `forward` let its last owner go for its silence, or
/// has another; `None` when the link stood still as it was asked.
fn left_for_silence(forward: &Path, lives: impl Fn() -> bool) -> Option<bool> {
    let mut client = match place::connect_asking(forward, Role::Lookup, &[], &lives) {
        Ok((client, _)) => client,
        Err(e) if hello_cut_short(&e) => return None,
        // Closed with no answer: its jar has gone, or ssh has.
        Err(_) => return Some(false),
    };
    let said = described(&mut client, lives)?;
    let left = said.iter().find(|(k, _)| k == OWNER_LEFT);
    Some(left.is_none_or(|(_, why)| OwnerLeft::from_word(why) == Some(OwnerLeft::Silent)))
}

/// What the jar says of itself to `client`; `None` when it was cut off.
fn described(client: &mut Client, lives: impl Fn() -> bool) -> Option<Vec<(String, String)>> {
    client.send(&Msg::Describe).ok()?;
    while lives() {
        if let Some(Msg::Description { fields }) = client.recv(LET_GO_POLL).ok()? {
            return Some(fields);
        }
    }
    None
}

/// Whether `e` is a jar's answer to a hello that didn't come whole in its time,
/// as a link that stands still cuts one: it refuses nobody.
pub(super) fn hello_cut_short(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Refusal>()
        .is_some_and(|refusal| refusal.reason == reason::INVALID)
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

    /// Wait before the next try: a tab taken back after a stall no longer than
    /// ssh lives, as there is no other.
    pub(super) fn pause(&self, pace: &mut Pace) -> anyhow::Result<()> {
        let stalled = self.reason == Why::Stalled;
        pace.wait_while(self.watch, || !stalled || lives(&self.tab.host))
    }
}

impl Reached<'_> {
    /// Whether an owner that gives no word of itself is another's: the jar let
    /// this spyc's own connection go before this take-back, which has left
    /// none of its own there.
    pub(super) fn taken_in_a_stall(&self) -> bool {
        self.start.reason == Why::Stalled && self.start.tab.jar().trouble.is_empty()
    }

    /// Whether to go on waiting for the jar to take this spyc: while ssh lives,
    /// and no longer than for any jar.
    pub(super) fn waits_for_its_jar(&self) -> impl Fn() -> bool + use<'_> {
        let until = Instant::now() + ADOPT_WAIT;
        move || Instant::now() < until && lives(&self.start.tab.host)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::os::unix::fs::DirBuilderExt as _;

    use super::let_go;
    use crate::pane::jar::test_dir::TestDir;

    /// Nothing listens where ssh did, as it ends: the link has dropped, and
    /// ssh, not a clock, says so. With ssh living on, only its socket went.
    #[test]
    fn a_closed_forward_is_a_drop_once_ssh_has_ended() {
        let dir = TestDir::new("stl");
        let private = dir.path().join("spyc/remote");
        (std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&private))
        .unwrap();
        let forward = private.join("f.sock");
        spyc_jar::dead_socket::dead_socket(&forward);
        let looks = Cell::new(0);
        let ending = || {
            looks.set(looks.get() + 1);
            looks.get() < 4
        };
        assert!(!let_go(&forward, ending));
        assert!(let_go(&forward, || true));
        std::fs::remove_file(&forward).unwrap();
        assert!(let_go(&forward, || true));
        assert!(!let_go(&forward, || false));
    }
}
