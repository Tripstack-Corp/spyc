//! The address beside each host in `Space h` and `:remote list`: the name it was
//! given by and its IP address.
//!
//! The name is the one in `user@host`, or else the one `ssh` says it goes by
//! (`remote::address`), and stays the same as the host connects. A connected host's IP
//! address is its connection's own (`Standing::Connected`), and any other's is where
//! `ssh` would go. `ssh` is asked on a worker for each host, once while a list of hosts
//! is in view: with none in view nothing is asked, and what was heard is forgotten. The
//! list is drawn without waiting for one. An address, and a name `ssh` gave, goes
//! nowhere but to those rows.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use super::super::landing::{Landing, spawn_worker};
use super::super::{App, Wake};
use crate::remote::address::{self, At};
use crate::remote::{Standing, ssh};
use crate::ui::pager::{PagerView, PickerKind};
use crate::ui::remote_hosts::Address;

/// Where `ssh` would go for an alias, or `None`; it may block.
pub(in crate::app) type Ask = Arc<dyn Fn(&str) -> Option<At> + Send + Sync>;

/// How many hosts are asked about at once.
const AT_ONCE: usize = 8;

/// What is known of the hosts in view, by `ssh` alias.
pub(in crate::app) struct Addresses {
    landed: Landing<(String, Option<At>)>,
    /// The aliases a worker is out for.
    out: HashSet<String>,
    heard: HashMap<String, Option<At>>,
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
    /// Whether the picker, or the list `:remote list` shows, is in view or under its
    /// help.
    fn hosts_in_view(&self) -> bool {
        self.is_open_under(|v| v.picker == Some(PickerKind::Hosts) || v.remote_hosts.is_some())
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
            let alias = match ssh::hosts().standing(&host) {
                // Its alias and its connection say all there is.
                Some(Standing::Connected { alias, at, .. })
                    if at.is_some() && address::host_in(&alias).is_some() =>
                {
                    None
                }
                Some(Standing::Connected { alias, .. }) => Some(alias),
                _ => self.noted_alias(&host),
            };
            if let Some(alias) = alias {
                self.asks_address(alias);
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

    /// What `host`'s row has for its address. A connected host goes by the alias of its
    /// `connection`, to the IP address that has, if known.
    pub(super) fn address_of(
        &self,
        host: &str,
        connection: Option<(String, Option<IpAddr>)>,
    ) -> Address {
        let (alias, connected) = match connection {
            Some((alias, at)) => (Some(alias), Some(at)),
            None => (self.noted_alias(host), None),
        };
        let heard = &self.runtime.pickers.hosts.addresses.heard;
        let heard = alias.as_ref().and_then(|alias| heard.get(alias)?.clone());
        let At { name, ip } = heard.unwrap_or_default();
        let name = alias.as_deref().and_then(address::name_in).or(name);
        let ip = match connected {
            // Where a name was found is no word on where its connection went.
            Some(at) if name.is_some() => at,
            Some(at) => at.or(ip),
            None => ip,
        };
        let ip = ip.map_or_default(|ip| ip.to_string());
        match name {
            Some(shown) => Address { shown, ip },
            None => Address {
                shown: ip,
                ip: String::new(),
            },
        }
    }

    /// Draw the list `:remote list` shows again, if it is in view or under its help,
    /// with the addresses that came in after it. Whether that changed it.
    pub(super) fn redraw_host_list(&mut self) -> bool {
        let is_the_list = |v: &PagerView| v.remote_hosts.is_some() && v.picker.is_none();
        let shown = self.view.project().pager.as_ref();
        let mut views = std::iter::successors(shown, |view| view.covered.as_deref());
        let Some(view) = views.find(|view| is_the_list(view)) else {
            return false;
        };
        let old = view.remote_hosts.as_ref();
        let (board, _) = self.hosts_board(old, Instant::now());
        let room = self.hosts_room(view);
        let lines = board.lines(room, &self.view.theme);
        let names = board.column_names(room);
        if view.lines == lines && view.column_names == names {
            return false;
        }
        if let Some(view) = self.view.project_mut().view_that(is_the_list) {
            view.lines = lines.into();
            view.column_names = names;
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
