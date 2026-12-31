//! Tabs whose program runs on another host (#2182): `:tab @<host> [command]`,
//! a startup tab with `host`, `^a R` and `^a F` on one, and one a saved
//! session names. Each goes by the tab's own `FarTab` and to its host only,
//! whatever state the tab is in (SPYC-TRAP `remote-never-local`): nothing here
//! falls back to starting a program on this machine.
//!
//! Only the user's own configuration may name a host, and a repository's
//! startup tab may not go to one.

use std::path::Path;

use super::pane_tabs::TabSlot;
use super::session_restore::shell_tab::runs_a_command;
use super::session_restore::unsent::{HAD_ENDED, RUNS_AGAIN};
use super::{App, Effect, Mode, Prompt, PromptKind, TabEntry, TabInfo, state};
use crate::pane::jar::remote::kept::Found;
use crate::pane::jar::remote::{FarTab, Why, held_for_its_prompt};
use crate::pane::tabs::strip_exit_suffix;
use crate::state::sessions::{SavedProgramState, SavedRemote, SavedTab};

mod new_tab;
pub(super) use new_tab::RESUME;

const USAGE: &str = "usage: :tab @<host> [command]";

/// `:tab @<host> [command]`: a tab on that host; with no command, your shell
/// there. `:tab [command]` in a column on a host is one there, in its folder.
pub(super) fn cmd_tab(app: &mut App, args: &str) -> Vec<Effect> {
    if !args.trim().starts_with('@') && app.opens_there(args.trim()) {
        return Vec::new();
    }
    let words = args.trim().strip_prefix('@').map(|rest| {
        rest.split_once(char::is_whitespace)
            .map_or((rest, ""), |(host, command)| (host, command.trim()))
    });
    match words {
        Some((host, command)) if !host.is_empty() => {
            app.open_remote_tab(host, command, None);
        }
        _ => app.state.flash_error(USAGE),
    }
    Vec::new()
}

/// What a remote tab is called until it is named: its program and its host.
fn label_of(command: &str, host: &str) -> String {
    let program = if command.trim().is_empty() {
        "shell".to_string()
    } else {
        TabInfo::new(command, Path::new("")).shown_label()
    };
    format!("{}@{host}", spyc_jar::clean::shown_name(&program))
}

/// A save's `copy_of` for the tab `info`: a remote tab always names a host
/// there, its own unless a copy holds it, so a 3.0 spyc, which reads no
/// `remote`, leaves it unstarted.
pub(super) fn saved_copy_of(info: &TabInfo) -> Option<String> {
    let own = || info.far.as_ref().map(|far| far.host.clone());
    info.copy_of.clone().or_else(own)
}

/// Note `alias` as the way to `host` for whatever reaches it. A test's own way
/// stays.
pub(super) fn note_way(host: &str, alias: &str, compression: bool) {
    let hosts = crate::remote::ssh::hosts();
    #[cfg(test)]
    if hosts.has_way(host) {
        return;
    }
    hosts.note_way(host, crate::remote::Way::system(alias, compression));
}

impl App {
    /// Open a tab running `command` on `host`, in `cwd` there, else in the
    /// home directory there. Whether one opened.
    pub(super) fn open_remote_tab(
        &mut self,
        host: &str,
        command: &str,
        cwd: Option<&Path>,
    ) -> bool {
        if !self.knows_host(host, true) {
            self.no_such_host(host);
            return false;
        }
        let mut info = TabInfo::new(command, Path::new(""));
        info.relabel(&label_of(command, host));
        let far = FarTab::new(&info.id, host, None).in_folder(cwd.unwrap_or(Path::new("")));
        info.far = Some(self.far_tab(far));
        let opened = self.open_far(info, Why::New, TabSlot::Append);
        if opened {
            self.lists_host(host);
        }
        // Before the program runs there: a spyc killed ahead of its next
        // save would leave nothing here that names the tab.
        if opened && self.state.session_id.is_some() {
            self.autosave_now();
        }
        opened
    }

    /// Open a tab on what `host` said it runs, called `name` (`app::remote_hosts`):
    /// taken back while it runs, and never started.
    pub(super) fn open_far_program(&mut self, host: &str, found: &Found, name: &str) {
        if !self.knows_host(host, true) {
            return self.no_such_host(host);
        }
        let jar = &found.jar;
        let mut info = TabInfo::new(&jar.command, Path::new(""));
        if let Some(id) = &found.tab
            && self.runtime.place_of_pane(id).is_none()
        {
            info.id.clone_from(id);
        }
        info.relabel(name);
        let saved = SavedRemote {
            host: host.to_string(),
            instance: jar.instance.clone(),
            socket: jar.socket.clone(),
        };
        let runs = SavedProgramState::Running;
        let far = FarTab::from_saved(&info.id, &saved, Path::new(&jar.cwd), runs);
        info.far = Some(self.far_tab(far));
        if self.open_far(info, Why::Found, TabSlot::Append) {
            self.lists_host(host);
            if self.state.session_id.is_some() {
                self.autosave_now();
            }
        }
    }

    fn far_tab(&self, mut far: FarTab) -> FarTab {
        far.place.clone_from(&self.runtime.jar_place);
        far.project_there = self.project_on(&far.host);
        far.with_tools(self.runtime.mcp.far_tools.clone())
    }

    /// Whether spyc knows `host` ([`Self::alias_of`]): the way there is then
    /// noted for whatever reaches it, and tabs that wait for the host have it
    /// tried at once. One the user disconnected is connected again only when
    /// they have `asked` for it.
    pub(super) fn knows_host(&self, host: &str, asked: bool) -> bool {
        let Some(alias) = self.alias_of(host) else {
            return false;
        };
        let hosts = crate::remote::ssh::hosts();
        if asked {
            hosts.ask_for(host);
        } else {
            hosts.hurry(host);
        }
        let compression = self.state.active_project().config.remote.compresses(host);
        note_way(host, &alias, compression);
        true
    }

    /// The tab `info` describes, its `far` set, on a stand-in while a worker
    /// goes to its host.
    fn open_far(&mut self, mut info: TabInfo, why: Why, slot: TabSlot) -> bool {
        let Some(far) = info.far.clone() else {
            return false;
        };
        info.cwd.clone_from(&far.cwd);
        if self.state.active_project().pane.zoom == state::ZoomTarget::TopList {
            self.state.active_project_mut().pane.zoom = state::ZoomTarget::None;
        }
        self.read_added_hosts();
        let size = self.tab_start_size(info.agent().kind(), info.feeds_strip());
        let pane = match self.start_far_pane(&far, why, &info.command, size) {
            Ok(pane) => pane,
            Err(e) => {
                self.state.flash_error(format!("pane: {e:#}"));
                return false;
            }
        };
        let label = info.shown_label();
        let entry = TabEntry::new(pane, info);
        self.put_in_slot(entry, slot);
        self.state.active_project_mut().focus = state::Focus::Pane;
        if why == Why::New {
            self.state
                .flash_hint(format!("pane: {label} (^W k for list)"));
        }
        true
    }

    /// `^a R` on the active project's tab at `idx` when it is on another
    /// host: its program ends there and starts there again, the tab keeping
    /// its id, its name `label` and its place. Whether the tab is one.
    ///
    /// SPYC-TRAP(remote-never-local): asked before anything of a local tab's
    /// restart, whatever the tab shows.
    pub(super) fn restarts_far(&mut self, idx: usize, label: &str) -> bool {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let Some((was, pane)) = tabs
            .and_then(|t| t.tabs().get(idx))
            .map(|e| (&e.info, &e.pane))
        else {
            return false;
        };
        let Some(far) = &was.far else {
            return false;
        };
        if pane.host.saw_program_end() {
            far.jar_gone();
        }
        let mut info = TabInfo::new(&was.command, Path::new(""));
        info.id.clone_from(&was.id);
        info.claim_owner.clone_from(&was.claim_owner);
        info.relabel(&crate::pane::tabs::strip_exit_suffix(label));
        let host = far.host.clone();
        let shown = spyc_jar::clean::shown_name(&info.shown_label());
        let said = format!("pane: restarted {shown} on {host}");
        info.when_started = vec![(said, true)];
        info.far = Some(far.pass_on());
        // A host no longer in the configuration is said by the start.
        self.knows_host(&host, true);
        self.open_far(info, Why::Again, TabSlot::Replace(idx));
        self.prune_orphaned_pager_streams();
        true
    }

    /// `^a R` on the active tab when it is on another host and shows no
    /// program: asked when one may still run there, which `y` ends, or where
    /// nobody can reach it, beside which `y` starts another. `None` for
    /// a local tab, else whether it was asked; a live tab is left to the usual
    /// confirm.
    pub(super) fn asked_to_restart_far(&mut self) -> Option<bool> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        let far = tabs.active_info().far.as_ref()?;
        let pane = tabs.active();
        // `ssh` would ask for something there, so the tab waits for this key.
        if pane.starting() && crate::remote::ssh::hosts().waits_for_user(&far.host) {
            let host = far.host.clone();
            if !self.knows_host(&host, true) {
                crate::remote::ssh::hosts().ask_for(&host);
            }
            self.state.flash_info(format!("trying {host} again"));
            return Some(true);
        }
        let live = !pane.is_closed() && pane.exit_status().is_none() && !pane.detached();
        if (live && !far.jar().away()) || pane.host.saw_program_end() || !far.jar().may_run() {
            return Some(false);
        }
        let host = &far.host;
        if !matches!(self.state.mode, Mode::Normal) {
            let said = format!(
                "restart: its program may still run on {host}; ^a R again once nothing else is asked"
            );
            self.state.flash_info(said);
            return Some(true);
        }
        let doubt = far.jar().doubt;
        far.asks_about(doubt);
        let label = spyc_jar::clean::shown_name(&self.active_tab_label());
        let question = doubt.map_or_else(
            || {
                format!(
                    "restart '{label}'? Its program may still run on {host}: y ends it there, \
                     then starts it again [y/N] "
                )
            },
            |doubt| doubt.question(&self.active_tab_label(), host),
        );
        self.ask_of_active_tab(Prompt::simple(PromptKind::RestartPane, question));
        Some(true)
    }

    /// Ask before closing the active tab, on another host, when it shows no
    /// program and its own may run on there: whether it asked.
    pub(super) fn asked_to_end_far(&mut self) -> bool {
        let label = spyc_jar::clean::shown_name(&self.active_tab_label());
        let Some(host) = self.away_host() else {
            return false;
        };
        let question = format!(
            "close '{}'? its program may still run on {host}; this ends it there if it can [y/N] ",
            strip_exit_suffix(&label)
        );
        self.ask_of_active_tab(
            Prompt::simple(PromptKind::ClosePane, question).answered_once_drawn(),
        );
        true
    }

    /// The host the active tab's program may run on, the tab showing none.
    fn away_host(&mut self) -> Option<String> {
        let tabs = self.runtime.project_mut().pane_tabs.as_mut()?;
        let index = tabs.active_index();
        let host = tabs.tabs_mut().get_mut(index)?.may_run_unseen_on()?;
        Some(host.to_string())
    }

    /// `bytes` typed into the active tab, which shows no program, go nowhere:
    /// said, and counted where a program of the tab's may still run on its host.
    pub(super) fn typed_into_an_ended_tab(&mut self, bytes: usize) {
        let Some(host) = self.away_host() else {
            self.state.flash_info(self.exited_hint());
            return;
        };
        if let Some(tabs) = self.runtime.project().pane_tabs.as_ref() {
            tabs.active().host.note_lost_input(bytes);
        }
        self.state.flash_info(format!(
            "not sent: this tab has no link to {host}; ^d, then spyc attach, takes it back"
        ));
    }

    /// The question `^a R` asked of the active tab was turned down.
    pub(super) fn far_restart_turned_down(&self) {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        if let Some(far) = tabs.and_then(|t| t.active_info().far.as_ref()) {
            far.asks_about(None);
        }
    }

    /// The starts of the tabs `landed` have come to an end. A question that
    /// stands about the active one, on another host, was asked while its
    /// program was on its way: with none come it goes, never swapped for another
    /// that a key already on its way would answer.
    pub(super) fn far_question_outdated(&mut self, landed: &[String]) {
        let key = match &self.state.mode {
            Mode::Prompting(p) if matches!(p.kind, PromptKind::RestartPane) => "^a R",
            Mode::Prompting(p) if matches!(p.kind, PromptKind::ClosePane) => "^a x",
            _ => return,
        };
        let Some(tabs) = self.runtime.project().pane_tabs.as_ref() else {
            return;
        };
        let (info, pane) = (tabs.active_info(), tabs.active());
        let asked_of = info.far.is_some() && landed.contains(&info.id);
        if !asked_of || pane.jarred() || pane.starting() {
            return;
        }
        self.state.mode = Mode::Normal;
        self.view.needs_full_repaint = true;
        let said = format!("this tab changed before you answered; press {key} again");
        self.state.flash_info(said);
    }

    /// The host the active tab's program runs on, when it is another one.
    pub(super) fn active_far_host(&self) -> Option<&str> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        Some(tabs.active_info().far.as_ref()?.host.as_str())
    }

    /// `^a F` on a tab on another host: another tab there, running the same
    /// command in the directory it started in, unless that sends a prompt again.
    /// Whether the active tab is one.
    pub(super) fn forks_far(&mut self) -> bool {
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let Some(info) = tabs.map(crate::pane::PaneTabs::active_info) else {
            return false;
        };
        let Some(far) = &info.far else {
            return false;
        };
        if info.held() {
            self.state
                .flash_info("fork: this tab hasn't started: press ^a R first");
            return true;
        }
        if crate::agent::behind_a_shell::command_gives_a_prompt(&info.command) {
            self.state.flash_info(
                "fork: another copy would be sent this tab's prompt again; :tab @<host> opens one",
            );
            return true;
        }
        let (host, cwd, command) = (far.host.clone(), far.cwd.clone(), info.command.clone());
        self.open_remote_tab(&host, &command, Some(&cwd));
        true
    }

    /// Put back `tab`, saved as one on another host: taken back while its
    /// program runs there, and started there again once it has gone where `back` is
    /// `Why::Restored`, unless its command gives an agent a prompt it has had. A
    /// `copy` of a session, by the name of
    /// where the first may run, holds the tab, as it does a local one: the
    /// program there is the first's. Whether it opened.
    pub(super) fn restore_far_tab(
        &mut self,
        tab: &SavedTab,
        copy: Option<&str>,
        back: Why,
    ) -> bool {
        use crate::pane::jar::Lost;
        let Some(saved) = &tab.remote else {
            return false;
        };
        let mut info = TabInfo::new(&tab.command, Path::new(""));
        // A copy's has an id of its own, as a local one has: what the first
        // started is kept by its id, and a restart here would go for that.
        if copy.is_none() && !tab.pane_id.is_empty() {
            info.id.clone_from(&tab.pane_id);
        }
        // Held by an earlier copy: a tab of no copy names its own host there
        // ([`saved_copy_of`]).
        let held =
            (tab.copy_of.as_deref()).filter(|by| *by != saved.host && !saved.host.is_empty());
        if let Some(by) = copy.or(held) {
            info.copy_of = Some(by.to_string());
            let far = FarTab::new(&info.id, &saved.host, None).in_folder(&tab.cwd);
            info.far = Some(self.far_tab(far));
            let why = format!(
                "spyc: this tab wasn't started: it is in a copy of a session, whose own tab may\n\
                 still run its program on {}.\n\n^a R starts another there.\n",
                saved.host
            );
            return self.open_far_ended(info, &why, Lost::Unstarted);
        }
        let mut far = FarTab::from_saved(&info.id, saved, &tab.cwd, tab.program_state);
        if !runs_a_command(tab) {
            far = far.runs_no_command();
        }
        let far = self.far_tab(far);
        let nothing_there = !far.jar().may_run() && !far.start_kept();
        info.far = Some(far);
        if !saved.is_whole() {
            return self.open_far_ended(
                info,
                "spyc: this tab ran on another host, and its saved record can't be read, so\n\
                 nothing was started. ^a x closes it.\n",
                Lost::Held,
            );
        }
        if back == Why::TakenOver && tab.program_state == SavedProgramState::Ended {
            let why = "spyc: this tab's program wasn't running when this spyc took the tab\n\
                       over, so it wasn't started again.\n\n^a R starts it again.\n";
            if !tab.says_it_ran() {
                return self.open_far_ended(info, why, Lost::Unstarted);
            }
            let size = self.far_stand_in_size();
            return self.open_far_on(info, crate::pane::jar::ended_unknown(why, size), size);
        }
        let prompted = crate::agent::behind_a_shell::command_gives_a_prompt(&tab.command);
        if prompted && nothing_there {
            info.held_for_its_prompt = true;
            let why = held_for_its_prompt(&tab.command);
            return self.open_far_ended(info, why, Lost::Unstarted);
        }
        let ended = tab.program_state == SavedProgramState::Ended;
        if back == Why::LeftEnded && ended && nothing_there {
            let why = format!("{HAD_ENDED}{RUNS_AGAIN}");
            let size = self.far_stand_in_size();
            return self.open_far_on(info, crate::pane::jar::ended_unknown(&why, size), size);
        }
        let why = if prompted && back != Why::TakenOver {
            Why::OnlyBack
        } else {
            back
        };
        self.knows_host(&saved.host, false);
        self.open_far(info, why, TabSlot::Append)
    }

    /// The tab `info` on another host, ended, `why` on its screen.
    fn open_far_ended(&mut self, info: TabInfo, why: &str, lost: crate::pane::jar::Lost) -> bool {
        let size = self.far_stand_in_size();
        self.open_far_on(info, crate::pane::jar::ended(why, lost, size), size)
    }

    fn far_stand_in_size(&self) -> (u16, u16) {
        self.tab_start_size(crate::state::sessions::AgentKind::Other, false)
    }

    /// The tab `info` on another host, on `stand_in`, of that size.
    fn open_far_on(
        &mut self,
        mut info: TabInfo,
        stand_in: crate::pane::jar::Jarred,
        size: (u16, u16),
    ) -> bool {
        self.read_added_hosts();
        if let Some(far) = &info.far {
            info.cwd.clone_from(&far.cwd);
        }
        match crate::pane::Pane::standing_in(stand_in, false, size, self.make_pane_wake()) {
            Ok(mut pane) => {
                pane.try_harvest_exit_status();
                self.put_in_slot(TabEntry::new(pane, info), TabSlot::Append);
                true
            }
            Err(e) => {
                self.state.flash_error(format!("pane: {e:#}"));
                false
            }
        }
    }

    /// At a quit, tell each remote tab's start that its tab goes, before
    /// anything of it ends: what each may run on its host, by its label. One
    /// whose start still waits for a connection there is left to the next spyc:
    /// its host may never answer.
    pub(super) fn close_far_tabs(&self) -> Vec<(String, String, FarTab)> {
        let hosts = crate::remote::ssh::hosts();
        (self.runtime.every_tab_set())
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter_map(|e| {
                let mut far = e.info.far.as_ref()?.close()?;
                if e.pane.starting() && hosts.connected(&far.host).is_none() {
                    far.leave();
                }
                Some((e.info.id.clone(), e.info.shown_label(), far))
            })
            .collect()
    }

    /// At a handover, start nothing more on another host: what a start sent
    /// already is the next spyc's to ask for, by the mark it left.
    /// Whether that ended a connection a start had just made.
    pub(super) fn leave_far_starts(&self) -> bool {
        let tabs = self.runtime.every_tab_set().flat_map(|(_, t)| t.tabs());
        tabs.filter(|entry| entry.lets_far_go()).count() > 0
    }

    /// The quit's save named each remote program as running, and was made
    /// before any was ended: save again without those of `ended` that have
    /// gone, or `spyc -r` would ask their hosts about programs it ended.
    pub(super) fn save_far_ends(&mut self, ended: &[(String, FarTab)]) {
        let Some(mut manifest) = self.runtime.autosave.at_quit.take() else {
            return;
        };
        let seen: Vec<_> = (self.runtime.every_tab_set())
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|e| e.pane.host.saw_program_end())
            .map(|e| e.info.id.clone())
            .collect();
        let mut changed = false;
        for tab in manifest.projects.iter_mut().flat_map(|p| &mut p.tabs) {
            let far = ended.iter().find(|(id, _)| *id == tab.pane_id);
            if let Some((_, far)) = far
                && far.jar().gone
                && tab.remote.is_some()
            {
                // One this quit told to end is saved so already. One that ended
                // by itself says that it ran, seen here or found gone by its host.
                // One the quit ended with no word of it here names nothing, so
                // that it starts again (#2788).
                let (state, remote) = match tab.program_state {
                    told @ SavedProgramState::ToldToEnd => (told, far.saved()),
                    _ if seen.contains(&tab.pane_id) => far.saved_ended(),
                    ran @ SavedProgramState::Running if !far.jar().ended_from_here => {
                        (ran, far.saved())
                    }
                    _ => (SavedProgramState::Ended, far.saved()),
                };
                (tab.program_state, tab.remote) = (state, Some(remote));
                changed = true;
            }
        }
        if changed && crate::state::sessions::save_session(&manifest).is_ok() {
            self.listed_in_a_save(&manifest);
        }
    }

    /// End what `left` may still run on its hosts, but the programs whose end
    /// came over their own connections: the quit waits for them, and names
    /// one whose host can't say it ended (`see_closes_out`).
    pub(super) fn end_far_tabs(&self, left: Vec<(String, String, FarTab)>) {
        for (id, label, far) in left {
            let ended = (self.runtime.every_tab_set())
                .flat_map(|(_, tabs)| tabs.tabs())
                .any(|e| e.info.id == id && e.pane.host.saw_program_end());
            if ended {
                far.saw_far_end();
            } else {
                let tab = format!("tab {}", spyc_jar::clean::shown_name(&label));
                if far.is_left() {
                    self.closes().never_reached(tab, &far.host);
                } else if self.far_left() {
                    self.closes().leave_far(&tab, &far.host);
                } else {
                    self.closes().end_far(tab, far);
                }
            }
        }
    }
}
