//! The address beside each host in `Space h` and `:remote list`.
//!
//! A connected host's is its connection's own (`Standing::Connected`). For any
//! other, `ssh` is asked where it would go (`remote::address`), on a worker for each
//! host, once while a list of hosts is in view: with none in view nothing is asked,
//! and what was heard is forgotten. The list is drawn without waiting for one. An
//! address goes nowhere but to those rows.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use super::super::landing::{Landing, spawn_worker};
use super::super::{App, Wake};
use crate::remote::{Standing, ssh};
use crate::ui::pager::PickerKind;

/// Where `ssh` would go for an alias, or `None`; it may block.
pub(in crate::app) type Ask = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// How many hosts are asked about at once.
const AT_ONCE: usize = 8;

/// What is known of the hosts in view, by `ssh` alias.
pub(in crate::app) struct Addresses {
    landed: Landing<(String, Option<String>)>,
    /// The aliases a worker is out for.
    out: HashSet<String>,
    heard: HashMap<String, Option<String>>,
    pub(in crate::app) ask: Ask,
}

impl Default for Addresses {
    fn default() -> Self {
        Self {
            landed: Landing::default(),
            out: HashSet::new(),
            heard: HashMap::new(),
            ask: asks(),
        }
    }
}

#[cfg(not(test))]
fn asks() -> Ask {
    Arc::new(crate::remote::address::of_alias)
}

/// A test's picker reads no configuration of the user's and looks nothing up,
/// unless the test says how.
#[cfg(test)]
fn asks() -> Ask {
    Arc::new(|_| None)
}

impl App {
    /// Whether the picker, or the list `:remote list` shows, is in view.
    fn hosts_in_view(&self) -> bool {
        let view = self.active_pager_ref();
        view.is_some_and(|v| v.picker == Some(PickerKind::Hosts) || v.remote_hosts.is_some())
    }

    /// Take the addresses that have landed, and have those not known yet asked for,
    /// while the hosts are in view. Whether any landed for them.
    pub(super) fn settle_addresses(&mut self) -> bool {
        let known = &mut self.runtime.pickers.hosts.addresses;
        let landed = known.landed.drain();
        for (alias, _) in &landed {
            known.out.remove(alias);
        }
        if !self.hosts_in_view() {
            self.runtime.pickers.hosts.addresses.heard.clear();
            return false;
        }
        let any = !landed.is_empty();
        self.runtime.pickers.hosts.addresses.heard.extend(landed);
        for host in self.known_hosts() {
            let stands = ssh::hosts().standing(&host);
            if !matches!(stands, Some(Standing::Connected(_, Some(_))))
                && let Some(alias) = self.noted_alias(&host)
            {
                let _ = (alias, Self::asks_address);
            }
        }
        any
    }

    fn asks_address(&mut self, alias: String) {
        let known = &mut self.runtime.pickers.hosts.addresses;
        let asked = known.heard.contains_key(&alias) || known.out.contains(&alias);
        if asked || known.out.len() >= AT_ONCE {
            return;
        }
        known.out.insert(alias.clone());
        let sender = (known.landed).sender(self.runtime.pane_wake_tx.clone(), Wake::Remote);
        let ask = Arc::clone(&known.ask);
        let stopped = alias.clone();
        spawn_worker(
            sender,
            move || {
                let at = ask(&alias);
                (alias, at)
            },
            move |_| (stopped, None),
        );
    }

    /// [`App::alias_of`] by what was last read of spyc's own file.
    fn noted_alias(&self, host: &str) -> Option<String> {
        let named = &self.state.active_project().config.remote.hosts;
        let added = || Some(&self.runtime.pickers.hosts.added.get(host)?.alias);
        named.get(host).or_else(added).cloned()
    }

    /// Where `ssh` said it would go for `host`, unless that is only its name again.
    pub(super) fn heard_address(&self, host: &str) -> Option<String> {
        let heard = &self.runtime.pickers.hosts.addresses.heard;
        let at = heard.get(&self.noted_alias(host)?)?.clone();
        at.filter(|at| at != host)
    }

    /// Draw the list `:remote list` shows again, if it is in view, with the addresses
    /// that came in after it. Whether that changed it.
    pub(super) fn redraw_host_list(&mut self) -> bool {
        let Some(view) = self.view.project().pager.as_ref() else {
            return false;
        };
        let Some(old) = view.remote_hosts.as_ref().filter(|_| view.picker.is_none()) else {
            return false;
        };
        let (board, _) = self.hosts_board(Some(old), Instant::now());
        let lines = board.lines(self.hosts_room(view), &self.view.theme);
        if view.lines == lines {
            return false;
        }
        if let Some(view) = self.view.project_mut().pager.as_mut() {
            view.lines = lines.into();
            view.remote_hosts = Some(board);
            view.find_matches_again();
            view.clamp_state_to_lines();
        }
        true
    }

    /// Whether an address is still being asked for.
    #[cfg(test)]
    pub(in crate::app) fn addresses_awaited(&self) -> bool {
        !self.runtime.pickers.hosts.addresses.out.is_empty()
    }
}
