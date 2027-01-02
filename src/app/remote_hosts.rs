//! A project's remote hosts (#2182): `Space h`, and the `:remote` commands that
//! do the same with no picker, in the same words.
//!
//! A host is known by the user's own `[remote.hosts]`, or was added in spyc
//! (`state::remote_hosts`); the user's file wins ([`App::alias_of`]). Which of
//! them are a project's own is its list (`Project::remote_hosts`), saved with
//! the session: a host gets on it as a tab opens there, or as the user adds it.
//!
//! The picker is a pager one, made as the agent board is: its board is kept on
//! its pager beside the lines drawn from it, and [`App::settle_remote_hosts`]
//! brings it up to date before every wait, the highlight staying on its host.
//! Nothing here waits for a host: how one stands is what this side knows
//! already (`Hosts::standing`), and opening the picker connects none. Its address may
//! come in after (`addresses`). A
//! connection's end is a worker's, since `ssh` may take a moment to go.

use std::collections::{BTreeSet, HashMap};
use std::net::IpAddr;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub(super) mod addresses;
mod moved;
mod on_its_way;
mod production;
pub(super) mod programs;
mod ssh_names;

pub(super) use moved::changed_hosts;

use super::landing::{Landing, spawn_worker};
use super::remote_host::Work;
use super::run::RunCtx;
use super::scheduler::Deadline;
use super::state::ProjectId;
use super::{App, Effect, Mode, PagerView, Prompt, PromptKind, Wake};
use crate::pane::TabEntry;
use crate::remote::{Failure, Standing, ssh};
use crate::state::remote_hosts as kept;
use crate::ui::pager::list_keys::ListKeys;
use crate::ui::pager::{PickerKind, pager_inner_area};
use crate::ui::remote_hosts::{Board, Row, State};
use crate::ui::remote_programs::Programs;

const TITLE: &str = "remote hosts";

const USAGE: &str = "usage: :remote connect|disconnect|remove <host>, :remote add <host> \
                     [ssh alias], :remote production <host> [off] or :remote list";

/// How long the picker goes without another look at a host that may change with
/// no word to spyc: an idle connection ends in silence.
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// What the picker and the `:remote` commands keep between two looks.
#[derive(Default)]
pub(super) struct Known {
    /// The hosts the user disconnected, and whether that ended the connection, or
    /// what stopped it. Woken by `Wake::Remote`; [`App::apply_remote_ends`] drains it.
    ended: Landing<(String, Result<bool, String>)>,
    /// The hosts added in spyc, as last read (`state::remote_hosts`).
    added: kept::Added,
    /// Production hosts with a tab open that nothing names any more
    /// (`App::keeps_marks`).
    still_marked: BTreeSet<String>,
    /// What each connected host said it runs.
    pub(super) programs: programs::Heard,
    /// What `ssh` said of where the hosts in view are.
    pub(super) addresses: addresses::Addresses,
    /// `a` opened the command line, so the host it adds is shown in the picker.
    adding: bool,
    /// What `Tab` completes the added host's alias with.
    names: ssh_names::Names,
}

/// `:remote`.
pub(super) fn cmd_remote(app: &mut App, args: &str) -> Vec<Effect> {
    let words: Vec<&str> = args.split_whitespace().collect();
    match words.as_slice() {
        ["connect", name] => return app.remote_connect(name),
        ["disconnect", name] => return app.disconnect_host(name),
        ["list"] => app.list_hosts(),
        ["add", name] => app.add_host(name, None),
        ["add", name, alias] => app.add_host(name, Some(alias)),
        ["remove", name] => return app.remove_host(name),
        ["production", name] => app.marks_production(name, Some(true)),
        ["production", name, "off"] => app.marks_production(name, Some(false)),
        _ => app.state.flash_error(USAGE),
    }
    Vec::new()
}

/// The host's name in an `address` such as `me@buildbox`. An address with a
/// colon gives none: `host:/path` is how a folder there is named.
fn named_by(address: &str) -> Option<&str> {
    let (user, host) = address.split_once('@')?;
    (!user.is_empty() && !host.is_empty() && !host.contains(['@', ':'])).then_some(host)
}

/// A name the user typed, as it is said back.
fn shown(name: &str) -> String {
    spyc_jar::clean::shown_name(&crate::shell::assignments::without_values(name))
}

fn counted(tabs: usize) -> String {
    format!("{tabs} tab{}", if tabs == 1 { "" } else { "s" })
}

/// What a disconnect's question says of the `tabs` it cuts off and the `lists` of
/// columns there, after its first sentence; nothing with neither.
fn what_stays(tabs: usize, lists: usize) -> String {
    let and_lists = match lists {
        0 => String::new(),
        1 => " and a file list".into(),
        n => format!(" and {n} file lists"),
    };
    let stay = if tabs + lists == 1 { "stays" } else { "stay" };
    match (tabs, lists) {
        (0, 0) => String::new(),
        (0, 1) => " Its file list stays as it is.".into(),
        (0, n) => format!(" Its {n} file lists stay as they are."),
        (1, _) => format!(" Its 1 tab{and_lists} {stay} and its program runs on there."),
        (n, _) => format!(
            " Its {}{and_lists} {stay} and their programs run on there.",
            counted(n)
        ),
    }
}

/// Whether a disconnect cuts `entry`: its program runs on its host, or may.
const fn is_cut(entry: &TabEntry) -> bool {
    entry.pane.starting() || !entry.pane.is_closed()
}

/// The tabs on one host.
#[derive(Default)]
struct OnHost {
    here: usize,
    elsewhere: Vec<(String, usize)>,
    /// How many of them a disconnect cuts.
    cut: usize,
    /// One waits for the host, which is out of reach.
    waits: bool,
}

impl App {
    /// What `ssh` is given for `host`: what the user's own files say, else what it
    /// was added with. A project's file names none (`config::remote`).
    pub(super) fn alias_of(&self, host: &str) -> Option<String> {
        let named = &self.state.active_project().config.remote.hosts;
        let named = named.get(host).cloned();
        named.or_else(|| Some(kept::load().remove(host)?.alias))
    }

    /// Say that spyc knows no host `name`.
    pub(super) fn no_such_host(&mut self, name: &str) {
        let said = shown(name);
        let reached = if named_by(name).is_some() {
            ""
        } else {
            " <user@address>"
        };
        self.state.flash_error(format!(
            "remote: no host named {said} in [remote.hosts], or added: :remote add \
             {said}{reached} adds it"
        ));
    }

    /// Put `host` on the active project's list. Whether that is news.
    pub(super) fn lists_host(&mut self, host: &str) -> bool {
        let listed = &mut self.state.active_project_mut().remote_hosts;
        let news = !listed.iter().any(|h| h == host);
        if news {
            listed.push(host.to_string());
        }
        news
    }

    fn save_host_list(&mut self) {
        if self.state.session_id.is_some() {
            self.autosave_now();
        }
    }

    /// `:remote add <name> [alias]`: put a host on this project's list, one spyc
    /// doesn't know yet with what `ssh` is given for it.
    fn add_host(&mut self, name: &str, alias: Option<&str>) {
        if alias.is_none()
            && self.alias_of(name).is_none()
            && let Some(host) = named_by(name)
        {
            return match self.alias_of(host) {
                Some(other) if other != name => self.state.flash_error(format!(
                    "remote: {} is already a host (ssh {}); to add this one, :remote add <name> {}",
                    shown(host),
                    shown(&other),
                    shown(name)
                )),
                known => self.add_host(host, known.is_none().then_some(name)),
            };
        }
        let named = &self.state.active_project().config.remote.hosts;
        let said = shown(name);
        let done = match alias {
            Some(_) if named.contains_key(name) => {
                self.state.flash_error(format!(
                    "remote: {said} is in your config already; :remote add {said} adds it to this \
                     project"
                ));
                return;
            }
            Some(alias) => match self.keeps(name, alias) {
                Ok(()) => format!("remote: added {said}, ssh {}", shown(alias)),
                Err(e) => {
                    self.state.flash_error(format!("remote: {e:#}"));
                    return;
                }
            },
            None if self.alias_of(name).is_none() => return self.no_such_host(name),
            None => format!("remote: {said} is on this project's list"),
        };
        if self.lists_host(name) {
            self.save_host_list();
        }
        self.state.flash_info(done);
        self.read_added_hosts();
        self.note_moved_hosts([name.to_string()]);
        if std::mem::take(&mut self.runtime.pickers.hosts.adding) {
            self.open_remote_hosts();
            self.relocate_flash_into_pager();
        }
        self.redraw_hosts();
        self.highlight_host(name);
    }

    /// Have the picker in view, if one is, highlight `host`.
    fn highlight_host(&mut self, host: &str) {
        if !self.picker_in_view(PickerKind::Hosts) {
            return;
        }
        if let Some(view) = self.view.project_mut().pager.as_mut()
            && let Some(line) = view.remote_hosts.as_ref().and_then(|b| b.line_of(host))
        {
            view.picker_cursor = Some(line);
            view.keep_picker_in_view();
        }
    }

    /// `:remote remove <name>`: take a host off this project's list; one that
    /// isn't on it and was added in spyc is forgotten.
    fn remove_host(&mut self, name: &str) -> Vec<Effect> {
        self.read_added_hosts();
        let said = shown(name);
        let on = self.tabs_by_host().remove(name).unwrap_or_default();
        let listed = &mut self.state.active_project_mut().remote_hosts;
        if let Some(at) = listed.iter().position(|h| h == name) {
            listed.remove(at);
            self.save_host_list();
            let stays = if on.here > 0 {
                let tabs = counted(on.here);
                format!("; it is shown there while it has {tabs} here")
            } else {
                String::new()
            };
            let off = format!("remote: {said} is off this project's list{stays}");
            self.state.flash_info(off);
            return Vec::new();
        }
        let tabs = on.here + on.elsewhere.iter().map(|(_, n)| n).sum::<usize>();
        if !kept::load().contains_key(name) {
            if self.alias_of(name).is_some() {
                self.state
                    .flash_error(format!("can't remove {said}: it's in your config file"));
            } else {
                self.no_such_host(name);
            }
        } else if tabs > 0 {
            let tabs = counted(tabs);
            self.state
                .flash_error(format!("remote: {said} has {tabs} open; close them first"));
        } else if self.is_production(name) && self.may_be_connected(name) {
            self.state.flash_error(format!(
                "remote: {said} is a production host; disconnect it first"
            ));
        } else {
            match kept::forget(name) {
                Ok(_) => {
                    self.runtime.pickers.hosts.added.remove(name);
                    self.note_moved_hosts([name.to_string()]);
                    if self.alias_of(name).is_some() {
                        self.state.flash_info(format!(
                            "remote: {said} stays: it's in your config file too"
                        ));
                        return Vec::new();
                    }
                    let connected = self.may_be_connected(name);
                    let fx = connected.then(|| Self::cut_off(name));
                    self.state.flash_info(format!("remote: forgot {said}"));
                    return fx.into_iter().collect();
                }
                Err(e) => self.state.flash_error(format!("remote: {e:#}")),
            }
        }
        Vec::new()
    }

    /// Whether `name` has a connection, or is being given one.
    fn may_be_connected(&self, name: &str) -> bool {
        !matches!(
            ssh::hosts().standing(name),
            Some(Standing::CutOff | Standing::Not { .. })
        )
    }

    /// `:remote disconnect <name>` and `D`: end the connection, asked first when
    /// that cuts a tab off, or when `name` is a production host. A column there
    /// alone asks nothing: it keeps its list, and `:cd` connects again.
    fn disconnect_host(&mut self, name: &str) -> Vec<Effect> {
        let on = self.tabs_by_host().remove(name).unwrap_or_default();
        let lists = self.state.columns_on(name);
        let any = on.here > 0 || !on.elsewhere.is_empty() || lists > 0;
        if !any && self.alias_of(name).is_none() {
            self.no_such_host(name);
            return Vec::new();
        }
        let said = shown(name);
        let cut = on.cut > 0 && !ssh::hosts().is_cut_off(name);
        if !cut && !self.may_be_connected(name) {
            self.state
                .flash_info(format!("remote {said}: not connected"));
            return Vec::new();
        }
        match self.disconnect_question(name) {
            Some(question) => self.asks_to_disconnect(name, question),
            None => return vec![self.disconnects(name)],
        }
        Vec::new()
    }

    /// What is asked before host `name` is disconnected, as things stand now;
    /// `None` where nothing is.
    fn disconnect_question(&mut self, name: &str) -> Option<String> {
        self.read_added_hosts();
        let production = self.is_production(name);
        let tabs = self.tabs_by_host().remove(name).map_or(0, |on| on.cut);
        let cut = tabs > 0 && !ssh::hosts().is_cut_off(name);
        if !cut && !production {
            return None;
        }
        let said = shown(name);
        let which = if production { "production host " } else { "" };
        let stays = what_stays(if cut { tabs } else { 0 }, self.state.columns_on(name));
        Some(format!(
            "Disconnect {which}{said}?{stays} Nothing connects {said} again until you do."
        ))
    }

    fn asks_to_disconnect(&mut self, name: &str, question: String) {
        let kind = PromptKind::DisconnectHost(name.to_string());
        self.state.mode = Mode::Prompting(Prompt::simple(kind, question).answered_once_drawn());
    }

    /// The answer: only `y` disconnects the host the question names, and only while
    /// the question still says what that cuts off. Else it is asked anew: a Lua
    /// script may have opened a tab there meanwhile.
    pub(super) fn handle_disconnect_host_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Mode::Prompting(asked) = std::mem::replace(&mut self.state.mode, Mode::Normal) else {
            return Vec::new();
        };
        match (asked.kind, key.code) {
            (PromptKind::DisconnectHost(name), KeyCode::Char('y' | 'Y')) => {
                let now = self.disconnect_question(&name);
                if let Some(now) = now.filter(|now| *now != asked.prefix) {
                    self.asks_to_disconnect(&name, now);
                    return Vec::new();
                }
                let fx = vec![self.disconnects(&name)];
                self.redraw_hosts();
                fx
            }
            _ => Vec::new(),
        }
    }

    fn disconnects(&mut self, name: &str) -> Effect {
        self.state
            .flash_info(format!("remote {}: disconnecting", shown(name)));
        Self::cut_off(name)
    }

    /// Host `name` is cut off now, and its connection ended by a worker.
    fn cut_off(name: &str) -> Effect {
        ssh::hosts().cut_off(name);
        Effect::Remote(Work::Disconnect(name.to_string()))
    }

    /// `Effect::Remote`'s executor half for a disconnect.
    pub(super) fn spawn_remote_disconnect(&self, name: String) {
        let landing = &self.runtime.pickers.hosts.ended;
        let sender = landing.sender(self.runtime.pane_wake_tx.clone(), Wake::Remote);
        let cooking = self.start_cooking();
        let stopped = name.clone();
        spawn_worker(
            sender,
            move || {
                let _cooking = cooking;
                let ended = ssh::hosts().end_cut_off(&name);
                (name, Ok(ended))
            },
            move |why| (stopped, Err(why)),
        );
    }

    /// Pre-recv drain: flash each host whose connection has ended, and take the names
    /// read for a host being added.
    pub(super) fn apply_remote_ends(&mut self) -> bool {
        let landed = self.runtime.pickers.hosts.ended.drain();
        let any = self.apply_ssh_names() | !landed.is_empty();
        for (name, ended) in landed {
            let name = shown(&name);
            match ended {
                Ok(true) => self
                    .state
                    .flash_info(format!("remote {name}: disconnected")),
                // The user has asked for the host again since.
                Ok(false) => {}
                Err(why) => self
                    .state
                    .flash_error(format!("remote {name}: the disconnect stopped: {why}")),
            }
        }
        any
    }

    /// The tabs on each host, in every project.
    fn tabs_by_host(&self) -> HashMap<String, OnHost> {
        let sets: HashMap<ProjectId, _> = self.runtime.every_tab_set().collect();
        let mut hosts: HashMap<String, OnHost> = HashMap::new();
        for project in self.state.open_projects() {
            let Some(tabs) = sets.get(&project.id) else {
                continue;
            };
            for entry in tabs.tabs() {
                let Some(far) = &entry.info.far else {
                    continue;
                };
                let on = hosts.entry(far.host.clone()).or_default();
                on.cut += usize::from(is_cut(entry));
                on.waits |= entry.host_away();
                if project.id == self.state.active {
                    on.here += 1;
                    continue;
                }
                let label = project.label();
                match on.elsewhere.iter_mut().find(|(p, _)| *p == label) {
                    Some((_, n)) => *n += 1,
                    None => on.elsewhere.push((label, 1)),
                }
            }
        }
        hosts
    }

    /// How `host` is at `now`, with its system, and when that next reads
    /// differently; `None` when that can't be seen at this moment.
    fn host_state(&self, host: &str, waits: bool, now: Instant) -> Option<Stands> {
        let of = |state| Stands {
            state,
            system: String::new(),
            connection: None,
            next: None,
        };
        let soon = |state| Stands {
            next: Some(now + LOOK_AGAIN),
            ..of(state)
        };
        if self.runtime.connects_to(host) {
            return Some(soon(State::Connecting));
        }
        Some(match ssh::hosts().standing(host)? {
            Standing::Connected { system, alias, at } => Stands {
                system: system.to_string(),
                connection: Some((alias, at)),
                ..soon(State::Connected)
            },
            Standing::Connecting => soon(State::Connecting),
            Standing::CutOff => of(State::NotConnected),
            Standing::Not { next, failed } => {
                let asks = failed.as_ref().is_some_and(Failure::would_ask);
                match failed {
                    _ if waits && !asks => {
                        let left = next.map(|at| at.saturating_duration_since(now));
                        let secs = left.map(|l| l.as_secs() + u64::from(l.subsec_nanos() > 0));
                        let secs = secs.filter(|s| *s > 0);
                        let drops = next.zip(secs);
                        Stands {
                            next: Some(drops.map_or(now + LOOK_AGAIN, |(at, secs)| {
                                at.checked_sub(Duration::from_secs(secs - 1)).unwrap_or(now)
                            })),
                            ..of(State::Lost(secs))
                        }
                    }
                    Some(failed) => of(State::Failed(failed.to_string())),
                    None => of(State::NotConnected),
                }
            }
        })
    }

    /// Every host the picker names, by name.
    fn known_hosts(&self) -> BTreeSet<String> {
        let project = self.state.active_project();
        let tabs = self.runtime.every_tab_set();
        let of_tabs = tabs.flat_map(|(_, tabs)| tabs.tabs());
        let of_tabs = of_tabs.filter_map(|tab| Some(&tab.info.far.as_ref()?.host));
        (project.config.remote.hosts.keys())
            .chain(self.runtime.pickers.hosts.added.keys())
            .chain(&project.remote_hosts)
            .chain(of_tabs)
            .cloned()
            .collect()
    }

    /// Whether `name` is a host's: one spyc knows, or one it has forgotten that a
    /// tab or a list is still on.
    pub(super) fn is_a_host(&self, name: &str) -> bool {
        self.alias_of(name).is_some()
            || self.state.columns_on(name) > 0
            || self.known_hosts().contains(name)
    }

    /// The board at `now`, and when it next reads differently. A host that can't
    /// be looked at this moment keeps what `old` says of it.
    fn hosts_board(&self, old: Option<&Board>, now: Instant) -> (Board, Option<Instant>) {
        let project = self.state.active_project();
        let mut on = self.tabs_by_host();
        let named = &project.config.remote.hosts;
        let added = &self.runtime.pickers.hosts.added;
        let mut next: Option<Instant> = None;
        let mut rows = Vec::new();
        for host in self.known_hosts() {
            let on = on.remove(&host).unwrap_or_default();
            let stands = self.host_state(&host, on.waits, now);
            let before = old.filter(|_| stands.is_none());
            let before = before.and_then(|old| old.row(&host));
            let stands = stands.unwrap_or_else(|| Stands {
                state: before.map_or(State::Connecting, |r| r.state.clone()),
                system: before.map_or_else(String::new, |r| r.system.clone()),
                connection: None,
                next: Some(now + LOOK_AGAIN),
            });
            if let Some(at) = stands.next {
                next = Some(next.map_or(at, |next| next.min(at)));
            }
            let unnamed = !named.contains_key(&host) && !added.contains_key(&host);
            let idle = stands.state == State::NotConnected;
            let address = self.address_of(&host, stands.connection);
            rows.push(Row {
                ours: on.here > 0 || project.remote_hosts.contains(&host),
                address: match before {
                    Some(row) => row.address.clone().or_more(address),
                    None => address,
                },
                production: self.is_production(&host),
                state: if unnamed && idle {
                    State::Unnamed
                } else {
                    stands.state
                },
                system: stands.system,
                tabs: on.here,
                elsewhere: on.elsewhere,
                more: self.more_on(&host),
                host,
            });
        }
        (Board::new(rows), next)
    }

    /// `:remote list`: the picker's rows, to read.
    fn list_hosts(&mut self) {
        self.read_added_hosts();
        let mut view = Self::hosts_view(TITLE);
        let (board, _) = self.hosts_board(None, Instant::now());
        let room = self.hosts_room(&view);
        view.lines = board.lines(room, &self.view.theme).into();
        view.column_names = board.column_names(room);
        view.remote_hosts = Some(board);
        self.set_pager(view);
    }

    fn hosts_view(title: &str) -> PagerView {
        let mut view = PagerView::new_styled(title, Vec::new());
        view.no_history = true;
        view.show_line_numbers = false;
        view.wrap = false;
        view
    }

    /// The columns the rows have: the pager's frame, less its border.
    pub(super) fn hosts_room(&self, view: &PagerView) -> usize {
        let (w, h) = self.view.term_size;
        let frame = pager_inner_area(ratatui::layout::Rect::new(0, 0, w, h), view);
        usize::from(frame.width.saturating_sub(2))
    }

    /// `Space h`: open the picker, the first of this project's hosts highlighted.
    pub(super) fn open_remote_hosts(&mut self) {
        self.clear_pending_pickers();
        self.asks_hosts_anew();
        self.show_remote_hosts();
    }

    fn show_remote_hosts(&mut self) {
        self.read_added_hosts();
        let mut view = Self::hosts_view(TITLE);
        view.list_keys = Some(ListKeys::HOSTS);
        view.picker = Some(PickerKind::Hosts);
        view.remote_hosts = Some(Board::default());
        self.set_pager(view);
        self.redraw_hosts();
    }

    /// Bring the picker in view up to date, and arm the wake for its next change;
    /// disarm it with none in view. Whether the frame changed.
    pub(super) fn settle_remote_hosts(&mut self, now: Instant, ctx: &mut RunCtx) -> bool {
        // The command line `a` opened is gone.
        if !matches!(self.state.mode, Mode::Prompting(_)) {
            self.runtime.pickers.hosts.adding = false;
            self.forget_ssh_names();
        }
        self.settle_remote_programs();
        let filled = self.settle_addresses() && self.redraw_host_list();
        let (changed, next) = self.refresh_hosts(now);
        match next {
            Some(at) => ctx.scheduler.arm(Deadline::RemoteHosts, at),
            None => ctx.scheduler.disarm(Deadline::RemoteHosts),
        }
        changed || filled
    }

    /// The picker redrawn from what is known now, no host asked.
    pub(super) fn redraw_hosts(&mut self) {
        self.refresh_hosts(Instant::now());
    }

    /// The picker in view as its hosts are at `now`: whether that changed it, and
    /// when to look again.
    fn refresh_hosts(&mut self, now: Instant) -> (bool, Option<Instant>) {
        if !self.picker_in_view(PickerKind::Hosts) {
            return (false, None);
        }
        let Some(view) = self.view.project().pager.as_ref() else {
            return (false, None);
        };
        if let Some(old) = view.remote_programs.as_ref() {
            let host = old.host.clone();
            return (self.refresh_programs(&host), None);
        }
        let old = view.remote_hosts.as_ref();
        let (board, next) = self.hosts_board(old, now);
        let cursor = view.picker_cursor.unwrap_or(0);
        let on = old.and_then(|old| old.row_at(cursor));
        let line = on
            .and_then(|row| board.line_of(&row.host))
            .or_else(|| board.row_at(cursor).and_then(|r| board.line_of(&r.host)));
        let room = self.hosts_room(view);
        let lines = board.lines(room, &self.view.theme);
        let names = board.column_names(room);
        if old == Some(&board)
            && view.lines == lines
            && view.column_names == names
            && view.picker_cursor == line
        {
            return (false, next);
        }
        if let Some(view) = self.view.project_mut().pager.as_mut() {
            view.lines = lines.into();
            view.column_names = names;
            view.remote_hosts = Some(board);
            view.picker_cursor = line;
            view.find_matches_again();
            view.clamp_state_to_lines();
            view.keep_picker_in_view();
        }
        (true, next)
    }

    /// `Enter`: what runs on `host`, in the picker's place.
    fn show_programs_on(&mut self, host: &str) {
        let mut view = Self::hosts_view(&format!("programs on {}", shown(host)));
        view.list_keys = Some(ListKeys::PROGRAMS);
        view.picker = Some(PickerKind::Hosts);
        view.remote_programs = Some(Programs::new(host.to_string(), Vec::new(), String::new()));
        self.set_pager(view);
        self.refresh_programs(host);
    }

    /// The list in view brought up to date with what runs on `host`, the
    /// highlight staying on its program. Whether that changed it.
    fn refresh_programs(&mut self, host: &str) -> bool {
        let programs = self.programs_on(host);
        let Some(view) = self.view.project().pager.as_ref() else {
            return false;
        };
        let old = view.remote_programs.as_ref();
        let cursor = view.picker_cursor.unwrap_or(0);
        let on = old.and_then(|old| old.row_at(cursor));
        let line = on.and_then(|row| programs.line_of(&row.socket));
        let line = line.or_else(|| programs.row_at(0).map(|_| 0));
        let room = self.hosts_room(view);
        let lines = programs.lines(room, &self.view.theme);
        let names = programs.column_names(room);
        if old == Some(&programs)
            && view.lines == lines
            && view.column_names == names
            && view.picker_cursor == line
        {
            return false;
        }
        if let Some(view) = self.view.project_mut().pager.as_mut() {
            view.lines = lines.into();
            view.column_names = names;
            view.remote_programs = Some(programs);
            view.picker_cursor = line;
            view.find_matches_again();
            view.clamp_state_to_lines();
            view.keep_picker_in_view();
        }
        true
    }

    /// The keys of what runs on a host. The rest fall through to the pager's.
    fn handle_remote_programs(&mut self, key: KeyEvent, viewport: u16) -> Option<Vec<Effect>> {
        let view = self.view.project_mut().pager.as_mut()?;
        let cursor = view.picker_cursor.unwrap_or(0);
        let programs = view.remote_programs.as_ref()?;
        let host = programs.host.clone();
        match key.code {
            KeyCode::Char('j' | 'k') | KeyCode::Down | KeyCode::Up => {
                let down = matches!(key.code, KeyCode::Char('j') | KeyCode::Down);
                if let Some(to) = programs.step(cursor, down) {
                    view.picker_move(to as isize - cursor as isize, viewport);
                }
                Some(Vec::new())
            }
            KeyCode::Enter => {
                let socket = programs.row_at(cursor).map(|row| row.socket.clone())?;
                Some(self.opens_program(&host, &socket))
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.back_to_hosts(&host);
                Some(Vec::new())
            }
            _ => None,
        }
    }

    /// The picker's keys. The rest fall through to the pager's.
    pub(super) fn handle_pager_remote_hosts(
        &mut self,
        key: KeyEvent,
        viewport: u16,
    ) -> Option<Vec<Effect>> {
        self.picker_in_view(PickerKind::Hosts).then_some(())?;
        let other = KeyModifiers::CONTROL | KeyModifiers::ALT;
        if key.modifiers.intersects(other) {
            return None;
        }
        let view = self.view.project_mut().pager.as_mut()?;
        if view.remote_programs.is_some() {
            return self.handle_remote_programs(key, viewport);
        }
        let cursor = view.picker_cursor.unwrap_or(0);
        let board = view.remote_hosts.as_ref()?;
        if let KeyCode::Char('j' | 'k') | KeyCode::Down | KeyCode::Up = key.code {
            let down = matches!(key.code, KeyCode::Char('j') | KeyCode::Down);
            if let Some(to) = board.step(cursor, down) {
                let delta = to as isize - cursor as isize;
                // Going up, the line above comes into view too: a part's first
                // host brings its heading.
                let above = isize::from(!down);
                view.picker_move(delta - above, viewport);
                view.picker_move(above, viewport);
            }
            return Some(Vec::new());
        }
        let host = board.row_at(cursor).map(|row| row.host.clone());
        let fx = match (key.code, host) {
            (KeyCode::Char('a'), _) => self.asks_for_a_host(),
            (KeyCode::Enter, Some(host)) => {
                self.show_programs_on(&host);
                Vec::new()
            }
            (KeyCode::Char('t'), Some(host)) => {
                self.clear_pager();
                self.view.needs_full_repaint = true;
                self.open_remote_tab(&host, "", None);
                Vec::new()
            }
            (KeyCode::Char('c'), Some(host)) => self.remote_connect(&host),
            (KeyCode::Esc, Some(host)) if self.gives_up_connects(Some(&host)) => Vec::new(),
            (KeyCode::Char('D'), Some(host)) => self.disconnect_host(&host),
            (KeyCode::Char('x'), Some(host)) => self.remove_host(&host),
            (KeyCode::Char('P'), Some(host)) => {
                self.marks_production(&host, None);
                Vec::new()
            }
            (KeyCode::Char('t' | 'c' | 'D' | 'x' | 'P') | KeyCode::Enter, None) => Vec::new(),
            _ => return None,
        };
        self.redraw_hosts();
        Some(fx)
    }

    /// `a`: the command that adds a host, for its name and what `ssh` is given. A
    /// pager in view keeps the keys from a command line, so the picker closes, and
    /// is back once the host is added.
    fn asks_for_a_host(&mut self) -> Vec<Effect> {
        const ADD: &str = "remote add ";
        self.leaves_the_picker();
        self.runtime.pickers.hosts.adding = true;
        let mut prompt = Prompt::shell(PromptKind::Command, ":");
        prompt.buffer = ADD.into();
        if let Some(editor) = prompt.editor.as_mut() {
            editor.set_content(ADD);
        }
        self.state.mode = Mode::Prompting(prompt);
        self.asks_ssh_names()
    }
}

/// [`App::host_state`]'s answer.
struct Stands {
    state: State,
    system: String,
    /// What `ssh` was given for its connection, and the IP address that goes to.
    connection: Option<(String, Option<IpAddr>)>,
    next: Option<Instant>,
}

#[cfg(test)]
mod tests {
    use super::what_stays;

    #[test]
    fn a_disconnect_says_what_stays() {
        for (tabs, lists, want) in [
            (0, 0, ""),
            (1, 0, " Its 1 tab stays and its program runs on there."),
            (2, 0, " Its 2 tabs stay and their programs run on there."),
            (
                1,
                1,
                " Its 1 tab and a file list stay and its program runs on there.",
            ),
            (
                2,
                2,
                " Its 2 tabs and 2 file lists stay and their programs run on there.",
            ),
            (0, 1, " Its file list stays as it is."),
            (0, 2, " Its 2 file lists stay as they are."),
        ] {
            assert_eq!(what_stays(tabs, lists), want, "{tabs} tabs, {lists} lists");
        }
    }
}
