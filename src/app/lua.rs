//! App-layer glue for the embedded Lua engine (`src/lua/`).
//!
//! Lazy-spawns the worker on first use, submits a script run with a context
//! snapshot, and — on the pre-recv drain ([`App::handle_lua_done`]) — translates
//! the [`LuaRequest`]s a finished script produced into spyc's existing
//! effect/action vocabulary. Lua never mutates the `App` directly; it only
//! enqueues requests, which this module applies on the main thread, so the MVU
//! contract holds (requests are data; the existing handlers run the effects).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};

use crate::keymap::user::{BoundAction, UserBinding, UserKeymap};
use crate::lua::{LuaJob, LuaOutcome, LuaRequest, LuaWorker, RegKind, Registration};
use crate::mcp_cmd::{McpCommand, McpResponse};

use super::lua_events::{EV_STARTUP, LuaEventState};
use super::{App, Deadline, Effect, Message, Mode, Prompt, PromptKind, RunCtx, Wake};

mod as_started;

/// Cap on how many times `spyc.action(name, count)` re-applies an action — the
/// requests run on the main thread, so an enormous count would block the loop.
const MAX_ACTION_REPEAT: u32 = 1_000;

/// Soft threshold after which an in-flight Lua job raises the interactive
/// "keep waiting? [y/N]" runaway prompt. The worker's hard wall-clock ceiling
/// (`DEFAULT_CEILING`, 30s) is the backstop even if the user keeps choosing to
/// wait. Possible only because the interpreter is off-thread, so the loop is
/// free to render the modal and read the answer while the script runs.
const LUA_RUNAWAY_SOFT: Duration = Duration::from_secs(1);

/// Tracks the currently-running Lua job (main side) for the runaway watchdog.
/// Held in `Runtime` (an `Instant` is fine there — it's not the pure Model);
/// `None` whenever no job is in flight. Jobs are serial + busy-guarded, so at
/// most one exists at a time, and one drained outcome means it finished.
pub struct LuaInflight {
    /// Human display name for the modal ("init.lua", a script name, etc.).
    pub name: String,
    /// When the (current) watchdog window started — `Instant::now()` at submit,
    /// reset on a "keep waiting" so the prompt re-fires after another window.
    pub started_at: Instant,
    /// Whether the runaway prompt has already been raised for this window
    /// (so the watchdog raises it at most once per window).
    pub prompted: bool,
}

/// Pure runaway-watchdog decision: should the "keep waiting?" prompt be raised
/// now? True iff a job is in flight, hasn't been prompted for this window, and
/// has run at least `soft`. Clock-free (the caller computes `elapsed`) so it's
/// unit-testable like `route.rs` / `focus.rs`.
pub(super) const fn lua_runaway_due(prompted: bool, elapsed: Duration, soft: Duration) -> bool {
    !prompted && elapsed.as_millis() >= soft.as_millis()
}

/// Sentinel prefix for a `spyc.map`-registered key binding: a synthetic
/// `BoundAction::Lua("@map:<idx>")` keymap entry whose `<idx>` indexes
/// [`LuaRegistry::maps`]. Distinguishes a registered-callback binding from a
/// `map KEY lua <name>` file binding (which names a script under `lua/`).
const MAP_SENTINEL: &str = "@map:";

/// The synthetic keymap entry for `spyc.map` registration `idx`.
fn map_binding(idx: usize, chord: crate::keymap::user::KeyChord) -> UserBinding {
    UserBinding {
        chord,
        action: BoundAction::Lua(format!("{MAP_SENTINEL}{idx}")),
    }
}

/// The runtime registries `init.lua` populates via `spyc.map` / `spyc.command`
/// / `spyc.on`. Each entry maps a trigger to the worker-side `fn_id` of the Lua
/// callback to invoke. Held in `Runtime` (it tracks live worker state); rebuilt
/// from scratch on every `init.lua` (re)load.
#[derive(Default)]
pub struct LuaRegistry {
    /// `spyc.map` callbacks with their keys, indexed by position; the
    /// `@map:<idx>` keymap sentinel addresses this. Each push also appends a
    /// synthetic binding to every open project's keymap, so the index and the
    /// bindings stay in lockstep, and the key is kept for a project opened
    /// later ([`App::install_lua_maps`]).
    pub maps: Vec<(u64, crate::keymap::user::KeyChord)>,
    /// `spyc.command` callbacks, keyed by `:`-command name.
    pub commands: HashMap<String, u64>,
    /// `spyc.on` callbacks, keyed by event name — `App::fire_lua_event` looks
    /// them up to dispatch. Any name registers, but only `startup` /
    /// `dir_changed` / `project_changed` / `agent_status` are wired to a
    /// dispatch site.
    pub events: HashMap<String, Vec<u64>>,
}

impl LuaRegistry {
    /// Drop every registered callback id. Paired with a `Reload` job (which
    /// re-runs init.lua) so the next drain re-populates from the fresh
    /// registrations.
    fn clear(&mut self) {
        self.maps.clear();
        self.commands.clear();
        self.events.clear();
    }
}

/// The built-in action a script names:
///
/// 1. [`crate::keymap::action::action_from_name`], the **full** `Action`
///    vocabulary (`git_blame`, `worktree_list`, `goto_first`, …), so the entire
///    keymap is scriptable, not just the curated DSL verbs.
/// 2. Failing that [`crate::config::dsl::parse_action`], for the DSL-only
///    aliases whose spelling differs from the canonical name (`enter`/`edit`
///    → `enter_or_edit`, `nextfile` → `down`, `keys` → `help`, …). Only
///    `Plain` actions count: DSL verbs needing inline args
///    (`unix`/`jump`/`command`/`lua`) are refused, and `spyc.cmd(":…")` is the
///    escape hatch for those.
fn action_named(name: &str) -> Option<crate::keymap::action::Action> {
    crate::keymap::action::action_from_name(name).or_else(
        || match crate::config::dsl::parse_action(name, "") {
            Ok(BoundAction::Plain(action)) => Some(action),
            _ => None,
        },
    )
}

impl App {
    /// Ensure the Lua worker is running (lazy spawn). Returns whether one is
    /// available — false when Lua is disabled (`--no-lua` / `:lua off`) or no
    /// wake channel exists yet (pre-`run()` / the test harness).
    pub(super) fn ensure_lua_worker(&mut self) -> bool {
        if !crate::lua::enabled() {
            return false;
        }
        if self.runtime.lua.is_some() {
            return true;
        }
        let Some(tx) = self.runtime.pane_wake_tx.clone() else {
            return false;
        };
        self.runtime.lua = Some(LuaWorker::spawn(move || {
            let _ = tx.send(Message::Wake(Wake::Lua));
        }));
        true
    }

    /// Trigger a `map KEY lua <name>` binding. A `@map:<idx>` sentinel name
    /// fires the `spyc.map`-registered callback at that index; any other name
    /// runs the file `<config_root>/lua/<name>.lua`. Both submit with the
    /// current context snapshot.
    pub(super) fn apply_lua_binding(&mut self, name: &str) -> Vec<Effect> {
        if !self.ensure_lua_worker() {
            self.state
                .flash_error("lua is disabled (--no-lua / :lua off)");
            return Vec::new();
        }
        if let Some(idx) = name.strip_prefix(MAP_SENTINEL) {
            return self.fire_registered_map(idx);
        }
        let Some(lua_dir) = crate::state::config_root().map(|r| r.join("lua")) else {
            self.state
                .flash_error("lua: no config dir ($HOME / $XDG_CONFIG_HOME unset)");
            return Vec::new();
        };
        if self.lua_busy_flash() {
            return Vec::new();
        }
        let snapshot = self.lua_snapshot();
        self.submit_lua_job(
            name.to_string(),
            LuaJob::RunFile {
                name: name.to_string(),
                lua_dir,
                snapshot,
            },
        );
        Vec::new()
    }

    /// Fire a `spyc.map`-registered callback by its `@map:<idx>` index.
    fn fire_registered_map(&mut self, idx: &str) -> Vec<Effect> {
        let Some(fn_id) = idx
            .parse::<usize>()
            .ok()
            .and_then(|i| self.runtime.lua_registry.maps.get(i).map(|(id, _)| *id))
        else {
            self.state.flash_error("lua: stale mapped binding");
            return Vec::new();
        };
        if self.lua_busy_flash() {
            return Vec::new();
        }
        let snapshot = self.lua_snapshot();
        self.submit_lua_job(
            "mapped key".to_string(),
            LuaJob::RunRegistered {
                fn_id,
                snapshot,
                event: None,
            },
        );
        Vec::new()
    }

    /// Dispatch a Lua-registered `:`-command (the COMMAND_TABLE fallthrough).
    /// `Some(effects)` when a registered callback was submitted; `None` when no
    /// Lua command of that name exists (so the caller flashes "unknown").
    pub(super) fn dispatch_lua_command(&mut self, name: &str) -> Option<Vec<Effect>> {
        let fn_id = *self.runtime.lua_registry.commands.get(name)?;
        if !self.ensure_lua_worker() {
            self.state
                .flash_error("lua is disabled (--no-lua / :lua off)");
            return Some(Vec::new());
        }
        // The script reads the column as it is now.
        if self.state.list_has_changed() {
            self.state
                .flash_info(format!(":{name} not run: the list has changed since"));
            return Some(Vec::new());
        }
        if self.lua_busy_flash() {
            return Some(Vec::new());
        }
        let snapshot = self.lua_snapshot();
        self.submit_lua_job(
            format!(":{name}"),
            LuaJob::RunRegistered {
                fn_id,
                snapshot,
                event: None,
            },
        );
        Some(Vec::new())
    }

    /// Best-effort serialize: flash + return true when a script is already
    /// running rather than stacking runs when a trigger fires repeatedly.
    fn lua_busy_flash(&mut self) -> bool {
        if self.runtime.lua.as_ref().is_some_and(LuaWorker::is_busy) {
            self.state.flash_error("lua: a script is already running");
            true
        } else {
            false
        }
    }

    /// Submit `job` to the worker, flashing on a send error (worker gone). On a
    /// successful submit, record `lua_inflight` (the `name` is the runaway
    /// modal's display label) so the watchdog can raise the "keep waiting?"
    /// prompt if the job runs past `LUA_RUNAWAY_SOFT`. With nothing in flight,
    /// also record the project it was started in (`lua_origin`) and what the
    /// columns show (`lua_events.asked_on`).
    pub(super) fn submit_lua_job(&mut self, name: String, job: LuaJob) {
        if let Some(worker) = self.runtime.lua.as_ref() {
            match worker.submit(job) {
                Ok(()) => {
                    if self.runtime.lua_inflight.is_none() {
                        self.runtime.lua_origin = self.state.active;
                        self.runtime.lua_events.asked_on = Some(Box::new(self.state.lists_now()));
                    }
                    self.runtime.lua_inflight = Some(LuaInflight {
                        name,
                        started_at: Instant::now(),
                        prompted: false,
                    });
                }
                Err(e) => self.state.flash_error(format!("lua: {e:#}")),
            }
        }
    }

    /// Drain finished Lua runs (pre-recv scan). Returns `(needs_draw, effects)`,
    /// mirroring `apply_file_outcomes`: an error flashes; a failed/aborted run
    /// applied nothing; a successful run's requests translate to effects/actions
    /// and its registrations (from a `Load`/`Reload`) install live bindings.
    ///
    /// A run started in a project the user has since left
    /// (`runtime.lua_origin`) has its error named for that project, and its
    /// requests are dropped and said so: they would act on the view in front
    /// of the user. Its registrations still install. So are the requests of
    /// a run that lands while `^d`'s session jar starts, as keys are then
    /// (`App::input_held_for_handover`): the spyc there restores the session
    /// as saved.
    ///
    /// They are for the files and folder there were as the run was started
    /// ([`Self::apply_as_started`]).
    pub(super) fn handle_lua_done(&mut self) -> (bool, Vec<Effect>) {
        let Some(worker) = self.runtime.lua.as_ref() else {
            return (false, Vec::new());
        };
        let outcomes: Vec<LuaOutcome> = worker.drain_outcomes();
        if outcomes.is_empty() {
            return (false, Vec::new());
        }
        // The job finished (jobs are serial + busy-guarded, so one outcome ⇒
        // the in-flight job is done). If the inflight slot is already `None`,
        // the user aborted via the runaway prompt (which flashed + cleared it),
        // so suppress the abort error the outcome carries — it's not news.
        let user_aborted = self.runtime.lua_inflight.is_none();
        self.runtime.lua_inflight = None;
        // Dismiss the runaway modal if it's still up (the job beat the user to
        // the answer).
        if matches!(
            &self.state.mode,
            Mode::Prompting(p) if matches!(p.kind, PromptKind::LuaRunaway)
        ) {
            self.state.mode = Mode::Normal;
            self.view.needs_full_repaint = true;
        }
        let origin = self.runtime.lua_origin;
        let here = origin == self.state.active;
        let held = self.runtime.handover_state.held();
        let mut effects = Vec::new();
        let mut dropped = false;
        let mut fire_startup = false;
        for outcome in outcomes {
            if outcome.from_load {
                let pending = &mut self.runtime.lua_events.loads_pending;
                *pending = pending.saturating_sub(1);
                fire_startup = *pending == 0;
            }
            if let Some(err) = outcome.error {
                if !user_aborted {
                    self.land_in(origin, |app| app.state.flash_error(err));
                }
                continue;
            }
            // A reload queued behind this load registers the same again.
            if self.runtime.lua_events.loads_pending == 0 {
                for Registration { kind, fn_id } in outcome.registrations {
                    self.apply_lua_registration(kind, fn_id);
                }
            }
            if !here || held {
                dropped |= !outcome.requests.is_empty();
                continue;
            }
            effects.extend(self.apply_as_started(outcome.requests));
        }
        if dropped && held {
            self.state.flash_info(format!(
                "lua: what the script asked for was dropped; {}",
                super::detach::MID_HANDOVER
            ));
        } else if dropped {
            self.drop_landing(
                origin,
                "lua: what the script asked for was dropped; run it again there",
            );
        }
        // Fire `startup` once, AFTER the last load's `on` handlers are installed. Not
        // suppressed by the re-entrancy guard — it's the intended first fire,
        // not a request-application side effect (it also doesn't submit through
        // the busy worker, since we're mid-drain — see `fire_lua_event`).
        if fire_startup {
            self.fire_lua_event(
                EV_STARTUP,
                serde_json::Value::Object(serde_json::Map::new()),
            );
        }
        (true, effects)
    }

    /// Install one `init.lua` registration as a live binding: a `Map` appends a
    /// synthetic `@map:<idx>` keymap entry (which the existing resolver routes
    /// straight back to `apply_lua_binding`); a `Command` records a runtime
    /// `:`-command; an `Event` is recorded under its name for `fire_lua_event`
    /// to dispatch. Any event name registers, but only `startup` / `dir_changed`
    /// / `project_changed` / `agent_status` are wired to a dispatch site.
    fn apply_lua_registration(&mut self, kind: RegKind, fn_id: u64) {
        match kind {
            RegKind::Map(key) => {
                let chord = match crate::config::dsl::parse_key(&key) {
                    Ok(c) => c,
                    Err(e) => {
                        self.state
                            .flash_error(format!("lua: spyc.map bad key '{key}': {e:#}"));
                        return;
                    }
                };
                let idx = self.runtime.lua_registry.maps.len();
                self.runtime.lua_registry.maps.push((fn_id, chord.clone()));
                // A key `init.lua` maps is the user's, so it binds in every
                // open project, as `~/.spycrc.toml`'s bindings do.
                for project in self.state.open_projects_mut() {
                    project.user_keymap.push(map_binding(idx, chord.clone()));
                }
            }
            RegKind::Command(name) => {
                self.runtime.lua_registry.commands.insert(name, fn_id);
            }
            RegKind::Event(event) => {
                self.runtime
                    .lua_registry
                    .events
                    .entry(event)
                    .or_default()
                    .push(fn_id);
            }
        }
    }

    /// Apply a script's requests in order, up to a pick that is refused: what
    /// follows would be of the files that were picked before. Those after one that
    /// opens a folder wait until it is open ([`Self::land_folder`]). `:cd` and the like open theirs
    /// in the effects returned, after every request has run.
    ///
    /// One may change the focused cwd or PROJECT_HOME, now or in the effects
    /// returned, so `applying_requests` is set: `settle_lua_events`, later in
    /// this pass of the loop, then re-baselines the change instead of firing
    /// `dir_changed` or `project_changed`, or an `on("dir_changed")` handler
    /// that navigates would loop. With no request nothing changed, and a move
    /// the user makes in the same pass still fires.
    pub(super) fn apply_lua_requests(&mut self, requests: Vec<LuaRequest>) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.runtime.lua_events.applying_requests |= !requests.is_empty();
        let mut requests = requests.into_iter();
        while let Some(request) = requests.next() {
            let asked = self.state.folders.asked;
            match self.apply_lua_request(request) {
                Ok(asked_for) => self.extend_from_here(&mut effects, asked_for),
                Err(why) => {
                    let dropped = if requests.as_slice().is_empty() {
                        ""
                    } else {
                        "the rest of the script was dropped: "
                    };
                    self.flash_lua_error(dropped, &why);
                    break;
                }
            }
            // A prompt it opened is on what is selected here, not where the next
            // request goes.
            self.state.note_asked_on();
            if self.state.folders.asked != asked
                && let Some(opening) = self.state.cur_mut().opening.as_mut()
            {
                opening.requests.extend(requests);
                break;
            }
        }
        effects
    }

    /// Translate one finished-script request into spyc's existing vocabulary,
    /// reusing `execute_mcp_command` for the overlapping mutations, `apply` for
    /// built-in actions, and `dispatch_command` for `:` commands. An error is why the
    /// requests after it can't be carried out; any other failure is only said.
    fn apply_lua_request(&mut self, req: LuaRequest) -> Result<Vec<Effect>, String> {
        Ok(match req {
            LuaRequest::Action { name, count } => self.run_lua_action(&name, count),
            LuaRequest::Command(line) if self.script_opens_no_tab_there(&line) => Vec::new(),
            LuaRequest::Command(line) => self.dispatch_command(&line),
            LuaRequest::Navigate(path) => {
                let cmd = McpCommand::NavigateTo { path };
                if let Some(McpResponse::Error { message }) = self.mcp_refused_mid_handover(&cmd) {
                    self.state.flash_error(format!("lua: {message}"));
                } else if let McpCommand::NavigateTo { path } = cmd {
                    self.navigate(&path, "lua: navigate failed");
                }
                Vec::new()
            }
            LuaRequest::Pick(patterns) => {
                self.run_lua_mcp(McpCommand::PickFiles { patterns })?;
                Vec::new()
            }
            LuaRequest::ClearPicks => {
                self.say_lua_mcp(McpCommand::ClearPicks);
                Vec::new()
            }
            LuaRequest::Filter(pattern) => {
                self.say_lua_mcp(McpCommand::SetFilter { pattern });
                Vec::new()
            }
            LuaRequest::ReportStatus(status) => {
                self.say_lua_mcp(McpCommand::ReportStatus {
                    pane_id: None,
                    pane: None,
                    status,
                    ttl_ms: None,
                    note: None,
                    session_id: None,
                    claude_home: None,
                    claude_credential: None,
                    hook_event: None,
                });
                Vec::new()
            }
            LuaRequest::Notify(msg) => {
                self.state.flash_info(msg);
                Vec::new()
            }
            LuaRequest::Warn(msg) => {
                self.state.flash_error(msg);
                Vec::new()
            }
        })
    }

    /// Run a built-in action named by its canonical snake_case name, `count`
    /// times (clamped).
    fn run_lua_action(&mut self, name: &str, count: Option<u32>) -> Vec<Effect> {
        let Some(action) = action_named(name) else {
            self.state
                .flash_error(format!("lua: unknown action '{name}'"));
            return Vec::new();
        };
        let repeats = count.unwrap_or(1).clamp(1, MAX_ACTION_REPEAT);
        let mut fx = Vec::new();
        for done in 1..=repeats {
            let asked = self.state.folders.asked;
            if self.script_opens_here(&action) {
                continue;
            }
            match self.apply(&action) {
                Ok(e) => fx.extend(e),
                Err(e) => {
                    self.state
                        .flash_error(format!("lua: action '{name}': {e:#}"));
                    break;
                }
            }
            // The next time is in the folder this one opens.
            if self.state.folders.asked != asked
                && let Some(opening) = self.state.cur_mut().opening.as_mut()
            {
                if done < repeats {
                    opening.requests.push(LuaRequest::Action {
                        name: name.to_string(),
                        count: Some(repeats - done),
                    });
                }
                break;
            }
        }
        fx
    }

    /// Run an MCP-vocabulary mutation, surfacing an error response as a flash.
    fn say_lua_mcp(&mut self, cmd: McpCommand) {
        if let Err(why) = self.run_lua_mcp(cmd) {
            self.flash_lua_error("", &why);
        }
    }

    /// Say why a request failed, after what came of the script if anything did. `why` names
    /// what the script passed: a path, a pattern.
    fn flash_lua_error(&mut self, dropped: &str, why: &str) {
        let why = spyc_jar::clean::shown_joined(why, spyc_jar::client::SHOWN_AT_MOST);
        self.state.flash_error(format!("lua: {dropped}{why}"));
    }

    /// Run an MCP-vocabulary mutation: why, for one that is refused.
    ///
    /// An agent's picks are refused while a folder opens. A script's are not:
    /// what it asks for next counts on them.
    fn run_lua_mcp(&mut self, cmd: McpCommand) -> Result<(), String> {
        let openings = self.state.hide_openings();
        let done = self.execute_mcp_command(cmd);
        for (side, opening) in openings {
            self.state.col_mut(side).opening = Some(opening);
        }
        match done {
            McpResponse::Error { message } => Err(message),
            McpResponse::Ok { .. } => Ok(()),
        }
    }

    /// Resolve `<config_root>/init.lua` if Lua is enabled and the file exists.
    fn init_lua_path(&self) -> Option<std::path::PathBuf> {
        if !crate::lua::enabled() {
            return None;
        }
        let path = crate::state::config_root()?.join("init.lua");
        path.is_file().then_some(path)
    }

    /// Load `~/.config/spyc/init.lua` (if present + Lua enabled) by submitting a
    /// `Load` job. Called once from `run()` after the wake channel is wired, so
    /// `ensure_lua_worker` can spawn. A no-op (silent) when there's no init.lua
    /// — the common case — so a configless run pays nothing.
    pub(super) fn load_init_lua(&mut self) {
        let Some(init_path) = self.init_lua_path() else {
            return;
        };
        if !self.ensure_lua_worker() {
            return;
        }
        // `startup` fires once this Load's `spyc.on` registrations drain +
        // install (see `handle_lua_done`).
        self.runtime.lua_events.loads_pending += 1;
        let snapshot = self.lua_snapshot();
        self.submit_lua_job(
            "init.lua".to_string(),
            LuaJob::Load {
                init_path,
                snapshot,
            },
        );
    }

    /// Bind every `spyc.map` key registered so far in `keymap`: a project's
    /// opened after `init.lua` ran.
    pub(super) fn install_lua_maps(&self, keymap: &mut UserKeymap) {
        for (idx, (_, chord)) in self.runtime.lua_registry.maps.iter().enumerate() {
            keymap.push(map_binding(idx, chord.clone()));
        }
    }

    /// Drop every `init.lua` registration: the registries, and the synthetic
    /// `@map:` entries they put in every project's keymap, which would
    /// otherwise point at callbacks that are gone, or pile up beside the ones
    /// a reload registers.
    fn forget_lua_registrations(&mut self) {
        self.runtime.lua_registry.clear();
        for project in self.state.open_projects_mut() {
            project.user_keymap.retain(
                |b| !matches!(&b.action, BoundAction::Lua(name) if name.starts_with(MAP_SENTINEL)),
            );
        }
    }

    /// Re-run `init.lua` after a config reload (`^R` / `:lua reload`): forget
    /// the old registrations and submit a `Reload` job; the next
    /// [`App::handle_lua_done`] re-applies the fresh registrations (re-appending
    /// the synthetic keymap entries).
    ///
    /// `verbose` flashes when there's no init.lua / Lua is off — wanted for an
    /// explicit `:lua reload`, but silent for the implicit `^R` config reload
    /// (a configless user shouldn't get a Lua flash every `^R`).
    pub(super) fn reload_init_lua(&mut self, verbose: bool) {
        self.forget_lua_registrations();
        // Reset event bookkeeping too: reload re-registers the `spyc.on`
        // handlers, so the last-fired agent-status baselines start fresh (a
        // re-registered handler should see the current statuses as its first
        // fires) and `startup` re-fires once the reload's registrations install.
        self.runtime.lua_events.last_agent_status.clear();
        let Some(init_path) = self.init_lua_path() else {
            if verbose {
                if crate::lua::enabled() {
                    self.state.flash_info("lua: no init.lua to reload");
                } else {
                    self.state
                        .flash_error("lua is disabled (--no-lua / :lua off)");
                }
            }
            return;
        };
        if !self.ensure_lua_worker() {
            return;
        }
        // Re-fire `startup` when the reload's registrations install.
        self.runtime.lua_events.loads_pending += 1;
        let snapshot = self.lua_snapshot();
        self.submit_lua_job(
            "init.lua".to_string(),
            LuaJob::Reload {
                init_path,
                snapshot,
            },
        );
    }

    /// Runaway watchdog (PRE-recv). While a Lua job is in flight and the
    /// runaway prompt hasn't been raised for the current window, arm a
    /// `LuaRunaway` deadline at `started_at + LUA_RUNAWAY_SOFT`; when that
    /// instant has passed, raise the "keep waiting? [y/N]" modal and mark the
    /// window prompted. Idle stays 0 dps: the deadline is armed ONLY while a
    /// job is in-flight + un-prompted. Returns whether a redraw is needed.
    pub(crate) fn settle_lua_runaway(&mut self, now_pre: Instant, ctx: &mut RunCtx) -> bool {
        let Some(inflight) = self.runtime.lua_inflight.as_ref() else {
            ctx.scheduler.disarm(Deadline::LuaRunaway);
            return false;
        };
        if inflight.prompted {
            ctx.scheduler.disarm(Deadline::LuaRunaway);
            return false;
        }
        let elapsed = now_pre.saturating_duration_since(inflight.started_at);
        if lua_runaway_due(inflight.prompted, elapsed, LUA_RUNAWAY_SOFT) {
            // Only raise the modal in Normal mode — never stomp an open prompt
            // (a confirm dialogue, the `:` line, …) — and not while the editor
            // or a `D` pager has the keyboard, or the editor has it back once a
            // modal pager over it closes: they hand an open prompt the keys, so
            // the next key the user typed there would answer it, and any key
            // but `y` aborts the script. Re-armed below so it re-fires once the
            // user is back.
            let typing_over = match self.state.active_project().focus {
                super::state::Focus::Overlay
                | super::state::Focus::Pager(crate::ui::pager::Mount::TopPane) => true,
                // What a modal pager covers has the keys back once it closes:
                // the editor, or `b`'s own `D` pager.
                super::state::Focus::Pager(crate::ui::pager::Mount::Overlay) => {
                    self.focused_col_has_overlay()
                        || (self.focused_side() == super::state::Side::Right
                            && self.view.project().pager_right.is_some())
                }
                _ => false,
            };
            if matches!(self.state.mode, Mode::Normal) && !typing_over {
                let secs = elapsed.as_secs().max(1);
                let name = inflight.name.clone();
                self.runtime
                    .lua_inflight
                    .as_mut()
                    .expect("inflight present (checked above)")
                    .prompted = true;
                self.state.mode = Mode::Prompting(Prompt::simple(
                    PromptKind::LuaRunaway,
                    format!("lua '{name}' running {secs}s — keep waiting? [y/N] "),
                ));
                ctx.scheduler.disarm(Deadline::LuaRunaway);
                return true;
            }
            // A prompt is up, or the editor or a `D` pager has the keyboard:
            // re-arm a short retry so the modal appears as soon as the user is
            // back (rather than waiting another full window).
            ctx.scheduler
                .arm(Deadline::LuaRunaway, now_pre + LUA_RUNAWAY_SOFT);
            return false;
        }
        ctx.scheduler
            .arm(Deadline::LuaRunaway, inflight.started_at + LUA_RUNAWAY_SOFT);
        false
    }
}

impl App {
    /// Single-key confirm for the runaway "keep waiting? [y/N]" prompt. `y`/`Y`
    /// re-arms the watchdog window (so it re-prompts after another
    /// `LUA_RUNAWAY_SOFT` if the script is still running) and keeps waiting;
    /// the worker's hard ceiling (timed from the ORIGINAL job start, untouched
    /// here) remains the backstop. Anything else — `n`/`N`/Esc/Enter/a stray
    /// key — requests the abort: the worker's instruction hook unwinds the
    /// script at its next check, and the eventual `LuaDone` carries the abort
    /// error (suppressed by `handle_lua_done`, since we flash here + clear the
    /// inflight slot).
    pub(super) fn handle_lua_runaway_confirm_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let keep_waiting = matches!(key.code, KeyCode::Char('y' | 'Y'));
        self.state.mode = Mode::Normal;
        self.view.needs_full_repaint = true;
        if keep_waiting {
            // Re-arm: reset the window so the prompt re-fires after another
            // soft threshold while the same job keeps running.
            if let Some(inflight) = self.runtime.lua_inflight.as_mut() {
                inflight.started_at = Instant::now();
                inflight.prompted = false;
            }
            return Vec::new();
        }
        // Abort the in-flight script (hook unwinds at its next check).
        let name = self
            .runtime
            .lua_inflight
            .as_ref()
            .map_or_else(|| "script".to_string(), |i| i.name.clone());
        if let Some(worker) = self.runtime.lua.as_ref() {
            worker.request_abort();
        }
        self.runtime.lua_inflight = None;
        self.state.flash_info(format!("lua: '{name}' aborted"));
        Vec::new()
    }
}

/// `:lua [status|on|off|reload]` — inspect, toggle, or reload the engine. The
/// panic button when a user's own config wedges things; `--no-lua` is the
/// startup equivalent. `reload` re-runs `init.lua` so edits take without `^R`.
pub(super) fn cmd_lua(app: &mut App, args: &str) -> Vec<Effect> {
    match args.trim() {
        "" | "status" => {
            let maps = app.runtime.lua_registry.maps.len();
            let cmds = app.runtime.lua_registry.commands.len();
            let state = if !crate::lua::enabled() {
                "disabled".to_string()
            } else if app.runtime.lua.as_ref().is_some_and(LuaWorker::is_busy) {
                "running a script".to_string()
            } else if app.runtime.lua.is_some() {
                format!("ready — {maps} map(s), {cmds} command(s)")
            } else {
                "enabled (not yet spawned)".to_string()
            };
            app.state.flash_info(format!("lua: {state}"));
        }
        "off" => {
            crate::lua::set_enabled(false);
            // Drop the worker: aborts any in-flight run and joins the thread.
            // The registries (now backed by dropped worker-side fns) go too,
            // along with the runaway-watchdog slot for the killed job.
            app.runtime.lua = None;
            app.forget_lua_registrations();
            app.runtime.lua_inflight = None;
            app.runtime.lua_events = LuaEventState::default();
            app.state.flash_info("lua: disabled");
        }
        "on" => {
            if crate::lua::enabled() {
                // A second load would register each map and handler again.
                app.state
                    .flash_info("lua: already on (`:lua reload` runs init.lua again)");
                return Vec::new();
            }
            crate::lua::set_enabled(true);
            app.state.flash_info("lua: enabled");
            // Re-load init.lua so `spyc.map`/`spyc.command` re-register after a
            // prior `:lua off` cleared them.
            app.load_init_lua();
        }
        "reload" => {
            app.reload_init_lua(true);
        }
        other => {
            let got = crate::shell::assignments::without_values(other);
            app.state.flash_error(format!(
                "lua: unknown subcommand '{got}' (status|on|off|reload)"
            ));
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// The pure runaway decision: prompt only once a job has run past the soft
    /// threshold and hasn't already been prompted for this window.
    #[test]
    fn lua_runaway_due_boundaries() {
        let soft = Duration::from_secs(1);
        // Below the threshold → not due, regardless of prompted.
        assert!(!lua_runaway_due(false, Duration::from_millis(999), soft));
        assert!(!lua_runaway_due(true, Duration::from_millis(999), soft));
        // Exactly at the threshold → due (>= boundary), un-prompted only.
        assert!(lua_runaway_due(false, Duration::from_secs(1), soft));
        assert!(!lua_runaway_due(true, Duration::from_secs(1), soft));
        // Past the threshold → due iff un-prompted.
        assert!(lua_runaway_due(false, Duration::from_secs(5), soft));
        assert!(!lua_runaway_due(true, Duration::from_secs(5), soft));
        // Zero elapsed → never due.
        assert!(!lua_runaway_due(false, Duration::ZERO, soft));
    }

    /// #1980: a script's failed call is flashed with the path it gave cleaned
    /// and cut.
    #[test]
    fn a_failed_calls_flash_shows_the_scripts_path_cleaned() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = App::test_app(tmp.path().to_path_buf());
        let path = format!("/no\u{202e}such/\u{200b}{}", "x".repeat(900));
        app.apply_lua_requests(vec![LuaRequest::Navigate(path)]);
        app.land_open_folders();
        let flash = app.flash_text().unwrap_or_default();
        assert!(flash.starts_with("lua: "), "premise: {flash:?}");
        assert!(flash.contains(r"/no\u{202e}such/\u{200b}"), "{flash:?}");
        assert!(!flash.contains(&"x".repeat(400)), "uncut: {flash:?}");
    }

    /// A joined emoji or a Persian word in that path shows as it is.
    #[test]
    fn a_failed_calls_flash_keeps_a_joiner_inside_a_name() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = App::test_app(tmp.path().to_path_buf());
        let path = "/none/\u{1F469}\u{200D}\u{1F4BB}/\u{645}\u{6CC}\u{200C}\u{62E}\u{648}";
        app.apply_lua_requests(vec![LuaRequest::Navigate(path.into())]);
        app.land_open_folders();
        let flash = app.flash_text().unwrap_or_default();
        assert!(flash.contains(path), "{flash:?}");
    }

    /// Regression: a `spyc.command`-registered `:`-command (from init.lua) must
    /// route through the App-layer Lua dispatch, NOT be swallowed by the pure
    /// `AppState::dispatch_command`'s "unknown command" arm. The pure half can't
    /// see the runtime Lua registry, so it flashed "unknown command" + returned
    /// `Handled`, short-circuiting the App layer — so init.lua `:`-commands
    /// reported "unknown command". `App::dispatch_command` now resolves a Lua
    /// command name (that isn't a built-in) before the pure short-circuit.
    #[test]
    fn lua_registered_command_is_not_reported_unknown() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            // Register a `:blame` command as init.lua's `spyc.command` would.
            app.runtime
                .lua_registry
                .commands
                .insert("blame".to_string(), 0);
            app.state.flash = None;
            let _ = app.dispatch_command("blame");
            // The test harness has no worker (no `pane_wake_tx`), so the Lua
            // path flashes "lua is disabled" — the point is it ROUTED to Lua,
            // not "unknown command".
            let unknown = app
                .state
                .flash
                .as_ref()
                .is_some_and(|f| f.text.contains("unknown command"));
            assert!(
                !unknown,
                "a registered Lua `:`-command must route to Lua, not flash 'unknown command'"
            );
        });
    }

    /// An un-prompted in-flight job whose window has elapsed raises the modal,
    /// marks the window prompted, and disarms the deadline.
    #[test]
    fn watchdog_raises_modal_after_soft_threshold() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let now = Instant::now();
            app.runtime.lua_inflight = Some(LuaInflight {
                name: "slow".to_string(),
                // Started well past the soft threshold.
                started_at: now.checked_sub(Duration::from_secs(3)).unwrap(),
                prompted: false,
            });
            let mut ctx = RunCtx::for_test();
            let drew = app.settle_lua_runaway(now, &mut ctx);
            assert!(drew, "raising the modal needs a redraw");
            assert!(
                matches!(
                    &app.state.mode,
                    Mode::Prompting(p) if matches!(p.kind, PromptKind::LuaRunaway)
                ),
                "the runaway modal must be up"
            );
            assert!(
                app.runtime
                    .lua_inflight
                    .as_ref()
                    .is_some_and(|i| i.prompted),
                "the window must be marked prompted (raise at most once)"
            );
            // Modal up → the deadline is disarmed (re-armed on the user's
            // answer, not while the modal blocks).
            assert!(ctx.scheduler.next().is_none(), "deadline disarmed once up");
        });
    }

    /// While the editor or a `D` pager has the keyboard the modal waits, since
    /// either hands an open prompt the next key the user types there; it is
    /// raised once the user is back in the file list.
    #[test]
    fn watchdog_waits_while_the_editor_or_a_d_pager_has_the_keyboard() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let now = Instant::now();
            app.runtime.lua_inflight = Some(LuaInflight {
                name: "slow".to_string(),
                started_at: now.checked_sub(Duration::from_secs(3)).unwrap(),
                prompted: false,
            });
            let mut ctx = RunCtx::for_test();
            for focus in [
                crate::app::state::Focus::Overlay,
                crate::app::state::Focus::Pager(crate::ui::pager::Mount::TopPane),
            ] {
                app.state.active_project_mut().focus = focus;
                assert!(!app.settle_lua_runaway(now, &mut ctx), "{focus:?}");
                assert!(
                    matches!(app.state.mode, Mode::Normal),
                    "raised over {focus:?}"
                );
                assert!(
                    ctx.scheduler.next().is_some(),
                    "no retry armed over {focus:?}"
                );
            }
            app.state.active_project_mut().focus = crate::app::state::Focus::FileList;
            assert!(app.settle_lua_runaway(now, &mut ctx), "back in the list");
            assert!(matches!(
                &app.state.mode,
                Mode::Prompting(p) if matches!(p.kind, PromptKind::LuaRunaway)
            ));
        });
    }

    /// A modal pager opened over the editor has the keyboard only until it
    /// closes, when the editor has it back, so the modal waits then too. Over
    /// the file list it is raised, to wait behind the pager.
    #[test]
    fn watchdog_waits_while_a_modal_pager_covers_the_editor() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let now = Instant::now();
            app.runtime.lua_inflight = Some(LuaInflight {
                name: "slow".to_string(),
                started_at: now.checked_sub(Duration::from_secs(3)).unwrap(),
                prompted: false,
            });
            let mut ctx = RunCtx::for_test();
            let wake = app.make_pane_wake();
            let editor = crate::pane::Pane::spawn(
                "cat",
                24,
                80,
                tmp.path(),
                &app.view.project().context_path,
                wake,
            )
            .expect("the editor spawns");
            app.runtime.project_mut().top_overlay = Some(editor);
            app.set_pager(crate::ui::pager::PagerView::new_plain(
                "Help",
                vec!["help".to_string()],
            ));
            app.recompute_focus();
            assert!(!app.settle_lua_runaway(now, &mut ctx), "over the editor");
            assert!(matches!(app.state.mode, Mode::Normal));

            app.runtime.project_mut().top_overlay = None;
            app.recompute_focus();
            assert!(app.settle_lua_runaway(now, &mut ctx), "over the file list");
        });
    }

    /// Likewise for a modal pager over `b`'s own `D` pager, which has the
    /// keyboard back once it closes.
    #[test]
    fn watchdog_waits_while_a_modal_pager_covers_bs_d_pager() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let now = Instant::now();
            app.runtime.lua_inflight = Some(LuaInflight {
                name: "slow".to_string(),
                started_at: now.checked_sub(Duration::from_secs(3)).unwrap(),
                prompted: false,
            });
            let mut ctx = RunCtx::for_test();
            app.open_second_commander_at(tmp.path());
            assert_eq!(app.focused_side(), crate::app::state::Side::Right);
            let mut d = crate::ui::pager::PagerView::new_plain("d", vec!["d".to_string()]);
            d.mount = crate::ui::pager::Mount::TopPane;
            app.view.project_mut().pager_right = Some(d);
            app.set_pager(crate::ui::pager::PagerView::new_plain(
                "Help",
                vec!["help".to_string()],
            ));
            app.recompute_focus();
            assert!(!app.settle_lua_runaway(now, &mut ctx), "over b's pager");
            assert!(matches!(app.state.mode, Mode::Normal));
        });
    }

    /// No in-flight job → the watchdog is inert and disarms the deadline (idle
    /// stays 0 dps).
    #[test]
    fn watchdog_inert_without_inflight() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let mut ctx = RunCtx::for_test();
            assert!(!app.settle_lua_runaway(Instant::now(), &mut ctx));
            assert!(
                ctx.scheduler.next().is_none(),
                "no job → LuaRunaway disarmed, nothing to wake for"
            );
        });
    }

    /// A young in-flight job arms the deadline at `started_at + soft` but does
    /// not raise the modal yet.
    #[test]
    fn watchdog_arms_but_waits_below_threshold() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            let now = Instant::now();
            app.runtime.lua_inflight = Some(LuaInflight {
                name: "fresh".to_string(),
                started_at: now,
                prompted: false,
            });
            let mut ctx = RunCtx::for_test();
            let drew = app.settle_lua_runaway(now, &mut ctx);
            assert!(!drew, "below threshold → no modal yet");
            assert!(matches!(app.state.mode, Mode::Normal), "no modal yet");
            assert!(
                ctx.scheduler.next().is_some(),
                "the soft-threshold deadline must be armed"
            );
        });
    }

    /// Answering `n` to the runaway prompt clears the inflight slot, flashes,
    /// and returns to Normal mode (the abort request is a no-op in the harness,
    /// where no worker is spawned, but the main-side bookkeeping still runs).
    #[test]
    fn answering_no_aborts_and_clears_inflight() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.runtime.lua_inflight = Some(LuaInflight {
                name: "loop".to_string(),
                started_at: Instant::now(),
                prompted: true,
            });
            app.state.mode = Mode::Prompting(Prompt::simple(
                PromptKind::LuaRunaway,
                "lua 'loop' running 1s — keep waiting? [y/N] ",
            ));
            let _ = app.handle_lua_runaway_confirm_key(key(KeyCode::Char('n')));
            assert!(matches!(app.state.mode, Mode::Normal), "n closes the modal");
            assert!(
                app.runtime.lua_inflight.is_none(),
                "n clears the inflight slot (the job is being aborted)"
            );
            assert_eq!(app.flash_text(), Some("lua: 'loop' aborted"));
        });
    }

    /// Answering `y` keeps waiting: the modal closes, the inflight slot
    /// survives, and the window is re-armed (prompted reset) so the prompt can
    /// re-fire after another soft threshold.
    #[test]
    fn answering_yes_rearms_and_keeps_waiting() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.runtime.lua_inflight = Some(LuaInflight {
                name: "slow".to_string(),
                started_at: Instant::now().checked_sub(Duration::from_secs(5)).unwrap(),
                prompted: true,
            });
            app.state.mode = Mode::Prompting(Prompt::simple(
                PromptKind::LuaRunaway,
                "lua 'slow' running 5s — keep waiting? [y/N] ",
            ));
            let _ = app.handle_lua_runaway_confirm_key(key(KeyCode::Char('y')));
            assert!(matches!(app.state.mode, Mode::Normal), "y closes the modal");
            let inflight = app
                .runtime
                .lua_inflight
                .as_ref()
                .expect("y keeps waiting → inflight survives");
            assert!(!inflight.prompted, "the window is re-armed for a re-prompt");
        });
    }

    /// When the job finishes after the user already aborted (inflight already
    /// cleared), the abort error the outcome carries is suppressed — it's not
    /// news. (`handle_lua_done` no-ops with no worker; this asserts the
    /// inflight-clearing contract via the watchdog instead.)
    #[test]
    fn abort_clears_inflight_so_done_suppresses_error() {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = App::test_app(tmp.path().to_path_buf());
            app.runtime.lua_inflight = Some(LuaInflight {
                name: "loop".to_string(),
                started_at: Instant::now(),
                prompted: true,
            });
            app.state.mode = Mode::Prompting(Prompt::simple(
                PromptKind::LuaRunaway,
                "lua 'loop' running 1s — keep waiting? [y/N] ",
            ));
            let _ = app.handle_lua_runaway_confirm_key(key(KeyCode::Char('n')));
            // The abort cleared the slot; a later `handle_lua_done` would see
            // `lua_inflight == None` and treat the outcome as a user-abort.
            assert!(app.runtime.lua_inflight.is_none());
        });
    }
}
