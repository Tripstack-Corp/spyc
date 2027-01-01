//! What runs on a host that no tab here has: the count on its row in `Space h`,
//! and the list `Enter` opens (`ui::remote_programs`).
//!
//! Each connected host in the picker is asked once for each time it opens, on a
//! worker of its own (`remote::programs`), through the connection that is there.
//! A host that says nothing leaves its own row without an answer and no other's,
//! and holds up no key.
//!
//! `Enter` on a program goes to its tab, or opens it in one, which takes back
//! what runs and never starts it. One another spyc on this machine has, or that
//! another session running here has a tab for, its host disconnected there, say,
//! goes the way of `:attach tab`: that spyc is asked for its session, the user first
//! where a terminal has it open. A jar is taken only by its token, so one started from
//! another machine, or by a spyc on the host itself, is listed and not opened.

use std::collections::{HashMap, HashSet};

use super::super::landing::{Landing, spawn_worker};
use super::super::state::ProjectId;
use super::super::{App, Effect, Wake};
use super::shown;
use crate::pane::jar::listed::{Has, Listed};
use crate::pane::jar::remote::kept::{self, Found};
use crate::remote::{Standing, ssh};
use crate::ui::pager::PickerKind;
use crate::ui::remote_hosts::More;
use crate::ui::remote_programs::{Program, Programs};

type Answer = Result<Vec<Found>, String>;

/// What the hosts in the picker said they run.
#[derive(Default)]
pub(in crate::app) struct Heard {
    landed: Landing<(String, Answer, HashSet<String>)>,
    /// The hosts a worker is out for.
    out: HashSet<String>,
    /// The hosts asked since the picker opened, or they were connected.
    asked: HashSet<String>,
    answers: HashMap<String, Answer>,
    /// The jars on each host that another session here had a tab for as that host
    /// answered, by socket there.
    elsewhere: HashMap<String, HashSet<String>>,
}

#[cfg(test)]
impl Heard {
    /// `host` answered `answer`.
    pub(in crate::app) fn hear(&mut self, host: &str, answer: Answer) {
        self.answers.insert(host.to_string(), answer);
    }
}

/// The tabs that have a jar on another host: by host and socket there.
type Holders = HashMap<(String, String), (ProjectId, String)>;

/// What a row says of a program that is another session's.
const ANOTHERS: &str = "open in another spyc";

/// `jar`'s name for a row.
fn name_of(jar: &Listed) -> String {
    let label = crate::pane::tabs::restored_label(&jar.label, &jar.command);
    let label = crate::pane::tabs::shown_label(&label);
    if !label.is_empty() {
        return shown(&label);
    }
    if jar.command.is_empty() {
        return "a program with no name".into();
    }
    shown(&jar.command)
}

/// Why `found`, which no tab here has, can't be opened: in a row's words, and as
/// a sentence's end. `None` when it can be, or may be asked for.
fn shut(found: &Found) -> Option<(&'static str, &'static str)> {
    let jar = &found.jar;
    let away = (
        "open on another machine",
        "is open in a spyc on another machine: detach it there first",
    );
    let terminal = (
        "open in another terminal",
        "is open in another terminal: leave it there first",
    );
    let keyless = (
        "started from elsewhere",
        "was started from another machine, or on its host, so this spyc has no key to it",
    );
    if jar.silent {
        return Some(("gives no answer", "gives no answer there"));
    }
    if jar.ended {
        return Some(("has ended", "has ended"));
    }
    match jar.has() {
        Has::Elsewhere => Some(away),
        Has::Unnamed => Some(terminal),
        Has::This => Some(("closing here", "is one this spyc is letting go")),
        Has::Nobody | Has::Another(_) => (!found.token).then_some(keyless),
    }
}

impl App {
    /// Forget what the hosts said, as the picker opens: each is asked again.
    pub(super) fn asks_hosts_anew(&mut self) {
        let heard = &mut self.runtime.pickers.hosts.programs;
        heard.asked.clear();
        heard.answers.clear();
    }

    /// With the picker in view or under its help, ask each connected host that hasn't been, and
    /// take what has landed.
    pub(in crate::app) fn settle_remote_programs(&mut self) {
        let heard = &mut self.runtime.pickers.hosts.programs;
        for (host, answer, elsewhere) in heard.landed.drain() {
            heard.out.remove(&host);
            heard.elsewhere.insert(host.clone(), elsewhere);
            heard.answers.insert(host, answer);
        }
        if !self.is_open_under(|view| view.picker == Some(PickerKind::Hosts)) {
            return;
        }
        for host in self.known_hosts() {
            match ssh::hosts().standing(&host) {
                Some(Standing::Connected { .. }) => self.asks_what_runs(&host),
                // Its next connection is asked anew.
                Some(_) => {
                    let heard = &mut self.runtime.pickers.hosts.programs;
                    heard.asked.remove(&host);
                    heard.answers.remove(&host);
                }
                None => {}
            }
        }
    }

    fn asks_what_runs(&mut self, host: &str) {
        let heard = &mut self.runtime.pickers.hosts.programs;
        if heard.asked.contains(host) || !heard.out.insert(host.to_string()) {
            return;
        }
        heard.asked.insert(host.to_string());
        let cooking = self.runtime.cooking.start();
        let sender = (heard.landed).sender(self.runtime.pane_wake_tx.clone(), Wake::Remote);
        let place = self.runtime.jar_place.clone();
        let others = self.other_sessions();
        let (name, stopped) = (host.to_string(), host.to_string());
        spawn_worker(
            sender,
            crate::state::on_this_root(move || {
                let _cooking = cooking;
                let answer = match ssh::hosts().connected(&name) {
                    Some((link, at)) => {
                        crate::remote::programs::on_host(&link, &at).and_then(|jars| {
                            kept::found(place, &name, jars).map_err(|e| format!("{e:#}"))
                        })
                    }
                    None => Err("its connection has gone".into()),
                };
                let elsewhere = others.far_jars_on(&name);
                (name, answer, elsewhere)
            }),
            move |why| (stopped, Err(why), HashSet::new()),
        );
    }

    /// The tab each jar on another host is in, in every project.
    fn holders(&self) -> Holders {
        let tabs = self.runtime.every_tab_set();
        tabs.flat_map(|(project, tabs)| tabs.tabs().iter().map(move |tab| (project, tab)))
            .filter_map(|(project, tab)| {
                let far = tab.info.far.as_ref()?;
                let jar = far.jar();
                let at = (far.host.clone(), jar.socket.clone());
                jar.may_run().then(|| (at, (project, tab.info.id.clone())))
            })
            .collect()
    }

    /// What `host`'s row says runs there beside the tabs here.
    pub(super) fn more_on(&self, host: &str) -> More {
        let heard = &self.runtime.pickers.hosts.programs;
        let Some(answer) = heard.answers.get(host) else {
            return if heard.out.contains(host) {
                More::Asking
            } else {
                More::Unasked
            };
        };
        let Ok(found) = answer else {
            return More::Unknown;
        };
        let holders = self.holders();
        let more = found.iter().filter(|found| {
            let at = (host.to_string(), found.jar.socket.clone());
            !found.jar.ended && !holders.contains_key(&at)
        });
        More::Runs(more.count())
    }

    /// The list of what runs on `host`.
    pub(super) fn programs_on(&self, host: &str) -> Programs {
        let heard = &self.runtime.pickers.hosts.programs;
        let said = |said: String| Programs::new(host.to_string(), Vec::new(), said);
        let found = match heard.answers.get(host) {
            Some(Ok(found)) => found,
            Some(Err(why)) => {
                let why = spyc_jar::clean::shown(why, spyc_jar::client::SHOWN_AT_MOST);
                return said(format!("{} can't tell what runs there: {why}", shown(host)));
            }
            None if heard.out.contains(host) => {
                return said(format!("asking {} what runs there", shown(host)));
            }
            None => return said(format!("{} isn't connected", shown(host))),
        };
        let (holders, elsewhere) = (self.holders(), heard.elsewhere.get(host));
        let rows = found.iter().map(|found| {
            let jar = &found.jar;
            let tab = holders.get(&(host.to_string(), jar.socket.clone()));
            let has = match tab {
                Some((project, _)) if *project == self.state.active => "in a tab here".into(),
                Some((project, _)) => {
                    let mut open = self.state.open_projects();
                    let name = open.find(|p| p.id == *project).map(|p| shown(&p.label()));
                    format!("in a tab in {}", name.unwrap_or_default())
                }
                None => match (shut(found), jar.has()) {
                    (Some((why, _)), _) => why.into(),
                    (None, Has::Another(_)) => ANOTHERS.into(),
                    _ if elsewhere.is_some_and(|jars| jars.contains(&jar.socket)) => {
                        ANOTHERS.into()
                    }
                    _ => "no tab has it".into(),
                },
            };
            Program {
                socket: jar.socket.clone(),
                name: name_of(jar),
                project: shown(&jar.project),
                cwd: spyc_jar::clean::shown_path(&jar.cwd, spyc_jar::clean::NAME_AT_MOST),
                opens: tab.is_some() || shut(found).is_none(),
                has,
            }
        });
        let rows: Vec<Program> = rows.collect();
        let none = format!("nothing of spyc's runs on {}", shown(host));
        Programs::new(host.to_string(), rows, none)
    }

    /// `Enter` on the program whose jar is at `socket` on `host`.
    pub(super) fn opens_program(&mut self, host: &str, socket: &str) -> Vec<Effect> {
        let at = (host.to_string(), socket.to_string());
        if let Some((project, tab)) = self
            .holders()
            .get(&at)
            .and_then(|(_, id)| self.runtime.place_of_pane(id))
        {
            self.leaves_the_picker();
            self.go_to_agent(project, tab);
            return Vec::new();
        }
        let answers = &self.runtime.pickers.hosts.programs.answers;
        let Some(found) = (answers.get(host))
            .and_then(|answer| answer.as_ref().ok())
            .and_then(|found| found.iter().find(|found| found.jar.socket == socket))
            .cloned()
        else {
            return Vec::new();
        };
        let name = name_of(&found.jar);
        if let Some((_, why)) = shut(&found) {
            self.state.flash_info(format!("{name} {why}"));
            return Vec::new();
        }
        // Another session's, whether or not its connection is up at this moment.
        if let Some(session) = self.other_sessions().with_far_jar(host, socket) {
            self.leaves_the_picker();
            self.attach_tab(&session);
        } else if let Has::Another(pid) = found.jar.has() {
            let pid = pid.map_or_else(String::new, |pid| format!(" (pid {pid})"));
            self.state.flash_info(format!(
                "{name} is open in another spyc{pid}; leave that one first"
            ));
        } else {
            self.leaves_the_picker();
            self.open_far_program(host, &found, &name);
        }
        Vec::new()
    }

    pub(super) fn leaves_the_picker(&mut self) {
        self.clear_pager();
        self.view.needs_full_repaint = true;
    }

    /// From what runs on `host` back to the hosts, it highlighted.
    pub(super) fn back_to_hosts(&mut self, host: &str) {
        self.show_remote_hosts();
        self.highlight_host(host);
    }
}
