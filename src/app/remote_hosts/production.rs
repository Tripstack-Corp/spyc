//! Production hosts: the ones the user marked, so that nobody ends something
//! there by habit. A host has its mark by its name, wherever a tab on it is:
//! the user's own `[remote.hosts.NAME] production = true`, or for a host added
//! in spyc `P` in `Space h` and `:remote production` (`state::remote_hosts`).
//! A repository's file can do neither (`config::remote`).
//!
//! The mark shows and asks, and does nothing else. The draw pass goes by what
//! was last read of spyc's own file, never the file.

use super::{App, is_cut, kept, shown};
use crate::app::mouse::tab_hit::{TabCell, tab_layout};
use crate::app::{Mode, Prompt, PromptKind};
use crate::pane::{PaneTabs, TabEntry};

impl App {
    /// Whether the user marked `host`. A project's own files may each name it: one
    /// that marks it is enough, so that a tab asks wherever the user goes.
    pub(in crate::app) fn is_production(&self, host: &str) -> bool {
        let hosts = &self.runtime.pickers.hosts;
        let added = hosts.added.get(host);
        self.is_marked_by_a_file(host)
            || added.is_some_and(|added| added.production)
            || hosts.still_marked.contains(host)
    }

    /// Do `read`, which reads anew what names the hosts. A production host that has a
    /// tab open and that nothing names after it, renamed in the user's file or
    /// forgotten by another spyc, keeps its mark: the tab is on it still.
    pub(in crate::app) fn keeps_marks(&mut self, read: impl FnOnce(&mut Self)) {
        let tabs = self.runtime.every_tab_set();
        let far = tabs.flat_map(|(_, tabs)| tabs.tabs());
        let far = far.filter_map(|tab| Some(&tab.info.far.as_ref()?.host));
        let marked: Vec<String> = far.filter(|h| self.is_production(h)).cloned().collect();
        read(self);
        let is_named = |host: &String| {
            let mut projects = self.state.open_projects();
            projects.any(|p| p.config.remote.hosts.contains_key(host))
                || self.runtime.pickers.hosts.added.contains_key(host)
        };
        let still = marked.into_iter().filter(|h| !is_named(h)).collect();
        self.runtime.pickers.hosts.still_marked = still;
    }

    /// Whether the user's own configuration, as an open project has it, marks `host`.
    fn is_marked_by_a_file(&self, host: &str) -> bool {
        let mut projects = self.state.open_projects();
        projects.any(|p| p.config.remote.production.contains(host))
    }

    pub(in crate::app) fn is_on_production(&self, tab: &TabEntry) -> bool {
        let far = tab.info.far.as_ref();
        far.is_some_and(|far| self.is_production(&far.host))
    }

    /// The production host the active tab is on, as it is shown.
    pub(in crate::app) fn active_production_host(&self) -> Option<String> {
        let host = self.active_far_host()?;
        self.is_production(host).then(|| shown(host))
    }

    /// `tabs` fitted into a bar `width` wide, those on a production host with
    /// room for their mark.
    pub(in crate::app) fn tab_cells(
        &self,
        tabs: &PaneTabs,
        is_scrolling: bool,
        width: u16,
    ) -> Vec<TabCell> {
        tab_layout(tabs, is_scrolling, width, |tab| self.is_on_production(tab))
    }

    /// Add `name` to spyc's own file, with the mark that a tab still open on it has
    /// kept.
    pub(super) fn keeps(&self, name: &str, alias: &str) -> anyhow::Result<()> {
        kept::add(name, alias)?;
        if self.runtime.pickers.hosts.still_marked.contains(name) {
            kept::mark(name, true)?;
        }
        Ok(())
    }

    /// Read spyc's own file again: another spyc may have marked a host. One that
    /// can't be read clears no mark.
    pub(in crate::app) fn read_added_hosts(&mut self) {
        self.keeps_marks(|app| kept::reload(&mut app.runtime.pickers.hosts.added));
    }

    /// Ask `prompt` about the active tab, by the name of the production host it is
    /// on.
    pub(in crate::app) fn ask_of_active_tab(&mut self, prompt: Prompt) {
        let prompt = self.naming_production(prompt);
        let tabs = self.runtime.project().pane_tabs.as_ref();
        let id = tabs.map(|tabs| tabs.active_info().id.clone());
        self.state.ask_of_tab(prompt, id);
    }

    /// `question`, about the active tab, by the name of the production host it is
    /// on.
    fn naming_production(&mut self, mut question: Prompt) -> Prompt {
        self.read_added_hosts();
        let ends = matches!(
            question.kind,
            PromptKind::ClosePane | PromptKind::RestartPane
        );
        if ends && let Some(host) = self.active_production_host() {
            question.prefix = format!("production host {host}: {}", question.prefix);
        }
        question
    }

    /// Ask before `verb` (`kind`'s) is done to the active tab, on a production
    /// host, where nothing else asked: whether it asked.
    pub(in crate::app) fn asked_as_production(&mut self, kind: PromptKind, verb: &str) -> bool {
        self.read_added_hosts();
        let Some(host) = self.active_production_host() else {
            return false;
        };
        if !matches!(self.state.mode, Mode::Normal) {
            let said = format!("{host} is a production host: answer what is asked first");
            self.state.flash_info(said);
            return true;
        }
        let label = crate::pane::tabs::strip_exit_suffix(&self.active_tab_label());
        let label = spyc_jar::clean::shown_name(&label);
        self.ask_of_active_tab(Prompt::simple(
            kind,
            format!("{verb} tab '{label}'? [y/N] "),
        ));
        true
    }

    /// The tabs a quit would end on production hosts, for its question to name.
    pub(in crate::app) fn production_everywhere(&self) -> Option<String> {
        self.production_among(self.runtime.every_tab_set().map(|(_, tabs)| tabs))
    }

    /// The same of the project in view.
    pub(in crate::app) fn production_in_view(&self) -> Option<String> {
        self.production_among(self.runtime.project().pane_tabs.iter())
    }

    fn production_among<'a>(&self, sets: impl Iterator<Item = &'a PaneTabs>) -> Option<String> {
        let mut hosts = std::collections::BTreeSet::new();
        for tab in sets.flat_map(PaneTabs::tabs) {
            if let Some(far) = &tab.info.far
                && (is_cut(tab) || (far.jar().may_run() && !tab.pane.host.saw_program_end()))
                && self.is_production(&far.host)
            {
                hosts.insert(shown(&far.host));
            }
        }
        let s = if hosts.len() == 1 { "" } else { "s" };
        let names: Vec<String> = hosts.into_iter().collect();
        (!names.is_empty())
            .then(|| format!("ends programs on production host{s} {}", names.join(", ")))
    }

    /// `P`, and `:remote production <host> [off]`: mark a host added in spyc, or
    /// clear its mark; with no `on`, the other of the two.
    pub(super) fn marks_production(&mut self, name: &str, on: Option<bool>) {
        let said = shown(name);
        self.read_added_hosts();
        let on = on.unwrap_or_else(|| !self.is_production(name));
        let named = &self.state.active_project().config.remote.hosts;
        let kept_here = self.runtime.pickers.hosts.added.contains_key(name);
        // A mark kept in spyc's own file can be cleared whoever names the host now.
        if self.is_marked_by_a_file(name) || (named.contains_key(name) && (on || !kept_here)) {
            self.state.flash_error(format!(
                "remote: your own configuration names {said}: production = {on} under \
                 [remote.hosts.{said}] there says it"
            ));
            return;
        }
        match kept::mark(name, on) {
            Ok(true) if on => {
                let done = format!("remote: {said} is a production host");
                self.state.flash_info(done);
            }
            Ok(true) => {
                let done = format!("remote: {said} is no longer a production host");
                self.state.flash_info(done);
            }
            Ok(false) => self.no_such_host(name),
            Err(e) => self.state.flash_error(format!("remote: {e:#}")),
        }
        self.read_added_hosts();
        self.redraw_hosts();
    }
}
