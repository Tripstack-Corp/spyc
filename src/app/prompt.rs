//! The one-line input prompt: `Prompt` (kind + prefix + buffer +
//! optional vi line editor) and `PromptKind` (the full vocabulary of
//! prompt contexts). Re-exported from `crate::app` so the
//! `super::{Prompt, PromptKind}` imports in `state`/`route` keep resolving. The
//! `simple`/`shell` ctors are `pub` because both `app` and its sibling `state`
//! module construct prompts.
//!
//! The `impl App` block holds the submit/cancel methods: `cancel_prompt` and
//! `dispatch_prompt` (the terminal-touching half of prompt submission; the
//! pure-domain half lives in `AppState::dispatch_prompt`). Tab completion is
//! `tab_completion`'s.

use crate::keymap::Resolver;
use crate::shell;
use crate::ui::line_edit::LineEditor;

use super::state::folder::AskedOn;
use super::unseen_ends::AnsweredBy;
use super::worktree_ops::WorktreeAnswer;
use super::{App, Effect, Mode, state};

pub struct Prompt {
    pub kind: PromptKind,
    pub prefix: String,
    pub buffer: String,
    /// When set, this prompt uses the vi line editor with history.
    pub editor: Option<LineEditor>,
    /// What an empty buffer submits, drawn dimmed in its place (`J` offers
    /// the last path the pane printed). Typing hides it; `→`/`End` on the
    /// empty buffer loads it for editing. Honoured by the vi-editor prompts. At a
    /// single-key confirm it is a word to the user, and nothing submits it.
    pub suggestion: Option<String>,
    /// Which input answers it, for a single-key confirm.
    pub answered_by: AnsweredBy,
    /// The folder and selection its answer is for, once the input that opened
    /// it is dealt with.
    pub asked_on: Option<Box<AskedOn>>,
}

impl Prompt {
    /// Simple prompt (pattern pick, search, jump, etc.) — no vi editing.
    pub fn simple(kind: PromptKind, prefix: impl Into<String>) -> Self {
        Self {
            kind,
            prefix: prefix.into(),
            buffer: String::new(),
            editor: None,
            suggestion: None,
            answered_by: AnsweredBy::Any,
            asked_on: None,
        }
    }

    /// This single-key confirm, answered only by input read after a frame has
    /// shown it: a key typed ahead of it answers nothing.
    pub(super) fn answered_once_drawn(mut self) -> Self {
        self.answered_by = AnsweredBy::NoneYet;
        self
    }

    /// This single-key confirm, which replaces files: a yes only from hands that were still
    /// since a frame has shown it (`file_ops::still`). `chord`, half typed in the list, was
    /// dropped for it.
    pub(super) fn answered_once_still(mut self, chord: Resolver) -> Self {
        self.answered_by = AnsweredBy::once_still(chord);
        self
    }

    /// Hold this question, up already, until a frame shows it. The pop-ups
    /// about jars no spyc owns do that by a count of their own
    /// (`orphan_jars`).
    pub(super) fn hold_until_drawn(&mut self) {
        if !matches!(
            self.kind,
            PromptKind::OrphanJars { .. } | PromptKind::OrphanJarsDiscard { .. }
        ) {
            self.answered_by.hold_until_drawn();
        }
    }

    /// Shell prompt (`!` / `;`) — vi line editor with history support.
    pub fn shell(kind: PromptKind, prefix: impl Into<String>) -> Self {
        Self {
            kind,
            prefix: prefix.into(),
            buffer: String::new(),
            editor: Some(LineEditor::new()),
            suggestion: None,
            answered_by: AnsweredBy::Any,
            asked_on: None,
        }
    }

    /// The renderer's view of this prompt. One constructor for the draw and
    /// for the layout's height reservation, so the two can't wrap differently: both go
    /// through [`super::App::prompt_line`], which knows the `outcome`.
    pub fn line<'a>(
        &'a self,
        theme: &'a crate::ui::theme::Theme,
        outcome: Option<String>,
    ) -> crate::ui::prompt::PromptLine<'a> {
        crate::ui::prompt::PromptLine {
            prefix: &self.prefix,
            buffer: &self.buffer,
            theme,
            cursor_pos: self.editor.as_ref().map(|e| e.cursor),
            vi_mode: self.editor.as_ref().map(|e| e.mode),
            suggestion: self.suggestion.as_deref(),
            outcome,
        }
    }
}

pub enum PromptKind {
    PatternPick,
    ShellCmd,
    /// Incremental search. `saved_cursor` is where the cursor was when `/`
    /// was pressed, so Esc can restore it.
    Search {
        saved_cursor: usize,
    },
    Jump,
    CopyTo,
    MoveTo,
    MakeDir,
    NewFile,
    /// Confirm removal. Only a single `y`/`Y` keypress proceeds; anything
    /// else (including Enter/Esc) cancels.
    RemoveConfirm,
    /// Confirm purge-all from the graveyard view (cascade
    /// everything to system trash). Same single-key shape as
    /// RemoveConfirm; routed separately because the verb and
    /// destination are different. Holds the entries there were as it asked:
    /// one buried since is kept.
    GraveyardPurgeAllConfirm(Vec<crate::state::graveyard::Entry>),
    /// Confirm taking every post off this board, `:board clear`.
    BoardClearConfirm(crate::agent::board_posts::Whose),
    /// Confirm taking this thread off the board in view, `x` there.
    BoardTakeOffConfirm(crate::state::boards::TakeOff),
    /// Confirm dropping an agent's claims on a file, by their ids: the row of
    /// a claimed file's menu (#2818).
    DropClaims(Vec<u64>),
    SetEnv,
    /// `!` — capture command output with ANSI colours, show in in-app pager.
    ShellCmdCaptured,
    /// New pane tab step 1: command to run. `ask_cwd` (`^a C`) asks for the
    /// working directory next; without it (`^a c`) the tab opens in
    /// `[pane] new_tab_cwd`.
    PaneNewTabCmd {
        ask_cwd: bool,
    },
    /// New pane tab step 2 (`^a C` only): working directory.
    PaneNewTabCwd,
    /// Rename the active pane tab.
    PaneRenameTab,
    /// W n — branch name for new worktree.
    WorktreeNewBranch,
    /// W d — confirm removing the worktree the question names (`[y/N]`).
    WorktreeDeleteConfirm(std::path::PathBuf),
    /// `=` — temporary file list filter (glob pattern, `!` for picks, empty clears).
    Limit,
    /// `:` — vim-style command line.
    Command,
    /// `Space n` — a directory to open as a project (#99).
    ProjectOpen,
    /// The first time `agent` starts in spyc: wire it into its own user
    /// configuration (status hooks + MCP entry), once, for every project?
    /// `y`/`Y` → remember-allow + install; `n`/`N` → remember-deny. Any other
    /// key (including Esc) defers the prompt without recording anything.
    HookConsent {
        agent: crate::state::sessions::AgentKind,
    },
    /// A project-local `.spycrc.toml` declares startup tabs this user hasn't
    /// answered for in this exact form (`state::tab_consent`). A centred
    /// pop-up listing every command. `y` approves this list and opens it, `n`
    /// declines it (remembered for this list), `Esc` skips it this launch;
    /// both of those open the user's own tabs instead. Anything else re-raises
    /// it, because a stray key must not answer a question about running
    /// commands.
    ProjectTabsConsent {
        source: std::path::PathBuf,
        tabs: Vec<crate::config::PaneTabConfig>,
    },
    /// Startup offer to install/update the Claude skill in `~/.claude/skills/`,
    /// raised only when the embedded copy differs from what's installed. Same
    /// single-key `[Y/n]` shape as `HookConsent`; `n` is remembered against
    /// `fingerprint` (the skill's content identity) so it asks again only when
    /// the skill itself changes. `overwrites_edits` is set when the installed
    /// copy carries local edits an update would discard, so the prompt can say so.
    SkillUpdate {
        fingerprint: String,
        overwrites_edits: bool,
    },
    /// `^a x` on a tab whose child is still running — confirm before killing it
    /// (closing a live claude loses the session). Single-key: `y`/`Y` closes,
    /// anything else keeps it. Closes the tab it asked about
    /// (`AskedOn::of_tab`) or none, since that one may go before the answer. An
    /// exited tab skips this, unless its program's end wasn't seen and it may run
    /// (`unseen_ends`).
    ClosePane,
    /// `:q` while quitting would end a running process, or one that may still
    /// run (`unseen_ends`), or drop unwritten archive changes. Single-key: `y`/`Y` quits, anything else stays.
    QuitConfirm,
    /// `^d` in a plain spyc, or `:upgrade`, while it would drop unwritten
    /// archive changes. Single-key: `y`/`Y` goes ahead, anything else stays.
    LeaveConfirm(super::detach::Leaving),
    /// `Space x` on a project a tab or editor of which still has a child
    /// running, or a tab one that may (`unseen_ends`): closing the project ends them. Single-key: `y`/`Y` closes the
    /// project named, anything else keeps it.
    CloseProject(state::ProjectId),
    /// A copy or a move, in this project, that would replace files (`file_ops/asks.rs`).
    /// Only `y`/`Y` replaces them.
    ReplaceConfirm(state::ProjectId, Box<super::file_ops::Asks>),
    /// Large file-pipe confirmation: only an unmodified `y`/`Y` queues it.
    PipeConfirm {
        payload: Vec<u8>,
        tab_id: String,
        on_ok: Box<str>,
    },
    /// `^a R` on a tab whose child is still running — a restart kills it, so it
    /// loses the session exactly as `^a x` does. Same single-key shape as
    /// [`Self::ClosePane`]: `y`/`Y` restarts, anything else keeps the tab. An
    /// exited tab has nothing to lose and restarts without asking.
    RestartPane,
    /// A mount big enough to ask about first — a `.tar.gz` that has to be
    /// extracted, or an archive whose expansion ratio looks like a bomb. `y`/`Y`
    /// / Enter re-issues the mount as confirmed; anything else abandons it.
    /// `path` is the archive, carried so the answer doesn't depend on where the
    /// cursor has wandered since.
    ArchiveMountConfirm {
        path: std::path::PathBuf,
    },
    /// Unmounting an archive that has unwritten changes. `y`/`Y`/Enter writes it
    /// back (and the write's own completion drops the mount); anything else drops
    /// the mount and the changes with it. Defaults to yes — the changes are the
    /// user's work, so the safe answer is to keep them. `named` is the changes
    /// there were as it asked: a drop is of no others.
    ArchiveWriteConfirm {
        archive: std::path::PathBuf,
        named: Box<crate::mcp_cmd::UnwrittenArchive>,
    },
    /// A Lua script has run past the soft threshold — "keep waiting? [y/N]".
    /// `y`/`Y` re-arms the watchdog and keeps waiting; `n`/`N`/Esc (or any
    /// other key) requests the abort. Raised from the runaway watchdog
    /// (`settle_lua_runaway`); the worker's hard ceiling is the backstop.
    LuaRunaway,
    /// `:upgrade` found an older spyc installed (`detach::upgrade_ask`): move
    /// the session to it? Only `y` does; any other key stays.
    OlderUpgrade,
    /// `:attach project` or `:attach tab` of a session a terminal has
    /// (`project_move::take_ask`): take it? Only `y` does; any other key leaves
    /// it there.
    TakeSession,
    /// `D` in `Space h`, or `:remote disconnect`, on a host with tabs: only `y`
    /// ends the connection to the host named.
    DisconnectHost(String),
    /// `:start-held`: start the held tabs of `project`, each named? Only `y`
    /// does; any other key starts none.
    StartHeld {
        project: state::ProjectId,
        tabs: Vec<super::session_restore::start_held::HeldTab>,
    },
    /// Jars no spyc owns were found at the start (`app::orphan_jars`): `r`
    /// restores them, a lowercase `d` asks [`Self::OrphanJarsDiscard`], `Esc` leaves
    /// them running; any other key re-raises it. A letter with `Ctrl` or
    /// `Alt` held is no answer, here as at every single-key confirm. While
    /// `asking`, each jar is asked again for the key typed, and only `Esc`
    /// answers.
    OrphanJars {
        asking: bool,
    },
    /// The `-r` picker's choice of a session saved on another machine
    /// (#1848), with the claims of other machines' spycs on it the question
    /// showed: `t` takes it over past those, `c` restores a copy here;
    /// anything else, `Enter` too, restores nothing.
    RestoreElsewhere(
        Box<crate::state::sessions::Manifest>,
        Box<crate::state::sessions::claim::Shown>,
    ),
    /// `d` at [`Self::OrphanJars`]: end their programs, or, with every
    /// program ended, discard their jars? `asks` says which, for its title.
    /// Only `Y`, shift-y, does, which no word typed by accident gives; any
    /// other key goes back to the offer.
    OrphanJarsDiscard {
        asks: OrphanDiscard,
    },
}

/// What `d`'s question about jars no spyc owns asks (#2131), told by the
/// helper that words it, so its title agrees with its text.
pub enum OrphanDiscard {
    /// End the programs still running; a jar whose program has ended goes too.
    Programs,
    /// Discard the one jar, its program ended.
    Jar,
    /// Discard several jars, their programs ended.
    Jars,
}

impl PromptKind {
    /// True when this prompt draws as a centred pop-up over everything (the
    /// consents), not on the prompt row: the ask reads as a modal, not a
    /// status line lost beneath the pane.
    pub const fn draws_as_popup(&self) -> bool {
        matches!(
            self,
            Self::HookConsent { .. }
                | Self::BoardTakeOffConfirm(_)
                | Self::ProjectTabsConsent { .. }
                | Self::OlderUpgrade
                | Self::TakeSession
                | Self::DisconnectHost(_)
                | Self::StartHeld { .. }
                | Self::OrphanJars { .. }
                | Self::OrphanJarsDiscard { .. }
        )
    }

    /// True when pressing Tab in this prompt completes a filesystem path.
    ///
    /// The single allowlist for path completion: both the simple-prompt
    /// (`handle_prompt_key`) and the vi-prompt (`handle_vi_prompt_key`) Tab
    /// handlers consult this one predicate, so the set can't drift between
    /// them — which it had (the simple list omitted the shell/command kinds).
    ///
    /// The shell/command kinds (`;`/`!`/`:`) take path arguments, so they
    /// complete too. They only ever appear as vi-editor prompts (built via
    /// `Prompt::shell`), so listing them here is harmless for the
    /// simple-prompt caller — those kinds never reach it.
    pub const fn wants_path_completion(&self) -> bool {
        matches!(
            self,
            Self::Jump
                | Self::CopyTo
                | Self::MoveTo
                | Self::MakeDir
                | Self::NewFile
                | Self::PaneNewTabCwd
                | Self::ProjectOpen
                | Self::ShellCmd
                | Self::ShellCmdCaptured
                | Self::Command
        )
    }
}

impl App {
    /// Whether `Tab` completes at the prompt on screen. At `^a c` it does for a
    /// tab on a host, whose folder is the list's.
    pub(super) fn completes_at_prompt(&self) -> bool {
        let Mode::Prompting(prompt) = &self.state.mode else {
            return false;
        };
        let there = || self.state.col(self.state.side_of_question()).is_far();
        prompt.kind.wants_path_completion()
            || matches!(prompt.kind, PromptKind::PaneNewTabCmd { .. }) && there()
    }

    /// Close the prompt without dispatching. Restores search cursor,
    /// clears Tab-applied filters and leaves the history at its end.
    pub fn cancel_prompt(&mut self) {
        self.end_history_browse();
        let Mode::Prompting(p) = std::mem::replace(&mut self.state.mode, Mode::Normal) else {
            return;
        };
        if let PromptKind::Search { saved_cursor } = p.kind {
            // Restore the FOCUSED column's cursor (search ran on `cur()`).
            let at = self.state.row_of(p.asked_on.as_deref(), saved_cursor);
            self.state.cur_mut().cursor.index = at;
            let len = self.state.cur().rows.len();
            self.state.cur_mut().cursor.clamp(len);
        }
        self.clear_tab_preview();
        // The history it may open instead runs a line as this prompt would.
        self.view.history_asked_on = p.asked_on;
        // Clear any stashed state from the two-step new-tab prompt.
        self.state.pending_new_tab_cmd = None;
    }

    /// Carry out a submitted prompt on what it was opened on, wherever the
    /// column has gone since. A prompt it opens in turn is on the same.
    pub(super) fn answer_prompt(&mut self, mut prompt: Prompt) -> Vec<Effect> {
        let on = prompt.asked_on.take();
        self.answering(on, |app| app.dispatch_prompt(prompt))
    }

    /// Do `what` as the answer to a prompt opened on `on`.
    pub(super) fn answering<T>(
        &mut self,
        on: Option<Box<AskedOn>>,
        what: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let outer = std::mem::replace(&mut self.state.folders.answering, on);
        let done = what(self);
        self.state.note_asked_on();
        self.state.folders.answering = outer;
        done
    }

    /// Make the folder `name`, typed at `+`, with those it is in.
    fn make_dir_typed(&mut self, name: &str) {
        if name.is_empty() {
            return;
        }
        let Some(name) = self.typed_to_make(name, "make files or folders") else {
            return;
        };
        let target = crate::paths::expand(&name);
        let resolved = if target.is_absolute() {
            target
        } else {
            self.state.asked_dir().join(&target)
        };
        match std::fs::create_dir_all(&resolved) {
            Ok(()) => self
                .state
                .flash_info(format!("created {}", resolved.display())),
            Err(e) => self
                .state
                .flash_error(format!("couldn't create the folder: {e:#}")),
        }
        self.state.refresh_listing();
    }

    /// Dispatch a submitted prompt.
    ///
    /// Pure-domain arms are handled by `AppState::dispatch_prompt`;
    /// terminal-touching arms (shell, pager, overlay, copy/move) stay here.
    #[allow(clippy::needless_pass_by_value)]
    pub fn dispatch_prompt(&mut self, prompt: Prompt) -> Vec<Effect> {
        use state::Update;

        // Clear a Tab-applied preview filter before dispatching (see
        // `clear_tab_preview` — a user-set `=`/`:limit` filter is preserved).
        self.clear_tab_preview();

        self.refresh_harpoon_for_prompt(&prompt);
        // Try the pure-domain handler first, normalized to the unified
        // `Update`.
        match Update::from(self.state.dispatch_prompt(&prompt.kind, &prompt.buffer)) {
            Update::Handled(_) => {
                // Some pure-domain prompts can shift PROJECT_HOME; `apply`'s
                // post-action reconcile only fires for `Action` dispatches, so
                // reconcile here too (a cheap no-op when project_home is
                // unchanged). `PromptResult` carries no effects, so the
                // `Handled` payload is always empty.
                self.reconcile_harpoon();
                return Vec::new();
            }
            // `PromptResult` only maps to `Handled`/`Defer`; `OpenPager`/`Quit`
            // are unreachable here — handle defensively (no panic on the input
            // path) should the producer's result type ever widen.
            Update::OpenPager(_) | Update::Quit => return Vec::new(),
            Update::Defer => {}
        }

        // --- Terminal-touching arms ---
        match prompt.kind {
            PromptKind::ShellCmd => {
                self.run_foreground_shell_overlay(&prompt.buffer);
                Vec::new()
            }
            PromptKind::ShellCmdCaptured => {
                // `!` alone repeats the last captured command.
                let cmd = if prompt.buffer.trim() == "!" {
                    if let Some(c) = self.state.last_captured_cmd.clone() {
                        c
                    } else {
                        self.state.flash_error("no previous ! command");
                        return Vec::new();
                    }
                } else {
                    prompt.buffer.clone()
                };
                self.run_captured_shell(&cmd, &prompt.buffer);
                Vec::new()
            }
            PromptKind::CopyTo => self.run_selection_to(&prompt.buffer, false),
            PromptKind::MoveTo => self.run_selection_to(&prompt.buffer, true),
            PromptKind::PaneNewTabCmd { .. } | PromptKind::PaneNewTabCwd => {
                self.open_prompted_pane_tab(&prompt)
            }
            PromptKind::ProjectOpen => {
                self.open_project_typed(&prompt.buffer);
                Vec::new()
            }
            PromptKind::PaneRenameTab => {
                let name = prompt.buffer.trim().to_string();
                if !name.is_empty()
                    && let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut()
                {
                    tabs.active_info_mut().relabel(&name);
                }
                Vec::new()
            }
            PromptKind::NewFile => {
                let name = prompt.buffer.trim().to_string();
                if name.is_empty() {
                    return Vec::new();
                }
                let Some(name) = self.typed_to_make(&name, "make files or folders") else {
                    return Vec::new();
                };
                let target = crate::paths::expand(&name);
                let resolved = if target.is_absolute() {
                    target
                } else {
                    self.state.asked_dir().join(&target)
                };
                // Create parent dirs if needed, then touch the file.
                if let Some(parent) = resolved.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if !resolved.exists() {
                    let _ = std::fs::write(&resolved, "");
                }
                let mut argv = shell::resolve_editor();
                if argv.is_empty() {
                    self.state.flash_error("$EDITOR not set");
                    return Vec::new();
                }
                let program = argv.remove(0);
                argv.push(resolved.to_string_lossy().into_owned());
                super::spawn_foreground(program, argv, false)
            }
            PromptKind::Command => self.run_typed_command(&prompt.buffer),
            // MakeDir / Worktree do unbounded blocking IO (`create_dir_all`,
            // in-process gix worktree ops — repo opens +
            // checkout writes), so the pure-domain
            // `AppState::dispatch_prompt` punts them here. Each reconciles
            // harpoon afterward — they used to return `Handled`, whose App-side
            // path called `reconcile_harpoon`; the worktree arms re-anchor
            // `project_home`, so the reconcile must still run.
            PromptKind::Jump => self.jump_to(prompt.buffer.trim()),
            PromptKind::MakeDir => {
                self.make_dir_typed(prompt.buffer.trim());
                self.reconcile_harpoon();
                Vec::new()
            }
            PromptKind::WorktreeNewBranch => {
                let branch = prompt.buffer.trim();
                if branch.is_empty() {
                    return Vec::new();
                }
                vec![Effect::Worktree(WorktreeAnswer::New {
                    dir: self.state.asked_dir().to_path_buf(),
                    branch: branch.to_string(),
                    home: self.state.active_project().home.clone(),
                })]
            }
            PromptKind::WorktreeDeleteConfirm(tree) => {
                if !prompt.buffer.trim().eq_ignore_ascii_case("y") {
                    return Vec::new();
                }
                vec![Effect::Worktree(WorktreeAnswer::Remove(tree))]
            }
            // These should have been handled by AppState — unreachable in practice.
            _ => Vec::new(),
        }
    }
}
