//! `AppState` command/prompt dispatch: `dispatch_command` (the `:`-command
//! pure transition) and `dispatch_prompt`. Split from `state` verbatim.

use std::path::PathBuf;

use crate::app::command_table::{CmdLayer, command_layer, setenv_name, unknown_command};
use crate::app::{Effect, Mode, Prompt, PromptKind};

use super::{AppState, CommandResult, PromptResult};

impl AppState {
    /// Apply a `limit` token to the focused column's temp filter — the single
    /// source shared by the `=` prompt (`PromptKind::Limit`) and the `:limit`
    /// command so they can't drift. Tokens: empty clears, `!` = picks only,
    /// `git`/`g` = git changes, `h`/`harpoon` = harpoon, anything else = a
    /// literal glob. Flashes the outcome. Returns `true` when the filter changed
    /// and the rows should rebuild; `false` on an error that left it untouched
    /// (empty harpoon / not in a git repo).
    fn apply_limit_token(&mut self, token: &str) -> bool {
        match token {
            "" => {
                self.cur_mut().temp_filter = None;
                self.flash_info("limit cleared");
            }
            "!" => {
                self.cur_mut().temp_filter = Some("!".to_string());
                self.flash_info("limit: picks only");
            }
            "h" | "harpoon" => {
                if self.cur().harpoon_filter_set.is_empty() {
                    self.flash_error(
                        "harpoon is empty (no repo or PROJECT_HOME); nothing to \
                         filter",
                    );
                    return false;
                }
                self.cur_mut().temp_filter = Some("h".to_string());
                self.flash_info("limit: harpoon");
            }
            "git" | "g" => {
                if self.cur().git.files.is_empty() {
                    self.flash_error("not in a git repository (or no changes)");
                    return false;
                }
                self.cur_mut().temp_filter = Some("git".to_string());
                self.flash_info("limit: git changes");
            }
            pat => {
                self.cur_mut().temp_filter = Some(pat.to_string());
                self.flash_info(format!("limit: {pat}"));
            }
        }
        true
    }

    /// Handle the pure-domain arms of `:` commands.
    ///
    /// (See [`COMMAND_TABLE`] for the canonical registry of base names — the
    /// `NotHandled` routing at the bottom of this fn derives from it, so the
    /// two can't drift.)
    ///
    /// Returns `CommandResult::Handled` when the command was fully processed,
    /// `CommandResult::OpenPager` when the caller should open the pager with
    /// the supplied lines, or `CommandResult::NotHandled` when the caller
    /// (which owns the terminal) must process it.
    pub fn dispatch_command(&mut self, input: &str) -> CommandResult {
        let input = input.trim();
        if input.is_empty() {
            return CommandResult::Handled;
        }

        // :q / :quit — defer to App so the path matches Action::Quit
        // exactly (double-tap confirm, running-process warning, and
        // save_session on confirm). Setting should_quit from
        // pure-domain would skip pane teardown + session persistence.
        // The typed `Quit` variant forces the App-side match to
        // handle it; dropping that arm is a compile error.
        if input == "q" || input == "quit" {
            return CommandResult::Quit;
        }
        // Bare `:detach` and `:detach project` are the App's (`project_move`).

        // :limit [token] — shares `apply_limit_token` with the `=` prompt
        // (`PromptKind::Limit`) so `:limit git` / `:limit h` behave exactly like
        // `=git` / `=h` (the git-changes / harpoon filters), not literal globs.
        if input == "limit" || input == "limit " {
            if self.apply_limit_token("") {
                self.rebuild_rows_keeping_cursor();
            }
            return CommandResult::Handled;
        }
        if let Some(pat) = input.strip_prefix("limit ") {
            if self.apply_limit_token(pat.trim()) {
                self.rebuild_rows_keeping_cursor();
            }
            return CommandResult::Handled;
        }

        // :cd [<path>] — chdir via `Effect::ChangeDir` (the
        // `CommandResult::Post` carrier keeps this pure-domain arm free of the
        // blocking listing read, which a worker makes;
        // a failure flashes `"cd: {e}"`).
        if input == "cd" {
            // Honour a `:setenv HOME=…` override (consistent with `gh`/Home and
            // the shell spawn); envset::var falls back to the real environment.
            let home = crate::envset::var("HOME").unwrap_or_else(|| "/".into());
            return CommandResult::Post(vec![Effect::ChangeDir {
                path: PathBuf::from(home),
                focus: None,
                on_ok: None,
                err_prefix: "cd",
            }]);
        }
        if let Some(raw) = input.strip_prefix("cd ") {
            let raw = raw.trim();
            if raw.is_empty() {
                self.flash_error("cd: missing path");
                return CommandResult::Handled;
            }
            return CommandResult::Post(vec![Effect::ChangeDir {
                path: self.path_here(raw),
                focus: None,
                on_ok: None,
                err_prefix: "cd",
            }]);
        }

        // :sort [mode]
        if input == "sort" {
            self.flash_info(format!("sort: {}", self.cur().sort_order));
            return CommandResult::Handled;
        }
        if let Some(rest) = input.strip_prefix("sort ") {
            let rest = rest.trim();
            // `:sort reverse` / `:sort -` toggles direction.
            if rest == "reverse" || rest == "-" {
                self.cur_mut().sort_reversed = !self.cur().sort_reversed;
                self.apply_sort();
                self.flash_info(format!(
                    "sort: {}{}",
                    self.cur().sort_order,
                    if self.cur().sort_reversed {
                        " (reversed)"
                    } else {
                        ""
                    },
                ));
                return CommandResult::Handled;
            }
            match crate::fs::listing::SortMode::parse(rest) {
                Some(mode) => {
                    self.cur_mut().sort_order = mode;
                    self.apply_sort();
                    self.flash_info(format!(
                        "sort: {mode}{}",
                        if self.cur().sort_reversed {
                            " (reversed)"
                        } else {
                            ""
                        },
                    ));
                }
                None => self.flash_error(unknown_sort_mode(rest)),
            }
            return CommandResult::Handled;
        }

        // :version
        if input == "version" {
            self.flash_info(format!("\u{1f336}\u{fe0f} spyc {}", crate::VERSION));
            return CommandResult::Handled;
        }

        // :whoami — flash user@host.
        if input == "whoami" {
            self.flash_info(self.user_host.clone());
            return CommandResult::Handled;
        }

        // :startdir [.|<path>] — manage the `` ` `` jump target.
        if input == "startdir" {
            self.flash_start_dir();
            return CommandResult::Handled;
        }
        if let Some(arg) = input.strip_prefix("startdir ") {
            match self.resolve_dir_arg(arg.trim()) {
                Ok(canon) => self.move_start_dir(canon),
                Err(e) => self.flash_error(format!("startdir: {e:#}")),
            }
            return CommandResult::Handled;
        }

        // :project [.|<path>|clear] — manage PROJECT_HOME.
        if input == "project" {
            self.flash_info(format!("PROJECT_HOME: {}", self.project_home_display()));
            return CommandResult::Handled;
        }
        if let Some(arg) = input.strip_prefix("project ") {
            return self.project_command(arg);
        }

        if let Some(done) = self.cmd_name(input) {
            return done;
        }

        // :marks
        if input == "marks" {
            if self.marks.entries.is_empty() {
                self.flash_info("no marks set");
                return CommandResult::Handled;
            }
            return CommandResult::OpenPager {
                title: "marks".to_string(),
                lines: self.marks_listed(),
            };
        }

        // :set key=value
        if input == "set" {
            self.flash_error("usage: :set key=value");
            return CommandResult::Handled;
        }
        if let Some(assignment) = input.strip_prefix("set ") {
            let assignment = assignment.trim();
            if let Some((key, value)) = assignment.split_once('=') {
                let key = key.trim();
                let value = value.trim();
                match key {
                    "sort" => match crate::fs::listing::SortMode::parse(value) {
                        Some(mode) => {
                            self.cur_mut().sort_order = mode;
                            self.apply_sort();
                            self.flash_info(format!("sort={mode}"));
                        }
                        None => self.flash_error(format!("invalid sort mode: {value}")),
                    },
                    "flags" => match crate::ui::status_flags::FlagsMode::parse(value) {
                        Some(mode) => {
                            self.status_flags_override = Some(mode);
                            self.flash_info(format!("flags={mode}"));
                        }
                        None => self.flash_error(format!(
                            "invalid flags mode: {value} (auto, short or full)"
                        )),
                    },
                    _ => self.flash_error(format!("unknown setting: {}", setenv_name(key))),
                }
            } else {
                self.flash_error("usage: :set key=value");
            }
            return CommandResult::Handled;
        }

        // Symbol-prefixed shell commands (free-form args) are App-handled;
        // they don't name-complete and aren't in the registry.
        if input.starts_with('!') || input.starts_with(';') {
            return CommandResult::NotHandled;
        }

        // Named commands: the registry decides. An `App`-layer name passes
        // through for `App::dispatch_command`; a `Pure`-layer name matched its
        // arm above and already returned, so it can't reach here. Anything not
        // in the table is genuinely unknown.
        let name = input.split_whitespace().next().unwrap_or("");
        if matches!(command_layer(name), Some(CmdLayer::App)) {
            return CommandResult::NotHandled;
        }

        self.flash_error(unknown_command(input));
        CommandResult::Handled
    }

    /// Pick each entry of the list whose name the glob `pattern` matches.
    fn pick_matching(&mut self, pattern: &str) {
        match glob::Pattern::new(pattern) {
            Ok(pat) => {
                // Collect first: the entries read borrows `cur()`, which
                // would clash with the `cur_mut()` insert in the loop body.
                let matched: Vec<std::path::PathBuf> = self
                    .cur()
                    .listing
                    .entries
                    .iter()
                    .filter(|e| pat.matches(&e.name))
                    .map(|e| e.path.clone())
                    .collect();
                for path in &matched {
                    self.cur_mut().picks.insert(path);
                }
                self.cur_mut().list_generation = self.cur().list_generation.wrapping_add(1);
            }
            // Don't swallow an invalid glob — tell the user why nothing
            // got picked instead of silently no-op'ing.
            Err(e) => self.flash_error(format!("bad pattern: {e:#}")),
        }
    }

    /// Handle the pure-domain arms of prompt submission.
    ///
    /// Returns `PromptResult::Handled` when fully processed, or
    /// `PromptResult::NotHandled` when the caller must handle it (terminal I/O).
    pub fn dispatch_prompt(&mut self, kind: &PromptKind, buffer: &str) -> PromptResult {
        match kind {
            PromptKind::PatternPick if self.list_has_moved() => {
                self.flash_info("nothing picked: the folder has changed");
                PromptResult::Handled
            }
            PromptKind::PatternPick => {
                self.pick_matching(buffer);
                PromptResult::Handled
            }
            PromptKind::Search { .. } => {
                if !buffer.is_empty() {
                    self.last_search = Some(buffer.to_string());
                }
                PromptResult::Handled
            }
            PromptKind::SetEnv => {
                self.set_env(buffer.trim());
                PromptResult::Handled
            }
            PromptKind::Limit => {
                if self.apply_limit_token(buffer.trim()) {
                    self.rebuild_rows_keeping_cursor();
                }
                PromptResult::Handled
            }
            PromptKind::PaneNewTabCmd { ask_cwd } => {
                let cmd = buffer.trim().to_string();
                let there = self.far_folder();
                if cmd.is_empty() {
                    if let Some((host, _)) = there {
                        let host = spyc_jar::clean::shown_name(&host);
                        self.flash_info(format!(
                            "no command given (:tab alone opens your shell on {host})"
                        ));
                    }
                    return PromptResult::Handled;
                }
                self.pending_new_tab_cmd = Some(cmd);
                // `^a c`: the App starts the tab in `[pane] new_tab_cwd`.
                if !*ask_cwd {
                    return PromptResult::NotHandled;
                }
                // `^a C` is for somewhere other than `^a c`'s directory, so it
                // offers the focused column's worktree root (`gw`'s target), or on
                // another host the folder shown.
                let (question, cwd_default) = there.map_or_else(
                    || {
                        let root = self.pane_cwd_for(crate::config::NewTabCwd::WorktreeRoot);
                        ("tab folder: ".to_string(), root.display().to_string())
                    },
                    |(host, folder)| {
                        let host = spyc_jar::clean::shown_name(&host);
                        let folder = folder.to_string_lossy().into_owned();
                        (format!("tab folder on {host}: "), folder)
                    },
                );
                let mut p = Prompt::shell(PromptKind::PaneNewTabCwd, question);
                p.buffer.clone_from(&cwd_default);
                if let Some(ed) = p.editor.as_mut() {
                    ed.set_content(&cwd_default);
                }
                self.mode = Mode::Prompting(p);
                PromptResult::Handled
            }
            PromptKind::RemoveConfirm
            | PromptKind::HookConsent { .. }
            | PromptKind::SkillUpdate { .. }
            | PromptKind::ProjectTabsConsent { .. }
            | PromptKind::ClosePane
            | PromptKind::QuitConfirm
            | PromptKind::LeaveConfirm(_)
            | PromptKind::CloseProject(_)
            | PromptKind::PipeConfirm { .. }
            | PromptKind::ReplaceConfirm(..)
            | PromptKind::RestoreElsewhere(..)
            | PromptKind::RestartPane
            | PromptKind::LuaRunaway
            | PromptKind::OlderUpgrade
            | PromptKind::TakeSession
            | PromptKind::DisconnectHost(_)
            | PromptKind::StartHeld { .. }
            | PromptKind::OrphanJars { .. }
            | PromptKind::OrphanJarsDiscard { .. }
            | PromptKind::ArchiveMountConfirm { .. }
            | PromptKind::ArchiveWriteConfirm { .. }
            | PromptKind::BoardClearConfirm(_)
            | PromptKind::DropClaims(_)
            | PromptKind::BoardTakeOffConfirm(_)
            | PromptKind::GraveyardPurgeAllConfirm(_) => PromptResult::Handled,
            // These need terminal/overlay/pager — caller handles them.
            // Terminal-touching — handled by `App::dispatch_prompt`.
            // Jump / MakeDir / Worktree* do unbounded blocking IO (chdir,
            // create_dir_all, git shell-outs); keeping them out of this
            // pure-domain producer is the Stage-3 de-IO. The rest spawn
            // panes / pagers / editors.
            PromptKind::NewFile
            | PromptKind::ShellCmd
            | PromptKind::ShellCmdCaptured
            | PromptKind::CopyTo
            | PromptKind::MoveTo
            | PromptKind::PaneNewTabCwd
            | PromptKind::ProjectOpen
            | PromptKind::PaneRenameTab
            | PromptKind::Command
            | PromptKind::Jump
            | PromptKind::MakeDir
            | PromptKind::WorktreeNewBranch
            | PromptKind::WorktreeDeleteConfirm(_) => PromptResult::NotHandled,
        }
    }
}

/// What `:sort` says of `typed`, which may be a command typed after it.
fn unknown_sort_mode(typed: &str) -> String {
    let got = crate::shell::assignments::without_values(typed);
    format!("unknown sort mode: {got} (name|size|mtime|ext|reverse)")
}

impl AppState {
    /// `:setenv [-p] NAME=VALUE`: the variable is the project's own, which
    /// `crate::envset` hands to every program it starts; `-p` saves it too.
    fn set_env(&mut self, line: &str) {
        let (save, line) = match line.strip_prefix("-p") {
            Some(rest) if rest.is_empty() || rest.starts_with(char::is_whitespace) => {
                (true, rest.trim_start())
            }
            _ => (false, line),
        };
        let Some((name, value)) = line.split_once('=') else {
            if !line.is_empty() || save {
                self.flash_error("setenv: expected NAME=VALUE");
            }
            return;
        };
        let name = name.trim();
        if name.is_empty() {
            self.flash_error("setenv: missing variable name");
            return;
        }
        // No name holds a blank: what follows it is the value, typed with no
        // `=` before it, and a `=` in that value.
        if name.contains(char::is_whitespace) {
            self.flash_error("setenv: expected NAME=VALUE");
            return;
        }
        self.active_project_mut().env.set(name, value, save);
        // The name alone: a flash is written to the session's event log.
        self.flash_info(if save {
            format!("setenv {name}: saved as plain text, so not for secrets")
        } else {
            format!("setenv {name}")
        });
    }
}

impl AppState {
    /// `:name [NEW]`: rename the session (`Effect::NameSession`), or show its
    /// name when bare.
    fn cmd_name(&mut self, input: &str) -> Option<CommandResult> {
        if input == "name" {
            self.flash_info(format!("session name: {}", self.session_display()));
            return Some(CommandResult::Handled);
        }
        let arg = input.strip_prefix("name ")?;
        match crate::state::session_names::normalize(arg) {
            Some(name) if self.session_name.as_deref() == Some(name.as_str()) => {
                self.flash_info(format!("session name: {name}"));
                Some(CommandResult::Handled)
            }
            Some(name) => Some(CommandResult::Post(vec![Effect::NameSession { name }])),
            None => {
                self.flash_error("name: use at least one letter from a to z, or a number");
                Some(CommandResult::Handled)
            }
        }
    }
}
