//! Each tab's SSH-agent link (`pane::ssh_agent`): made as the tab starts and
//! again as its start lands (#2329), removed as it closes, and in between kept in place and pointed at the
//! agent of the terminal spyc has now. On macOS the links are under
//! `$TMPDIR`, whose cleaner removes what nothing has used for three days, so
//! each running tab's is made again at every attach and every [`FRESHEN`]
//! (#1865). A program that has ended needs none, and a `detached` tab's is
//! its other spyc's to keep.

use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use crate::pane::ssh_agent;
use crate::pane::tabs::TabEntry;

use super::scheduler::Deadline;
use super::{App, RunCtx};

/// How often the running tabs' links are made again: well within the three
/// days macOS's cleaner allows, and two wakes a day.
pub(super) const FRESHEN: Duration = Duration::from_hours(12);

/// When the running tabs' links were last made, by both clocks: `Instant`
/// stands still while a Mac sleeps, and the wall clock can be set back.
#[derive(Clone, Copy)]
pub(super) struct Freshened {
    at: Instant,
    wall: SystemTime,
}

impl Freshened {
    /// Whether [`FRESHEN`] has passed by either clock. Too early or too late
    /// costs nothing: the links are made again, the same.
    fn due(self, now: Instant, wall: SystemTime) -> bool {
        now.saturating_duration_since(self.at) >= FRESHEN
            || wall
                .duration_since(self.wall)
                .is_ok_and(|passed| passed >= FRESHEN)
    }
}

/// Whether `tab`'s program runs here, or is starting.
const fn runs_here(tab: &TabEntry) -> bool {
    !tab.pane.is_closed() && !tab.pane.detached()
}

impl App {
    /// The link tab `pane_id`'s program is given as its `SSH_AUTH_SOCK`,
    /// pointed at this spyc's terminal's agent (`pane::ssh_agent`); `None`
    /// with no agent, and the program keeps the one spyc has. A link that
    /// can't be made is flashed, saying why.
    pub(super) fn tab_ssh_agent(&mut self, pane_id: &str) -> Option<std::path::PathBuf> {
        let agent = self.runtime.ssh.agent.as_ref()?;
        let link = ssh_agent::tab_link(self.runtime.ssh.links.as_deref()?, pane_id);
        match ssh_agent::point(&link, agent) {
            Ok(()) => Some(link),
            Err(e) => {
                self.state.flash_error(format!(
                    "SSH agent: this tab keeps the current one if you attach from another \
                     terminal: {e:#}"
                ));
                None
            }
        }
    }

    /// Remove tab `pane_id`'s SSH-agent link, its program ended
    /// (`pane::ssh_agent`).
    pub(super) fn remove_tab_link(&self, pane_id: &str) {
        let Some(dir) = &self.runtime.ssh.links else {
            return;
        };
        if let Err(e) = ssh_agent::remove_tab_link(dir, pane_id) {
            crate::spyc_debug!("ssh agent: tab {pane_id}'s link stays: {e:#}");
        }
    }

    /// A terminal attached to spyc's own jar: when `spyc attach` named its
    /// agent, every tab's link points there now (`pane::ssh_agent`). Each
    /// running tab's link is made again whichever agent that is, as a cleaner
    /// may have taken it.
    pub(super) fn follow_attached_agent(&mut self) {
        let (Some(jar), Some(dir)) = (&self.runtime.own_jar, &self.runtime.ssh.links) else {
            return;
        };
        let named = ssh_agent::pointed_at(&ssh_agent::session_link(dir, jar.address()));
        let Some(agent) = named.filter(|a| self.runtime.ssh.agent.as_ref() != Some(a)) else {
            self.point_links(|tab, _| runs_here(tab));
            return;
        };
        let reaches = format!("SSH agent: the tabs reach {} now", agent.display());
        self.runtime.ssh.agent = Some(agent);
        self.point_links(|tab, link| runs_here(tab) || link.symlink_metadata().is_ok());
        if self
            .runtime
            .every_tab_set()
            .any(|(_, tabs)| !tabs.tabs().is_empty())
        {
            self.state.note_event(&reaches);
        }
    }

    /// Make the links of `landed`, tabs whose start has landed, again: a start
    /// can take longer than another spyc's sweep waits before it takes a link
    /// for a gone tab's (`ssh_agent::remove_gone`, #2329). With the jar up,
    /// the sweep sees the tab.
    pub(super) fn remake_links(&self, landed: &[String]) {
        self.point_links(|tab, _| runs_here(tab) && landed.contains(&tab.info.id));
    }

    /// Point the link of each tab `wanted`, given the tab and its link, at
    /// this spyc's terminal's agent, making it where it's gone.
    fn point_links(&self, wanted: impl Fn(&TabEntry, &Path) -> bool) {
        let (Some(agent), Some(dir)) = (&self.runtime.ssh.agent, &self.runtime.ssh.links) else {
            return;
        };
        for tab in self
            .runtime
            .every_tab_set()
            .flat_map(|(_, tabs)| tabs.tabs())
        {
            let id = &tab.info.id;
            let link = ssh_agent::tab_link(dir, id);
            if wanted(tab, &link)
                && let Err(e) = ssh_agent::point(&link, agent)
            {
                crate::spyc_debug!("ssh agent: tab {id} keeps the link it has: {e:#}");
            }
        }
    }

    /// Make the running tabs' links again once [`FRESHEN`] has passed since
    /// the first of them started, or since the last time. Its wake is armed
    /// only while there is an agent and a running tab, and it changes nothing
    /// on screen.
    pub(super) fn settle_ssh_links(&mut self, now: Instant, wall: SystemTime, ctx: &mut RunCtx) {
        let ssh = &self.runtime.ssh;
        let kept = ssh.agent.is_some()
            && ssh.links.is_some()
            && self
                .runtime
                .every_tab_set()
                .any(|(_, tabs)| tabs.tabs().iter().any(runs_here));
        if !kept {
            self.runtime.ssh.freshened = None;
            ctx.scheduler.disarm(Deadline::SshLinks);
            return;
        }
        let last = match self.runtime.ssh.freshened {
            Some(last) if !last.due(now, wall) => last,
            last => {
                // With no last time, the tab has just been given its link.
                if last.is_some() {
                    self.point_links(|tab, _| runs_here(tab));
                }
                Freshened { at: now, wall }
            }
        };
        self.runtime.ssh.freshened = Some(last);
        ctx.scheduler.arm(Deadline::SshLinks, last.at + FRESHEN);
    }
}
