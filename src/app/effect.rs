//! The `Effect` vocabulary: what a handler asks the run loop to do, as data.
//!
//! `run_effects` is the **sole** executor of `Effect`s. A handler asks for a side
//! effect by returning one, so a test can check what was asked for without
//! running it. `From<PostAction>` makes a `PostAction` an effect:
//! `PostAction::Spawn` is [`Effect::ForegroundExec`], which tears down the TUI,
//! runs the child and restores.
//!
//! `Effect` and its executor live under this module (not `mod.rs`) to keep
//! the event loop under the anti-monolith ceiling
//! (`app::guard_tests::mod_rs_stays_decomposed`): the vocabulary here, and
//! `run_effects` in the `executor` child, an `impl App` block that reaches
//! App's private state and helpers (`set_pager`, `open_file`)
//! via the descendant-module rule — same pattern as `actions` / `key_dispatch`.

use std::path::PathBuf;

use anyhow::Result;
use crossterm::event::KeyEvent;

use crate::pane::Pane;

use super::{
    PostAction, archive_ops, file_ops, graveyard_ops, image_ops, inventory_ops, mermaid_ops,
};

mod executor;
mod far_route;
mod pane_text;

/// A side effect for the run loop to execute. Producers (handlers) return
/// a `Vec<Effect>` describing *what* should happen; `run_effects` is the
/// only place that *does* it. The empty `Vec` is the no-op (there is no
/// `None` variant) — see `From<PostAction>`.
#[derive(Debug)]
pub enum Effect {
    /// Rebind or cancel the one visible agent strip consumer.
    AgentHud(Option<super::state::agent_hud::Binding>),
    /// Read the system clipboard and route it as a paste (middle-click).
    ///
    /// A paste, not raw bytes: it goes through the same `handle_paste` path as a
    /// terminal-delivered `Event::Paste`, so it lands wherever pastes land and
    /// inherits the bracketed-paste gating (#170) rather than re-deriving it.
    PasteFromClipboard,
    /// Put the terminal into (or out of) real mouse reporting. Emitted only by
    /// [`App::settle_mouse_mode`], which reconciles `[mouse] capture` against
    /// what the terminal is actually in — so this is idempotent by construction
    /// and never needs to be emitted speculatively.
    SetMouseMode { capture: bool },
    /// Ask the terminal to report key repeats and releases, or stop. Emitted
    /// only by [`App::settle_key_event_types`], so it is idempotent by
    /// construction.
    SetKeyEventTypes { on: bool },
    /// Move the process cwd to the focused column's directory. Emitted only by
    /// [`App::settle_process_cwd`], so it is idempotent by construction.
    SetProcessCwd { dir: std::path::PathBuf },
    /// Tear the TUI down, run a child in the foreground, restore. The
    /// only TUI-tearing effect; == the former `PostAction::Spawn`.
    ForegroundExec {
        program: String,
        args: Vec<String>,
        /// Whether to pause for a keypress after the child exits so the
        /// user can read its output before the TUI is restored.
        pause_after: bool,
        /// `$`'s own handoff (#686): paints the `subshell_banner` marker
        /// and exports `SPYC_SUBSHELL=1` for the child's prompt to show.
        subshell: bool,
        /// Where the child runs; `None` for the focused column's directory.
        cwd: Option<std::path::PathBuf>,
    },

    /// A-class. Copy `text` to the system clipboard, then flash the
    /// per-site success message reconstructed from `ok` — or a uniform
    /// `"yank failed: {e}"` on error (every status-bar yank site shares
    /// that one failure string, so it is not carried). `text` is
    /// materialized in the producer (not a pane handle); a pane's text is read
    /// only when asked for, by [`Self::ReadPaneText`].
    CopyToClipboard { text: String, ok: ClipMsg },

    /// A-class. Copy `text` to the system clipboard, then flash `ok_msg` (on
    /// success) or `"yank failed: {e}"` (on error) in the **active pager's**
    /// title bar — the pager yank (`y`/`Y`/visual), routed through the executor
    /// instead of an inline `clipboard::copy` in the motion/visual handlers.
    /// Distinct from [`Self::CopyToClipboard`] (which flashes the status bar):
    /// the pager confirms in its own title where the user is looking. The
    /// success message is composed in the producer (it knows the line count).
    CopyToPagerClipboard { text: String, ok_msg: String },

    /// Read the last answer of the agent in a tab from its session file, on a
    /// detached worker, and copy it as [`Self::CopyToClipboard`] does once it
    /// has landed (`:copy-answer`, `clipboard/answer.rs`).
    CopyAnswer(super::clipboard::answer::AnswerAsk),

    /// A-class. Write `content` to a timestamped `spyc_output_*.txt` in the
    /// process cwd (the focused column), then flash the saved path or the error
    /// in the active pager's title — the pager `s` save, routed through the
    /// executor instead of an inline `std::fs::write` in the motion handler (the
    /// effects-as-data contract). `content` is materialized in the producer; the
    /// write is bounded (pager output, not a streaming source).
    SavePagerOutput { content: String },
    /// A tab whose agent finished turns out of view is seen again: recap them
    /// on a worker (`App::start_away_recap`), which lands on
    /// `runtime.away_recaps` and wakes with `Message::Wake(Wake::AwayRecap)`.
    AwayRecap(super::away_recap::Absence),

    /// A-class. Send `sig` to the program of the task `on_ok` names,
    /// through `PtyHost::signal` (its jar's, when it runs in one: never the
    /// pid a jar reported), then on success toggle the task's `paused` flag
    /// and flash per `on_ok`, or flash `on_err` on failure. The flash
    /// always lands on the status bar (`state.flash_*`), never the pager
    /// footer — true for both `:pause`/`:resume` and the pager `S`/`C`
    /// keys. `#[cfg(unix)]`, as signals are.
    #[cfg(unix)]
    SignalGroup {
        sig: spyc_jar::proto::JarSignal,
        on_ok: SigOk,
        on_err: String,
    },

    /// A-class. `^z`-toggle the pane tab `tab` (its id): `SIGSTOP`
    /// (`resume == false`) stops the agent's process group, or `SIGCONT`
    /// (`resume == true`) wakes it, through `Pane::suspend`: locally the pty's
    /// foreground group (`tcgetpgrp`), the agent itself, since a pane execs the
    /// agent (it's the direct child / session leader, no job-control wrapper
    /// shell to reclaim the tty); in a jar, by the jar. **`SIGSTOP`, not
    /// `SIGTSTP`, is deliberate**: Claude catches `SIGTSTP` and runs a
    /// self-suspend handler that on macOS ends in the false-exit
    /// (`exited 146`); `SIGSTOP` is uncatchable, so the agent just freezes and
    /// the reader keeps blocking (never EOF, see `tasks.rs`). The
    /// `TabInfo.suspended` flip + flash run in the producer (pure state); the
    /// signal is the effect, and one that fails undoes the flip. `#[cfg(unix)]`, like `SignalGroup`.
    #[cfg(unix)]
    SignalPane { tab: String, resume: bool },

    /// A-class. Send `sig` to the live `!` capture's foreground job: `^C`'s
    /// interrupt. A real signal, not the old `0x03` byte, so it interrupts a
    /// raw-mode reader (e.g. `gh secret set`) that ignores the byte. It
    /// reaches the PTY's foreground group, the command a `zsh -i -c` or
    /// `bash -i -c` wrapper runs as a job of its own: locally by its number,
    /// in a jar by the jar, which reads that group from the PTY it holds
    /// (`PtyHost::signal_foreground`). `#[cfg(unix)]`, like `SignalPane`.
    #[cfg(unix)]
    SignalCapture { sig: spyc_jar::proto::JarSignal },

    /// A-class. Deliver `input` (pre-encoded key or pre-built bytes) to a
    /// pane, then flash `on_ok` when accepted. Failures always show their cause,
    /// using `err_prefix` or the default "pane input" prefix. The
    /// target is resolved at executor time; safe because exactly one
    /// `SendToPane` is emitted per key and no converted site switches tabs in
    /// its own body.
    SendToPane {
        target: PaneTarget,
        input: PaneInput,
        on_ok: Option<String>,
        err_prefix: Option<&'static str>,
    },

    /// A-class. Write `bytes` (a pre-encoded key or raw paste) to the running
    /// `!`-capture child's master writer, so prompts (sudo / ssh passwords) are
    /// answered through the sole executor instead of an inline write in the
    /// key/paste handlers — the same effects-as-data routing the pane sinks use
    /// via [`Effect::SendToPane`]. The capture child is a bare `PtyHost` (not a
    /// `Pane`), so it gets its own variant; a missing `pending_capture` skips
    /// the write silently (matches the former `if let Some(capture)` guard).
    SendToCapture { bytes: Vec<u8> },

    /// Write `learned.json`, what the user has learned of the keymap
    /// (`state::learned`). Emitted only when a count or the first-menu flag
    /// changed, so a key's writes stop once its hint has faded; small and that
    /// rare, it is written in place.
    SaveLearned(crate::state::Learned),

    /// A-class. Set the terminal title. The compose + dedup stay loop-side
    /// (`term_title_effect`); only the `term_title::set` IO is the effect.
    SetTerminalTitle { title: String },

    /// `:project config`: open the user's own config file for the project
    /// anchored at `anchor` in the editor, `file` when it has one, else one
    /// made for it and named `label` (`App::edit_project_config`).
    EditProjectConfig {
        anchor: PathBuf,
        label: String,
        file: Option<PathBuf>,
    },

    /// `:project name NEW`: name the project anchored at `anchor` `name`, by
    /// renaming its own config file, or making one (`App::name_project`).
    NameProject { anchor: PathBuf, name: String },

    /// `:name NEW`: have the session go by `name`, already normalized,
    /// unless another session that runs goes by it (`App::name_session`).
    NameSession { name: String },

    /// `L` on a directory: walk it off-thread and show the tree of sizes
    /// beneath it (`App::open_disk_tree`).
    OpenDiskTree { root: PathBuf },

    /// The same on a folder of another host, `path` there: the host counts
    /// (`App::open_far_tree`).
    OpenFarTree { host: String, path: PathBuf },

    /// Ask the offered jars no spyc owns again, on a worker; what each says
    /// comes back for the take-back, or for the question whether to discard
    /// them (`App::ask_orphans_again`).
    AskOrphanJarsAgain,

    /// End the jars no spyc owns at `sockets`, and their programs, on a
    /// worker; each failure comes back to be said (`App::discard_orphans`).
    DiscardOrphanJars { sockets: Vec<PathBuf> },

    /// A-class. Fire a desktop notification and/or ring the terminal bell that an agent
    /// pane changed to `Blocked` ("needs me") or `Done`. Emitted by
    /// `settle_agent_activity` on the status transition, gated by `[notify]` + focused-tab
    /// suppression (the pure decision, incl. the SSH-aware `system`-vs-`osc9` routing,
    /// lives in `agent_status.rs`, so this carries only the resolved channels). `system` =
    /// `Some((summary, body))` → the OS notifier (`notifications::send`, off-thread so the
    /// loop never blocks on the system / D-Bus round trip); `osc9` = `Some(message)` → an
    /// OSC-9 terminal escape (client-side over SSH); `bell` rings the terminal bell (a
    /// cheap inline stdout write). Each is independent, so a bell-only or osc9-only config
    /// works without an empty popup.
    Notify {
        system: Option<(String, String)>,
        osc9: Option<String>,
        bell: bool,
    },

    /// A-class. Read the active pane's text from the live host (a bounded,
    /// yank-gated `&self` read — never per-frame) and route it to `then`. The
    /// producer is pure-Model (it just emits this); the live-`PtyHost` read +
    /// the no-pane / empty guards + the clipboard IO all run in `run_effects`,
    /// decoupling the yank handlers from the Runtime. For `gf`/`gF`
    /// (`PaneTextKind::Pickable` + `PaneTextSink::GotoFile`) the executor reads
    /// the pickable lines (+ the pane's cwd) and `goto_file_navigate` resolves
    /// the path reference and chdirs to it, the whole chain synchronous in this
    /// one pass.
    ReadPaneText {
        kind: PaneTextKind,
        then: PaneTextSink,
    },

    /// Move the focused column to a folder. The read may block for as long as
    /// the disk takes, so a worker makes it (`app/navigate/opening.rs`), and
    /// the folder is in place in a later pass of the loop. The effects after
    /// this one in its list wait for it. On success the cursor goes to
    /// `focus`, by path, and `on_ok` is flashed. On failure the column stays
    /// and `"{err_prefix}: {e}"` is flashed. A folder of a mounted archive
    /// needs no read, and is in place at once.
    ///
    /// Scope: the pure-Model arms (`gh`/Home, `gs`/start, `gp`/project-home,
    /// `gw`, prev-dir, mark-jump, `..`/climb and `:cd`) route through this
    /// effect. The finder, the pickers, `gf`, worktrees, a harpoon slot and an
    /// agent's `navigate_to` have more to say of the folder they want, so they
    /// ask `App::ask_for_folder` for it, which this effect comes to as well.
    ChangeDir {
        path: PathBuf,
        focus: Option<PathBuf>,
        on_ok: Option<String>,
        err_prefix: &'static str,
    },

    /// Run a graveyard mutation (archive / restore / purge-all) on a detached
    /// worker thread — its tar+zstd / trash IO is proportional to the tree size
    /// and must never block the event loop. The worker lands a
    /// `GraveyardOutcome` on `runtime.graveyard.results` and wakes the loop
    /// with `Message::Wake(Wake::Graveyard)`; `apply_graveyard_outcomes`
    /// (pre-recv scan) does the flash + listing/graveyard refresh. The cheap
    /// prep (which paths, which entry, the in-memory entry list) is done by the
    /// producer.
    Graveyard(graveyard_ops::GraveyardOp),
    /// Run an archive op (mount / materialize / clean staging) on a detached
    /// worker: indexing a compressed tar decompresses the whole stream, so it can
    /// never run on the event loop. The outcome lands in `runtime.archive_results`
    /// and wakes with `Message::Wake(Wake::Archive)`; `apply_archive_outcomes` applies it.
    Archive(archive_ops::ArchiveOp),

    /// Render a ` ```mermaid ` block to a PNG on a detached worker and open it in
    /// the OS image viewer — parse/layout/raster/font-load is far too heavy for
    /// the loop. The worker lands an `ImageOutcome` on
    /// `runtime.image_results` and wakes with `Message::Wake(Wake::Image)`;
    /// `apply_image_outcomes` (pre-recv scan) surfaces it in the pager status
    /// line. See `docs/archive/MERMAID_PAGER_PLAN.md`.
    RenderMermaid(mermaid_ops::MermaidRenderOp),

    /// Read + decode an image file on a detached worker and show it
    /// full-screen. Shares `RenderMermaid`'s landing and wake message — same
    /// destination (the `ImageView` overlay), different producer.
    OpenImage(image_ops::ImageOpenOp),

    /// Stream an agent transcript into an image index (`^a g`). Multi-MB and
    /// mostly base64, so never on the loop. Lands as `ImageOutcome::Indexed`.
    IndexTranscriptImages(image_ops::TranscriptIndexOp),

    /// Read whatever image is on the system clipboard, as the user pastes it
    /// into an agent pane. Off-thread: `arboard` returns raw RGBA (33 MB for a
    /// 4K screenshot) and this then encodes it.
    CaptureClipboardImage(image_ops::ClipboardCaptureOp),

    /// Show bytes the caller already holds (an uncommitted pasted image)
    /// full-screen. Same worker shape as the other image producers — the decode
    /// and protocol encode are the cost, not the fetch.
    ShowImageBytes(image_ops::ImageBytesOp),

    /// Re-read + decode one already-indexed transcript image and show it
    /// full-screen. The index deliberately holds no bytes, so this is where they
    /// are actually read.
    OpenTranscriptImage(image_ops::TranscriptImageOpenOp),

    /// Run a file operation (copy / move / pipe) on a detached worker thread to
    /// avoid blocking the event loop. The worker lands its outcome on
    /// `runtime.file_results` and wakes with `Message::Wake(Wake::FileOp)`.
    FileOp(file_ops::FileOp),

    /// Run an inventory mutation (yank / remove / clear / put) on a detached
    /// worker thread to avoid blocking the event loop. The worker lands its
    /// outcome on `runtime.inventory_results` and wakes with
    /// `Message::Wake(Wake::Inventory)`.
    Inventory(inventory_ops::InventoryOp),

    /// Read a Makefile for the make menu on a detached worker; it lands on
    /// `runtime.makefile_reads` and wakes with `Message::Wake(Wake::Makefile)`.
    ReadMakefile(super::make_menu::MakefileRead),

    /// Connect to a remote host and ready it, end its connection or send it a
    /// pasted image, on a worker; it lands on the project's `remote_results`,
    /// `pickers.hosts.ended` or `runtime.pastes.far_images`, with
    /// `Message::Wake(Wake::Remote)`.
    Remote(super::remote_host::Work),

    /// Read what `:pane-info` asks of a tab on a detached worker: its jar's
    /// describe, or a jarless tab's foreground process. It lands on its
    /// project's `pane_info` flight and wakes with `Wake::PaneInfo`.
    ReadPaneInfo(super::activity_diagnostics::pane_info::PaneInfoRead),

    /// The answer to a worktree prompt, `W n` or `W d`: the shared worktree
    /// worker carries it out, and `apply_worktree_outcomes` moves the focused
    /// column when it lands.
    Worktree(super::worktree_ops::WorktreeAnswer),
}

/// Which slice of the active pane's text to materialize.
#[derive(Debug, Clone, Copy)]
pub enum PaneTextKind {
    /// The visible screen (`Pane::visible_lines`).
    Visible,
    /// The recent scrollback + visible screen, capped at `n` lines
    /// (`Pane::recent_lines`).
    Scrollback(usize),
    /// The newest `n` lines, ending at the last with text
    /// (`Pane::last_lines`).
    LastLines(usize),
    /// The path-pickable text (`Pane::pickable_text`): the visible viewport
    /// while scrolling, else the last `n` lines. Used by `gf`/`gF` with
    /// [`PaneTextSink::GotoFile`].
    Pickable(usize),
}

/// Where a [`Effect::ReadPaneText`] result goes.
#[derive(Debug)]
pub enum PaneTextSink {
    /// Copy to the system clipboard, flashing `ok` on success (same
    /// reconstruction as [`Effect::CopyToClipboard`]).
    Clipboard { ok: ClipMsg },
    /// `gf`/`gF`: extract a path reference from the read lines and navigate
    /// to it (`goto_file_navigate`). `open_at_line` (gF) also opens the file
    /// in the pager at the referenced line. Paired with
    /// [`PaneTextKind::Pickable`].
    GotoFile { open_at_line: bool },
    /// `J`: offer the newest path reference in the read lines as the jump
    /// prompt's default (`spawn_jump_default`). With no pane open there's
    /// nothing to offer, which isn't an error.
    JumpDefault,
}

/// Which pane a [`Effect::SendToPane`] targets. `Active` is the active
/// tab (`pane_tabs.active_mut()`); `Overlay` is the top overlay pty
/// (`top_overlay`). Resolved in the executor — if the target is gone the
/// send is skipped (matching the former `if let Some(…)` guards).
#[derive(Debug)]
pub enum PaneTarget {
    Active,
    Overlay,
    /// The tab of this id, in whichever project, in front or not.
    Tab(String),
}

/// Apply accepted prompt/interrupt input to semantic and scrape-derived activity.
pub(super) fn clear_blocked_for_input(
    info: &mut crate::pane::tabs::TabInfo,
    input: &PaneInput,
    recovery: Option<&mut crate::agent::codex_recovery::CodexRecovery>,
) {
    let leaves_insert = super::esc_guard::follow_prompt(info, input);
    if !input.settles_prompt() {
        if input.may_answer() {
            info.questions.typed();
        }
        return;
    }
    // The user has seen the tab and answered it: the program's blocked, done
    // and error records have done their job (#927).
    info.program.acknowledge();
    let question_waiting = recovery
        .as_ref()
        .is_some_and(|state| state.question_waiting());
    let reported = |info: &crate::pane::tabs::TabInfo, status| {
        info.reported
            .as_ref()
            .is_some_and(|report| report.status == status)
    };
    if input.interrupts_agent() && !leaves_insert {
        info.esc.interrupted();
        if !question_waiting && reported(info, crate::pane::AgentActivity::Working) {
            info.reported = None;
        }
    }
    // A new prompt takes over from the background work the agent is waiting
    // on. An interrupt does not: it stops nothing that is running in the
    // background, and that work still wakes the agent.
    if !input.interrupts_agent() {
        info.held_waiting = None;
        if reported(info, crate::pane::AgentActivity::Waiting) {
            info.reported = None;
        }
    }
    let blocked = |status| status == crate::pane::AgentActivity::Blocked;
    if !question_waiting && reported(info, crate::pane::AgentActivity::Blocked) {
        // Only Claude Code's hooks tell its questions apart.
        if info.agent().kind() == crate::state::sessions::AgentKind::Claude {
            let ends_a_turn = info.questions.settle_front(input.interrupts_agent());
            let works = |r: &mut crate::pane::ReportedStatus| {
                r.status == crate::pane::AgentActivity::Working
            };
            if ends_a_turn {
                info.behind.take_if(works);
            }
        } else {
            info.questions.settle();
        }
        info.after_a_question();
        // Retire the same ordinary latch in the correlation model. Otherwise a
        // later question completion would inherit an already answered approval.
        if let Some(recovery) = recovery {
            *recovery = crate::agent::codex_recovery::CodexRecovery::default();
        }
    }
    if info
        .scrape_status
        .is_some_and(|(status, _)| blocked(status))
    {
        info.scrape_status = None;
    }
}

/// What to deliver to the pane. `Key` routes through `Pane::send_key`
/// (preserving its key-trace logging + empty-bytes guard); `Bytes` routes
/// through `Pane::send_bytes` (its own key-trace logging) — so each former
/// call site keeps its exact write path byte-for-byte. `Paths` is rendered at
/// delivery, against the receiving pane's cwd.
#[derive(Debug)]
pub enum PaneInput {
    Bytes(Vec<u8>),
    Key(KeyEvent),
    /// A key let go, for a program that asked for key releases (#1176). Its
    /// own variant so nothing that reads a typed key (prompt tracking, an
    /// interrupt, a blocked agent's answer) takes a release for one.
    KeyRelease(KeyEvent),
    /// Marked as a paste when the child asked for that. Text tracking commits
    /// only after the child input queue accepts the paste.
    Paste {
        text: String,
    },
    /// `^a >`: the lines the pane holds until its program asks for paste marks,
    /// as they are (`app::held_lines`).
    Held,
    /// Large file content explicitly confirmed for this exact recipient.
    ConfirmedPipe {
        bytes: Vec<u8>,
        tab_id: String,
    },
    /// `^a s`: paths to type, anchored on the pane's cwd
    /// (`shell::pane_path_payload`).
    Paths(Vec<crate::shell::PanePath>),
    /// A `[prompts]` template, rendered against the pane's cwd like `Paths`
    /// and pasted the way the child takes a paste.
    Prompt(super::prompt_templates::PromptText),
}

impl PaneInput {
    /// Deliver to `pane` via the matching write path.
    pub(crate) fn send_to(&mut self, pane: &mut Pane) -> Result<()> {
        self.name_esc(pane);
        match self {
            Self::Bytes(bytes) => pane.send_bytes(bytes),
            Self::Paste { text } => pane.send_paste(text),
            Self::Held => {
                pane.send_held_lines();
                Ok(())
            }
            Self::ConfirmedPipe { bytes, .. } => pane.send_confirmed_pipe(std::mem::take(bytes)),
            Self::Key(key) | Self::KeyRelease(key) => pane.send_key(*key),
            Self::Paths(paths) => {
                // Read fresh, not the tab's cached `live_cwd`: a shell that just
                // ran `cd` would otherwise get paths relative to where it was,
                // resolving to the wrong file. An unreadable cwd sends them all
                // absolute.
                let cwd = pane.process_id().and_then(crate::proc_cwd::cwd_for_pid);
                let payload = crate::shell::pane_path_payload(paths, cwd.as_deref());
                pane.send_bytes(payload.as_bytes())
            }
            Self::Prompt(text) => {
                // Fresh, for the reason `Paths` reads it fresh.
                let cwd = pane.process_id().and_then(crate::proc_cwd::cwd_for_pid);
                pane.send_paste(&text.render(cwd.as_deref()))
            }
        }
    }

    /// A terminal with the kitty protocol tells `^[` from `Esc`. Where `pane`'s
    /// program gets one byte for both, it is an `Esc` to all that reads this
    /// input, so it interrupts and dismisses as one.
    fn name_esc(&mut self, pane: &Pane) {
        use crossterm::event::{KeyCode, KeyModifiers};
        if let Self::Key(key) = self
            && key.code == KeyCode::Char('[')
            && key.modifiers == KeyModifiers::CONTROL
            && pane.gets_esc_for_ctrl_bracket()
        {
            key.code = KeyCode::Esc;
            key.modifiers = KeyModifiers::NONE;
        }
    }

    /// An explicit interrupt key, excluding arrows and pasted control bytes.
    fn interrupts_agent(&self) -> bool {
        use crossterm::event::{KeyCode, KeyModifiers};
        match self {
            Self::Key(key) => match key.code {
                KeyCode::Esc => key.modifiers.is_empty(),
                KeyCode::Char('c' | 'C') => {
                    key.modifiers.contains(KeyModifiers::CONTROL)
                        && key
                            .modifiers
                            .difference(KeyModifiers::CONTROL | KeyModifiers::SHIFT)
                            .is_empty()
                }
                _ => false,
            },
            Self::Bytes(bytes) => matches!(bytes.as_slice(), b"\x1b" | b"\x03"),
            _ => false,
        }
    }

    /// Whether the key typed after this one waits for the loop's next pass: an
    /// `Esc`, `^[` among them, or a `^c`.
    pub(super) fn ends_a_burst(&self) -> bool {
        use crossterm::event::{KeyCode, KeyModifiers};
        let bracket = matches!(self, Self::Key(key) if key.code == KeyCode::Char('[')
            && key.modifiers == KeyModifiers::CONTROL);
        bracket || self.interrupts_agent()
    }

    /// Whether this input, which settles nothing by itself, may have answered a
    /// question: a digit or a letter, `Shift-Tab`, which allows edits, or a
    /// paste. An arrow, a page key or a `^` chord only moves, and the mouse and
    /// focus reports come as bytes.
    const fn may_answer(&self) -> bool {
        use crossterm::event::{KeyCode, KeyModifiers};
        match self {
            Self::Key(key) => match key.code {
                KeyCode::Char(_) => !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL.union(KeyModifiers::ALT)),
                KeyCode::BackTab => true,
                _ => false,
            },
            Self::Paste { .. } => true,
            _ => false,
        }
    }

    /// Whether this input settles a prompt the agent is blocked on — the signal
    /// that clears a latched `Blocked` dot. Enter answers it; **Esc and `^c`
    /// dismiss it**, which ends the block just as decisively (the agent's
    /// question is gone either way, and nothing needs the user any more).
    ///
    /// Dismissal has to be handled here because no hook reports it: Claude Code
    /// ends a declined turn as a user interrupt, and `Stop` — the event that
    /// would report `done` — does not fire on an interrupt. Left to the hooks
    /// alone the dot stays red until the next prompt or the idle-notification
    /// backstop, long after the question left the screen.
    ///
    /// Exact matches only. A bare Esc / `\x03` byte is the key; `\x1b[A` and
    /// friends are arrows, and typing, menu navigation, or a paste that merely
    /// *contains* one of these leaves the dot red until the user commits.
    pub(super) const fn settles_prompt(&self) -> bool {
        use crossterm::event::{KeyCode, KeyModifiers};
        match self {
            Self::Key(k) => match k.code {
                KeyCode::Enter | KeyCode::Esc => true,
                // `^c` arrives as the letter plus the modifier, either case.
                KeyCode::Char('c' | 'C') => k.modifiers.contains(KeyModifiers::CONTROL),
                _ => false,
            },
            Self::Bytes(b) => matches!(b.as_slice(), b"\r" | b"\n" | b"\r\n" | b"\x1b" | b"\x03"),
            Self::KeyRelease(_)
            | Self::Held
            | Self::Paths(_)
            | Self::Prompt(_)
            | Self::Paste { .. }
            | Self::ConfirmedPipe { .. } => false,
        }
    }
}

/// The success action for an [`Effect::SignalGroup`]: which task to toggle
/// (carries its id, re-found in the executor — same tick, so still
/// present) and the resulting paused-state + flash string.
#[cfg(unix)]
#[derive(Debug)]
pub enum SigOk {
    /// SIGSTOP succeeded → `task.paused = true`, flash
    /// `"task #{id} paused — :resume to continue"`.
    Pause(u32),
    /// SIGCONT succeeded → `task.paused = false`, flash `"task #{id} resumed"`.
    Resume(u32),
}

/// The success-flash recipe for a [`Effect::CopyToClipboard`], rich enough
/// to reconstruct each of the four status-bar yank strings byte-for-byte
/// in the executor — line counts recomputed via `lines().count()`,
/// previews via `chars().take(N)` with a byte-length-gated `…`. A bare
/// count could only reconstruct `MultiPath`.
#[derive(Debug)]
pub enum ClipMsg {
    /// `"yanked {n} lines from pane"`, or `1 line` — `n = text.lines().count()`.
    PaneLines,
    /// `"yanked {n} lines (full scrollback)"`, or `1 line` — `n = text.lines().count()`.
    Scrollback,
    /// `"yanked path: {preview}{…}"` — preview = `text.chars().take(80)`,
    /// `…` iff `text.len() > 80` (byte length).
    SinglePath,
    /// `"yanked {count} paths"`. `count` is carried (a path may contain a
    /// newline, so it can't be recovered from `text` reliably).
    MultiPath { count: usize },
    /// `"yanked prompt: {preview}{…}"` — preview = `text.chars().take(60)`,
    /// `…` iff `text.len() > 60` (byte length).
    Prompt,
    /// `"{preview}{…} (copied)"` — a drag-selected substring of a single-line chrome
    /// surface (status bar, pane divider). Echoes what was taken, because the whole
    /// point is picking one item out of the line and the user should see which.
    ///
    /// The confirmation is a **suffix**: what was selected is usually whatever the
    /// status bar was already saying, so a `copied: ` prefix produced a line nearly
    /// identical to the one it replaced — `copied: <path>: not a regular file` reads
    /// as a copy that failed, not as a successful copy of an error message. Trailing
    /// it leaves the echo starting where the user's eye already is.
    ///
    /// `whole_row` is the row's full text, set when the row copied from is the one
    /// the echo lands on — the flash row. Echoing the fragment there would replace
    /// the message with a piece of itself, so the message the user copied *from*
    /// disappears and the surviving text looks left-shifted under the highlight,
    /// which is how this was reported. The status bar and divider pass `None`: they
    /// live on other rows and survive their own echo.
    StatusLine { whole_row: Option<String> },
    /// `"copied {count} name(s)"` / `"copied {count} path(s)"` — a file-list row
    /// selection. `count` is carried because a name may contain a newline, so it
    /// can't be recovered from `text`; `paths` distinguishes the modifier-held copy.
    ListNames { count: usize, paths: bool },
}

/// The suffix [`ClipMsg::StatusLine`] appends to its echo.
///
/// A const shared with [`strip_copy_marker`] so the two cannot drift: the echo is
/// written onto the very row a later copy reads back, and a stripper that guessed
/// at the spelling would let the marker accumulate.
pub const COPY_MARKER: &str = " (copied)";

/// Drop a trailing [`COPY_MARKER`] from a chrome row's text.
///
/// spyc's own annotation, never content: copying a row that already carries one
/// must not put it on the clipboard, and must not nest a second marker into the
/// next echo.
pub fn strip_copy_marker(text: &str) -> &str {
    text.trim_suffix(COPY_MARKER)
}

/// How many lines `text` has, in words.
fn counted_lines(text: &str) -> String {
    match text.lines().count() {
        1 => "1 line".to_owned(),
        n => format!("{n} lines"),
    }
}

impl ClipMsg {
    /// Render the success flash for a completed copy of `text`.
    ///
    /// Reachable across the app layer so a test of the surface that PRODUCES the
    /// copy can round-trip through the real formatter — the echo lands back on the
    /// row a second copy reads, so a hand-written stand-in would test a string the
    /// user never sees.
    pub(in crate::app) fn success(&self, text: &str) -> String {
        match self {
            Self::PaneLines => format!("yanked {} from pane", counted_lines(text)),
            Self::Scrollback => format!("yanked {} (full scrollback)", counted_lines(text)),
            Self::SinglePath => {
                let preview: String = text.chars().take(80).collect();
                let ellipsis = if text.len() > 80 { "…" } else { "" };
                format!("yanked path: {preview}{ellipsis}")
            }
            Self::MultiPath { count } => format!("yanked {count} paths"),
            Self::StatusLine { whole_row } => {
                // Show the whole row when the echo would otherwise eat it; the
                // drag highlight still marks which part went to the clipboard.
                //
                // Uncapped in that case, unlike the fragment below. The cap exists
                // so a long selection doesn't bury the marker, but a whole row is
                // already one screen row wide and the renderer clips it — capping
                // it at 60 chars REWROTE the message shorter each time it was
                // copied, and once the marker itself fell past the cut the row
                // read `…to clear (c… (copied)`.
                let Some(row) = whole_row else {
                    let preview: String = text.chars().take(60).collect();
                    let ellipsis = if text.chars().count() > 60 { "…" } else { "" };
                    return format!("{preview}{ellipsis}{COPY_MARKER}");
                };
                format!("{row}{COPY_MARKER}")
            }
            Self::ListNames { count, paths } => {
                let unit = if *paths { "path" } else { "name" };
                format!(
                    "copied {count} {unit}{}",
                    if *count == 1 { "" } else { "s" }
                )
            }
            Self::Prompt => {
                let preview: String = text.chars().take(60).collect();
                let ellipsis = if text.len() > 60 { "…" } else { "" };
                format!("yanked prompt: {preview}{ellipsis}")
            }
        }
    }
}

#[cfg(unix)]
impl SigOk {
    /// The task id this signal targets.
    const fn task_id(&self) -> u32 {
        match self {
            Self::Pause(id) | Self::Resume(id) => *id,
        }
    }

    /// The `paused` flag to set on success — STOP pauses, CONT resumes.
    const fn paused(&self) -> bool {
        matches!(self, Self::Pause(_))
    }

    /// The status-bar success flash, byte-identical to the former inline
    /// `pause_task` / `resume_task` sites (note the U+2014 em-dash).
    fn message(&self) -> String {
        match self {
            Self::Pause(id) => format!("task #{id} paused — :resume to continue"),
            Self::Resume(id) => format!("task #{id} resumed"),
        }
    }
}

/// Conversion from the legacy `PostAction::Spawn` carrier to the effect
/// list. The `Spawn` builders stay byte-identical and reach
/// `Effect::ForegroundExec` through this shim.
impl From<PostAction> for Vec<Effect> {
    fn from(pa: PostAction) -> Self {
        match pa {
            PostAction::Spawn {
                program,
                args,
                pause_after,
                subshell,
            } => vec![Effect::ForegroundExec {
                program,
                args,
                pause_after,
                subshell,
                cwd: None,
            }],
        }
    }
}

/// Test-only **intent matchers** over a slice of [`Effect`]s.
///
/// The pure `apply()` transitions return `Vec<Effect>`; a test wants to assert
/// *what was requested* — a chdir to `/tmp`, a pane read — without pinning the
/// effect's struct layout. Destructuring
/// `Effect::ChangeDir { path, focus, on_ok, err_prefix }` inline in every test
/// means a new field breaks them all. These matchers are the **single** place
/// that destructures (with `..`, so new fields are transparent); tests read the
/// fields they care about through the view.
///
/// A boolean `requests_*` is for "an intent was emitted" checks, a `*View` for
/// a test that asserts fields. Add the matcher the test needs, not a
/// speculative shelf of unused helpers.
#[cfg(test)]
pub mod matchers {
    use std::path::Path;

    use super::{Effect, PaneTextKind, PaneTextSink};

    /// Intent assertions over `&[Effect]`. Works on a `Vec<Effect>`,
    /// `fx.as_slice()`, or a borrowed slice (the impl is on `[Effect]`).
    pub trait EffectSliceExt {
        /// The sole emitted effect as a [`ChangeDirView`], iff the slice is
        /// *exactly* one `ChangeDir`. `None` otherwise — so a stray extra
        /// effect is still caught, matching the old `[Effect::ChangeDir { .. }]`
        /// single-element patterns.
        fn change_dir(&self) -> Option<ChangeDirView<'_>>;

        /// The sole `ReadPaneText`'s `(kind, sink)`, iff the slice is exactly
        /// one `ReadPaneText`.
        fn read_pane_text(&self) -> Option<(&PaneTextKind, &PaneTextSink)>;

        /// The sole `InventoryOp`, iff the slice is exactly one `Effect::Inventory`.
        fn inventory(&self) -> Option<&crate::app::inventory_ops::InventoryOp>;

        /// The text the one `CopyToClipboard` copies and the flash it lands.
        /// `None` when no effect, or more than one, copies to the clipboard.
        fn clipboard(&self) -> Option<(&str, String)>;

        fn pane_key(&self) -> Option<crossterm::event::KeyEvent>;
        /// The bytes the one `SendToPane` writes to the active pane, a key
        /// encoded as `Pane::send_key` encodes it. `None` when no effect, or
        /// more than one, sends to it.
        fn pane_bytes(&self) -> Option<Vec<u8>>;
        fn clipboard_capture_tab(&self) -> Option<&str>;
        fn transcript_index(&self) -> Option<&crate::app::image_ops::TranscriptIndexOp>;
        /// The first effect that types at a child: input, a paste or a piped
        /// file for a pane, or input for a `!` capture, searching the effect an
        /// archive op holds back too.
        fn typed_input(&self) -> Option<&Effect>;
        /// The signals sent to a `!` capture's process group, in order.
        #[cfg(unix)]
        fn capture_signals(&self) -> Vec<spyc_jar::proto::JarSignal>;
    }

    /// Whether running `effect` puts input in front of a pane's or a `!`
    /// capture's child. Exhaustive, so a new variant is classified here.
    fn types_at_a_child(effect: &Effect) -> bool {
        use crate::app::file_ops::FileOp;
        match effect {
            Effect::SendToPane { .. } | Effect::SendToCapture { .. } => true,
            // Lands where a paste lands: the pane, when it has the keyboard.
            Effect::PasteFromClipboard => true,
            Effect::FileOp(op) => match op {
                FileOp::PipeContent { .. } => true,
                FileOp::Copy { .. }
                | FileOp::CopyOut(_)
                | FileOp::Allowed(_)
                | FileOp::Move { .. }
                | FileOp::RenameEach { .. }
                | FileOp::GitRestore { .. }
                | FileOp::LongList { .. }
                | FileOp::FileType { .. }
                | FileOp::PageFile { .. }
                | FileOp::RefreshListing { .. }
                | FileOp::Relist { .. }
                | FileOp::FindGone { .. }
                | FileOp::WhyGit(_)
                | FileOp::OpenFolder(_) => false,
            },
            Effect::Archive(op) => held_back(op).is_some_and(types_at_a_child),
            #[cfg(unix)]
            Effect::SignalGroup { .. }
            | Effect::SignalPane { .. }
            | Effect::SignalCapture { .. } => false,
            Effect::AgentHud(_)
            | Effect::SetMouseMode { .. }
            | Effect::SetKeyEventTypes { .. }
            | Effect::SetProcessCwd { .. }
            | Effect::ForegroundExec { .. }
            | Effect::CopyToClipboard { .. }
            | Effect::CopyToPagerClipboard { .. }
            | Effect::CopyAnswer(_)
            | Effect::SavePagerOutput { .. }
            | Effect::AwayRecap(_)
            | Effect::SaveLearned(_)
            | Effect::SetTerminalTitle { .. }
            | Effect::EditProjectConfig { .. }
            | Effect::NameProject { .. }
            | Effect::NameSession { .. }
            | Effect::OpenDiskTree { .. }
            | Effect::OpenFarTree { .. }
            | Effect::AskOrphanJarsAgain
            | Effect::DiscardOrphanJars { .. }
            | Effect::Notify { .. }
            | Effect::ReadPaneText { .. }
            | Effect::ChangeDir { .. }
            | Effect::Graveyard(_)
            | Effect::RenderMermaid(_)
            | Effect::OpenImage(_)
            | Effect::IndexTranscriptImages(_)
            | Effect::CaptureClipboardImage(_)
            | Effect::ShowImageBytes(_)
            | Effect::OpenTranscriptImage(_)
            | Effect::Inventory(_)
            | Effect::ReadMakefile(_)
            | Effect::ReadPaneInfo(_)
            | Effect::Remote(_)
            | Effect::Worktree(_) => false,
        }
    }

    /// The effect an archive op re-issues once the bytes it extracts exist.
    fn held_back(op: &crate::app::archive_ops::ArchiveOp) -> Option<&Effect> {
        use crate::app::archive_ops::{ArchiveOp, MaterializeThen};
        let then = match op {
            ArchiveOp::Mount { then, .. } => return then.as_deref(),
            ArchiveOp::Materialize { then, .. } | ArchiveOp::MaterializeMany { then, .. } => then,
            ArchiveOp::Write { .. } | ArchiveOp::Clean { .. } | ArchiveOp::CleanLeft { .. } => {
                return None;
            }
        };
        match then {
            MaterializeThen::Retry(effect) => Some(effect),
            MaterializeThen::Mount { then, .. } => then.as_deref(),
            MaterializeThen::OpenPager(_) | MaterializeThen::Edit { .. } => None,
        }
    }

    impl EffectSliceExt for [Effect] {
        fn change_dir(&self) -> Option<ChangeDirView<'_>> {
            match self {
                [
                    Effect::ChangeDir {
                        path,
                        focus,
                        on_ok,
                        err_prefix,
                        ..
                    },
                ] => Some(ChangeDirView {
                    path,
                    focus: focus.as_deref(),
                    on_ok: on_ok.as_deref(),
                    err_prefix,
                }),
                _ => None,
            }
        }

        fn read_pane_text(&self) -> Option<(&PaneTextKind, &PaneTextSink)> {
            match self {
                [Effect::ReadPaneText { kind, then, .. }] => Some((kind, then)),
                _ => None,
            }
        }

        fn pane_key(&self) -> Option<crossterm::event::KeyEvent> {
            self.iter().find_map(|effect| match effect {
                Effect::SendToPane {
                    input: super::PaneInput::Key(key),
                    ..
                } => Some(*key),
                _ => None,
            })
        }

        fn pane_bytes(&self) -> Option<Vec<u8>> {
            let mut sends = self.iter().filter_map(|effect| match effect {
                Effect::SendToPane {
                    target: super::PaneTarget::Active,
                    input,
                    ..
                } => Some(input),
                _ => None,
            });
            let bytes = match sends.next()? {
                super::PaneInput::Key(key) => crate::pane::input::encode_key(*key, false),
                super::PaneInput::Bytes(bytes) => bytes.clone(),
                _ => return None,
            };
            sends.next().is_none().then_some(bytes)
        }

        fn clipboard_capture_tab(&self) -> Option<&str> {
            self.iter().find_map(|effect| match effect {
                Effect::CaptureClipboardImage(op, ..) => Some(op.tab_id.as_str()),
                _ => None,
            })
        }

        fn transcript_index(&self) -> Option<&crate::app::image_ops::TranscriptIndexOp> {
            match self {
                [Effect::IndexTranscriptImages(op, ..)] => Some(op),
                _ => None,
            }
        }

        fn inventory(&self) -> Option<&crate::app::inventory_ops::InventoryOp> {
            match self {
                [Effect::Inventory(op, ..)] => Some(op),
                _ => None,
            }
        }

        fn clipboard(&self) -> Option<(&str, String)> {
            let mut copies = self.iter().filter_map(|effect| match effect {
                Effect::CopyToClipboard { text, ok } => Some((text.as_str(), ok.success(text))),
                _ => None,
            });
            let copy = copies.next()?;
            copies.next().is_none().then_some(copy)
        }

        fn typed_input(&self) -> Option<&Effect> {
            self.iter().find(|effect| types_at_a_child(effect))
        }

        #[cfg(unix)]
        fn capture_signals(&self) -> Vec<spyc_jar::proto::JarSignal> {
            self.iter()
                .filter_map(|effect| match effect {
                    Effect::SignalCapture { sig } => Some(*sig),
                    _ => None,
                })
                .collect()
        }
    }

    /// Borrowed view over an `Effect::ChangeDir`'s fields, decoupling tests
    /// from the struct's layout: only the one destructure in `change_dir`
    /// sees the fields (via `..`), so a new field never breaks a caller.
    pub struct ChangeDirView<'a> {
        path: &'a Path,
        focus: Option<&'a Path>,
        on_ok: Option<&'a str>,
        err_prefix: &'a str,
    }

    impl ChangeDirView<'_> {
        /// The destination directory.
        pub fn path(&self) -> &Path {
            self.path
        }
        /// The row to focus after the chdir, if any.
        pub fn focus(&self) -> Option<&Path> {
            self.focus
        }
        /// The success flash, if any.
        pub fn on_ok(&self) -> Option<&str> {
            self.on_ok
        }
        /// The error-flash prefix.
        pub fn err_prefix(&self) -> &str {
            self.err_prefix
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ClipMsg, Effect, PaneInput, PostAction};

    #[test]
    fn pane_input_settles_prompt_on_commit_or_decline() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let key = |c| PaneInput::Key(KeyEvent::new(c, KeyModifiers::NONE));
        // Answering: a real Enter keypress or a bare CR/LF.
        assert!(key(KeyCode::Enter).settles_prompt());
        assert!(PaneInput::Bytes(b"\r".to_vec()).settles_prompt());
        assert!(PaneInput::Bytes(b"\n".to_vec()).settles_prompt());
        assert!(PaneInput::Bytes(b"\r\n".to_vec()).settles_prompt());
        // Dismissing settles it too — the question is off the screen either way,
        // and no hook reports the dismissal (a declined turn ends as an interrupt,
        // which doesn't fire `Stop`), so this is the only signal spyc gets.
        let ctrl = |c| PaneInput::Key(KeyEvent::new(c, KeyModifiers::CONTROL));
        assert!(key(KeyCode::Esc).settles_prompt());
        assert!(PaneInput::Bytes(b"\x1b".to_vec()).settles_prompt());
        assert!(ctrl(KeyCode::Char('c')).settles_prompt());
        assert!(ctrl(KeyCode::Char('C')).settles_prompt());
        assert!(PaneInput::Bytes(b"\x03".to_vec()).settles_prompt());
        // Everything else leaves a latched blocked dot stuck: navigation, typing,
        // and pastes that merely *contain* a newline.
        assert!(!key(KeyCode::Char('y')).settles_prompt());
        assert!(!key(KeyCode::Down).settles_prompt());
        assert!(!PaneInput::Bytes(b"line1\nline2".to_vec()).settles_prompt());
        assert!(!PaneInput::Bytes(b"1".to_vec()).settles_prompt());
        assert!(!key(KeyCode::Char('3')).settles_prompt());
        // A bare `c` is a letter, not an interrupt — only the modifier makes it one.
        assert!(!key(KeyCode::Char('c')).settles_prompt());
        assert!(!PaneInput::Bytes(b"c".to_vec()).settles_prompt());
        // And other ctrl chords are ordinary keystrokes to the child.
        for c in ['a', 'd', 'z', 'r'] {
            assert!(
                !ctrl(KeyCode::Char(c)).settles_prompt(),
                "^{c} must not settle the prompt"
            );
        }
        // An escape *sequence* is a keypress, not a decline — the arrow keys the
        // user presses to move through the very question this would clear.
        for seq in [&b"\x1b[A"[..], b"\x1b[B", b"\x1b[C", b"\x1b[D", b"\x1bOA"] {
            assert!(
                !PaneInput::Bytes(seq.to_vec()).settles_prompt(),
                "escape sequence {seq:?} must not read as a decline"
            );
        }
    }

    #[test]
    fn clip_pane_lines_count_recomputed_from_text() {
        // The count is `lines().count()` on the carried text — a trailing
        // newline does NOT add a phantom line (matches the former inline
        // `text.lines().count()`).
        assert_eq!(
            ClipMsg::PaneLines.success("a\nb\nc"),
            "yanked 3 lines from pane"
        );
        assert_eq!(
            ClipMsg::PaneLines.success("a\nb\n"),
            "yanked 2 lines from pane"
        );
        assert_eq!(
            ClipMsg::PaneLines.success("solo"),
            "yanked 1 line from pane"
        );
    }

    #[test]
    fn clip_scrollback_string() {
        assert_eq!(
            ClipMsg::Scrollback.success("x\ny"),
            "yanked 2 lines (full scrollback)"
        );
        assert_eq!(
            ClipMsg::Scrollback.success("x"),
            "yanked 1 line (full scrollback)"
        );
    }

    #[test]
    fn clip_multipath_uses_carried_count_not_text() {
        // count is carried, so a path containing a newline can't inflate it.
        assert_eq!(
            ClipMsg::MultiPath { count: 3 }.success("/a\nwith newline\n/b\n/c"),
            "yanked 3 paths"
        );
    }

    #[test]
    fn clip_single_path_no_ellipsis_under_80_bytes() {
        let p = "/short/path";
        assert_eq!(ClipMsg::SinglePath.success(p), format!("yanked path: {p}"));
    }

    #[test]
    fn clip_single_path_ellipsis_over_80_bytes_ascii() {
        let p = "a".repeat(100);
        let preview: String = p.chars().take(80).collect();
        assert_eq!(
            ClipMsg::SinglePath.success(&p),
            format!("yanked path: {preview}…")
        );
    }

    /// A chrome selection echoes what was taken with the confirmation **trailing**
    /// it. A `copied: ` prefix put the marker where the user's eye starts, on a line
    /// that is usually whatever the status bar was already saying — so copying an
    /// error off it produced `copied: <path>: not a regular file`, which reads as a
    /// copy that failed rather than a successful copy of a failure message.
    #[test]
    fn clip_status_line_echo_trails_the_confirmation() {
        assert_eq!(
            ClipMsg::StatusLine { whole_row: None }
                .success("/Users/me/src/spyc/docs: not a regular file"),
            "/Users/me/src/spyc/docs: not a regular file (copied)"
        );
        // The echo is not prefixed, so it still begins with the selected text.
        assert!(
            !ClipMsg::StatusLine { whole_row: None }
                .success("anything")
                .starts_with("copied"),
            "the marker trails"
        );
    }

    /// Over the preview limit the `…` stays attached to the text it truncated,
    /// ahead of the confirmation — `<preview>… (copied)`, never `<preview> (copied)…`.
    #[test]
    fn clip_status_line_ellipsis_precedes_the_confirmation() {
        let long = "z".repeat(75);
        let preview: String = long.chars().take(60).collect();
        assert_eq!(
            ClipMsg::StatusLine { whole_row: None }.success(&long),
            format!("{preview}… (copied)")
        );
    }

    /// Copying part of a FLASH echoes the whole message, not the fragment. The
    /// echo lands on the flash row, so echoing the fragment replaces the message
    /// with a piece of itself — reported as the line jumping left, because the
    /// drag highlight kept its columns while the text under it got shorter.
    #[test]
    fn clip_status_line_echo_keeps_the_message_it_was_taken_from() {
        let whole = "directory not found, returning to project home";
        // Columns 14..41 of that message — the reported drag.
        let fragment = "found, returning to project";
        assert_eq!(
            ClipMsg::StatusLine {
                whole_row: Some(whole.to_string())
            }
            .success(fragment),
            format!("{whole} (copied)"),
            "the message survives its own copy"
        );
        // The status bar and divider are other rows: they still echo the fragment,
        // which is the point of substring selection.
        assert_eq!(
            ClipMsg::StatusLine { whole_row: None }.success(fragment),
            format!("{fragment} (copied)")
        );
    }

    #[test]
    fn clip_prompt_ellipsis_gated_on_byte_length_with_multibyte() {
        // 30 'é' chars = 60 bytes (2 bytes each). `chars().take(60)` keeps
        // all 30; the `…` gate is on BYTE length (`text.len() > 60`), so
        // 60 bytes is NOT over the threshold → no ellipsis. This pins the
        // char-preview vs byte-gate distinction the inline site had.
        let exactly_60_bytes = "é".repeat(30);
        assert_eq!(exactly_60_bytes.len(), 60);
        assert_eq!(
            ClipMsg::Prompt.success(&exactly_60_bytes),
            format!("yanked prompt: {exactly_60_bytes}")
        );

        // 31 'é' = 62 bytes > 60 → ellipsis; preview is the first 60 CHARS
        // (= all 31 here, since take(60) > 31), so the whole string then `…`.
        let over = "é".repeat(31);
        assert_eq!(over.len(), 62);
        let preview: String = over.chars().take(60).collect();
        assert_eq!(
            ClipMsg::Prompt.success(&over),
            format!("yanked prompt: {preview}…")
        );
    }

    #[test]
    fn identified_question_input_guard_is_used_by_the_effect_executor() {
        let production = crate::guard_support::production_half(include_str!("pane_input.rs"));
        let active = production
            .split_once("PaneTarget::Active => self.runtime.project_mut().pane_tabs.as_mut()")
            .unwrap()
            .1;
        let active = active.split_once("PaneTarget::Overlay =>").unwrap().0;
        assert!(active.contains("clear_blocked_for_input(info, &input, recovery);"));
        assert!(active.contains("self.state.codex_recovery.get_mut(&info.id)"));
    }

    #[test]
    fn post_action_spawn_maps_to_one_foreground_exec() {
        let effects: Vec<Effect> = PostAction::Spawn {
            program: "sh".to_string(),
            args: vec!["-c".to_string(), "echo hi".to_string()],
            pause_after: true,
            subshell: false,
        }
        .into();
        match effects.as_slice() {
            [
                Effect::ForegroundExec {
                    program,
                    args,
                    pause_after,
                    subshell,
                    cwd,
                },
            ] => {
                assert_eq!(*cwd, None);
                assert_eq!(program, "sh");
                assert_eq!(args, &["-c".to_string(), "echo hi".to_string()]);
                assert!(pause_after, "pause_after must flow through byte-identical");
                assert!(!subshell);
            }
            other => panic!("expected one ForegroundExec, got {other:?}"),
        }
    }

    #[test]
    fn post_action_spawn_subshell_flows_through() {
        let effects: Vec<Effect> = PostAction::Spawn {
            program: "zsh".to_string(),
            args: vec![],
            pause_after: false,
            subshell: true,
        }
        .into();
        match effects.as_slice() {
            [Effect::ForegroundExec { subshell, .. }] => {
                assert!(subshell, "subshell must flow through byte-identical");
            }
            other => panic!("expected one ForegroundExec, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn sig_pause_message_state_and_id() {
        let s = super::SigOk::Pause(7);
        assert_eq!(s.message(), "task #7 paused — :resume to continue");
        assert!(s.paused(), "STOP success sets paused = true");
        assert_eq!(s.task_id(), 7);
    }

    #[cfg(unix)]
    #[test]
    fn sig_resume_message_state_and_id() {
        let s = super::SigOk::Resume(42);
        assert_eq!(s.message(), "task #42 resumed");
        assert!(!s.paused(), "CONT success sets paused = false");
        assert_eq!(s.task_id(), 42);
    }

    #[cfg(unix)]
    #[test]
    fn sig_pause_uses_em_dash_not_ascii_hyphen() {
        // U+2014 EM DASH — pins the exact separator (the inline site used
        // it; a refactor to " - " would be a silent byte divergence).
        let m = super::SigOk::Pause(1).message();
        assert!(m.contains('\u{2014}'), "must contain the em-dash U+2014");
        assert!(!m.contains(" - "), "must not be an ASCII ' - '");
    }
}
