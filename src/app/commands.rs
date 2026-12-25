//! Colon-command dispatch: `App::dispatch_command`, the terminal-touching
//! half of the `:` command surface (shell-out, pager, overlay, task/pane
//! lifecycle). The pure-domain arms live in `AppState::dispatch_command`
//! (`src/app/state.rs`); this method tries that first, then handles the
//! arms that need terminal / pane / session access.
//!
//! The same child-module `impl App` pattern as `render` / `pager_handler`:
//! reads App's private state via the descendant rule, `pub` because
//! `dispatch_prompt` in `app` calls it.

use crate::keymap::Action;
use crate::pane::PaneTabs;
use crate::ui::pager::PagerView;

use super::activity_diagnostics::activity_dump_lines;
pub(super) use super::activity_diagnostics::cmd_why_status;
use super::command_table::{self, CmdHandler};
use super::state::Focus;
use super::{App, ClipMsg, Effect, PaneTextKind, PaneTextSink};

impl App {
    /// Run `cmd` as a foreground shell overlay that PERSISTS after exit (no
    /// auto-dismiss — the user reads the output), expanding `%`/selection
    /// placeholders first. Shared by the `:;cmd` command and the `;`-prompt
    /// (`ShellCmd`) arms — they had independent copies of this spawn block.
    /// Flashes on expand/spawn error, and refuses inside an archive mount as
    /// the `;` key does: `:;` reaches here without that key's gate, and a
    /// mount's path is no directory to spawn in.
    pub(super) fn run_foreground_shell_overlay(&mut self, cmd: &str) {
        if let Some(why) = self.state.mount_refusal(&Action::ShellForegroundPrompt) {
            self.state.flash_error(why);
            return;
        }
        let expanded = match self.state.expand_selection_percent(cmd) {
            Ok(s) => s,
            Err(e) => {
                self.state.flash_error(e.to_string());
                return;
            }
        };
        let (rows, cols) = Self::top_overlay_size(
            self.effective_pane_pct(),
            self.runtime.project().pane_tabs.is_some(),
        );
        let cwd = self.state.cur().listing.dir.clone();
        let wake = self.make_pane_wake();
        match self.overlay_pane(&expanded, (rows, cols), &cwd, wake) {
            Ok(p) => {
                // Initial focus on the new overlay so the user drives the
                // subprocess directly; `^a j` hands focus to the bottom pane.
                self.runtime.project_mut().top_overlay = Some(p);
                self.state.active_project_mut().focus = Focus::Overlay;
            }
            Err(e) => self.state.flash_error(format!("spawn: {e:#}")),
        }
    }

    /// Run `cmd` as a captured (background-able) shell command: record it as the
    /// last `!` command, expand `%`/selection placeholders, and hand off to
    /// `start_capture` with `display` as the task label. Shared by the `:!cmd`
    /// command and the `!`-prompt (`ShellCmdCaptured`) arms. Flashes on error.
    pub(super) fn run_captured_shell(&mut self, cmd: &str, display: &str) {
        self.state.last_captured_cmd = Some(cmd.to_string());
        match self.state.expand_selection_percent(cmd) {
            Ok(expanded) => self.start_capture(&expanded, cmd, display),
            Err(e) => self.state.flash_error(e.to_string()),
        }
    }

    /// Parse and dispatch a `:` command.
    ///
    /// Pure-domain arms are handled by `AppState::dispatch_command`;
    /// terminal-touching arms (shell, pager, overlay) stay here.
    pub fn dispatch_command(&mut self, input: &str) -> Vec<Effect> {
        use super::state::Update;
        spyc_jar::panic_at::reached(spyc_jar::panic_at::Point::TuiCommand);

        // A `spyc.command`-registered `:`-command (from init.lua) isn't in the
        // static COMMAND_TABLE, and the pure `AppState::dispatch_command` can't
        // see the runtime Lua registry — for an unregistered name it flashes
        // "unknown command" and returns `Handled`, short-circuiting this method
        // before any App-layer arm runs. So resolve a Lua command FIRST, but
        // only when the name isn't a built-in table command (built-ins keep
        // precedence — a Lua command can't shadow one).
        let (lua_name, _) = command_table::split_name_args(input.trim());
        if command_table::lookup(lua_name).is_none()
            && let Some(effects) = self.dispatch_lua_command(lua_name)
        {
            return effects;
        }

        if let ("limit", token) = command_table::split_name_args(input.trim()) {
            self.refresh_harpoon_for_limit(token);
        }
        // Try the pure-domain handler first, normalized to the unified
        // `Update`. `Handled`/`Post` collapse into `Handled(effects)` (the run
        // loop executes whatever's there).
        match Update::from(self.state.dispatch_command(input)) {
            Update::Handled(effects) => return effects,
            Update::OpenPager(req) => {
                // Command-path pagers (`:marks`) assigned `self.view.pager`
                // directly via `new_plain` — preserve that exactly (no
                // `set_pager` / `remember_pager_position`), rebuilt from the
                // normalized request (columns 1, no fit = `new_plain`
                // defaults, so byte-identical to the old call).
                self.view.project_mut().pager = Some(PagerView::new_plain(req.title, req.lines));
                return Vec::new();
            }
            Update::Quit => {
                self.quit_command();
                return Vec::new();
            }
            Update::Defer => {}
        }

        // --- Terminal-touching arms (shell/pager/overlay) ---
        let input = input.trim();

        // :!! — repeat last captured command
        if input == "!!" || input == "!" {
            match self.state.last_captured_cmd.clone() {
                Some(cmd) => match self.state.expand_selection_percent(&cmd) {
                    Ok(expanded) => self.start_capture(&expanded, &cmd, &cmd),
                    Err(e) => self.state.flash_error(e.to_string()),
                },
                None => self.state.flash_error("no previous ! command"),
            }
            return Vec::new();
        }

        // :!<cmd> — captured shell command
        if let Some(cmd) = input.strip_prefix('!') {
            let cmd = cmd.trim();
            if cmd.is_empty() {
                self.state.flash_error("empty command");
                return Vec::new();
            }
            self.run_captured_shell(cmd, cmd);
            return Vec::new();
        }

        // :;<cmd> — foreground shell command
        if let Some(cmd) = input.strip_prefix(';') {
            let cmd = cmd.trim();
            if cmd.is_empty() {
                self.state.flash_error("empty command");
                return Vec::new();
            }
            self.run_foreground_shell_overlay(cmd);
            return Vec::new();
        }

        // Named commands: compile-checked table dispatch. A `CmdHandler::App`
        // entry can't exist without naming its handler fn, so a missing arm is
        // a build error rather than a runtime "unknown command" flash. Pure-
        // domain names were resolved above; anything unregistered is unknown.
        let (name, args) = command_table::split_name_args(input);
        if let Some(CmdHandler::App(handler)) =
            command_table::lookup(name).map(|spec| &spec.handler)
        {
            handler(self, args)
        } else {
            // Pure names were resolved above; Lua `:`-commands were resolved at
            // the top of this method (before the pure short-circuit); anything
            // unregistered is genuinely unknown.
            self.state.flash_error(format!("unknown command: {input}"));
            Vec::new()
        }
    }
}

// ── App-layer `:command` handlers (registered in COMMAND_TABLE) ─────────────
// Each receives the trimmed argument string (everything after the command
// name); no-arg commands ignore it. Terminal-touching — they live next to
// `dispatch_command`, and the registry names them so a missing handler is a
// build error. Behaviour mirrors the former `if input == "…"` / `strip_prefix`
// arms; the only change is that no-arg commands now tolerate trailing args
// instead of flashing "unknown" (a benign relaxation, no test depends on it).

/// `:undo` — restore the most-recent graveyard entry to its original path. The
/// "did I mean to do that?" escape hatch for `R`.
pub(super) fn cmd_undo(app: &mut App, _args: &str) -> Vec<Effect> {
    app.undo_last_remove()
}

/// `:date` — flash current date/time. Used to be bound to `D` but `D` now opens
/// the cursor file in $PAGER; the date utility lives on as a typed command.
pub(super) fn cmd_date(app: &mut App, _args: &str) -> Vec<Effect> {
    let _ = app.apply(&Action::Date);
    Vec::new()
}

/// `:about` — open the about page (`docs/ABOUT.md`, bundled) in the pager.
/// Same target as the `Space a` binding.
pub(super) fn cmd_about(app: &mut App, _args: &str) -> Vec<Effect> {
    let _ = app.apply(&Action::About);
    Vec::new()
}

/// `:why-git` — dump per-column git-marker refresh state to a saveable pager:
/// each column's repo root + resolved gitdir, the cached poll key vs the LIVE
/// on-disk one (`git::status::poll_key`, so you can see whether the 1 Hz poll will
/// SHORT-CIRCUIT or re-walk), the displayed `git.files` marker count, and the
/// worker generation. The diagnostic for "why is this column showing stale
/// markers": if the poll short-circuits (cache == on-disk) yet the markers
/// disagree with a fresh `git status`, the cache was stamped stale — capture
/// this dump the moment it recurs so the exact broken invariant is pinned.
pub(super) fn cmd_why_git(app: &mut App, _args: &str) -> Vec<Effect> {
    let mut view = PagerView::new_plain("why-git", why_git_lines(app));
    view.saveable = true;
    app.set_pager(view);
    Vec::new()
}

/// What `:why-git` says of a file with no marker because git ignores it.
const IGNORED_SHOW_NOTHING: &str =
    "An ignored file shows no marker: `git check-ignore -v FILE` names the rule that ignores it.";

/// Build the `:why-git` report (see [`cmd_why_git`]). Reads per-column git
/// state plus a couple of `stat`s on each column's live gitdir to compare
/// against its poll cache — the `→ next poll` verdict mirrors
/// `refresh_git_state_for`'s short-circuit condition.
fn why_git_lines(app: &App) -> Vec<String> {
    use super::state::Side;
    let mut out = vec![
        format!(
            "spyc {} (pid {}) — git dump @ {}",
            crate::VERSION,
            std::process::id(),
            crate::sysinfo::format_now(),
        ),
        String::new(),
    ];
    out.push(IGNORED_SHOW_NOTHING.to_string());
    out.push(String::new());
    for side in app.state.active_sides() {
        let c = app.state.col(side);
        let gc = &c.git_cache;
        let label = match side {
            Side::Left => "a (left)",
            Side::Right => "b (right)",
        };
        out.push(format!("[{label}]  cwd: {}", c.listing.dir.display()));
        out.push(format!(
            "    repo_root: {}",
            path_or_none(gc.current_repo_root.as_deref())
        ));
        out.push(format!(
            "    gitdir:    {}",
            path_or_none(gc.current_gitdir.as_deref())
        ));
        out.push(format!(
            "    branch:    {}",
            c.git.info.as_deref().unwrap_or("(no repo)")
        ));
        let mut names: Vec<&str> = c.git.files.keys().map(String::as_str).collect();
        names.sort_unstable();
        let sample = names.iter().take(6).copied().collect::<Vec<_>>().join(", ");
        out.push(format!(
            "    git.files: {} marker(s){}",
            names.len(),
            if names.is_empty() {
                String::new()
            } else {
                format!(" [{sample}{}]", if names.len() > 6 { ", …" } else { "" })
            }
        ));
        // The crux: the poll's freshness key (cached) vs the LIVE on-disk key.
        // Both sides must come from `poll_key` — a plain `stat(<gitdir>/HEAD)`
        // here reports a different quantity (it misses the resolved branch ref
        // and the config fold), which reads as an impossible cache-newer-than-
        // disk line and makes the verdict below lie.
        let cache_key = gc.git_poll_cache;
        let live = gc
            .current_gitdir
            .as_deref()
            .and_then(|gd| crate::git::status::poll_key(gd, gc.current_config_path.as_deref()));
        let (live_idx, live_head) = (live.map(|(i, _)| i), live.map(|(_, h)| h));
        out.push(format!(
            "    poll_cache: index={} head={}",
            epoch_secs(cache_key.map(|(i, _)| i)),
            epoch_secs(cache_key.map(|(_, h)| h)),
        ));
        out.push(format!(
            "    on-disk:    index={} head={}  (head = latest of HEAD/ref + config)",
            epoch_secs(live_idx),
            epoch_secs(live_head)
        ));
        out.push(format!(
            "    config:     {} mtime={}",
            path_or_none(gc.current_config_path.as_deref()),
            epoch_secs(
                gc.current_config_path
                    .as_deref()
                    .and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
            ),
        ));
        // As the git worker's last walk found them: a look here could wait on
        // a lost mount.
        for (file, time) in gc.excludes.files() {
            let time = epoch_secs(*time);
            out.push(format!("    excludes:   {} mtime={time}", file.display()));
        }
        // Mirrors `refresh_git_state_for`: skip the walk iff a full cached key
        // equals the (both-present) on-disk key and no rewalk is forced.
        let short_circuits = matches!(cache_key, Some((ci, ch)) if live_idx == Some(ci) && live_head == Some(ch))
            && !gc.pending_worktree_rewalk;
        out.push(format!(
            "    → next poll: {}",
            if short_circuits {
                "SHORT-CIRCUITS (cache == on-disk → walk skipped; the markers above are what stick)"
            } else {
                "RE-WALKS (cache != on-disk, or rewalk forced → markers will refresh next poll)"
            }
        ));
        match &gc.git_status_cache {
            Some(sc) => out.push(format!(
                "    status_cache: {} entr(y/ies) for {} (index={} head={})",
                sc.entries.len(),
                sc.repo_root.display(),
                epoch_secs(Some(sc.index_mtime)),
                epoch_secs(Some(sc.head_mtime)),
            )),
            None => out.push("    status_cache: (none)".to_string()),
        }
        out.push(format!(
            "    generation: {}   pending_rewalk: {}   worker: {}",
            gc.git_generation, gc.pending_worktree_rewalk, app.state.git_worker_available,
        ));
        out.push(String::new());
    }
    out
}

/// A `SystemTime` as `secs.mmm` since the epoch — stable + directly comparable
/// across the poll-cache vs on-disk lines; `—` for `None`.
fn epoch_secs(t: Option<std::time::SystemTime>) -> String {
    match t.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()) {
        Some(d) => format!("{}.{:03}", d.as_secs(), d.subsec_millis()),
        None => "—".to_string(),
    }
}

fn path_or_none(p: Option<&std::path::Path>) -> String {
    p.map_or_else(|| "(none)".to_string(), |p| p.display().to_string())
}

/// `:notify test` — fire every notification channel on demand (bell, the
/// spice-heat visual border pulse, and BOTH desktop mechanisms: the OS notifier
/// plus an OSC-9 escape), bypassing `[notify]` gating so you can verify each
/// without waiting for a real agent transition (`docs/archive/AGENT_AWARENESS_PLAN.md`).
/// Any other argument prints usage. App-layer (reads the clock to start the pulse).
pub(super) fn cmd_notify(app: &mut App, args: &str) -> Vec<Effect> {
    if args.trim() != "test" {
        app.state.flash_info("usage: :notify test");
        return Vec::new();
    }
    app.pulse_border();
    app.state
        .flash_info("notify test: fired bell + visual + desktop (system + osc9)");
    vec![Effect::Notify {
        system: Some((
            "spyc".to_string(),
            "notification test — all channels".to_string(),
        )),
        osc9: Some("spyc — notification test (all channels)".to_string()),
        bell: true,
    }]
}

/// `:hooks [on|on!|off]` — manage agent status-hook consent for the current
/// project: the escape hatch from the first-launch popup (e.g. an accidental
/// `no`). `on` grants consent + installs the hooks for any running claude/codex
/// panes in this project (Claude live-reloads them → next message; codex reads
/// config at startup → next launch); `on!` additionally **restarts the active
/// claude pane and resumes** it, for when the live reload doesn't take (claude
/// only); `off` revokes + uninstalls; no arg reports the current state. Consent
/// is keyed by the project root and saved.
pub(super) fn cmd_hooks(app: &mut App, args: &str) -> Vec<Effect> {
    app.hooks_command(args);
    Vec::new()
}

/// `:mouse on|off` — flip real mouse reporting for this session.
///
/// Writes only `state.config.mouse.capture`; the terminal follows on the next
/// loop bottom via [`App::settle_mouse_mode`]. That's the runtime escape hatch
/// from the selection trade-off: capture takes native click-drag selection away
/// from the emulator, and a user who needs it back mid-session shouldn't have to
/// edit an rc file and restart.
pub(super) fn cmd_mouse(app: &mut App, args: &str) -> Vec<Effect> {
    match args.trim() {
        "on" | "enable" | "yes" | "y" => {
            // The override, not `config.mouse.capture`: a config reload replaces
            // the whole config struct and would silently undo this.
            app.state.mouse_capture_override = Some(true);
            app.state.flash_info(
                "mouse: reporting on — terminal text selection needs Shift (Option/Fn on iTerm2)",
            );
        }
        "off" | "disable" | "no" | "n" => {
            app.state.mouse_capture_override = Some(false);
            app.state
                .flash_info("mouse: reporting off — native text selection restored");
        }
        "" | "status" => {
            let want = app.mouse_capture_wanted();
            // Report both halves: they diverge for exactly one loop iteration,
            // and if they ever diverge for longer that's the bug to see.
            let actual = crate::mouse_capture_is_on();
            let note = if want == actual { "" } else { " (applying…)" };
            let src = if app.state.mouse_capture_override.is_some() {
                " (this session)"
            } else {
                ""
            };
            app.state.flash_info(format!(
                "mouse: {}{note}{src} — `:mouse on|off` to change",
                if want { "on" } else { "off" }
            ));
        }
        // Hand control back to `[mouse] capture`, so a config change takes effect
        // again without restarting.
        "auto" | "default" | "config" => {
            app.state.mouse_capture_override = None;
            let want = app.state.active_project().config.mouse.capture;
            app.state.flash_info(format!(
                "mouse: following config ([mouse] capture = {want})"
            ));
        }
        other => app
            .state
            .flash_error(format!("usage: :mouse on|off|auto  (got `{other}`)")),
    }
    Vec::new()
}

/// `:dump-scrollback` — diagnostic for the ^a-v snapshot path. Drains the active
/// pane and writes the snapshot (one line per row) to `spyc-scrollback.txt` in
/// the state directory; useful when content visible on the live pane seems to
/// go missing in the pager — the file's tail shows whether the bytes reach our
/// terminal engine at snapshot time.
pub(super) fn cmd_dump_scrollback(app: &mut App, _args: &str) -> Vec<Effect> {
    app.dump_scrollback_snapshot();
    Vec::new()
}

/// `:yank-lines N` — copy the pane's newest N lines to the clipboard: `ya` for
/// part of it.
pub(super) fn cmd_yank_lines(app: &mut App, args: &str) -> Vec<Effect> {
    match args.parse() {
        Ok(n) if n > 0 => vec![Effect::ReadPaneText {
            kind: PaneTextKind::LastLines(n),
            then: PaneTextSink::Clipboard {
                ok: ClipMsg::PaneLines,
            },
        }],
        _ => {
            app.state
                .flash_error("yank-lines: how many lines? (`:yank-lines 150`)");
            Vec::new()
        }
    }
}

/// `:graveyard` — open the graveyard viewer (the default key was dropped in the
/// keymap slim). Routes through the action so its entry-hint flash fires.
pub(super) fn cmd_graveyard(app: &mut App, _args: &str) -> Vec<Effect> {
    app.apply(&Action::OpenGraveyardView).unwrap_or_default()
}

/// `:images` — the `^a g` gallery of images the focused agent tab received.
pub(super) fn cmd_images(app: &mut App, _args: &str) -> Vec<Effect> {
    app.apply(&Action::OpenImageGallery).unwrap_or_default()
}

// `:activity` / `:longlist` / `:filetype` / `:chmod` — typed entry points for
// features that are losing (or have lost) their default key, so they stay
// reachable and re-bindable (`map KEY command <name>`). Each just runs the
// same `Action` the key fired, returning its effects to the caller.

/// `:archive [info|list|unmount]` — inspect or drop an archive mount. Mounting
/// itself is `Enter` on the archive; this is the management surface.
pub fn cmd_archive(app: &mut App, arg: &str) -> Vec<Effect> {
    app.cmd_archive(arg)
}

/// `:activity` — toggle the activity monitor overlay (was `A`). `:activity dump`
/// instead opens a saveable pager with a per-pane breakdown of how every agent
/// tab's dot is derived (the `:why-status` reasoning for ALL panes at once) —
/// the `source` line is the crux: a live `report_status` self-report vs the
/// output-timing fallback. Easy to yank/save and paste when debugging the dots.
/// `:activity transparent|solid` picks how the overlay paints, and shows it.
pub(super) fn cmd_activity(app: &mut App, args: &str) -> Vec<Effect> {
    use super::activity::HudStyle;
    let (style, name) = match args.trim() {
        "" => return app.apply(&Action::ToggleActivity).unwrap_or_default(),
        "dump" => {
            let mut view = PagerView::new_plain("activity dump", activity_dump_lines(app));
            view.saveable = true;
            app.set_pager(view);
            return Vec::new();
        }
        "transparent" => (HudStyle::Transparent, "transparent"),
        "solid" => (HudStyle::Solid, "solid"),
        other => {
            app.state.flash_error(format!(
                "usage: :activity [dump|transparent|solid]  (got `{other}`)"
            ));
            return Vec::new();
        }
    };
    app.view.activity_style = style;
    app.view.show_activity = true;
    app.state.flash_info(format!("activity monitor: {name}"));
    Vec::new()
}

/// `:agent hud` controls the native strip; `list` / `registry` dump coordination to
/// a saveable pager (the orchestration view, sans a full screen). `list` = each
/// agent tab with its dot + owned scope claims; `registry` = the raw scope
/// registry (all claims + parked-waiter count). Invalid arguments print usage.
pub(super) fn cmd_agent(app: &mut App, args: &str) -> Vec<Effect> {
    let (verb, tail) = args
        .trim()
        .split_once(char::is_whitespace)
        .unwrap_or((args.trim(), ""));
    if verb == "hud" {
        return app.cmd_agent_hud(tail);
    }
    let (title, lines) = match args.trim() {
        "list" => ("agent list", agent_list_lines(app)),
        "registry" => ("agent registry", agent_registry_lines(app)),
        _ => {
            app.state
                .flash_info("usage: :agent list|registry | :agent hud off|compact|full|info|dump");
            return Vec::new();
        }
    };
    let mut view = PagerView::new_plain(title, lines);
    view.saveable = true;
    app.set_pager(view);
    Vec::new()
}

/// Build the `:agent registry` dump — every scope claim, with its owner tab's
/// project while several are open, + the parked-waiter count. Pure read of the
/// Model registry + Runtime waiters.
fn agent_registry_lines(app: &App) -> Vec<String> {
    let now = crate::sysinfo::epoch_secs();
    let mut out = vec![format!(
        "spyc {} (pid {}) — scope registry @ {}",
        crate::VERSION,
        std::process::id(),
        crate::sysinfo::format_now(),
    )];
    if app.state.scope_registry.is_empty() {
        out.push("(no scope claims)".to_string());
    }
    for c in &app.state.scope_registry {
        let age = now.saturating_sub(c.claimed_at_secs);
        let named = app
            .runtime
            .every_tab_set()
            .find_map(|(id, tabs)| {
                let owns = tabs.tabs().iter().any(|t| t.info.claim_owner == c.owner);
                owns.then_some(id)
            })
            .map_or_else(String::new, |id| app.in_project_note(id));
        out.push(String::new());
        out.push(format!(
            "[{}] {}{named} — {}  (claimed {age}s ago)",
            c.id,
            crate::pane::tabs::shown_label(&c.owner_label),
            c.intent.as_str(),
        ));
        out.push(format!("    paths: {}", c.paths.join(", ")));
        if let Some(pr) = &c.pr {
            out.push(format!("    pr: {pr}"));
        }
        if let Some(note) = &c.note {
            out.push(format!("    note: {note}"));
        }
    }
    let waiting = app.runtime.scope_waiters.len();
    if waiting > 0 {
        out.push(String::new());
        out.push(format!("{waiting} agent(s) parked in wait_for_scope_clear"));
    }
    out
}

/// Build the `:agent list` dump — each agent tab, in every project (under each
/// project's heading while several are open), with its activity dot + the
/// scope claims it owns. Pure read of the pane tabs + registry.
fn agent_list_lines(app: &App) -> Vec<String> {
    let mut out = vec![format!(
        "spyc {} — agents @ {}",
        crate::VERSION,
        crate::sysinfo::format_now(),
    )];
    let projects = app.tabs_by_project();
    let several = projects.len() > 1;
    for (heading, tabs) in projects {
        if several {
            out.push(String::new());
            out.push(heading);
        }
        match tabs {
            Some(tabs) => {
                let agents = agent_lines(app, tabs);
                if several && agents.is_empty() {
                    out.push("(no agents)".to_string());
                }
                out.extend(agents);
            }
            None => out.push("(no panes open)".to_string()),
        }
    }
    out
}

/// `:agent list`'s lines for one project's tabs: each agent, its dot and the
/// scope it claims.
fn agent_lines(app: &App, tabs: &crate::pane::PaneTabs) -> Vec<String> {
    use crate::state::sessions::AgentKind;
    let mut out = Vec::new();
    let active = tabs.active_index();
    for (i, e) in tabs.tabs().iter().enumerate() {
        let info = &e.info;
        if info.agent().kind() == AgentKind::Other {
            continue; // non-agent tab: no dot, no coordination role
        }
        let marker = if i == active { '*' } else { ' ' };
        out.push(String::new());
        out.push(format!(
            "{marker}[{}] {}  dot={}",
            i + 1,
            info.shown_label(),
            info.activity.name(),
        ));
        let claims: Vec<&str> = app
            .state
            .scope_registry
            .iter()
            .filter(|c| c.owner == info.claim_owner)
            .flat_map(|c| c.paths.iter().map(String::as_str))
            .collect();
        if claims.is_empty() {
            out.push("    scope: (none)".to_string());
        } else {
            out.push(format!("    scope: {}", claims.join(", ")));
        }
    }
    out
}

/// `:longlist` — long `ls -lh`-style listing of the selection (was `L`).
pub(super) fn cmd_longlist(app: &mut App, _args: &str) -> Vec<Effect> {
    app.apply(&Action::LongList).unwrap_or_default()
}

/// `:filetype` — run `file(1)` on the selection (was `f`).
pub(super) fn cmd_filetype(app: &mut App, _args: &str) -> Vec<Effect> {
    app.apply(&Action::FileType).unwrap_or_default()
}

/// `:chmod` — `chmod +x` the selection (was `^X`).
pub(super) fn cmd_chmod(app: &mut App, _args: &str) -> Vec<Effect> {
    app.apply(&Action::ChmodAdd('x')).unwrap_or_default()
}

/// `:setenv NAME=VALUE` sets the variable as the prompt would; a bare
/// `:setenv` opens the prompt. `:set` is for app settings (`:set sort=…`),
/// so the env-var setter gets its own command.
pub(super) fn cmd_setenv(app: &mut App, args: &str) -> Vec<Effect> {
    if args.is_empty() {
        return app.apply(&Action::SetEnvPrompt).unwrap_or_default();
    }
    app.state.dispatch_prompt(&super::PromptKind::SetEnv, args);
    Vec::new()
}

/// `:unsetenv NAME` takes back a variable `:setenv` set in this project.
pub(super) fn cmd_unsetenv(app: &mut App, args: &str) -> Vec<Effect> {
    let name = args.trim();
    if name.is_empty() {
        app.state.flash_error("unsetenv: expected NAME");
    } else if app.state.active_project_mut().env.unset(name) {
        app.state.flash_info(format!("unsetenv {name}"));
    } else {
        app.state
            .flash_error(format!("unsetenv: :setenv set no {name} in this project"));
    }
    Vec::new()
}

impl App {
    /// Keep spyc's own reads of `:setenv`'s variables
    /// ([`crate::envset::var`]) on the project in view.
    pub(super) fn settle_env(&self) {
        crate::envset::follow(&self.state.active_project().env);
    }
}

/// Outcome of parsing an optional numeric task-id `:command` argument.
enum TaskIdArg {
    /// No argument — use the command's "most-recent / default" path.
    Default,
    /// A valid numeric id.
    Id(u32),
    /// Non-numeric arg — `parse_task_id_arg` has already flashed the error;
    /// the caller should no-op.
    Invalid,
}

/// Parse the optional task-id argument shared by `:fg` / `:task` /
/// `:task-to-pane` / `:pause` / `:resume`. On a non-numeric arg, flashes
/// "`cmd`: expected task id (got …)" and returns [`TaskIdArg::Invalid`].
fn parse_task_id_arg(app: &mut App, args: &str, cmd: &str) -> TaskIdArg {
    if args.is_empty() {
        TaskIdArg::Default
    } else if let Ok(id) = args.parse::<u32>() {
        TaskIdArg::Id(id)
    } else {
        app.state
            .flash_error(format!("{cmd}: expected task id (got {args:?})"));
        TaskIdArg::Invalid
    }
}

/// `:fg [N]` — bring a backgrounded task back to the foreground. No arg =
/// most-recently-backgrounded task; numeric arg = id.
pub(super) fn cmd_fg(app: &mut App, args: &str) -> Vec<Effect> {
    match parse_task_id_arg(app, args, "fg") {
        TaskIdArg::Default => app.foreground_task(None),
        TaskIdArg::Id(id) => app.foreground_task(Some(id)),
        TaskIdArg::Invalid => {}
    }
    Vec::new()
}

/// `:task-to-pane [N]` — promote a backgrounded `!` task to a new pane tab. The
/// pty keeps running through the transition; we attach a terminal engine and
/// register it in `pane_tabs`. No arg = most-recent task; numeric arg = id.
pub(super) fn cmd_task_to_pane(app: &mut App, args: &str) -> Vec<Effect> {
    match parse_task_id_arg(app, args, "task-to-pane") {
        TaskIdArg::Default => app.promote_task_to_pane(None),
        TaskIdArg::Id(id) => app.promote_task_to_pane(Some(id)),
        TaskIdArg::Invalid => {}
    }
    Vec::new()
}

/// `:task-drop [N]` — `App::drop_task`.
pub(super) fn cmd_task_drop(app: &mut App, args: &str) -> Vec<Effect> {
    match parse_task_id_arg(app, args, "task-drop") {
        TaskIdArg::Default => app.drop_task(None),
        TaskIdArg::Id(id) => app.drop_task(Some(id)),
        TaskIdArg::Invalid => {}
    }
    Vec::new()
}

/// `:exec` — run the executable under the cursor as a `!` capture.
pub(super) fn cmd_exec(app: &mut App, args: &str) -> Vec<Effect> {
    if !args.is_empty() {
        app.state
            .flash_error("exec takes no arguments: it runs the file under the cursor");
        return Vec::new();
    }
    app.apply(&crate::keymap::Action::ExecuteEntry)
        .unwrap_or_else(|e| {
            app.state.flash_error(format!("exec: {e:#}"));
            Vec::new()
        })
}

/// `:pane-to-task [N]` — demote a pane tab to a background task (inverse of
/// `:task-to-pane`). The pty keeps running; we stop displaying it. No arg =
/// active tab; numeric arg = 1-indexed tab number (matches the `[1]` `[2]`
/// divider labels).
pub(super) fn cmd_pane_to_task(app: &mut App, args: &str) -> Vec<Effect> {
    if args.is_empty() {
        app.demote_pane_to_task();
        return Vec::new();
    }
    match args.parse::<usize>() {
        Ok(n) if n >= 1 => {
            let idx = n - 1;
            let len = app
                .runtime
                .project()
                .pane_tabs
                .as_ref()
                .map_or(0, PaneTabs::len);
            if idx >= len {
                app.state
                    .flash_error(format!("pane-to-task: no tab #{n} (have {len})"));
            } else {
                if let Some(tabs) = app.runtime.project_mut().pane_tabs.as_mut() {
                    tabs.switch_to(idx);
                }
                app.demote_pane_to_task();
            }
        }
        _ => app
            .state
            .flash_error(format!("pane-to-task: expected tab number (got {args:?})")),
    }
    Vec::new()
}

/// `:grep <pattern>` — project-wide content search. Walks PROJECT_HOME (or the
/// current listing dir if unset), gitignore-aware; results stream into a pager
/// as `path:line:col: text` so gf/gF jumps to the file.
pub(super) fn cmd_grep(app: &mut App, args: &str) -> Vec<Effect> {
    if args.is_empty() {
        app.state.flash_error("grep: pattern required");
    } else if app.state.mounts.contains(&app.state.cur().listing.dir) {
        // The searcher walks real directories, and a mount has none — searching
        // from here would report "no matches" for an archive full of them.
        app.state
            .flash_error("archive: grep is not available inside an archive");
    } else {
        app.open_grep_pager(args);
    }
    Vec::new()
}

/// `:task [N]` — open the task viewer (peek mode). No arg picks the most-recent
/// task; numeric arg targets a specific id.
pub(super) fn cmd_task(app: &mut App, args: &str) -> Vec<Effect> {
    match parse_task_id_arg(app, args, "task") {
        TaskIdArg::Default => app.open_task_viewer(None),
        TaskIdArg::Id(id) => app.open_task_viewer(Some(id)),
        TaskIdArg::Invalid => {}
    }
    Vec::new()
}

/// `:pause [N]` — pause a backgrounded task via SIGSTOP to its process group.
/// No arg = most-recent task; numeric = id.
pub(super) fn cmd_pause(app: &mut App, args: &str) -> Vec<Effect> {
    match parse_task_id_arg(app, args, "pause") {
        TaskIdArg::Default => app.pause_task(None),
        TaskIdArg::Id(id) => app.pause_task(Some(id)),
        TaskIdArg::Invalid => Vec::new(),
    }
}

/// `:resume [N]` — resume a paused backgrounded task via SIGCONT.
pub(super) fn cmd_resume(app: &mut App, args: &str) -> Vec<Effect> {
    match parse_task_id_arg(app, args, "resume") {
        TaskIdArg::Default => app.resume_task(None),
        TaskIdArg::Id(id) => app.resume_task(Some(id)),
        TaskIdArg::Invalid => Vec::new(),
    }
}

/// `:bprev` — step the pager buffer history backward (older).
pub(super) fn cmd_bprev(app: &mut App, _args: &str) -> Vec<Effect> {
    if let Some(mut current) = app.view.project_mut().pager.take() {
        // A flash describes the keypress that set it, so it must not ride into
        // history and resurface when this view is restored.
        current.flash = None;
        let msg = match app.view.project_mut().pager_history.go_back(current) {
            Ok(prev) => {
                app.view.project_mut().pager = Some(prev);
                app.view.needs_full_repaint = true;
                let back = app.view.project().pager_history.back_len();
                let fwd = app.view.project().pager_history.forward_len();
                format!("buffer ←{back} →{fwd}")
            }
            Err(current) => {
                // At the start of history -- keep the current pager
                // visible instead of closing it.
                app.view.project_mut().pager = Some(current);
                "no older buffers".to_string()
            }
        };
        pager_flash(app, msg);
    } else if let Some(prev) = app.view.project_mut().pager_history.pop_back() {
        app.view.project_mut().pager = Some(prev);
        app.view.needs_full_repaint = true;
        let msg = format!("buffer ←{}", app.view.project().pager_history.back_len());
        pager_flash(app, msg);
    } else {
        // No pager opened, so the user is looking at the list -- status bar.
        app.state.flash_info("no buffers in history");
    }
    Vec::new()
}

/// Land a buffer-history message on the pager the command just installed, not
/// the file-list status bar it is drawn over (#166).
fn pager_flash(app: &mut App, msg: String) {
    if let Some(view) = app.view.project_mut().pager.as_mut() {
        view.flash = Some(msg);
    }
}

/// `:bnext` — step the pager buffer history forward (newer).
pub(super) fn cmd_bnext(app: &mut App, _args: &str) -> Vec<Effect> {
    if let Some(mut current) = app.view.project_mut().pager.take() {
        current.flash = None;
        let msg = match app.view.project_mut().pager_history.go_forward(current) {
            Ok(next) => {
                app.view.project_mut().pager = Some(next);
                app.view.needs_full_repaint = true;
                let back = app.view.project().pager_history.back_len();
                let fwd = app.view.project().pager_history.forward_len();
                format!("buffer ←{back} →{fwd}")
            }
            Err(current) => {
                app.view.project_mut().pager = Some(current);
                "no newer buffers".to_string()
            }
        };
        pager_flash(app, msg);
    } else {
        // Nothing on screen to flash into -- status bar is the only surface.
        app.state.flash_info("no pager open");
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::ui::pager::PagerView;

    fn app_with_pager() -> App {
        let mut app = App::test_app(std::env::temp_dir());
        app.view.project_mut().pager = Some(PagerView::new_plain("t", vec!["line".to_string()]));
        app
    }

    /// Picking a style shows the monitor in it; a bad argument changes nothing
    /// instead of toggling the overlay as a bare `:activity` would.
    #[test]
    fn activity_style_argument_sets_the_style_and_shows_the_monitor() {
        use crate::app::activity::HudStyle;
        let mut app = App::test_app(std::env::temp_dir());
        assert_eq!(app.view.activity_style, HudStyle::Transparent, "default");

        app.dispatch_command("activity solid");
        assert!(app.view.show_activity);
        assert_eq!(app.view.activity_style, HudStyle::Solid);

        app.dispatch_command("activity transparent");
        assert!(app.view.show_activity, "a style never hides the monitor");
        assert_eq!(app.view.activity_style, HudStyle::Transparent);

        app.view.show_activity = false;
        app.dispatch_command("activity bogus");
        assert!(!app.view.show_activity, "a bad argument must not toggle");
        assert_eq!(app.view.activity_style, HudStyle::Transparent);
        let flash = app.state.flash.as_ref().map(|f| f.text.as_str());
        assert!(
            flash.is_some_and(|t| t.contains("usage: :activity")),
            "{flash:?}"
        );
    }

    /// #166: with a pager on screen the status bar is occluded by it, so the
    /// end-of-history report has to land in the pager.
    #[test]
    fn bprev_bnext_at_the_edges_flash_in_the_pager_not_the_status_bar() {
        for (cmd, msg) in [("bprev", "no older buffers"), ("bnext", "no newer buffers")] {
            let mut app = app_with_pager();
            let fx = app.dispatch_command(cmd);
            assert!(fx.is_empty(), ":{cmd} effects: {fx:?}");
            assert_eq!(
                app.view
                    .project()
                    .pager
                    .as_ref()
                    .and_then(|v| v.flash.as_deref()),
                Some(msg),
                ":{cmd}"
            );
            assert!(
                app.state.flash.is_none(),
                ":{cmd} must not flash the occluded status bar: {:?}",
                app.state.flash
            );
        }
    }

    /// Reopening a buffer from the list reports into the pager it just opened.
    #[test]
    fn bprev_reopening_from_the_list_flashes_in_the_reopened_pager() {
        let mut app = App::test_app(std::env::temp_dir());
        app.view
            .project_mut()
            .pager_history
            .push(PagerView::new_plain("older", vec!["a".to_string()]));
        app.dispatch_command("bprev");
        assert_eq!(
            app.view
                .project()
                .pager
                .as_ref()
                .and_then(|v| v.flash.as_deref()),
            Some("buffer ←0")
        );
        assert!(app.state.flash.is_none(), "{:?}", app.state.flash);
    }

    /// The deliberate exception: no pager opens, so the user is looking at the
    /// list and the status bar is the only surface that can carry the message.
    #[test]
    fn buffer_commands_with_no_pager_to_open_stay_on_the_status_bar() {
        for (cmd, msg) in [
            ("bprev", "no buffers in history"),
            ("bnext", "no pager open"),
        ] {
            let mut app = App::test_app(std::env::temp_dir());
            app.dispatch_command(cmd);
            assert!(app.view.project().pager.is_none(), ":{cmd} opened nothing");
            assert_eq!(
                app.state.flash.as_ref().map(|f| f.text.as_str()),
                Some(msg),
                ":{cmd} belongs on the status bar"
            );
        }
    }
}
