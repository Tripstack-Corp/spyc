//! Keyboard input dispatch: the top-level `handle_key` router and the
//! mode-specific sub-handlers it delegates to — bound-action application
//! (`apply_user`), the prompt editors (`handle_prompt_key`,
//! `handle_vi_prompt_key`), the modal confirm handlers (remove,
//! graveyard purge-all, Claude crash-recover), and `undo_last_remove`.
//!
//! The same child-module `impl App` pattern as render / pager_handler /
//! commands: methods read App's private state via the descendant-module rule.
//! Three are `pub` — the run loop calls `handle_key`, the `apply` action path
//! in actions.rs calls `handle_remove_confirm_key` via a synthetic `y` key, and
//! `commands` calls `undo_last_remove`; the rest stay private. The
//! tab-completion helpers these delegate to (`tab_complete_path` etc.) stay in
//! `app` and resolve via the same rule.

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::keymap::{Action, BoundAction, ResolverOutcome};
use crate::pane::paste::bracketed_paste;

use super::pager_handler::PagerAction;
use super::route;
use super::update::UiMsg;
use super::{App, Effect, Mode, PaneInput, PaneTarget, View, sh_c};

pub(super) use held_answer::HeldAnswer;

/// What a key destined for the bottom pane should do, w.r.t. `^z` job control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PaneKeyAction {
    /// `^z` on a tab whose child has no job control of its own — toggle
    /// spyc-managed suspend/resume.
    Toggle,
    /// A non-`^z` key while the tab is suspended — swallow it (the child is
    /// stopped; forwarding would queue keystrokes that "type" on resume).
    EatSuspended,
    /// Forward to the pty as normal (the common case + a shell's own `^z`).
    Forward,
}

/// Decide a bottom-pane key's `^z` job-control fate. **Pure** (route.rs/focus.rs
/// template): `^z` toggles a spyc-managed suspend on every tab EXCEPT a shell
/// one, where it forwards so the shell backgrounds its own foreground job; a
/// suspended tab swallows every other key. Toggle covers both directions:
/// `toggle_pane_suspend` suspends when running and resumes when suspended.
///
/// The carve-out is the shell, not "everything but an agent": `toggle_pane_suspend`
/// signals the pty's foreground process group, which works for any child. A
/// full-screen TUI (`htop`, `rmatrix`, `vim`) runs with `ISIG` off, so the
/// forwarded `^z` reached it as a literal byte it discards — the key read as
/// dead on every non-agent tab.
pub(super) const fn pane_suspend_key_action(
    key: KeyEvent,
    is_shell: bool,
    suspended: bool,
) -> PaneKeyAction {
    let is_ctrl_z =
        matches!(key.code, KeyCode::Char('z')) && key.modifiers.contains(KeyModifiers::CONTROL);
    if is_ctrl_z && !is_shell {
        PaneKeyAction::Toggle
    } else if suspended {
        PaneKeyAction::EatSuspended
    } else {
        PaneKeyAction::Forward
    }
}

impl App {
    /// A key as it arrives: what is done once for each, then what it does
    /// ([`Self::dispatch_key`]). One held for a folder arrives only here.
    pub fn handle_key(&mut self, key: KeyEvent) -> Result<Vec<Effect>> {
        self.view
            .last_keys
            .note(key.code, std::time::Instant::now());
        // A mouse text selection is a transient, pointer-made thing: the next
        // keyboard action retires it, the way a terminal's own selection clears when
        // you type. Both of these hold POSITIONS (list row indices, pane screen
        // cells) rather than content, so leaving one up after the content moves
        // highlights whatever now occupies those positions — a stale band on an
        // unrelated file after a chdir, which is how this was reported.
        //
        // The pager's `visual` selection is deliberately NOT cleared here: it is
        // modal by request (vim-consistent), so `j`/`k` extend it and `Esc` cancels.
        self.view.list_selection = None;
        self.clear_pane_selection();
        self.view.chrome_selection = None;

        // Per-key dispatch trace, opt-in via `--key-trace` / SPYC_KEY_TRACE.
        // Captures the input as it arrives so a user reproducing an
        // "input doesn't work" issue can ship a log. We re-trace the
        // dispatch decision wherever a key gets routed.
        if crate::key_trace::is_enabled() {
            crate::key_trace::log(&format!(
                "RX kind={:?} code={:?} mods={:?} pane_focused={} pending={:?}",
                key.kind,
                key.code,
                key.modifiers,
                self.state.pane_focused(),
                self.state.resolver.pending_display(),
            ));
            // Stamp so any subsequent TX (pty write) logs its
            // latency against this event.
            crate::key_trace::note_rx_event();
        }

        if self.answer_still_held(key) {
            crate::key_trace::log("  swallowed (the held answer)");
            return Ok(Vec::new());
        }

        if super::util::is_post_chord_bounce(
            self.view.focus_chord_completed,
            key,
            self.state.resolver.is_pending(),
        ) {
            crate::key_trace::log("  swallowed (the held chord key)");
            return Ok(Vec::new());
        }
        // Another key, or a new press: the chord's was let go.
        self.view.focus_chord_completed = None;
        self.dispatch_key(key)
    }

    /// Whether `key` is a `^C` that has nothing to end, now told so.
    ///
    /// ^C is intentionally a no-op at the spyc-normal level (we
    /// don't quit on Ctrl+C, that footgun's too easy with one
    /// stray chord). Flash a hint so the user isn't left
    /// wondering whether the key got captured -- common after
    /// coming back from a `p` → `$PAGER` takeover where they
    /// tried to ^C out of less and might have sent a second one
    /// in confusion.
    ///
    /// Exclusions:
    ///  - Capture mode forwards ^C to the child as 0x03 below.
    ///  - Prompting mode treats ^C as cancel (vi muscle memory:
    ///    `^C` in `:` should drop you back to normal mode, same
    ///    as Esc) -- handled in `handle_vi_prompt_key`.
    ///  - Pane focused: ^C must reach the child (zsh, etc.) so the
    ///    user can interrupt a running command. Forwarding happens
    ///    at the pane-focused dispatch below.
    ///  - Pager open: ^C is contextual to the pager (interrupt a
    ///    running task viewer, "process already stopped" hint
    ///    when the task is done, "press Esc / q to close" for
    ///    other pager views). Without this exclusion the user
    ///    sees the spyc-list flash on the *background* status
    ///    bar while looking at the pager — wrong screen for the
    ///    notice.
    fn says_ctrl_c_quits_nothing(&mut self, key: KeyEvent) -> bool {
        let pane_has_focus =
            self.runtime.project().pane_tabs.is_some() && self.state.pane_focused();
        if matches!(key.code, KeyCode::Char('c'))
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && self.runtime.pending_capture.is_none()
            && !matches!(self.state.mode, Mode::Prompting(_))
            && !pane_has_focus
            // There it types what the label `c` is on.
            && self.view.quick_select.is_none()
            && self.view.project().pager.is_none()
        {
            self.state.flash_info(
                "^C is not a quit binding — use Q (or :q) to quit, Esc to cancel modes",
            );
            return true;
        }
        false
    }

    /// What a key that has arrived does: as it does, or once the folder it was
    /// held for is open, or once the menu or question it was typed at has gone.
    pub(in crate::app) fn dispatch_key(&mut self, key: KeyEvent) -> Result<Vec<Effect>> {
        // Any keypress clears a lingering flash message.
        let unseen = self.state.clear_flash_for_key();
        // Per-turn; the pager sink re-arms it (#166 flash relocation).
        self.view.input_went_to_pager = false;

        if self.stops_a_look(key) {
            return Ok(Vec::new());
        }

        if self.says_ctrl_c_quits_nothing(key) {
            return Ok(Vec::new());
        }

        // Input routing. The destination decision lives in
        // `route::route_input` — a pure function over a small state
        // snapshot covering BOTH the modal overlays (finder, capture,
        // overlay-dismiss, quick-select, harpoon — which eat all input)
        // and the content destinations. Several routing-shape bugs
        // shipped within a week (#75, #78, #80, #81, plus the original
        // V-key bug) because every routing site reinvented the
        // (focus, mount, key-type) decision; the router collapses those
        // guards into one place and each sink here is a thin dispatch
        // arm. `handle_paste` matches the same `InputSink` exhaustively,
        // so keys and paste cannot drift. (The `^C` flash above stays
        // inline — it's a key-only side effect on the Resolver path, not
        // a sink; its guards already exclude every modal/content context,
        // and a paste never triggers it.) See `src/app/route.rs`.
        let snap = self.route_snapshot();
        let sink = route::route_input(snap, route::InputKind::Key(key));
        if let Some(effects) = self.key_behind_the_open(sink, key) {
            return Ok(effects);
        }
        match sink {
            // ── modal sinks: eat all input, checked before content ──
            route::InputSink::FindPicker => {
                // The finder always mounts its pager, so the `^C` flash
                // above (gated on `pager.is_none()`) never pre-empts it.
                self.handle_find_picker_key(key);
                return Ok(Vec::new());
            }
            route::InputSink::Capture => return Ok(self.handle_capture_key(key)),
            route::InputSink::OverlayDismiss => {
                self.dismiss_overlay();
                return Ok(Vec::new());
            }
            route::InputSink::QuickSelect => return Ok(self.handle_quick_select_key(key)),
            route::InputSink::Harpoon => return Ok(self.handle_harpoon_menu_key(key)),
            route::InputSink::ImageGallery => return Ok(self.handle_image_gallery_key(key)),
            route::InputSink::ImageView => return Ok(self.handle_image_view_key(key)),
            route::InputSink::Menu => return self.handle_menu_key(key),
            // ── content sinks ──
            route::InputSink::OverlayPty => {
                // Forward the keystroke to the overlay pty via the sole
                // executor (no flash — result was always ignored).
                return Ok(vec![Effect::SendToPane {
                    target: PaneTarget::Overlay,
                    input: PaneInput::Key(key),
                    on_ok: None,
                    err_prefix: None,
                }]);
            }
            route::InputSink::PagerKey => return Ok(self.handle_pager_key(key)),
            route::InputSink::PaneScroll => return Ok(self.handle_pane_scroll_key(key)),
            route::InputSink::PaneExitedFlash => {
                self.typed_into_an_ended_tab(1);
                return Ok(Vec::new());
            }
            route::InputSink::BottomPane => {
                // `^z` job-control for the bottom pane, decided purely (tested):
                // `^z` toggles a spyc-managed suspend/resume on any non-shell tab
                // (so claude can't self-suspend and trip the macOS false-exit, and
                // so a raw-mode TUI that ignores the byte still suspends); while
                // suspended every other key is swallowed (the child is stopped —
                // forwarding would queue keystrokes that "type" on resume); a
                // shell tab forwards so its own job control keeps working. Meta
                // chords never reach here (they route to the resolver), so
                // `^a-x` still closes a suspended tab.
                let (is_shell, suspended) = self.active_tab_shell_and_suspended();
                match pane_suspend_key_action(key, is_shell, suspended) {
                    PaneKeyAction::Toggle => {
                        return self.dispatch_key_action(Action::PaneToggleSuspend, key.code);
                    }
                    PaneKeyAction::EatSuspended => {
                        self.state.flash_info("pane suspended — ^z to resume");
                        return Ok(Vec::new());
                    }
                    PaneKeyAction::Forward => {}
                }
                return Ok(self.pane_key(key));
            }
            route::InputSink::Prompt => {
                return Ok(self.handle_prompt_key(key));
            }
            route::InputSink::Resolver => {
                // Fall through to the inventory/graveyard view
                // special cases and the resolver invocation below.
            }
        }
        if let Some(effects) = self.view_key(key) {
            return Ok(effects);
        }
        let by_leader = self.state.resolver.in_leader();
        let outcome = self.feed_resolver_noting(key);
        if crate::key_trace::is_enabled() {
            crate::key_trace::log(&format!("  resolver -> {outcome:?}"));
        }
        if !by_leader && self.only_asks_to_detach(&outcome, key, unseen) {
            return Ok(Vec::new());
        }
        match outcome {
            ResolverOutcome::Action(action) => return self.dispatch_key_action(action, key.code),
            ResolverOutcome::User(bound) => return self.dispatch_key_binding(bound),
            ResolverOutcome::Pending => self.arm_chord_hint(),
            ResolverOutcome::Ignored => self.clear_chord_hint(),
        }
        Ok(Vec::new())
    }

    /// A chord prefix is armed — schedule the which-key hint popup (unless
    /// disabled, or this is just a count prefix, which is `Pending` but not a
    /// chord). `settle_chord_hint` shows it if the chord is still pending when
    /// the delay elapses.
    fn arm_chord_hint(&mut self) {
        let config = &self.state.active_project().config;
        let delay = config.layout.chord_hint_delay_ms;
        if delay > 0 && self.state.resolver.is_pending() {
            self.view.chord_hint_due =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(delay));
            self.view.chord_hint = None;
        } else {
            self.clear_chord_hint();
        }
    }

    /// A key for the pane's program, not suspended: `Shift-PgUp` to the
    /// history or an image key if spyc takes it, else forwarded.
    fn pane_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if let Some(effects) = self.shift_page_up_into_history(key) {
            return effects;
        }
        if let Some(effects) = self.image_key(key) {
            return effects;
        }
        // The agent reads the system clipboard itself on its paste key
        // (the terminal can't carry image bytes), so this is spyc's one
        // chance to keep a copy of what it just took. Purely additive:
        // the key still forwards below, unmodified.
        let capture = self.plan_clipboard_capture(key);
        // Commit prompt tracking only after the input queue accepts it.
        // Clipboard capture rides alongside the key forward, which the
        // Claude vim `Esc` guard may drop (`esc_guard`).
        let mut effects = self.send_pane_key(key);
        effects.extend(capture);
        effects
    }

    /// A key held for a folder on its way in ([`Self::held_for_folder`]) or for
    /// a `W l`'s list ([`Self::held_for_worktrees`]), or one
    /// the inventory or graveyard view in the column takes itself: `Some`
    /// with its effects, `None` for the resolver. A chord's next key, and a
    /// prefix that arms one from the pane, are the resolver's, never a view's:
    /// the inventory's `x`, `p` and `Esc` also end `^a x`, `^a p` and `^a Esc`
    /// (#963).
    fn view_key(&mut self, key: KeyEvent) -> Option<Vec<Effect>> {
        let event = crossterm::event::Event::Key(key);
        if self.held_for_folder(&event) || self.held_for_worktrees(&event) {
            return Some(Vec::new());
        }
        let views_own = !super::util::is_spyc_meta_when_pane_focused(
            key,
            self.state.resolver.is_pending(),
            true,
        );
        if views_own && self.state.cur().view == View::Inventory {
            return self.inventory_view_key(key);
        }
        // Graveyard view: same shape as inventory; verbs are restore/purge
        // instead of put/tag. `dd` (vim-style two-key delete) is implemented
        // via the pager's `d` already being free here — second `d` confirms.
        if self.state.cur().view == View::Graveyard {
            if views_own {
                return Some(self.handle_graveyard_view_key(key));
            }
            // Any other key clears a half-typed `dd` or `gg`.
            self.view.graveyard_pending_d = None;
            self.view.graveyard_pending_g = false;
        }
        let gives_up = views_own && key.code == KeyCode::Esc && key.modifiers.is_empty();
        // `Esc` is a half-typed chord's or count's first.
        let half_typed = self.state.resolver.is_pending() || self.state.resolver.has_count();
        if gives_up && !half_typed && self.gives_up_connects(None) {
            return Some(Vec::new());
        }
        None
    }

    /// The inventory view's own keys. The verb arms require a *bare* key (no
    /// Ctrl/Alt) — matching `key.code` alone let `^d`/`^x` (common
    /// half-page-scroll chords) hit the `Char('x'|'d')` arm and destructively
    /// drop the cursor item. A modified key falls through to the resolver
    /// instead.
    fn inventory_view_key(&mut self, key: KeyEvent) -> Option<Vec<Effect>> {
        let bare = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => {
                self.state.toggle_inventory_view();
                Some(Vec::new())
            }
            KeyCode::Char('x' | 'd') if bare => Some(self.state.drop_cursor()),
            KeyCode::Char(' ' | 't') if bare => {
                if let Some(at) = self.state.inventory_cursor_index() {
                    self.state.inventory.toggle_pick(at);
                }
                self.state.cur_mut().list_generation =
                    self.state.cur().list_generation.wrapping_add(1);
                let rpc = self.state.cur().grid_dims.rows_per_col as usize;
                self.state
                    .cursor_move_vertical(1, rpc, self.state.cur().rows.len());
                Some(Vec::new())
            }
            KeyCode::Char('p') if bare => Some(self.put_inventory_to_cwd()),
            _ => None,
        }
    }

    /// Dispatch the action a key completed, counting it toward its menu hint's
    /// fade (`menu_hints`). The count's write goes first: an action may end in a
    /// `ForegroundExec`, which must be the tick's last effect.
    fn dispatch_key_action(&mut self, action: Action, code: KeyCode) -> Result<Vec<Effect>> {
        self.clear_chord_hint();
        // Its repeats aren't for the pane that has the keys from now on.
        if matches!(action, Action::PaneFocusDown | Action::PaneFocusUp) {
            self.view.focus_chord_completed = Some((std::time::Instant::now(), code));
        }
        let mut effects: Vec<Effect> = self.learn_key(&action).into_iter().collect();
        effects.extend(self.update(UiMsg::Action(action))?);
        Ok(effects)
    }

    /// Dispatch the user's own binding a key completed. A plain action counts
    /// as [`Self::dispatch_key_action`]'s does: the user's key teaches it too.
    fn dispatch_key_binding(&mut self, bound: BoundAction) -> Result<Vec<Effect>> {
        self.clear_chord_hint();
        let mut effects: Vec<Effect> = match &bound {
            BoundAction::Plain(action) => self.learn_key(action).into_iter().collect(),
            _ => Vec::new(),
        };
        effects.extend(self.update(UiMsg::Bound(bound))?);
        Ok(effects)
    }

    /// Tear down the which-key chord-hint popup and its pending timer. If a
    /// popup was actually on screen, request a full repaint so its overlay
    /// cells are cleared from underneath (the overlay-dismiss convention).
    pub(super) fn clear_chord_hint(&mut self) {
        self.view.chord_hint_due = None;
        if self.view.chord_hint.take().is_some() {
            self.view.needs_full_repaint = true;
        }
    }

    /// Handle a key for a live `!` capture: `^C` → SIGINT, `^\` → SIGKILL +
    /// teardown, `^Z` → background, else forward the bytes so prompts get
    /// answered. Classification is the pure [`PagerAction::of_capture_key`],
    /// whose three are the capture's menu too; reached via the
    /// `InputSink::Capture` arm, which guarantees `pending_capture` is set.
    fn handle_capture_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if self.runtime.pending_capture.is_none() {
            return Vec::new();
        }
        if let Some(action) = PagerAction::of_capture_key(key) {
            return self.apply_pager_key(action);
        }
        // A capture is a bare `PtyHost` with no terminal engine, so no DECCKM
        // state exists to honour — the CSI form is what a terminal that never
        // negotiated the mode sends.
        let bytes = crate::pane::input::encode_key(key, false);
        if bytes.is_empty() {
            Vec::new()
        } else {
            vec![Effect::SendToCapture { bytes }]
        }
    }

    /// Tear down a top-overlay subprocess that has exited and is being
    /// held on screen awaiting any input (so short-lived commands like
    /// `;ls` don't flash and vanish). Reached via the
    /// `InputSink::OverlayDismiss` dispatch arm.
    fn dismiss_overlay(&mut self) {
        self.runtime.project_mut().top_overlay = None;
        self.view.project_mut().overlay_awaiting_dismiss = false;
        self.view.project_mut().overlay_auto_dismiss = false;
        self.view.project_mut().overlay_column = None;
        self.view.needs_full_repaint = true;
        // The overlay just closed — drop the stale `Overlay` focus this frame.
        self.recompute_focus();
        self.state.flash_info("command finished");
    }

    /// Route a bracketed-paste event through the SAME authority as keys
    /// (`route_input`), matching `InputSink` exhaustively so paste and keys
    /// cannot diverge: a paste lands wherever a non-meta key would. The leaf
    /// behaviour differs per kind (a paste is a block; a key is one stroke),
    /// but the routing is shared. Returns effects for the sole executor
    /// (`run_effects`); a paste is infallible, so no `Result` (unlike
    /// `handle_key`, which can fail inside `update`).
    pub(crate) fn handle_paste(&mut self, text: String) -> Vec<Effect> {
        self.clear_pane_selection();
        if crate::key_trace::is_enabled() {
            crate::key_trace::log(&format!(
                "RX paste len={} pane_focused={} mode={:?}",
                text.len(),
                self.state.pane_focused(),
                std::mem::discriminant(&self.state.mode),
            ));
        }
        self.dispatch_paste(text)
    }

    /// [`Self::dispatch_key`], for a paste.
    pub(in crate::app) fn dispatch_paste(&mut self, text: String) -> Vec<Effect> {
        let snap = self.route_snapshot();
        let sink = route::route_input(snap, route::InputKind::Paste);
        if self.opens_for_a_paste(sink) {
            self.handle_pager_paste(&text);
            return Vec::new();
        }
        match sink {
            // ── modal sinks ──
            route::InputSink::FindPicker => {
                self.paste_into_find_picker(&text);
                Vec::new()
            }
            route::InputSink::Capture => {
                // Forward to the running `!` capture child RAW — no bracketed
                // markers. Captures are usually sudo / ssh / password prompts
                // that never enable bracketed-paste mode (DECSET 2004), so
                // wrapping would inject literal `\e[200~` escapes into the
                // answer. Matches the raw keystroke forwarding in
                // `handle_capture_key`. (Previously this leaked to the pane.)
                if text.is_empty() {
                    Vec::new()
                } else {
                    vec![Effect::SendToCapture {
                        bytes: text.into_bytes(),
                    }]
                }
            }
            route::InputSink::OverlayDismiss => {
                // Any input dismisses a held, exited overlay — a paste too.
                self.dismiss_overlay();
                Vec::new()
            }
            // A paste is no key of the menu's, so it closes the menu and lands
            // where it would have with none open.
            route::InputSink::Menu => {
                self.clear_chord_hint();
                self.dispatch_paste(text)
            }
            // No text sink — swallow (don't leak to the bottom pane). Quick-
            // select / harpoon / the image gallery are single-key menus;
            // pane-scrollback is effectively dead (scroll routes via PagerKey).
            route::InputSink::QuickSelect
            | route::InputSink::Harpoon
            | route::InputSink::ImageGallery
            | route::InputSink::ImageView
            | route::InputSink::PaneScroll => Vec::new(),
            // ── content sinks ──
            route::InputSink::Prompt => {
                if self.asks_to_connect() {
                    return self.paste_at_the_consent(text);
                }
                // Splice into the active prompt buffer. Strip newlines (prompts
                // are single-line). A question one key answers has none to show it
                // in, and a paste is no answer: it says that beside itself.
                if let Mode::Prompting(ref mut p) = self.state.mode
                    && !Self::answers_on_one_key(&p.kind)
                {
                    let clean = text.replace(['\n', '\r'], " ");
                    if let Some(ed) = p.editor.as_mut() {
                        // Editor (`!` / `;` / `:`): splice at the cursor, then
                        // sync the canonical buffer from the editor.
                        ed.insert_str(&clean);
                        p.buffer = ed.text();
                    } else {
                        // Simple prompt (search, mkdir, …): no cursor, append.
                        p.buffer.push_str(&clean);
                    }
                } else if let Mode::Prompting(ref mut p) = self.state.mode {
                    p.suggestion = Some("paste dropped: one key answers this".to_owned());
                }
                self.follow_search();
                Vec::new()
            }
            route::InputSink::PagerKey => {
                // Into the pager's `/`-search buffer when typing one; else a
                // pager has no text input, so it flashes a hint. (Previously a
                // paste here leaked to the bottom pane.)
                self.handle_pager_paste(&text);
                Vec::new()
            }
            route::InputSink::OverlayPty => {
                // Route to the `V`/`;` top-overlay subprocess, bracketed so it
                // arrives as one block. Don't steal focus.
                vec![Effect::SendToPane {
                    target: PaneTarget::Overlay,
                    input: PaneInput::Bytes(bracketed_paste(&text)),
                    on_ok: None,
                    err_prefix: None,
                }]
            }
            route::InputSink::BottomPane => {
                // The user is interacting with the bottom pane — focus it (as a
                // keystroke there would) and track the text for `yP`. The pane
                // wraps it in bracketed-paste markers only when the child
                // enabled the mode (`Pane::send_paste`).
                if !self.state.pane_focused() {
                    self.set_pane_focus(true);
                }
                vec![Effect::SendToPane {
                    target: PaneTarget::Active,
                    input: PaneInput::Paste { text },
                    on_ok: None,
                    err_prefix: None,
                }]
            }
            route::InputSink::PaneExitedFlash => {
                // An exited tab has no live pty — flash, never write bytes to a
                // dead pane (the former leak).
                self.typed_into_an_ended_tab(text.len());
                Vec::new()
            }
            route::InputSink::Resolver => {
                let event = crossterm::event::Event::Paste(text.clone());
                if self.held_for_folder(&event) || self.held_for_worktrees(&event) {
                    return Vec::new();
                }
                // File-list normal mode — nowhere sensible to send a paste.
                // Some terminals wrap rapid-fire keystrokes in bracketed paste,
                // so flash rather than silently drop.
                let n = text.chars().count();
                self.state.flash_info(format!(
                    "paste ignored ({n} chars) — open `:` or `^\\` to paste"
                ));
                Vec::new()
            }
        }
    }

    /// A paste while the F-finder is open is a filename to filter by, not input
    /// for the bottom pane. Newlines are stripped: the query is a single-line
    /// fuzzy filter over paths.
    fn paste_into_find_picker(&mut self, text: &str) {
        if let Some(picker) = self.runtime.find_picker.as_mut() {
            let clean = text.replace(['\n', '\r'], "");
            if !clean.is_empty() {
                picker.query.push_str(&clean);
                picker.refilter();
                self.render_find_picker();
            }
        }
    }

    /// Handle a terminal resize: lay every open project out again
    /// ([`Self::lay_out_project`]), so child shells re-render at the new size
    /// and the pagers baked for a width (help, about, a git view) reflow, then
    /// reload the split preview.
    pub(crate) fn handle_resize(&mut self, cols: u16, rows: u16) {
        let was_too_small = self.frame_too_small();
        self.view.term_size = (cols, rows);
        // The terminal drops the cells it is squeezed out of, and a burst that
        // ends at the size it began at, taken in one turn, leaves the frame's
        // size as it was, so ratatui would draw only what spyc changed (#1885).
        self.view.needs_full_repaint = true;
        // Below the floor nothing is laid out, so every pane keeps the size it
        // had: the next size that fits lays them out again (#1874).
        if self.frame_too_small() {
            return;
        }
        if was_too_small {
            self.end_blind_chord();
        }
        let area = ratatui::layout::Rect::new(0, 0, cols, rows);
        // A project the user isn't in is laid out again too, each to its own
        // layout, so its children and pagers fit when it is next in view.
        let projects: Vec<super::state::ProjectId> = self
            .state
            .open_projects()
            .map(|project| project.id)
            .collect();
        for id in projects {
            self.in_project(id, |app| app.lay_out_project(area));
        }
        // The split preview's markdown was wrapped to the old column width;
        // re-render it off-thread at the new width (no-op when no preview is
        // open). The in-flight guard collapses a resize-drag's event burst to a
        // single trailing re-render. The project in view's only: one reload
        // slot serves every project, and a switch reloads the arriving one's.
        self.kick_preview_reload();
    }

    /// Lay the active project out again for a terminal of `area`: its tabs,
    /// its top overlay, and the pagers baked for a width.
    fn lay_out_project(&mut self, area: ratatui::layout::Rect) {
        self.fit_tabs(area);
        self.fit_overlays();
        // Help content is baked at open time for the current width (wrap
        // points, column count). Rebuild so it matches the new dimensions.
        if self.help_is_open() {
            self.reopen_in_place(Self::build_help);
        }
        // Same for about: its markdown wrap points are baked at render time.
        if self.about_is_open() {
            self.reopen_in_place(Self::open_about);
        }
        let theme = self.view.theme.clone();
        if let Some(list) = self.view.project_mut().pager.as_mut() {
            list.fit_list(area);
            list.fit_list_help(area, &theme);
            if let Some(covered) = list.covered.as_deref_mut() {
                covered.fit_list(area);
            }
        }
        // A git-view pager (diff/show) bakes its side-by-side columns and
        // wrapped long lines to a fixed body width — re-lay-out at the new
        // width so it reflows. No-op when no git-view pager is open; the syntax
        // highlight is cached on the stream, so this is layout-only (no syntect).
        self.dispatch_pager_command(crate::app::pager_stream::PagerStreamCmd::Rerender);
    }

    /// Dispatch a user-defined binding. Inline-data actions (unix command,
    /// preset pattern, preset path) run through the same machinery as the
    /// built-in prompts but skip the prompt UI.
    pub(super) fn apply_user(&mut self, bound: &BoundAction) -> Result<Vec<Effect>> {
        if let Some(what) = crate::app::state::far::binding_refused(bound)
            && let Some(why) = self.state.refused_there(what)
        {
            self.state.flash_error(why);
            return Ok(Vec::new());
        }
        match bound {
            BoundAction::Plain(action) => return self.apply(action),
            BoundAction::UnixCmd(template) => {
                return match self.state.expand_selection_percent(template) {
                    Ok(cmd) => Ok(sh_c(&cmd, true)),
                    Err(e) => {
                        self.state.flash_error(e.to_string());
                        Ok(Vec::new())
                    }
                };
            }
            BoundAction::PatternPick(pattern) => {
                if let Ok(pat) = glob::Pattern::new(pattern) {
                    // Collect first: the entries read borrows `cur()`, which would
                    // clash with the `cur_mut()` insert in the loop body.
                    let matched: Vec<std::path::PathBuf> = self
                        .state
                        .cur()
                        .listing
                        .entries
                        .iter()
                        .filter(|e| pat.matches(&e.name))
                        .map(|e| e.path.clone())
                        .collect();
                    for path in &matched {
                        self.state.cur_mut().picks.insert(path);
                    }
                    self.state.cur_mut().list_generation =
                        self.state.cur().list_generation.wrapping_add(1);
                }
            }
            BoundAction::Jump(path) => return Ok(self.jump_to_bound(path)),
            BoundAction::Command(cmd) => {
                // Dispatch exactly like typed `:` input (table commands +
                // `:!`/`:;` shell). Gated to $HOME config via `is_executing`.
                return Ok(self.dispatch_command(cmd));
            }
            BoundAction::Lua(name) => {
                // Run a $HOME-config Lua script off-thread (gated by
                // `is_executing`). Submits a job and returns; results land via
                // `Message::Wake(Wake::Lua)` → `handle_lua_done`.
                return Ok(self.apply_lua_binding(name));
            }
            BoundAction::Prompt(name) => return Ok(self.send_prompt(name)),
            BoundAction::ToggleMaskFixed(n) => {
                if *n == 1 {
                    self.state.cur_mut().masks.toggle_mask1();
                } else if *n == 2 {
                    self.state.cur_mut().masks.toggle_mask2();
                }
                self.state.rebuild_rows_keeping_cursor();
            }
        }
        let row_count = self.state.cur().rows.len();
        self.state.cur_mut().cursor.clamp(row_count);
        Ok(Vec::new())
    }
}

mod below_floor;
mod confirms;
mod held_answer;
mod prompts;

#[cfg(test)]
mod suspend_key_tests {
    use super::{PaneKeyAction, pane_suspend_key_action};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn ctrl_z() -> KeyEvent {
        KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL)
    }
    fn plain(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[test]
    fn ctrl_z_toggles_on_a_non_shell_tab_running_or_suspended() {
        // Running: ^z suspends. Suspended: ^z resumes. Both Toggle.
        assert_eq!(
            pane_suspend_key_action(ctrl_z(), false, false),
            PaneKeyAction::Toggle
        );
        assert_eq!(
            pane_suspend_key_action(ctrl_z(), false, true),
            PaneKeyAction::Toggle
        );
    }

    #[test]
    fn shell_ctrl_z_forwards_for_its_own_job_control() {
        // The bug we must NOT reintroduce: a shell tab's ^z must reach the pty,
        // not get intercepted as a spyc suspend.
        assert_eq!(
            pane_suspend_key_action(ctrl_z(), true, false),
            PaneKeyAction::Forward
        );
    }

    #[test]
    fn suspended_tab_eats_non_ctrl_z_keys() {
        // While stopped, a stray key must not be forwarded (it would "type" on
        // resume); only ^z (handled above) wakes it.
        assert_eq!(
            pane_suspend_key_action(plain('j'), false, true),
            PaneKeyAction::EatSuspended
        );
    }

    #[test]
    fn running_tab_forwards_ordinary_keys() {
        assert_eq!(
            pane_suspend_key_action(plain('j'), false, false),
            PaneKeyAction::Forward
        );
        assert_eq!(
            pane_suspend_key_action(plain('j'), true, false),
            PaneKeyAction::Forward
        );
    }
}

#[cfg(test)]
mod capture_key_tests {
    use super::PagerAction;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn capture_key_action(key: KeyEvent) -> Option<PagerAction> {
        PagerAction::of_capture_key(key)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }
    fn plain(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[test]
    fn control_keys_are_spyc_managed() {
        assert_eq!(capture_key_action(ctrl('c')), Some(PagerAction::Interrupt));
        assert_eq!(capture_key_action(ctrl('\\')), Some(PagerAction::Kill));
        assert_eq!(
            capture_key_action(ctrl('4')),
            Some(PagerAction::Kill),
            "`^\\` as the byte 0x1c, which crossterm reads as Ctrl+4 (#2466)"
        );
        assert_eq!(capture_key_action(ctrl('z')), Some(PagerAction::Background));
    }

    #[test]
    fn everything_else_forwards_so_prompts_can_be_answered() {
        // A plain `c` is a password character, not an interrupt.
        assert_eq!(capture_key_action(plain('c')), None);
        assert_eq!(capture_key_action(plain('y')), None);
        assert_eq!(
            capture_key_action(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            None
        );
    }
}
