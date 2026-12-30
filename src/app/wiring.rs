//! The App half of agent wiring (#619): an agent's status hooks and its `spyc`
//! MCP entry live in that agent's own user configuration (`src/wiring/`), set
//! up once. This asks the one `[Y/n]` per agent, runs installs and removals on
//! a worker, serves `:hooks`, makes the startup pass, and says what
//! `:why-status` knows. What an agent that starts is looked up in is
//! `wiring/look.rs`'s, and what is said of an agent that ran as it was wired
//! is `wiring/restart.rs`'s.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use super::landing::{Landing, spawn_worker};
use super::message::Wake;
use super::{App, Mode, Prompt, PromptKind};
use crate::state::sessions::AgentKind;
use crate::state::wiring_consent;
use crate::threads;
use crate::wiring::{self, Env, Status};

#[cfg(test)]
mod consent_tests;
mod look;
mod restart;
#[cfg(test)]
mod restart_tests;

/// What a worker does to one agent's wiring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum WiringOp {
    /// Install it; then restart the claude tab whose id is `restart`
    /// (`:hooks on!`). An id, not an index: tabs can close or move while the
    /// install runs.
    Install {
        restart: Option<String>,
    },
    Remove,
}

/// A worker's result, landed on `runtime.wiring`.
pub(super) struct WiringOutcome {
    kind: AgentKind,
    op: WiringOp,
    before: Option<Status>,
    /// What there is now, or why nothing was done.
    after: Result<Status, String>,
}

/// How long spyc, leaving, waits for the codex homes being wired before it
/// says so, and in all: a few small files, each synced.
const HOMES_SAID_AFTER: Duration = Duration::from_secs(1);
const HOMES_WAIT: Duration = Duration::from_secs(10);

/// Held while a codex home is wired, so that two tabs' workers don't write one
/// home's files at once.
static CODEX_HOMES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Hold up the wiring of every codex home until what this gives drops.
#[cfg(test)]
pub(super) fn none_wired() -> std::sync::MutexGuard<'static, ()> {
    CODEX_HOMES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why nothing can be wired without a home.
fn no_home() -> String {
    "no $HOME, so nothing to wire".to_string()
}

/// What wiring agents leaves for the loop.
#[derive(Default)]
pub(super) struct WiringWork {
    /// Where a worker ([`App::start_wiring`]) lands its outcome before waking
    /// the loop with `Wake::Wiring`; `apply_wiring_outcomes` drains it every
    /// pre-recv scan.
    results: Landing<WiringOutcome>,
    /// Where a worker lands what it read of an agent that started
    /// (`wiring/look.rs`).
    looks: Landing<look::Seen>,
    /// Where a codex home's worker ([`App::wire_codex_home`]) lands what it
    /// changed; none for a home that was wired already.
    homes: Landing<Option<WiringOutcome>>,
    /// How often the user has answered for an agent: what was read before the
    /// last answer is read again.
    answers: u64,
    /// The agents that started while something was being asked, oldest first,
    /// each to be offered once nothing is.
    to_offer: Vec<AgentKind>,
    /// The tabs that ran an agent as it was wired, each to be told of once it
    /// is in front.
    to_tell: Vec<restart::ToTell>,
}

/// Whether `kind`'s status hooks are in place for an agent starting now: in
/// its user configuration, once the user wired it.
pub(super) fn hooks_present(kind: AgentKind) -> bool {
    wiring_consent::opted_in(kind)
        && Env::current()
            .and_then(|env| wiring::status(kind, &env))
            .is_some_and(|st| st.hooks.in_place())
}

/// The facts for an agent wired in user scope.
fn user_scope_facts(info: &crate::pane::TabInfo, kind: AgentKind) -> Vec<String> {
    let st = Env::current().and_then(|env| wiring::status(kind, &env));
    let mut facts = vec![match st {
        Some(st) if st.hooks.in_place() => format!(
            "reporter installed in {}",
            crate::paths::display_tilde(&st.hooks_file)
        ),
        Some(st) => format!(
            "MISSING from {} (`:hooks on {}`)",
            crate::paths::display_tilde(&st.hooks_file),
            wiring::name(kind)
        ),
        None => "MISSING: no user configuration to read".to_string(),
    }];
    let live = info.agent().status_hooks().is_some_and(|s| s.live_reload);
    facts.push(
        if live {
            "live reload supported"
        } else if info.status_hooks_restart_needed {
            "restart needed (changed after launch)"
        } else if info.status_hooks_at_spawn {
            "present at launch"
        } else {
            "not present at launch"
        }
        .to_string(),
    );
    if kind == AgentKind::Codex {
        facts.push("execution/trust unverified: review /hooks".to_string());
    } else {
        facts.push("hook execution unverified".to_string());
    }
    facts
}

/// Report installation facts without treating config presence or an agent's
/// self-report as proof that a lifecycle hook was trusted and executed.
pub(super) fn status_hooks_facts(info: &crate::pane::TabInfo) -> Option<Vec<String>> {
    let kind = info.agent().kind();
    info.agent().status_hooks()?;
    let name = wiring::name(kind);
    Some(match wiring_consent::answer(kind) {
        Some(true) => user_scope_facts(info, kind),
        Some(false) => vec![format!("off: {name} isn't wired (`:hooks on {name}`)")],
        None => vec![format!(
            "not set up: spyc asks when {name} starts (`:hooks on {name}`)"
        )],
    })
}

/// [`App::wire_at_startup`]'s work: bring each agent in `wired` up to date.
fn startup_pass(wired: &[AgentKind], env: &Env) {
    for kind in wired {
        let _ = wiring::install(*kind, env);
    }
}

/// One line per agent for `:hooks`.
fn summary() -> String {
    let each: Vec<String> = wiring::KINDS
        .into_iter()
        .map(|kind| {
            let state = match wiring_consent::answer(kind) {
                Some(true) => "on",
                Some(false) => "off",
                None => "not asked",
            };
            format!("{}: {state}", wiring::name(kind))
        })
        .collect();
    format!("{} — `:hooks on|off|ask [agent]`", each.join(" · "))
}

impl App {
    /// After an agent starts in a tab: ask, once per agent, whether to wire it.
    /// A prompt that is up keeps its place, and the offer waits for it to
    /// close ([`Self::offer_waiting_wiring`]).
    pub(super) fn offer_wiring(&mut self, kind: AgentKind) {
        if self.may_offer(kind) {
            self.look_at_wiring(kind, None);
        }
    }

    /// Whether `kind` may be asked about now. With a prompt up it waits for
    /// that to close.
    fn may_offer(&mut self, kind: AgentKind) -> bool {
        if !matches!(self.state.mode, Mode::Normal) {
            let waiting = &mut self.runtime.wiring.to_offer;
            if !waiting.contains(&kind) {
                waiting.push(kind);
            }
            return false;
        }
        self.view.mcp_running && wiring::KINDS.contains(&kind)
    }

    /// Ask whether to wire `kind`, for which no answer is kept. Whether it asks.
    fn ask_to_wire(&mut self, kind: AgentKind) -> bool {
        if !self.may_offer(kind) {
            return false;
        }
        let Some(env) = Env::current() else {
            return false;
        };
        let name = wiring::name(kind);
        let file =
            wiring::hooks_file(kind, &env).map_or_default(|f| crate::paths::display_tilde(&f));
        let restart = if kind == AgentKind::Codex {
            " Restart codex afterwards, and approve the hooks in /hooks."
        } else {
            ""
        };
        let question = Prompt::simple(
            PromptKind::HookConsent { agent: kind },
            format!(
                "Show {name}'s live status on its tab, and give it spyc's tools? spyc adds its hooks to {file} and its MCP entry to {name}'s own settings, once, for every project.{restart}"
            ),
        );
        // The agent has the keys, and what is typed for it may begin with a `y`.
        self.state.mode = Mode::Prompting(question.answered_once_drawn());
        true
    }

    /// Make the next offer to wire an agent that waited, or else say what waits
    /// to be said of the tab in front, when nothing else is being asked. Whether
    /// it did either.
    pub(super) fn offer_waiting_wiring(&mut self) -> bool {
        while matches!(self.state.mode, Mode::Normal) {
            if self.runtime.wiring.to_offer.is_empty() {
                return self.tell_of_restart();
            }
            let kind = self.runtime.wiring.to_offer.remove(0);
            self.offer_wiring(kind);
            if !matches!(self.state.mode, Mode::Normal) {
                return true;
            }
        }
        false
    }

    /// Install or remove `kind`'s wiring on a worker: claude's MCP entry goes
    /// through its CLI, which can take a second. Without a loop to wake (the
    /// test harness), it runs in place.
    pub(super) fn start_wiring(&self, kind: AgentKind, op: WiringOp) {
        // A test pins its wiring env to its own thread, where the work must run.
        let wake = self.runtime.pane_wake_tx.clone().filter(|_| !cfg!(test));
        let in_place = wake.is_none();
        let results = self.runtime.wiring.results.sender(wake, Wake::Wiring);
        let asked = op.clone();
        let work = move || {
            let env = Env::for_spyc();
            let before = env.as_ref().and_then(|env| wiring::status(kind, env));
            let after = env.as_ref().and_then(|env| match op {
                WiringOp::Install { .. } => wiring::install(kind, env),
                WiringOp::Remove => wiring::remove(kind, env),
            });
            WiringOutcome {
                kind,
                op,
                before,
                after: after.ok_or_else(no_home),
            }
        };
        if in_place {
            let _ = results.send(work());
        } else {
            spawn_worker(results, work, move |why| WiringOutcome {
                kind,
                op: asked,
                before: None,
                after: Err(why),
            });
        }
    }

    /// Report what wiring workers did, and flag the tabs that must restart to
    /// load hooks they read only at startup. Returns whether anything landed.
    pub(super) fn apply_wiring_outcomes(&mut self) -> bool {
        let looked = self.apply_wiring_looks();
        let mut landed = self.runtime.wiring.results.drain();
        landed.extend(self.runtime.wiring.homes.drain().into_iter().flatten());
        let any = looked || !landed.is_empty();
        for outcome in landed {
            self.apply_wiring_outcome(outcome);
        }
        any
    }

    fn apply_wiring_outcome(&mut self, outcome: WiringOutcome) {
        let name = wiring::name(outcome.kind);
        let after = match outcome.after {
            Ok(after) => after,
            Err(why) => {
                self.state.flash_error(format!("{name}: {why}"));
                return;
            }
        };
        let installing = outcome.op != WiringOp::Remove;
        let mut text = format!(
            "{name} {}: hooks {}; MCP {}",
            if installing { "wired" } else { "unwired" },
            wiring::describe(&after.hooks, &after.hooks_file, installing),
            wiring::describe(&after.mcp, &after.mcp_file, installing),
        );
        if let Some((part, file)) = &after.statusline {
            let _ = write!(
                text,
                "; statusLine {}",
                wiring::describe(part, file, installing)
            );
        }
        let live = crate::agent::profile_for(outcome.kind)
            .status_hooks()
            .is_some_and(|support| support.live_reload);
        let wrote_hooks = outcome
            .before
            .as_ref()
            .is_none_or(|before| before.hooks != wiring::Part::Current)
            && after.hooks == wiring::Part::Current;
        let wrote_sl = after
            .statusline
            .as_ref()
            .is_some_and(|(part, _)| *part == wiring::Part::Current)
            && outcome.before.as_ref().is_none_or(|before| {
                before
                    .statusline
                    .as_ref()
                    .is_none_or(|(part, _)| *part != wiring::Part::Current)
            });
        let finds = restart::Finds {
            tools: installing
                && after.mcp == wiring::Part::Current
                && (outcome.before.as_ref()).is_none_or(|b| b.mcp != wiring::Part::Current),
            hooks: installing && (wrote_hooks || wrote_sl) && !live,
        };
        let in_a_shell = if finds.tools || finds.hooks {
            let but = match &outcome.op {
                WiringOp::Install { restart } => restart.as_deref(),
                WiringOp::Remove => None,
            };
            self.restarts_to_tell(outcome.kind, finds, &after, but)
        } else {
            false
        };
        if finds.hooks {
            self.flag_wiring_restart(outcome.kind);
            let _ = write!(text, " — restart {name} to load them");
        } else if in_a_shell {
            let _ = write!(text, " — restart {name} to find spyc's tools");
        }
        if !installing {
            let waiting = &mut self.runtime.wiring.to_tell;
            waiting.retain(|w| w.agent != outcome.kind);
        }
        for note in &after.notes {
            let _ = write!(text, "; {note}");
        }
        let failed = [&after.hooks, &after.mcp]
            .into_iter()
            .chain(after.statusline.as_ref().map(|(p, _)| p))
            .any(|part| matches!(part, wiring::Part::Refused(_)));
        if failed {
            self.state.flash_error(text);
        } else {
            self.state.flash_info(text);
        }
        // The tab restarts in its own project, which need not be the one in
        // view by the time the install lands.
        if let WiringOp::Install {
            restart: Some(tab_id),
        } = outcome.op
            && let Some(project) = self.runtime.project_of_pane(&tab_id)
        {
            self.land_in(project, |app| app.restart_claude_tab(&tab_id));
        }
    }

    /// Mark `kind`'s tabs, in every project, as needing a restart: they read
    /// their hooks at startup, before this change.
    fn flag_wiring_restart(&mut self, kind: AgentKind) {
        let entries = self
            .runtime
            .every_tab_set_mut()
            .flat_map(|(_, tabs)| tabs.tabs_mut().iter_mut());
        for entry in entries {
            if entry.info.agent().kind() == kind {
                entry.info.status_hooks_restart_needed = true;
            }
        }
    }

    /// Record the user's answer for `kind`.
    fn keep_answer(&mut self, kind: AgentKind, answer: Option<bool>) {
        wiring_consent::set(kind, answer);
        self.runtime.wiring.answers += 1;
    }

    /// Record the user's answer for `kind` and act on it.
    fn set_wiring(&mut self, kind: AgentKind, answer: Option<bool>, restart: Option<String>) {
        self.keep_answer(kind, answer);
        let name = wiring::name(kind);
        match answer {
            Some(true) => {
                self.state.flash_info(format!("wiring {name}…"));
                self.start_wiring(kind, WiringOp::Install { restart });
            }
            Some(false) => {
                self.state.flash_info(format!("unwiring {name}…"));
                self.start_wiring(kind, WiringOp::Remove);
            }
            None => self
                .state
                .flash_info(format!("spyc asks again when {name} starts")),
        }
    }

    /// `[Y/n]` answered for `kind`: `y` wires it, `n` remembers the decline.
    pub(super) fn answer_wiring(&mut self, kind: AgentKind, yes: bool) {
        let name = wiring::name(kind);
        if yes {
            self.set_wiring(kind, Some(true), None);
        } else {
            self.keep_answer(kind, Some(false));
            self.state.flash_info(format!(
                "{name} not wired (`:hooks on {name}` to change that)"
            ));
        }
    }

    /// `:hooks [on|on!|off|ask] [agent]`. Without an agent, the active tab's.
    pub(super) fn hooks_command(&mut self, args: &str) {
        let mut words = args.split_whitespace();
        let verb = words.next().unwrap_or("status");
        if verb == "status" {
            self.state.flash_info(summary());
            return;
        }
        let active = self.runtime.project().pane_tabs.as_ref().map(|t| {
            let info = t.active_info();
            (info.id.clone(), info.agent().kind())
        });
        let kind = match words.next() {
            Some(name) => wiring::named(name),
            None => active
                .as_ref()
                .map(|(_, kind)| *kind)
                .filter(|kind| wiring::KINDS.contains(kind)),
        };
        let Some(kind) = kind else {
            self.state
                .flash_error("name an agent: `:hooks on|off|ask claude|codex|agy`");
            return;
        };
        match verb {
            "on" | "enable" | "yes" | "y" => self.set_wiring(kind, Some(true), None),
            "on!" | "enable!" => {
                let restart = active
                    .filter(|(_, active)| *active == AgentKind::Claude && kind == AgentKind::Claude)
                    .map(|(id, _)| id);
                self.set_wiring(kind, Some(true), restart);
            }
            "off" | "disable" | "no" | "n" => self.set_wiring(kind, Some(false), None),
            "ask" => self.set_wiring(kind, None, None),
            other => {
                let got = crate::shell::assignments::without_values(other);
                self.state.flash_error(format!(
                    "usage: :hooks [on|on!|off|ask] [claude|codex|agy]  (got `{got}`)"
                ));
            }
        }
    }

    /// At startup, on a worker: bring each wired agent's user configuration up
    /// to date with this spyc.
    pub(super) fn wire_at_startup(&mut self) {
        let wired: Vec<AgentKind> = wiring::KINDS
            .into_iter()
            .filter(|kind| wiring_consent::opted_in(*kind))
            .collect();
        let thread = threads::refusable(std::thread::Builder::new());
        let started = thread.spawn(move || {
            if let Some(env) = Env::for_spyc() {
                startup_pass(&wired, &env);
            }
        });
        if let Err(e) = started {
            self.state
                .flash_error(format!("agents' hooks: {}", threads::refused(&e)));
        }
    }

    /// A codex tab's `CODEX_HOME`, learned once its shell has run: codex reads
    /// its hooks there, so a wired codex gets them in that home too. On a
    /// worker, as the files are synced (#2552). The codex that runs there has
    /// read its hooks already: its restart is asked for from the outcome, which
    /// lands once the files are there.
    pub(super) fn wire_codex_home(&self, home: &Path) {
        let results = (self.runtime.wiring.homes).sender_awaited(self.loop_waker(Wake::Wiring));
        let home = home.to_path_buf();
        let work = move || codex_home_wired(&home);
        let work = crate::state::on_this_root(wiring::on_this_env(work));
        spawn_worker(results, work, |why| {
            Some(WiringOutcome {
                kind: AgentKind::Codex,
                op: WiringOp::Install { restart: None },
                before: None,
                after: Err(why),
            })
        });
    }

    /// spyc leaves (`leaving`, as the event log names it): wait for the codex
    /// homes being wired. A tab that `spyc -r` brings back has its home by its
    /// save, so nothing would wire that home again. A disk that doesn't answer
    /// in [`HOMES_WAIT`] is left to it, and the user told.
    pub(super) fn finish_codex_homes(&mut self, leaving: &str) {
        let start = Instant::now();
        let mut said = false;
        while self.runtime.wiring.homes.awaited() > 0 {
            let until = if said { HOMES_WAIT } else { HOMES_SAID_AFTER };
            let left = until.saturating_sub(start.elapsed());
            if self.runtime.wiring.homes.wait(left) {
                for outcome in self.runtime.wiring.homes.drain().into_iter().flatten() {
                    self.apply_wiring_outcome(outcome);
                }
            } else if said {
                let why = "codex's hooks weren't written in time: a new codex tab has them written";
                crate::stderr_capture::say(format_args!("spyc: {why}"));
                self.state.note_event(&format!("{leaving}: {why}"));
                return;
            } else {
                said = true;
                self.say_it_waits(leaving, "codex's hooks to be written");
            }
        }
    }
}

/// Wire the codex home `home`, if the user wired codex: what changed there.
fn codex_home_wired(home: &Path) -> Option<WiringOutcome> {
    let _one_at_a_time = CODEX_HOMES.lock().unwrap_or_else(PoisonError::into_inner);
    if !wiring_consent::opted_in(AgentKind::Codex) {
        return None;
    }
    let mut env = Env::for_spyc()?;
    if env.codex_home == home {
        return None;
    }
    env.codex_home = home.to_path_buf();
    let before = wiring::status(AgentKind::Codex, &env);
    let after = wiring::install(AgentKind::Codex, &env);
    (before != after).then(|| WiringOutcome {
        kind: AgentKind::Codex,
        op: WiringOp::Install { restart: None },
        before,
        after: after.ok_or_else(no_home),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;

    fn env(root: &Path) -> Env {
        Env {
            home: root.join("home"),
            claude_config_dir: None,
            codex_home: root.join("home/.codex"),
            codex_mcp: true,
            managed_mcp: Vec::new(),
            managed_settings: Vec::new(),
            claude_cli: None,
            spyc: "spyc".to_string(),
        }
    }

    /// Run `body` in an app with a throwaway state dir and agent configuration.
    pub(super) fn with_app(body: impl FnOnce(&mut App, &Path)) {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        crate::state::with_state_root(&root.join("state"), || {
            crate::wiring::with_env(env(&root), || {
                let mut app = App::test_app(root.clone());
                app.view.mcp_running = true;
                body(&mut app, &root);
            });
        });
    }

    fn asking_for(app: &App) -> Option<AgentKind> {
        match &app.state.mode {
            Mode::Prompting(Prompt {
                kind: PromptKind::HookConsent { agent },
                ..
            }) => Some(*agent),
            _ => None,
        }
    }

    /// spyc asks once per agent, not per project: an answered agent is never
    /// asked again, wherever it starts, and another agent still is.
    #[test]
    fn each_agent_is_asked_once_for_every_project() {
        with_app(|app, _| {
            app.offer_wiring(AgentKind::Claude);
            assert_eq!(asking_for(app), Some(AgentKind::Claude));
            app.answer_wiring(AgentKind::Claude, false);
            app.state.mode = Mode::Normal;

            app.offer_wiring(AgentKind::Claude);
            assert_eq!(asking_for(app), None, "claude answered");
            app.offer_wiring(AgentKind::Agy);
            assert_eq!(asking_for(app), Some(AgentKind::Agy));
            app.state.mode = Mode::Normal;
            app.offer_wiring(AgentKind::Zot);
            assert_eq!(asking_for(app), None, "zot isn't wired");
        });
    }

    /// Without an MCP socket there is nothing for the hooks to report to, so
    /// nothing is asked.
    #[test]
    fn nothing_is_asked_without_a_socket() {
        with_app(|app, _| {
            app.view.mcp_running = false;
            app.offer_wiring(AgentKind::Claude);
            assert_eq!(asking_for(app), None);
        });
    }

    /// `y` wires the agent in its user configuration, and nothing goes into the
    /// project it started in.
    #[test]
    fn yes_wires_the_agent_in_its_user_configuration() {
        with_app(|app, root| {
            let project = root.join("project");
            std::fs::create_dir_all(&project).unwrap();
            app.offer_wiring(AgentKind::Agy);
            app.state.mode = Mode::Normal;
            app.answer_wiring(AgentKind::Agy, true);
            assert!(app.apply_wiring_outcomes());
            assert_eq!(wiring_consent::answer(AgentKind::Agy), Some(true));
            assert!(
                std::fs::read_to_string(root.join("home/.gemini/config/hooks.json"))
                    .unwrap()
                    .contains("--report-status")
            );
            assert_eq!(std::fs::read_dir(&project).unwrap().count(), 0);
            assert!(hooks_present(AgentKind::Agy));
        });
    }

    /// `:hooks off codex` takes spyc's part out of codex's user configuration and
    /// remembers the answer; `:hooks ask codex` forgets it.
    #[test]
    fn hooks_off_unwires_and_ask_forgets() {
        with_app(|app, root| {
            app.hooks_command("on codex");
            assert!(app.apply_wiring_outcomes());
            let hooks = root.join("home/.codex/hooks.json");
            assert!(
                std::fs::read_to_string(&hooks)
                    .unwrap()
                    .contains("--report-status")
            );

            app.hooks_command("off codex");
            assert!(app.apply_wiring_outcomes());
            assert!(
                !std::fs::read_to_string(&hooks)
                    .unwrap()
                    .contains("--report-status")
            );
            assert_eq!(wiring_consent::answer(AgentKind::Codex), Some(false));

            app.hooks_command("ask codex");
            assert_eq!(wiring_consent::answer(AgentKind::Codex), None);
        });
    }

    #[test]
    fn hooks_without_an_agent_reports_each_one() {
        with_app(|app, _| {
            wiring_consent::set(AgentKind::Claude, Some(true));
            wiring_consent::set(AgentKind::Agy, Some(false));
            app.hooks_command("");
            let text = app.flash_text().unwrap();
            assert!(
                text.contains("claude: on")
                    && text.contains("codex: not asked")
                    && text.contains("agy: off"),
                "{text}"
            );
            app.hooks_command("on");
            assert!(app.flash_text().unwrap().contains("name an agent"));
        });
    }

    /// At startup a wired agent's user configuration is brought up to date.
    #[test]
    fn the_startup_pass_refreshes_a_wired_agent() {
        with_app(|_, root| {
            startup_pass(&[AgentKind::Claude], &env(root));
            assert!(
                std::fs::read_to_string(root.join("home/.claude/settings.json"))
                    .unwrap()
                    .contains("--report-status")
            );
        });
    }

    /// An entry a 3.0.0 spyc wrote is brought up to date with no new question
    /// (#2611).
    #[test]
    fn the_startup_pass_gives_an_older_codex_entry_the_jars_name() {
        with_app(|app, root| {
            wiring_consent::set(AgentKind::Codex, Some(true));
            let config = root.join("home/.codex/config.toml");
            std::fs::create_dir_all(config.parent().unwrap()).unwrap();
            let older = "[mcp_servers.spyc]\ncommand = \"spyc\"\nargs = [\"--mcp\"]\n\
                         env_vars = [\"SPYC_MCP_SOCK\", \"SPYC_PANE_ID\"]\n";
            std::fs::write(&config, older).unwrap();
            startup_pass(&[AgentKind::Codex], &env(root));
            let now = std::fs::read_to_string(&config).unwrap();
            assert!(now.contains("SPYC_JAR_SOCKET"), "{now}");
            app.offer_wiring(AgentKind::Codex);
            assert_eq!(asking_for(app), None);
        });
    }

    /// A codex tab whose `CODEX_HOME` isn't spyc's reads its hooks from that home,
    /// so a wired codex gets them there too.
    #[test]
    fn a_codex_home_learned_from_a_tab_is_wired_too() {
        with_app(|app, root| {
            wiring_consent::set(AgentKind::Codex, Some(true));
            let other = root.join("work-codex");
            app.wire_codex_home(&other);
            app.runtime.wiring.homes.wait_for_one();
            assert!(app.apply_wiring_outcomes());
            assert!(
                std::fs::read_to_string(other.join("hooks.json"))
                    .unwrap()
                    .contains("--report-status")
            );
            app.wire_codex_home(&other);
            app.runtime.wiring.homes.wait_for_one();
            assert!(
                !app.apply_wiring_outcomes(),
                "an unchanged home reports nothing"
            );
        });
    }

    /// Its files are synced, which may take long on a slow disk (#2552): spyc
    /// goes on meanwhile, and hears of them once they are there.
    #[test]
    fn a_codex_home_is_wired_on_a_worker() {
        with_app(|app, root| {
            wiring_consent::set(AgentKind::Codex, Some(true));
            let other = root.join("work-codex");
            let held = none_wired();
            app.wire_codex_home(&other);
            let hooks = other.join("hooks.json");
            assert!(!hooks.exists(), "wired on spyc's first thread");
            drop(held);
            let look = std::time::Duration::from_millis(2);
            crate::patience::until("the wiring lands", look, || app.apply_wiring_outcomes());
            let hooks = std::fs::read_to_string(hooks).unwrap();
            assert!(hooks.contains("--report-status"), "{hooks}");
        });
    }

    /// A tab brought back by `spyc -r` has its home by its save, so nothing would wire
    /// that home again: the end of spyc waits for its files.
    #[test]
    fn a_quit_waits_for_a_codex_homes_files() {
        with_app(|app, root| {
            wiring_consent::set(AgentKind::Codex, Some(true));
            let other = root.join("work-codex");
            let (holds, is_held) = std::sync::mpsc::channel();
            let slow = std::thread::spawn(move || {
                let _held = none_wired();
                let _ = holds.send(());
                std::thread::sleep(std::time::Duration::from_millis(200));
            });
            is_held.recv().unwrap();
            app.wire_codex_home(&other);
            app.see_closes_out("quit");
            let hooks = other.join("hooks.json");
            let there = hooks.exists();
            slow.join().unwrap();
            let look = std::time::Duration::from_millis(2);
            crate::patience::until("its files", look, || hooks.exists());
            assert!(there, "it left before the files were there");
        });
    }

    /// `:hooks off` as the home waits for its turn: nothing is written there.
    #[test]
    fn a_codex_home_that_waits_as_hooks_go_off_isnt_wired() {
        with_app(|app, root| {
            wiring_consent::set(AgentKind::Codex, Some(true));
            let other = root.join("work-codex");
            let held = none_wired();
            app.wire_codex_home(&other);
            // Its worker is at the lock, or not there yet: both come to the same.
            std::thread::sleep(std::time::Duration::from_millis(50));
            app.hooks_command("off codex");
            app.apply_wiring_outcomes();
            drop(held);
            app.runtime.wiring.homes.wait_for_one();
            assert!(!app.apply_wiring_outcomes());
            assert!(!other.join("hooks.json").exists());
        });
    }

    #[test]
    fn two_codex_homes_at_once_are_both_wired_and_told_of() {
        with_app(|app, root| {
            wiring_consent::set(AgentKind::Codex, Some(true));
            let homes = [root.join("codex-a"), root.join("codex-b")];
            for home in &homes {
                app.wire_codex_home(home);
            }
            let look = std::time::Duration::from_millis(2);
            crate::patience::until("both to land", look, || app.runtime.wiring.homes.len() == 2);
            assert!(app.apply_wiring_outcomes());
            app.settle_events();
            for home in &homes {
                let hooks = home.join("hooks.json");
                assert!(hooks.exists());
                let at = crate::paths::display_tilde(&hooks);
                let told = app.state.events.iter().any(|e| e.text.contains(&at));
                assert!(told, "{at} goes unsaid");
            }
        });
    }

    /// What a restart says when it reaches a shell tab running claude: it
    /// reports instead of respawning, since a respawn would restart the shell.
    /// So a test sees which tab a restart reached without starting claude.
    const SHELL_TAB_RESTART: &str = "claude runs in a shell here";

    /// A shell tab running claude (#544), over a `cat` standing in for both.
    pub(super) fn shell_running_claude(app: &mut App, dir: &Path) -> crate::pane::TabEntry {
        let wake = app.make_pane_wake();
        let pane =
            crate::pane::Pane::spawn("cat", 24, 80, dir, &app.view.project().context_path, wake)
                .expect("spawn cat");
        let mut info = crate::pane::TabInfo::new("zsh", dir);
        info.running = Some(crate::pane::RunningAgent {
            kind: AgentKind::Claude,
            pid: 1,
            started_epoch_secs: 0,
            backgrounded: false,
            on_shared_daemon: false,
        });
        crate::pane::TabEntry::new(pane, info)
    }

    /// What `:events` has: a restart's report comes after the install's, which
    /// stays on the status line when it is an error.
    fn noted(app: &mut App) -> String {
        app.settle_events();
        let events = app.state.events.iter();
        events
            .map(|e| e.text.clone())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Two claude tabs, the first one active: where `:hooks on!` is typed.
    fn two_claude_tabs(app: &mut App, dir: &Path) {
        let first = shell_running_claude(app, dir);
        let second = shell_running_claude(app, dir);
        let mut tabs = crate::pane::PaneTabs::new(first);
        tabs.push(second);
        tabs.switch_to(0);
        app.runtime.project_mut().pane_tabs = Some(tabs);
    }

    /// `:hooks on!` restarts the claude tab it was typed in once the install
    /// lands. The positive control for the case below: the restart's report is
    /// how these tests see where it went.
    #[test]
    fn hooks_on_bang_restarts_the_tab_it_was_typed_in() {
        with_app(|app, root| {
            two_claude_tabs(app, root);
            app.hooks_command("on! claude");
            app.state.flash = None;
            app.apply_wiring_outcomes();
            let noted = noted(app);
            assert!(
                noted.contains(SHELL_TAB_RESTART),
                "the restart never reached the tab: {noted}"
            );
        });
    }

    /// The install takes a moment, and the tab `:hooks on!` was typed in can
    /// close meanwhile. Its restart must go nowhere, not to whichever claude
    /// tab moved into its place.
    #[test]
    fn a_restart_for_a_closed_tab_goes_to_no_other_tab() {
        with_app(|app, root| {
            two_claude_tabs(app, root);
            app.hooks_command("on! claude");
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().expect("tabs");
            tabs.remove_at(0, &crate::pane::Closes::default());
            app.state.flash = None;
            app.apply_wiring_outcomes();
            let noted = noted(app);
            assert!(
                noted.contains("claude wired") && !noted.contains(SHELL_TAB_RESTART),
                "a closed tab's restart reached the tab that took its place: {noted}"
            );
        });
    }

    /// A second project, `yproj` under `root`, made the one the user is in.
    fn move_to_another_project(app: &mut App, root: &Path) {
        let home = root.join("yproj");
        std::fs::create_dir_all(&home).unwrap();
        let other = app.add_test_project(&home);
        app.make_active(other);
    }

    /// `:hooks on!` typed in one project restarts the claude tab it was typed
    /// in, though the install lands after the user moved to another project.
    #[test]
    fn a_restart_reaches_its_tab_in_another_project() {
        with_app(|app, root| {
            two_claude_tabs(app, root);
            app.hooks_command("on! claude");
            move_to_another_project(app, root);
            app.state.flash = None;
            app.apply_wiring_outcomes();
            let noted = noted(app);
            assert!(
                noted.contains(SHELL_TAB_RESTART),
                "the restart never reached the tab: {noted}"
            );
        });
    }

    /// A codex tab (`cat` under codex's name) in the active project.
    fn codex_tab(app: &mut App, dir: &Path) {
        let wake = app.make_pane_wake();
        let pane =
            crate::pane::Pane::spawn("cat", 24, 80, dir, &app.view.project().context_path, wake)
                .expect("spawn cat");
        let entry = crate::pane::TabEntry::new(pane, crate::pane::TabInfo::new("codex", dir));
        app.runtime.project_mut().pane_tabs = Some(crate::pane::PaneTabs::new(entry));
    }

    /// The control: wiring codex, which reads its hooks only at startup, flags
    /// its tab for a restart.
    #[test]
    fn wiring_flags_a_tab_for_restart() {
        with_app(|app, root| {
            codex_tab(app, root);
            app.start_wiring(AgentKind::Codex, WiringOp::Install { restart: None });
            app.apply_wiring_outcomes();
            let tabs = app.runtime.project().pane_tabs.as_ref().expect("the tab");
            assert!(tabs.tabs()[0].info.status_hooks_restart_needed);
        });
    }

    /// Wiring an agent that reads its hooks only at startup flags its tabs in
    /// every project for a restart, not only the project in view.
    #[test]
    fn wiring_flags_a_tab_in_another_project_for_restart() {
        with_app(|app, root| {
            let first = app.state.active;
            codex_tab(app, root);
            move_to_another_project(app, root);
            app.start_wiring(AgentKind::Codex, WiringOp::Install { restart: None });
            app.apply_wiring_outcomes();
            let flagged = app.as_project(first, |app| {
                app.runtime
                    .project()
                    .pane_tabs
                    .as_ref()
                    .expect("the tab")
                    .tabs()[0]
                    .info
                    .status_hooks_restart_needed
            });
            assert!(
                flagged,
                "the codex tab in the first project was never flagged"
            );
        });
    }
}
