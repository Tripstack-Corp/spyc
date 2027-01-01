//! Why a jar on another host didn't take this spyc as its owner, in the words of
//! its tab, and what the start does next.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use spyc_jar::client::Refusal;
use spyc_jar::limits::OWNER_DEADLINE;
use spyc_jar::proto::reason;

use super::super::described::Described;
use super::super::steps::Steps;
use super::super::take::{self, Holder};
use super::super::watch::Watch;
use super::super::{end_held, link};
use super::{FarStart, Next, Reached, Unsettled, Why, back, shown};

/// Why a jar that holds a connection of this spyc's from before isn't taken yet.
pub(super) const STILL_HELD: &str = "an earlier connection to its jar there hasn't closed yet";

/// The spyc that `word` names, for a screen: its pid and its host.
fn named(word: &str) -> Option<String> {
    let (named, host) = word.split_once('@')?;
    let pid = named.split('#').next()?.parse::<u32>().ok()?;
    Some(format!("spyc {pid} on {host}"))
}

/// [`take::holder`] of a jar on another host, by its owner's own word alone: the pid
/// its jar gives is that host's ssh server's. And in words, that owner and
/// the jar's own pid there.
fn holder_far(forward: &Path) -> Option<(Holder, String)> {
    let said = Described::by(forward).ok()?;
    let holder = if (said.field("owner")).is_some_and(|o| o.starts_with("connected")) {
        take::holder_by(said.field(take::OWNER_SPYC).filter(|s| !s.is_empty()), None)
    } else {
        Holder::Nobody
    };
    let owner = said.field(take::OWNER_SPYC).and_then(named);
    let owner = owner.unwrap_or_else(|| "a connection that names no spyc".into());
    let jar = (said.pid("pid")).map_or_else(String::new, |pid| format!(" (the jar is pid {pid})"));
    Some((holder, format!("{owner}{jar}")))
}

impl FarStart<'_> {
    /// What this start is doing, for its tab to show.
    pub(super) fn steps(&self) -> Arc<Steps> {
        self.watch.map_or_else(Arc::default, Watch::steps)
    }

    /// Its program may run there, `why` it can't be told: the tab says so.
    pub(super) fn asks_again(&self, said: &mut String, why: &str) {
        let host = &self.tab.host;
        self.say(
            said,
            format!("Its program may still run on {host}: {why}. Asking {host} again…"),
        );
    }
}

impl Reached<'_> {
    /// The jar still has a connection from before, `by` the spyc it names: a step
    /// of the start until the jar lets that go, which it does once it sees
    /// it closed or has heard nothing over it for [`OWNER_DEADLINE`].
    fn show_held(&self, by: Option<&str>) {
        let by = by.unwrap_or("an earlier connection");
        let what = format!("still held by {by}");
        self.start.steps().holds(&what, Some(OWNER_DEADLINE));
    }

    /// Why the jar didn't take this spyc as its owner, `e` its answer or that
    /// there was none.
    pub(super) fn not_taken(&self, e: &anyhow::Error, forward: &Path) -> Result<Next, Unsettled> {
        let host = &self.start.tab.host;
        if back::hello_cut_short(e) {
            return Err(Unsettled::Unheard(
                "the link stood still as its jar there was asked".into(),
            ));
        }
        if let Some(refusal) = e.downcast_ref::<Refusal>() {
            if refusal.reason != reason::OWNER_PRESENT {
                return Ok(self.done(&format!(
                    "This tab's jar on {host} refused this spyc ({}), so its program was neither \
                     taken back nor started again, and may run on there.\n^a x ends it, if the \
                     jar lets it, and closes this tab.",
                    shown(&refusal.why)
                )));
            }
            let (holder, by) = holder_far(forward).unzip();
            if holder == Some(Holder::Unnamed) && self.taken_meanwhile() {
                return Ok(self.done(&format!(
                    "A terminal (spyc attach) has this tab's program on {host}, so it wasn't \
                     taken back.\n^a x closes this tab."
                )));
            }
            if matches!(holder, Some(Holder::Other(_))) {
                if self.start.reason == Why::Found {
                    self.start.tab.is_anothers();
                }
                return Ok(self.done(&format!(
                    "Another spyc has this tab's program on {host}, so it was neither taken back \
                     nor started again.\n^a x closes this tab."
                )));
            }
            self.show_held(by.as_deref());
            return Err(Unsettled::Held);
        }
        if let Some(met) = spyc_jar::client::met_in(e) {
            return Ok(self.done(&link::met_screen(met)));
        }
        let mut trouble = format!("its jar there can't be reached through ssh ({e:#})");
        // Taken here and closed with no answer, as when sshd won't forward.
        if end_held::closed_unanswered(e) {
            let _ = write!(
                trouble,
                ": does {host}'s sshd allow forwarding (AllowTcpForwarding, \
                 AllowStreamLocalForwarding)?"
            );
        }
        self.start.tab.lock().trouble.clone_from(&trouble);
        Err(Unsettled::Unknown(trouble))
    }

    /// Its jar stopped answering, as `e` says.
    pub(super) fn unanswered(&self, e: &anyhow::Error) -> Unsettled {
        let trouble = format!("its jar there stopped answering ({e:#})");
        self.start.tab.lock().trouble.clone_from(&trouble);
        Unsettled::Unheard(trouble)
    }
}
